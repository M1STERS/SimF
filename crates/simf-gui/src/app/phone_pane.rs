//! The Phone tab of the bottom drawer: SimF's phone, beside the circuit's chips. It is there
//! once a program of the live run has used Bluetooth. It looks for devices, shows a Bluetooth
//! LE device's values to read, write and follow, and is a terminal for a Bluetooth serial
//! line. What is typed here is not saved.

use std::collections::HashMap;

use eframe::egui::{self, RichText};
use simf_core::BluetoothKind;
use simf_radio::phone::{
    Action, Characteristic, Connected, Found, Question, Service, Uuid, View, address_text,
    properties,
};

use super::SimfApp;
use super::serial_pane::pane_frame;
use crate::theme;

/// The most of a serial line that is kept.
const KEPT: usize = 20_000;
/// The most bytes of a value that are shown.
const SHOWN: usize = 64;

/// What is typed for a value.
#[derive(Debug, Clone, Default)]
struct Typed {
    text: String,
    hex: bool,
}

/// The state of the tab that is the window's.
#[derive(Debug, Default)]
pub(super) struct PhonePane {
    /// By the value's handle, for the device connected last.
    typed: HashMap<u16, Typed>,
    number: String,
    /// The terminal: what came and went, and the line being typed.
    terminal: String,
    line: String,
    /// The device the above is about.
    device: Option<String>,
    /// The run whose phone was told of.
    told: Option<u64>,
}

/// `text` as bytes in hexadecimal: `01 ff`, `0x01ff`, with spaces or commas or none.
fn hex(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || ",:-".contains(c)) {
        let word = word.strip_prefix("0x").unwrap_or(word);
        if !word.is_ascii() || !word.len().is_multiple_of(2) {
            return None;
        }
        for k in (0..word.len()).step_by(2) {
            let two = &word[k..k + 2];
            // (`from_str_radix` takes a sign.)
            if !two.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            bytes.push(u8::from_str_radix(two, 16).ok()?);
        }
    }
    Some(bytes)
}

/// A value as a person reads it: as text if it is some, as a number if it is short (the
/// lowest byte first, as Bluetooth's own values), and its bytes.
fn value_text(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "empty".into();
    }
    let mut parts = Vec::new();
    let text = std::str::from_utf8(bytes).ok();
    let shown = |t: &&str| !t.chars().any(|c| c.is_control() && c != '\n' && c != '\r');
    if let Some(text) = text.filter(shown).filter(|_| bytes.len() > 1) {
        let cut: String = text.chars().take(SHOWN).collect();
        let more = if cut.len() < text.len() { "…" } else { "" };
        parts.push(format!("\"{}{more}\"", cut.trim_end()));
    } else if bytes.len() <= 4 {
        let number = bytes
            .iter()
            .rev()
            .fold(0u32, |n, b| (n << 8) | u32::from(*b));
        parts.push(number.to_string());
    }
    let bytes_shown = bytes.iter().take(SHOWN / 4);
    let mut all: Vec<String> = bytes_shown.map(|b| format!("{b:02X}")).collect();
    if bytes.len() > SHOWN / 4 {
        all.push(format!("… ({} bytes)", bytes.len()));
    }
    parts.push(all.join(" "));
    parts.join("  ·  ")
}

/// What something is called: its description, else the standard's name, else its number.
fn called(uuid: Uuid, description: Option<&str>) -> String {
    match (description, uuid.name()) {
        (Some(text), _) if !text.is_empty() => text.to_string(),
        (_, Some(name)) => name.to_string(),
        _ => uuid.to_string(),
    }
}

/// A device's name, else its address.
fn device_text(name: Option<&str>, address: simf_core::BluetoothAddress) -> String {
    match name {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => address_text(address),
    }
}

impl SimfApp {
    /// What SimF's phone shows in the live run, once a program has used Bluetooth.
    pub fn phone(&self) -> Option<View> {
        self.live.as_ref()?.job.phone()
    }

    /// Does `action` with the phone, as the Phone tab does.
    pub fn phone_act(&mut self, action: Action) {
        if let Some(live) = &self.live {
            let _ = live.job.phone_act(action);
        }
    }

    /// Takes what the phone's serial line said, and says once in a run that the phone is there.
    pub(super) fn poll_phone(&mut self) {
        let Some(live) = &self.live else { return };
        let Some(view) = live.job.phone() else { return };
        let line = live.job.take_phone_line();
        let run = live.generation;
        let pane = &mut self.phone_pane;
        if pane.told != Some(run) {
            *pane = PhonePane {
                told: Some(run),
                ..PhonePane::default()
            };
            self.status =
                Some("The program uses Bluetooth: SimF's phone is in the Phone tab".into());
        }
        let device = view.connected.as_ref().map(|c| address_text(c.address));
        if device.is_some() && device != pane.device {
            pane.device = device;
            pane.typed.clear();
            pane.terminal.clear();
        }
        if view.question != Some(Question::Type) {
            pane.number.clear();
        }
        pane.write(&String::from_utf8_lossy(&line).replace('\r', ""));
    }

