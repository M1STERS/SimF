//! The web view of the page's panel, on Windows: WebView2, the system's own web engine, a child
//! of the window that follows the place [`SimfApp::web_page`] gives.
//!
//! It goes to no other page ([`goes`]): it asks the user about an address outside, for the
//! browser. (What a page has in it, such as a picture or a frame, may come from outside, as
//! in a browser.) It downloads nothing, has no developer tools, gives no
//! permission (camera, position…), keeps nothing between runs (a private session), and
//! has no way to speak to SimF.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use eframe::egui;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{
    NewWindowResponse, PermissionResponse, Rect, WebContext, WebView, WebViewBuilder,
    WebViewBuilderExtWindows,
};

use crate::SimfApp;
use crate::run::page::{Goes, goes};

/// The web view, while there is a page.
#[derive(Default)]
pub struct WebPageView {
    shown: Option<Shown>,
    /// The addresses outside that the page asked for since the last frame.
    outside: Rc<RefCell<Vec<String>>>,
}

struct Shown {
    // (Dropped before what it was made with.)
    view: WebView,
    _context: WebContext,
    address: String,
    /// Its place and the points' scale: on another screen the same place is other pixels.
    place: Option<(egui::Rect, f32)>,
}

impl std::fmt::Debug for WebPageView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebPageView").finish_non_exhaustive()
    }
}

/// The folder WebView2 needs for its own files. (Without one it makes it beside the
/// program.)
fn folder() -> Option<PathBuf> {
    if let Some(folder) = simf_mcu::host::portable_folder() {
        return Some(folder.join("WebView2"));
    }
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(folder.join("SimF").join("WebView2"))
}

/// `place` in the screen's pixels.
fn bounds(place: egui::Rect, scale: f32) -> Rect {
    let whole = |x: f32| f64::from((x * scale).round());
    Rect {
        position: PhysicalPosition::new(whole(place.min.x), whole(place.min.y)).into(),
        size: PhysicalSize::new(whole(place.width()), whole(place.height())).into(),
    }
}

impl WebPageView {
    /// After a frame of the window: makes, moves, hides or ends the view as `app` says.
    pub fn follow(&mut self, app: &mut SimfApp, frame: &eframe::Frame, ctx: &egui::Context) {
        let Some(page) = app.web_page() else {
            self.shown = None;
            // What it asked for goes with it.
            self.outside.borrow_mut().clear();
            return;
        };
        for address in self.outside.borrow_mut().drain(..) {
            app.page_asks(address);
        }
        if self
            .shown
            .as_ref()
            .is_some_and(|s| s.address != page.address)
        {
            self.shown = None;
        }
        let Some(shown) = &mut self.shown else {
            // Made the first time it is seen. (Once it has failed, `app` gives no place.)
            if let Some(place) = page.place {
                match self.make(&page.address, page.port, place, frame, ctx) {
                    Ok(shown) => self.shown = Some(shown),
                    Err(why) => app.web_page_failed(why),
                }
            }
            return;
        };
        // A press in the window beside the view does not take the keys from it by itself: the
        // window's own (F6, Esc) would go to the page. (If this fails, they do.)
        if shown.place.is_some() && ctx.input(|i| i.pointer.any_pressed()) {
            let _ = shown.view.focus_parent();
        }
        let place = page.place.map(|place| (place, ctx.pixels_per_point()));
        if shown.place == place {
            return;
        }
        let moved = match place {
            Some((place, scale)) => shown
                .view
                .set_bounds(bounds(place, scale))
                .and_then(|()| shown.view.set_visible(true)),
            // The keys go to the window again.
            None => shown
                .view
                .set_visible(false)
                .and_then(|()| shown.view.focus_parent()),
        };
        shown.place = place;
        if let Err(e) = moved {
            app.web_page_failed(e.to_string());
        }
    }

    fn make(
        &self,
        address: &str,
        port: u16,
        place: egui::Rect,
        frame: &eframe::Frame,
        ctx: &egui::Context,
    ) -> Result<Shown, String> {
        let mut context = WebContext::new(folder());
        let ask = {
            let (outside, ctx) = (self.outside.clone(), ctx.clone());
            move |url: &str| {
                outside.borrow_mut().push(url.to_string());
                ctx.request_repaint();
            }
        };
        let ask_too = ask.clone();
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(address)
            .with_bounds(bounds(place, ctx.pixels_per_point()))
            .with_incognito(true)
            .with_devtools(false)
            .with_clipboard(false)
            .with_general_autofill_enabled(false)
            .with_browser_accelerator_keys(false)
            .with_default_context_menus(false)
            .with_navigation_handler(move |url| {
                let to = goes(&url, port);
                if to == Goes::Browser {
                    ask(&url);
                }
                to == Goes::Here
            })
            .with_new_window_req_handler(move |url, _| {
                if goes(&url, port) != Goes::Nowhere {
                    ask_too(&url);
                }
                NewWindowResponse::Deny
            })
            .with_download_started_handler(|_, _| false)
            .with_permission_handler(|_| PermissionResponse::Deny)
            .build_as_child(frame)
            .map_err(|e| e.to_string())?;
        Ok(Shown {
            view,
            _context: context,
            address: address.to_string(),
            place: Some((place, ctx.pixels_per_point())),
        })
    }
}
