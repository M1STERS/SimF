//! The serial terminal, a tab of the bottom pane: what the live run's chips send over
//! USART0, and a line to type into a board's USB-serial line or a `uart()` source.

use eframe::egui::{self, RichText};

use super::SimfApp;
use crate::run::{BAUDS, DEFAULT_BAUD, Ending, Terminal, UsbLine, line_bytes};

/// The terminal and its settings. Its output stays after a live run ends, until the
/// next one starts.
#[derive(Debug)]
pub(super) struct SerialPane {
    pub(super) terminal: Terminal,
    /// The boards' USB-serial lines of the last live run.
    pub(super) usb: Vec<UsbLine>,
    /// The `uart()` sources of the last live run (the USB lines' too).
    pub(super) sources: Vec<String>,
    /// The port chosen (a [`SerialPort`]'s label).
    port: Option<String>,
    line: String,
    ending: Ending,
    /// The baud rate of the USB lines of the next live run.
    pub(super) baud: u32,
    /// Whether the bottom pane shows the terminal rather than the netlist.
    pub(super) shown: bool,
}

impl Default for SerialPane {
    fn default() -> Self {
        SerialPane {
            terminal: Terminal::default(),
            usb: Vec::new(),
            sources: Vec::new(),
            port: None,
            line: String::new(),
            ending: Ending::default(),
            baud: DEFAULT_BAUD,
            shown: false,
        }
    }
}

/// Where the terminal reads and types: a board (its chip's output, its USB line), a
/// chip that only sends, or a `uart()` source that only types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialPort {
    /// Its name in the terminal: the part's, or the source's.
    pub label: String,
    /// The part whose chip's output it shows.
    pub part: Option<String>,
    /// The source it types into.
    pub source: Option<String>,
}

impl SerialPane {
    /// Starts over for a new live run.
    pub(super) fn begin(&mut self, usb: Vec<UsbLine>) {
        self.terminal.clear();
        self.usb = usb;
        self.sources.clear();
        if !self.usb.is_empty() {
            self.shown = true;
        }
    }

    /// The ports: each board with a USB line, then each other chip that sent, then
    /// each other `uart()` source.
    pub(super) fn ports(&self) -> Vec<SerialPort> {
        let mut ports: Vec<SerialPort> = self
            .usb
            .iter()
            .map(|u| SerialPort {
                label: u.part.clone(),
                part: Some(u.part.clone()),
                source: Some(u.source.clone()),
            })
            .collect();
        for part in self.terminal.parts() {
            if !ports.iter().any(|p| p.label.eq_ignore_ascii_case(part)) {
                ports.push(SerialPort {
                    label: part.to_string(),
                    part: Some(part.to_string()),
                    source: None,
                });
            }
        }
        for source in &self.sources {
            let usb = self
                .usb
                .iter()
                .any(|u| u.source.eq_ignore_ascii_case(source));
            if !usb && !ports.iter().any(|p| p.label.eq_ignore_ascii_case(source)) {
                ports.push(SerialPort {
                    label: source.clone(),
                    part: None,
                    source: Some(source.clone()),
                });
            }
        }
        ports
    }

    /// The port chosen, or the first.
    fn port(&self) -> Option<SerialPort> {
        let ports = self.ports();
        self.port
            .as_ref()
            .and_then(|l| ports.iter().find(|p| &p.label == l).cloned())
            .or_else(|| ports.into_iter().next())
    }
}

impl SimfApp {
    /// What part `part`'s chip sent over USART0 in the live run (the last one, once it
    /// ended), as the terminal shows it.
    pub fn serial_output(&self, part: &str) -> String {
        self.serial.terminal.text(part)
    }

    /// The terminal's ports, as it lists them.
    pub fn serial_ports(&self) -> Vec<SerialPort> {
        self.serial.ports()
    }

    /// Types `text` and the terminal's line ending into port `port` (a board with a
    /// USB line, or a `uart()` source) of the live run, as Send does.
    pub fn send_serial(&mut self, port: &str, text: &str) -> Result<(), String> {
        let live = self
            .live
            .as_ref()
            .ok_or("no live run: start one to type into it")?;
        let ports = self.serial.ports();
        let port = ports
            .iter()
            .find(|p| p.label.eq_ignore_ascii_case(port))
            .ok_or_else(|| format!("`{port}` is not a port of this run"))?;
        let source = port
            .source
            .as_ref()
            .ok_or_else(|| format!("`{}` only sends: nothing types into it", port.label))?;
        live.job
            .type_bytes(source, &line_bytes(text, self.serial.ending))
    }