    /// The Phone tab.
    pub(super) fn phone_ui(&mut self, ui: &mut egui::Ui) {
        let Some(view) = self.phone() else {
            return;
        };
        let mut act = None;
        let colors = theme::of(ui.ctx());
        let pane = &mut self.phone_pane;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                pane_frame(&colors).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    match (&view.connected, view.connecting) {
                        (Some(device), _) => {
                            device_ui(ui, &view, device, &mut act);
                            if let Some(question) = view.question {
                                question_ui(ui, question, &mut pane.number, &mut act);
                            }
                            if device.address.kind == BluetoothKind::Classic {
                                pane.terminal_ui(ui, device, &mut act);
                            } else {
                                pane.values_ui(ui, device, &mut act);
                            }
                        }
                        (None, Some(to)) => {
                            let mut found = view.found.iter();
                            let found = found.find(|f| f.address == to);
                            let name = device_text(found.and_then(|f| f.name.as_deref()), to);
                            ui.horizontal(|ui| {
                                ui.label(format!("Connecting to {name}…"));
                                if ui.button("Stop").clicked() {
                                    act = Some(Action::Disconnect);
                                }
                            });
                        }
                        (None, None) => found_ui(ui, &view, &mut act),
                    }
                });
                beside_ui(ui, &view, &mut act);
            });
        if let Some(action) = act {
            self.phone_act(action);
        }
    }
}

/// The devices it finds.
fn found_ui(ui: &mut egui::Ui, view: &View, act: &mut Option<Action>) {
    let colors = theme::of(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("SimF's phone").strong());
        let look = if view.looking {
            "Stop looking"
        } else {
            "Look for devices"
        };
        if ui.button(look).clicked() {
            *act = Some(Action::Look(!view.looking));
        }
        if ui
            .button("Forget pairings")
            .on_hover_text("The phone pairs anew with a device it was paired with")
            .clicked()
        {
            *act = Some(Action::Forget);
        }
        if let Some(said) = &view.said {
            ui.label(said);
        }
    });
    if view.found.is_empty() {
        ui.label(
            RichText::new(if view.looking {
                "Nothing found yet"
            } else {
                "It is a phone of the simulation, near every chip: it does not use this \
                 computer's Bluetooth."
            })
            .color(colors.weak),
        );
        return;
    }
    egui::Grid::new("phone found")
        .num_columns(4)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for f in &view.found {
                ui.push_id(address_text(f.address), |ui| {
                    if f.connectable {
                        let name = device_text(f.name.as_deref(), f.address);
                        let button = ui.button("Connect");
                        // (For a screen reader, and for the tests: which one it is.)
                        button.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                format!("Connect to {name}"),
                            )
                        });
                        if button.clicked() {
                            *act = Some(Action::Connect(f.address));
                        }
                    } else {
                        ui.label(RichText::new("only tells").color(colors.weak))
                            .on_hover_text("It takes no connections");
                    }
                });
                ui.label(device_text(f.name.as_deref(), f.address));
                ui.label(RichText::new(address_text(f.address)).monospace());
                ui.label(RichText::new(about(f)).color(colors.weak));
                ui.end_row();
            }
        });
}

/// What a device tells of itself before a connection.
fn about(found: &Found) -> String {
    let mut parts = vec![format!("{} dBm", found.strength)];
    if found.address.kind == BluetoothKind::Classic {
        parts.push("Bluetooth serial and the like".into());
    }
    parts.extend(found.services.iter().map(|s| called(*s, None)));
    if let Some((maker, data)) = &found.maker {
        let data: String = data.iter().map(|b| format!("{b:02X}")).collect();
        parts.push(format!("maker {maker:04X}: {data}"));
    }
    parts.join("  ·  ")
}

/// The device it is connected to, and what it had to say.
fn device_ui(ui: &mut egui::Ui, view: &View, device: &Connected, act: &mut Option<Action>) {
    let colors = theme::of(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(device_text(device.name.as_deref(), device.address)).strong());
        ui.label(RichText::new(address_text(device.address)).monospace());
        ui.label(
            RichText::new(if device.encrypted {
                "paired, encrypted"
            } else {
                "not encrypted"
            })
            .color(colors.weak),
        );
        if ui.button("Disconnect").clicked() {
            *act = Some(Action::Disconnect);
        }
        if let Some(said) = &view.said {
            ui.label(said);
        }
    });
}

