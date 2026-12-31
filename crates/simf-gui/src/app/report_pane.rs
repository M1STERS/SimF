//! Help › Report a bug…: the text of a new issue of SimF's project on GitHub, shown before
//! anything opens. SimF sends nothing: the user's browser opens GitHub with the text, and the
//! user writes the rest there and sends it. The text has the versions of SimF and of the
//! system, and nothing of the circuit, the files or the user.

use std::fmt::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use eframe::egui::{self, Frame, Id, RichText};

use super::SimfApp;
use crate::dialog::{Buttons, Pressed};
use crate::theme;

/// Where a new issue is written.
const NEW: &str = "https://github.com/M1STERS/SimF/issues/new";

/// The text, while the window is open.
#[derive(Debug, Default)]
pub(super) struct ReportPane {
    text: Option<String>,
}

/// The text of a report, for this SimF on `system`.
fn text(system: &str) -> String {
    format!(
        "SimF {} on {system}\n\n### What I did\n\n\n### What I expected\n\n\n### What happened\n\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// The page of a new issue that already has `text`.
fn page(text: &str) -> String {
    let mut page = format!("{NEW}?body=");
    for byte in text.bytes() {
        // (RFC 3986, 2.3: the characters that stand for themselves.)
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            page.push(byte.into());
        } else {
            let _ = write!(page, "%{byte:02X}");
        }
    }
    page
}

/// The system's name and version, without anything of this computer or its user.
fn system() -> String {
    if !cfg!(windows) {
        return format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);
    }
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:/Windows".into());
    let mut command = Command::new(Path::new(&root).join("System32/cmd.exe"));
    command.args(["/D", "/C", "ver"]).stdin(Stdio::null());
    let said = simf_mcu::host::background(&mut command, 0).output();
    windows(&said.map_or(String::new(), |ran| {
        String::from_utf8_lossy(&ran.stdout).into_owned()
    }))
}

/// Windows as `ver` tells it, in any language: `Microsoft Windows [Version 10.0.26100.1]`.
fn windows(ver: &str) -> String {
    let inside = |c: char| c.is_ascii_digit() || c == '.';
    let mut words = ver.split(|c| !inside(c));
    let Some(version) = words.find(|w| w.split('.').count() == 4) else {
        return "Windows".into();
    };
    // Windows 11 is version 10.0 too, from the build 22000 on.
    let build = version.split('.').nth(2).and_then(|b| b.parse().ok());
    let name = match build {
        Some(22_000u32..) => "Windows 11",
        _ if version.starts_with("10.0.") => "Windows 10",
        _ => "Windows",
    };
    format!("{name} ({version})")
}

impl SimfApp {
    /// Opens the window, as Help › Report a bug… does.
    pub fn report_a_bug(&mut self) {
        self.report.text = Some(text(&system()));
    }

    /// Whether the window is open.
    pub(super) fn report_open(&self) -> bool {
        self.report.text.is_some()
    }

    /// The window.
    pub(super) fn report_dialog(&mut self, ctx: &egui::Context) {
        let Some(text) = &self.report.text else {
            return;
        };
        let mut pressed = None;
        let modal = egui::Modal::new(Id::unique("report a bug")).show(ctx, |ui| {
            let colors = theme::of(ui.ctx());
            ui.set_width(520.0);
            ui.heading("Report a bug");
            ui.label(
                "SimF's bugs are kept on GitHub. Open GitHub shows a new report in your browser \
                 with this text: write the rest there, and send it with its button.",
            );
            ui.add_space(6.0);
            Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(text.trim_end()).monospace());
            });
            ui.add_space(6.0);
            ui.label(
                "You need a GitHub account, and everyone can read the reports: leave out what is \
                 private.",
            );
            ui.label(
                RichText::new(
                    "SimF sends nothing by itself, and adds nothing about your circuit, your \
                     files or you. A small circuit that shows the bug helps, if you want to \
                     attach one there.",
                )
                .color(colors.weak),
            );
            pressed = Buttons::new("Open GitHub")
                .other("Copy", String::new())
                .show(ui);
        });
        let pressed = pressed.or(modal.should_close().then_some(Pressed::Cancel));
        match pressed {
            // The window stays: the text can be copied and the page opened.
            Some(Pressed::Other) => {
                ctx.copy_text(text.clone());
                self.status = Some("The report's text is copied".into());
            }
            Some(Pressed::Main) => {
                ctx.open_url(egui::OpenUrl::new_tab(page(text)));
                self.report.text = None;
            }
            Some(Pressed::Cancel) => self.report.text = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_of_windows_is_read_in_any_language() {
        let said = "\r\nMicrosoft Windows [Version 10.0.26100.4061]\r\n";
        assert_eq!(windows(said), "Windows 11 (10.0.26100.4061)");
        let said = "\r\nMicrosoft Windows [Versión 10.0.19045.5854]\r\n";
        assert_eq!(windows(said), "Windows 10 (10.0.19045.5854)");
        assert_eq!(windows(""), "Windows");
    }

    /// RFC 3986, 2.1: a character that would mean something else is `%` and its byte.
    #[test]
    fn the_text_goes_whole_into_the_address() {
        assert_eq!(
            page("a b&c=#\né~"),
            format!("{NEW}?body=a%20b%26c%3D%23%0A%C3%A9~")
        );
    }
}