    /// Sets the line ending typed after each line.
    pub fn set_serial_ending(&mut self, ending: Ending) {
        self.serial.ending = ending;
    }

    /// Sets the baud rate of the boards' USB lines from the next live run on.
    pub fn set_serial_baud(&mut self, baud: u32) {
        self.serial.baud = baud;
    }

    /// The bottom pane's tabs, when there is a terminal to show: the netlist and the
    /// terminal. Returns whether the terminal is shown.
    pub(super) fn bottom_tabs(&mut self, ui: &mut egui::Ui) -> bool {
        let any = !self.serial.ports().is_empty() || self.serial.shown;
        if any {
            if ui
                .selectable_label(!self.serial.shown, RichText::new("Netlist").strong())
                .clicked()
            {
                self.serial.shown = false;
            }
            if ui
                .selectable_label(self.serial.shown, RichText::new("Serial").strong())
                .clicked()
            {
                self.serial.shown = true;
            }
        } else {
            ui.strong("Netlist");
        }
        any && self.serial.shown
    }

    /// The terminal: the port, its output, and the line to send.
    pub(super) fn serial_ui(&mut self, ui: &mut egui::Ui) {
        let ports = self.serial.ports();
        let chosen = self.serial.port();
        ui.horizontal(|ui| {
            ui.label("Port");
            egui::ComboBox::from_id_salt("serial port")
                .selected_text(chosen.as_ref().map_or("none", |p| p.label.as_str()))
                .show_ui(ui, |ui| {
                    for p in &ports {
                        let selected = chosen.as_ref() == Some(p);
                        if ui.selectable_label(selected, &p.label).clicked() {
                            self.serial.port = Some(p.label.clone());
                        }
                    }
                });
            ui.separator();
            ui.label("Baud");
            egui::ComboBox::from_id_salt("serial baud")
                .selected_text(self.serial.baud.to_string())
                .show_ui(ui, |ui| {
                    for b in BAUDS {
                        ui.selectable_value(&mut self.serial.baud, b, b.to_string());
                    }
                })
                .response
                .on_hover_text("The boards' USB-serial lines: from the next live run on");
            egui::ComboBox::from_id_salt("serial ending")
                .selected_text(self.serial.ending.label())
                .show_ui(ui, |ui| {
                    for e in Ending::ALL {
                        ui.selectable_value(&mut self.serial.ending, e, e.label());
                    }
                });
            if ui.button("Clear").clicked() {
                self.serial.terminal.clear();
            }
        });
        let typing = chosen.as_ref().and_then(|p| p.source.clone());
        let mut send = false;
        ui.horizontal(|ui| {
            let can = self.live.is_some() && typing.is_some();
            let field = ui.add_enabled(
                can,
                egui::TextEdit::singleline(&mut self.serial.line)
                    .hint_text(match (&self.live, &typing) {
                        (None, _) => "Start a live run (Shift+F5) to type into it",
                        (Some(_), None) => "This port only sends",
                        (Some(_), Some(_)) => "Type a line, Enter to send",
                    })
                    .desired_width(ui.available_width() - 60.0),
            );
            if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                send = true;
                field.request_focus();
            }
            if ui.add_enabled(can, egui::Button::new("Send")).clicked() {
                send = true;
            }
        });
        if send && let Some(port) = &chosen {
            let line = std::mem::take(&mut self.serial.line);
            if let Err(e) = self.send_serial(&port.label, &line) {
                self.status = Some(e);
            }
        }
        let text = chosen
            .as_ref()
            .and_then(|p| p.part.as_ref())
            .map(|part| self.serial.terminal.text(part))
            .unwrap_or_default();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if text.is_empty() {
                    ui.label(RichText::new("Nothing received yet").weak());
                } else {
                    ui.label(RichText::new(text).monospace());
                }
            });
    }
}
