//! The page's panel: a chip's page in a small panel over the sheet, so that the circuit and
//! the page are worked together. The system's own web view shows it, which is not drawn by
//! egui: `web_view` puts it over the place this panel keeps for it, where
//! [`SimfApp::web_page`] says. Offered only where there is such a view
//! ([`SimfApp::offer_web_page`]).
//!
//! The view is always above what egui draws, so it hides while a menu, a dialog or a window
//! is over its place. (A tip may lie under it.)

use eframe::egui::{self, RichText};

use super::SimfApp;
use crate::dialog::{Buttons, Pressed};
use crate::icons::{self, Icon, Look};
use crate::theme;

/// The panel's size at first: the largest that leaves the circuit clear, or the first.
const SIZES: [egui::Vec2; 3] = [
    egui::Vec2::new(360.0, 280.0),
    egui::Vec2::new(300.0, 240.0),
    egui::Vec2::new(240.0, 200.0),
];
/// The least it can be made.
const LEAST: egui::Vec2 = egui::Vec2::new(220.0, 160.0);
/// From the sheet's edges, at first.
const GAP: f32 = 12.0;
/// A sheet lower than this has no room for it.
const LOW: f32 = 100.0;

/// Which page the web view shows, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct WebPage {
    /// The page's address.
    pub address: String,
    /// Its port on this computer.
    pub port: u16,
    /// Its place in the window, in points; `None` while it hides.
    pub place: Option<egui::Rect>,
}

/// The state of the panel.
#[derive(Debug, Default)]
pub(super) struct PagePanel {
    /// Whether this system has a web view.
    offered: bool,
    on: bool,
    /// The part whose page it shows.
    part: String,
    /// Its place, in the frame drawn last.
    place: Option<egui::Rect>,
    /// The page's address and port, while its port is open: read once a frame.
    at: Option<(String, u16)>,
    /// How many documents there were before this one: each has the panel at its own place.
    document: usize,
    /// An address outside that the page wants to open: the user is asked.
    asks: Option<String>,
    /// The user has said no: the page asks no more, or it could hold the window.
    refused: bool,
    /// Why the web view cannot show it.
    failed: Option<String>,
}

impl PagePanel {
    /// Forgets the page: its document or its port is going away.
    pub(super) fn forget(&mut self) {
        *self = PagePanel {
            offered: self.offered,
            document: self.document,
            ..PagePanel::default()
        };
    }

    /// Another document comes.
    pub(super) fn next_document(&mut self) {
        self.forget();
        self.document += 1;
    }

    /// What egui keeps the panel's place and size by.
    fn id(&self) -> egui::Id {
        egui::Id::unique(("page panel", self.document, &self.part))
    }
}

impl SimfApp {
    /// Says that this system has a web view, which shows a page where
    /// [`SimfApp::web_page`] says.
    pub fn offer_web_page(&mut self) {
        self.page.offered = true;
    }

    pub(super) fn has_web_page(&self) -> bool {
        self.page.offered
    }

    /// The address and port of the panel's page, while its port is open.
    fn page_at(&self) -> Option<(String, u16)> {
        if !self.page.offered || self.page.part.is_empty() {
            return None;
        }
        let address = self.page_address(&self.page.part)?;
        let port = address.trim_end_matches('/').rsplit(':').next()?;
        let port = port.parse().ok()?;
        Some((address, port))
    }

    /// Whether the page's panel is over the sheet: from Show here until its port closes,
    /// unless the user hides it. It is on the Circuit tab only.
    pub fn page_shown(&self) -> bool {
        self.page.on
            && !self.waves_only
            && !self.start
            && !self.code_shown()
            && self.page.at.is_some()
    }

    /// Shows the page of part `part` in a panel over the sheet, once its port is open
    /// ([`SimfApp::open_page`]), as Show here does.
    pub fn show_page(&mut self, part: &str) {
        self.page.part = part.to_string();
        self.page.failed = None;
        self.page.refused = false;
        self.page.at = self.page_at();
        self.show_code(false);
        self.page.on = true;
    }

    /// Each frame: once the page's port has closed, nothing of the page is left.
    pub(super) fn follow_page(&mut self) {
        self.page.place = None;
        let at = self.page_at();
        if self.page.at.is_some() && at.is_none() {
            self.page.forget();
        }
        self.page.at = at;
    }

    /// The page the web view shows, or none: then there is no view. Hidden, it stays as it
    /// is.
    pub fn web_page(&self) -> Option<WebPage> {
        let (address, port) = self.page.at.clone()?;
        let place = self.page.place.filter(|_| self.page_shown());
        Some(WebPage {
            address,
            port,
            place,
        })
    }