/// What the phone asks its user, about a pairing.
fn question_ui(
    ui: &mut egui::Ui,
    question: Question,
    number: &mut String,
    act: &mut Option<Action>,
) {
    ui.horizontal_wrapped(|ui| match question {
        Question::Type => {
            let label = ui.label("The device asks for the number it shows, six digits");
            let edit = egui::TextEdit::singleline(number).desired_width(70.0);
            let edit = ui.add(edit).labelled_by(label.id);
            let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let six = number.len() == 6 && number.bytes().all(|b| b.is_ascii_digit());
            let pair = ui.add_enabled(six, egui::Button::new("Pair"));
            if six && (pair.clicked() || entered) {
                *act = number.parse().ok().map(|n| Action::Number(Some(n)));
            }
            if ui.button("Do not pair").clicked() {
                *act = Some(Action::Number(None));
            }
        }
        Question::Show(number) => {
            ui.label("Type this number on the device:");
            ui.label(RichText::new(format!("{number:06}")).monospace().strong());
        }
        Question::Same(number) => {
            ui.label("Does the device show this number?");
            ui.label(RichText::new(format!("{number:06}")).monospace().strong());
            if ui.button("Yes, pair").clicked() {
                *act = Some(Action::Yes(true));
            }
            if ui.button("No").clicked() {
                *act = Some(Action::Yes(false));
            }
        }
    });
}

/// The devices beside the phone, for programs that look for some.
fn beside_ui(ui: &mut egui::Ui, view: &View, act: &mut Option<Action>) {
    let colors = theme::of(ui.ctx());
    egui::CollapsingHeader::new("The devices beside the phone")
        .default_open(view.sensor_connected)
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "A program that looks for devices finds two: \"SimF beacon\", which only \
                     tells that it is there, and \"SimF heart rate\", a sensor to connect to.",
                )
                .color(colors.weak),
            );
            ui.horizontal(|ui| {
                let mut rate = view.heart_rate;
                let label = ui.label("Heart rate");
                let slider = egui::Slider::new(&mut rate, 40..=200).suffix(" a minute");
                if ui.add(slider).labelled_by(label.id).changed() {
                    *act = Some(Action::HeartRate(rate));
                }
                ui.label(if view.sensor_connected {
                    "a chip is connected to it"
                } else {
                    "nobody is connected to it"
                });
            });
        });
}

impl PhonePane {
    /// Adds `text` to the terminal, and forgets the oldest lines of a long one.
    fn write(&mut self, text: &str) {
        self.terminal.push_str(text);
        if self.terminal.len() > KEPT {
            let from = self.terminal.len() - KEPT / 2;
            let cut = self.terminal.as_bytes()[from..]
                .iter()
                .position(|b| *b == b'\n')
                .map_or(from, |n| from + n + 1);
            let cut = (cut..=self.terminal.len()).find(|k| self.terminal.is_char_boundary(*k));
            self.terminal.drain(..cut.unwrap_or(0));
        }
    }

    /// The services of a Bluetooth LE device and their values.
    fn values_ui(&mut self, ui: &mut egui::Ui, device: &Connected, act: &mut Option<Action>) {
        let colors = theme::of(ui.ctx());
        if device.looking {
            ui.label(RichText::new("Finding what it has…").color(colors.weak));
        }
        // Every device has these two, about itself: not what one looks for.
        let own = |s: &&Service| matches!(s.uuid.number(), Some(0x1800 | 0x1801));
        for service in device.services.iter().filter(|s| !own(s)) {
            ui.add_space(4.0);
            self.service_ui(ui, service, act);
        }
        if device.services.iter().any(|s| own(&s)) {
            ui.add_space(4.0);
            egui::CollapsingHeader::new("What every device tells of itself").show(ui, |ui| {
                for service in device.services.iter().filter(own) {
                    self.service_ui(ui, service, act);
                }
            });
        }
    }

    fn service_ui(&mut self, ui: &mut egui::Ui, service: &Service, act: &mut Option<Action>) {
        ui.label(RichText::new(called(service.uuid, None)).strong())
            .on_hover_text(service.uuid.to_string());
        ui.indent(service.uuid.to_string(), |ui| {
            for c in &service.characteristics {
                ui.push_id(c.handle, |ui| self.value_ui(ui, c, act));
            }
        });
    }

