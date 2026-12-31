//! SimF's graphical interface: the window, apart from `main`, so that tests can drive
//! it headless with `egui_kittest`.
//!
//! The schematic itself (its file, undo, nets and netlist) is `simf_schematic`'s; this
//! crate only shows it.

mod app;
pub mod appearance;
pub mod arduino_cli;
mod canvas;
mod cargo_project;
mod code;
mod dialog;
mod editor;
pub mod examples;
mod icons;
pub mod knob;
pub mod notice;
pub mod picture;
mod properties;
pub mod recent;
pub mod run;
mod runner;
pub mod rust_tools;
mod said;
pub mod settings;
mod slider;
mod theme;
pub mod updates;
pub mod waves;
#[cfg(windows)]
pub mod web_view;

pub use app::{
    Drawer, FindRust, GeneratorKey, GeneratorView, KEYS, KeyGroup, Message, Monitor,
    SERIAL_NOT_IN_TIME, SerialPort, Servers, SimfApp, WebPage,
};
pub use canvas::{GeneratorFace, KNOB_NOTCH, MeterFace, ProbeTag, ScopeFace, TagState, View};
pub use code::lsp::{Link, Reads, Setup};
pub use editor::Tool;

/// Puts SimF's look (colours, fonts) on `ctx`. The window does it itself on its first
/// frame; `simf-gui` does it before, from eframe's creation context.
pub fn apply_theme(ctx: &eframe::egui::Context) {
    theme::apply(ctx);
}

/// SimF's icon, for the window's title bar and the task bar (256 × 256).
pub fn window_icon() -> eframe::egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the icon shipped in assets/ is a valid PNG")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_icon_is_256_pixels_square() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        // Transparent corners: the icon is a shape, not a square.
        assert_eq!(icon.rgba[3], 0);
    }
}