    /// The page wants to open `address`, outside it: the user is asked whether the browser
    /// opens it. One question at a time, and none after a no until the page is shown anew
    /// ([`SimfApp::show_page`]).
    pub fn page_asks(&mut self, address: String) {
        if !self.page.refused {
            self.page.asks.get_or_insert(address);
        }
    }

    /// The web view cannot show the page: why.
    pub fn web_page_failed(&mut self, why: String) {
        self.page.failed = Some(why);
    }

    /// The panel over the sheet, which is at `sheet`: its header, by which it is moved, and
    /// a place for the web view, or why there is none.
    pub(super) fn page_panel(&mut self, ctx: &egui::Context, sheet: egui::Rect) {
        let colors = theme::of(ctx);
        if !self.page_shown() || sheet.height() < LOW {
            return;
        }
        // The edges stay egui's: they resize the panel.
        let frame = egui::Frame::new()
            .fill(colors.chrome)
            .stroke(egui::Stroke::new(1.0, colors.field_line))
            .corner_radius(8)
            .inner_margin(8);
        // Clear of the circuit, the first time; then where and as large as the user has it.
        let id = self.page.id();
        let known = egui::AreaState::load(ctx, id).is_some();
        let first = if known {
            sheet
        } else {
            first_place(sheet, &self.parts_on_screen())
        };
        egui::Window::new("The chip's page")
            .id(id)
            .title_bar(false)
            .frame(frame)
            .default_rect(first)
            .min_size(LEAST.min(sheet.size()))
            .constrain_to(sheet)
            .show(ctx, |ui| {
                self.page_header(ui);
                ui.add_space(4.0);
                self.page_body(ui);
            });
    }

    /// Where each part is drawn, in the window's points.
    fn parts_on_screen(&self) -> Vec<egui::Rect> {
        let schematic = self.document.schematic();
        let parts = schematic.parts.iter().filter_map(|part| {
            let only = std::collections::BTreeSet::from([part.id]);
            let (low, high) = simf_schematic::bounds(schematic, &self.catalog, Some(&only))?;
            let (low, high) = (self.view.screen(low)?, self.view.screen(high)?);
            // (Its name and value are beside it.)
            Some(egui::Rect::from_min_max(low, high).expand(2.0 * self.view.scale))
        });
        parts.collect()
    }

    fn page_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hide =
                    icons::button(ui, Icon::Close, None, "Hide the page", Look::Quiet, false);
                if hide
                    .on_hover_text("Show here, in the Network tab, shows it again")
                    .clicked()
                {
                    self.page.on = false;
                }
                let out = icons::button(
                    ui,
                    Icon::OpenOutside,
                    None,
                    "Open the page in the browser",
                    Look::Quiet,
                    false,
                );
                if out.clicked()
                    && let Some((address, _)) = self.page.at.clone()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(address));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let title = format!("{}'s page", self.page.part);
                    // (Not selectable: a drag there moves the panel.)
                    ui.add(
                        egui::Label::new(RichText::new(title).strong())
                            .truncate()
                            .selectable(false),
                    );
                });
            });
        });
    }

    fn page_body(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        let place = ui.available_rect_before_wrap();
        let Some(why) = &self.page.failed else {
            ui.allocate_rect(place, egui::Sense::hover());
            self.page.place = Some(place);
            return;
        };
        let text = format!("The page cannot be shown in the window: {why}");
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| ui.label(RichText::new(text).color(colors.warn)));
    }

    /// The question about an address outside; then whether something is over the page.
    pub(super) fn page_question(&mut self, ctx: &egui::Context) {
        let colors = theme::of(ctx);
        if let Some(address) = self.page.asks.clone() {
            let mut answer = None;
            let modal = egui::Modal::new(egui::Id::unique("page asks")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading("Open this address in your browser?");
                ui.add_space(4.0);
                ui.label("The chip's page wants to open an address outside it:");
                ui.add(egui::Label::new(RichText::new(shortened(&address)).monospace()).wrap());
                ui.label(
                    RichText::new("If you do not, it asks no more until you press Show here.")
                        .color(colors.weak),
                );
                // The page opens this question, maybe while the user types in it.
                let buttons = Buttons::new("Open").cancel("Do not open").without_enter();
                answer = buttons.show(ui).map(|choice| choice == Pressed::Main);
            });
            if modal.should_close() {
                answer = answer.or(Some(false));
            }
            if let Some(open) = answer {
                self.page.asks = None;
                self.page.refused = !open;
                if open {
                    ctx.open_url(egui::OpenUrl::new_tab(address));
                }
            }
        }
        let id = self.page.id();
        let hidden =
            |place| covered(ctx, id, place) || ctx.memory(|m| m.top_modal_layer().is_some());
        if self.page.place.is_some_and(hidden) {
            self.page.place = None;
        }
    }
}