    fn value_ui(&mut self, ui: &mut egui::Ui, c: &Characteristic, act: &mut Option<Action>) {
        let colors = theme::of(ui.ctx());
        let can = |what: u8| c.properties & what != 0;
        let name = called(c.uuid, c.description.as_deref());
        // Which value a control is of: the names of the controls are the same in each row.
        let of = |response: &egui::Response, kind, what: &str| {
            let words = format!("{what} {name}");
            response.widget_info(|| egui::WidgetInfo::labeled(kind, true, &words));
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(&name).on_hover_text(c.uuid.to_string());
            if can(properties::READ) {
                let read = ui.button("Read");
                of(&read, egui::Role::Button, "Read");
                if read.clicked() {
                    *act = Some(Action::Read(c.handle));
                }
            }
            if can(properties::NOTIFY | properties::INDICATE) {
                let mut on = c.subscribed;
                let listen = ui.checkbox(&mut on, "Listen");
                if listen.changed() {
                    *act = Some(Action::Follow(c.handle, on));
                }
                let words = format!("Listen to {name}");
                listen.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, &words)
                });
            }
            if can(properties::WRITE | properties::WRITE_QUIETLY) {
                let typed = self.typed.entry(c.handle).or_default();
                let edit = egui::TextEdit::singleline(&mut typed.text)
                    .hint_text(if typed.hex { "01 ff" } else { "text" })
                    .desired_width(150.0);
                let edit = ui.add(edit);
                of(&edit, egui::Role::TextInput, "Value for");
                let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let kind = ui.checkbox(&mut typed.hex, "hex");
                kind.on_hover_text("The bytes in hexadecimal, such as 01 ff; else a text");
                let bytes = if typed.hex {
                    hex(&typed.text)
                } else {
                    Some(typed.text.clone().into_bytes())
                };
                let button = ui.add_enabled(bytes.is_some(), egui::Button::new("Write"));
                of(&button, egui::Role::Button, "Write");
                let button = button.on_disabled_hover_text("These are not bytes in hexadecimal");
                if let Some(bytes) = bytes.filter(|_| button.clicked() || entered) {
                    *act = Some(Action::Write(c.handle, bytes));
                }
            }
            if let Some(value) = &c.value {
                ui.label(RichText::new(value_text(value)).monospace());
            }
            if c.told > 0 {
                let s = if c.told == 1 { "" } else { "s" };
                ui.label(RichText::new(format!("told {} time{s}", c.told)).color(colors.weak));
            }
            if let Some(why) = &c.refused {
                ui.label(RichText::new(format!("refused: {why}")).color(colors.warn));
            }
        });
    }

    /// The terminal of a Bluetooth serial line.
    fn terminal_ui(&mut self, ui: &mut egui::Ui, device: &Connected, act: &mut Option<Action>) {
        let colors = theme::of(ui.ctx());
        if !device.line {
            ui.label(RichText::new("Opening the serial line…").color(colors.weak));
        }
        ui.horizontal(|ui| {
            let label = ui.label("Line to send");
            let width = (ui.available_width() - 130.0).clamp(80.0, 500.0);
            let edit = egui::TextEdit::singleline(&mut self.line).desired_width(width);
            let edit = ui.add(edit).labelled_by(label.id);
            let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let send = ui.add_enabled(device.line, egui::Button::new("Send"));
            if device.line && (send.clicked() || entered) {
                let line = std::mem::take(&mut self.line) + "\n";
                self.write(&format!("> {line}"));
                *act = Some(Action::Send(line.into_bytes()));
                edit.request_focus();
            }
            if ui.button("Clear").clicked() {
                self.terminal.clear();
            }
        });
        let height = ui.available_height().max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("phone terminal")
            .max_height(height)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(self.terminal.trim_end()).monospace());
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_typed_in_hexadecimal() {
        assert_eq!(hex("01 ff"), Some(vec![1, 255]));
        assert_eq!(hex("0x01FF,10"), Some(vec![1, 255, 16]));
        assert_eq!(hex(""), Some(vec![]));
        for wrong in ["1", "0g", "+1", "é", "01f"] {
            assert_eq!(hex(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_value_is_shown_as_what_it_may_be() {
        assert_eq!(value_text(b"on"), "\"on\"  ·  6F 6E");
        assert_eq!(value_text(&[74]), "74  ·  4A");
        assert_eq!(value_text(&[0x10, 0x27]), "10000  ·  10 27");
        assert_eq!(value_text(&[]), "empty");
        assert_eq!(value_text(&[0; 5]), "00 00 00 00 00");
        let long = value_text(&[b'x'; 100]);
        assert!(long.starts_with(&format!("\"{}…\"", "x".repeat(64))));
        assert!(long.ends_with("78 … (100 bytes)"), "{long}");
    }

    #[test]
    fn a_long_line_keeps_its_end() {
        let mut pane = PhonePane::default();
        for k in 0..5000 {
            pane.write(&format!("línea {k}\n"));
        }
        assert!(pane.terminal.len() <= KEPT);
        assert!(pane.terminal.starts_with("línea ") && pane.terminal.ends_with("línea 4999\n"));
    }
}
