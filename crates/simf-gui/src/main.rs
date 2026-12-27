//! `simf-gui`: SimF's window.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use simf_gui::appearance::Appearance;
use simf_gui::recent::RecentFiles;
use simf_gui::{Servers, SimfApp};
use simf_schematic::Document;

#[derive(Debug, Parser)]
#[command(
    name = "simf-gui",
    version,
    about = "SimF electronics simulator: the window"
)]
struct Cli {
    /// A schematic (`.simf`) to open, or waveforms (`.raw`, `.simr`) to view.
    file: Option<PathBuf>,
    /// A folder to look in for components and included files after the schematic's
    /// own, as with `simf run --lib`. Can be given several times.
    #[arg(long = "lib", value_name = "DIR")]
    libraries: Vec<PathBuf>,
    /// The theme to start with, whatever was chosen in the window: `simf` is SimF's own
    /// look. It lasts until the window is closed or another theme is chosen.
    #[arg(long, value_name = "NAME")]
    theme: Option<String>,
}

/// The window: SimF, and over its page's panel the system's web view, where SimF has one.
struct Window {
    app: SimfApp,
    #[cfg(windows)]
    page: simf_gui::web_view::WebPageView,
}

impl Window {
    #[allow(unused_mut)]
    fn new(mut app: SimfApp) -> Window {
        #[cfg(windows)]
        app.offer_web_page();
        Window {
            app,
            #[cfg(windows)]
            page: Default::default(),
        }
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
        #[cfg(windows)]
        {
            let ctx = ui.ctx().clone();
            self.page.follow(&mut self.app, frame, &ctx);
        }
    }

    fn on_exit(&mut self) {
        self.app.appearance_mut().keep_all();
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut look = Appearance::for_user();
    if let Some(name) = &cli.theme
        && let Err(e) = look.wear_for_session(name)
    {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    let mut app = match &cli.file {
        None => {
            let mut app = SimfApp::new(Document::default(), cli.libraries);
            app.show_start_page();
            app
        }
        Some(path) => match SimfApp::from_path(path, cli.libraries) {
            Ok(app) => app,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    if let Some(folder) = simf_models::models_folder() {
        app.set_models_folder(folder);
    }
    app.set_servers(Servers::system());
    app.use_recent_list(RecentFiles::for_user());
    let viewport = look.viewport();
    app.use_appearance(look);
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_title("SimF")
            .with_icon(simf_gui::window_icon()),
        ..eframe::NativeOptions::default()
    };
    match eframe::run_native(
        "SimF",
        options,
        Box::new(|cc| {
            // Before the first frame, so no frame is drawn in egui's own look.
            simf_gui::apply_theme(&cc.egui_ctx);
            app.appearance_mut().dress(&cc.egui_ctx);
            Ok(Box::new(Window::new(app)))
        }),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
