//! `simf-gui`: SimF's window.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use simf_gui::SimfApp;
use simf_schematic::Document;

#[derive(Debug, Parser)]
#[command(
    name = "simf-gui",
    version,
    about = "SimF electronics simulator: the window"
)]
struct Cli {
    /// A schematic (`.simf`) to open, or waveforms (`.raw`) to view.
    file: Option<PathBuf>,
    /// A folder to look in for components and included files after the schematic's
    /// own, as with `simf run --lib`. Can be given several times.
    #[arg(long = "lib", value_name = "DIR")]
    libraries: Vec<PathBuf>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let app = match &cli.file {
        None => SimfApp::new(Document::default(), cli.libraries),
        Some(path) => match SimfApp::from_path(path, cli.libraries) {
            Ok(app) => app,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 800.0])
            .with_title("SimF"),
        ..eframe::NativeOptions::default()
    };
    match eframe::run_native("SimF", options, Box::new(|_| Ok(Box::new(app)))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