/// Where the panel is first, in a corner of `sheet`: the largest of [`SIZES`] that covers none
/// of `parts`, or the first where it covers least. The lower right corner before the others.
fn first_place(sheet: egui::Rect, parts: &[egui::Rect]) -> egui::Rect {
    let room = sheet.shrink(GAP);
    let corners = [
        egui::Align2::RIGHT_BOTTOM,
        egui::Align2::LEFT_BOTTOM,
        egui::Align2::RIGHT_TOP,
        egui::Align2::LEFT_TOP,
    ];
    let covered = |panel: &egui::Rect| -> f32 {
        let common = parts.iter().map(|p| p.intersect(*panel));
        common.filter(|c| c.is_positive()).map(|c| c.area()).sum()
    };
    let best = |size: egui::Vec2| {
        let places = corners.map(|c| c.align_size_within_rect(size.min(room.size()), room));
        let least = places
            .into_iter()
            .min_by(|a, b| covered(a).total_cmp(&covered(b)));
        least.expect("four corners")
    };
    let clear = SIZES.into_iter().map(best).find(|p| covered(p) == 0.0);
    clear.unwrap_or_else(|| best(SIZES[0]))
}

/// `address`, its end left out if the question would not fit in the window.
fn shortened(address: &str) -> String {
    const MOST: usize = 300;
    match address.char_indices().nth(MOST) {
        None => address.to_string(),
        Some((end, _)) => {
            let more = address[end..].chars().count();
            format!("{}… (and {more} characters more)", &address[..end])
        }
    }
}

/// Whether a menu, a dialog or another window is over `place`, or under the panel `panel`
/// there: the web view would be above it too.
fn covered(ctx: &egui::Context, panel: egui::Id, place: egui::Rect) -> bool {
    ctx.memory(|m| {
        m.areas().visible_layer_ids().into_iter().any(|layer| {
            matches!(layer.order, egui::Order::Middle | egui::Order::Foreground)
                && layer.id != panel
                && m.area_rect(layer.id).is_some_and(|r| r.intersects(place))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_document_has_no_page_yet_but_may_have_one() {
        let mut page = PagePanel {
            offered: true,
            on: true,
            part: "U1".into(),
            place: None,
            at: Some(("http://127.0.0.1:1/".into(), 1)),
            document: 3,
            refused: true,
            asks: Some("https://example.com/".into()),
            failed: Some("why".into()),
        };
        page.forget();
        assert!(page.offered && !page.on && page.part.is_empty());
        assert!(page.asks.is_none() && page.failed.is_none());
        assert!(page.at.is_none() && !page.refused);
    }

    #[test]
    fn the_panel_s_place_is_of_its_document_and_part() {
        let mut app = SimfApp::new(simf_schematic::Document::default(), Vec::new());
        app.show_page("XDevKit1");
        let first = app.page.id();
        // The next run's page is where this one's was.
        app.page.forget();
        app.show_page("XDevKit1");
        assert_eq!(app.page.id(), first);
        app.show_page("XDevKit2");
        assert_ne!(app.page.id(), first);
        // Another document's part of the same name.
        app.forget_runs();
        app.show_page("XDevKit1");
        assert_ne!(app.page.id(), first);
    }

    #[test]
    fn the_panel_opens_where_it_covers_least() {
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
        };
        let sheet = rect(100.0, 50.0, 1000.0, 600.0);
        let at = |parts: &[egui::Rect]| first_place(sheet, parts);
        // 12 from the edges.
        assert_eq!(at(&[]), rect(728.0, 358.0, 360.0, 280.0));
        let led = rect(900.0, 500.0, 50.0, 50.0);
        assert_eq!(at(&[led]), rect(112.0, 358.0, 360.0, 280.0));
        let knob = rect(150.0, 450.0, 50.0, 50.0);
        assert_eq!(at(&[led, knob]), rect(728.0, 62.0, 360.0, 280.0));
        // Smaller, where that is enough to leave all clear: over the chip, no; beside it.
        let chip = rect(400.0, 70.0, 420.0, 100.0);
        assert_eq!(at(&[led, knob, chip]), rect(848.0, 62.0, 240.0, 200.0));
        // Something everywhere: the least of it.
        let small = rect(1000.0, 100.0, 10.0, 10.0);
        let other = rect(150.0, 100.0, 50.0, 50.0);
        let all = [led, knob, chip, other, small, rect(1050.0, 600.0, 9.0, 9.0)];
        assert_eq!(at(&all).size(), SIZES[0]);
    }

    #[test]
    fn a_long_address_leaves_room_for_the_answer() {
        let short = "https://example.com/é".to_string();
        assert_eq!(shortened(&short), short);
        let long = short + &"é".repeat(5000);
        let shown = shortened(&long);
        assert!(shown.starts_with("https://example.com/éé"), "{shown}");
        assert!(shown.ends_with("é… (and 4721 characters more)"), "{shown}");
        assert!(shown.chars().count() < 350);
    }
}
