//! The Network tab of the bottom drawer: for each part of the schematic with an ESP32,
//! how its Wi-Fi stands in the live run, and its page, opened in the system's browser.
//!
//! The chip's port and address are saved with the part; the names and passwords typed here
//! are not, and last until the document is closed.

use std::collections::HashMap;

use eframe::egui::{self, RichText};
use simf_net::{Joining, Settings};
use simf_schematic::ItemId;

use super::SimfApp;
use super::serial_pane::pane_frame;
use crate::run::page::{PageSettings, address_of, port_of};
use crate::run::{ChipNetwork, State, chip_lines};
use crate::theme;

/// What to do with the page's address once its port is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Browse,
    Show,
    Copy,
}

/// A part's state that is not saved.
#[derive(Clone, Default)]
struct PartUi {
    /// What is typed in the fields, while it is not what is set.
    port: Option<String>,
    address: Option<String>,
    /// The password of the chip's access point.
    password: String,
    /// The network around the chip, when it has a name.
    name: String,
    name_password: String,
    /// The port of this computer its page had last, to have it again.
    here: Option<u16>,
    then: Option<Then>,
}

impl PartUi {
    /// What is set of the chip's network, its address `address`.
    fn settings(self, address: Option<std::net::Ipv4Addr>) -> Settings {
        let some = |text: String| (!text.is_empty()).then_some(text);
        Settings {
            password: some(self.password),
            address,
            around: some(self.name).map(|name| (name, some(self.name_password))),
        }
    }
}

/// The state of the tab.
#[derive(Default)]
pub(super) struct NetworkPane {
    parts: HashMap<ItemId, PartUi>,
}

/// Nothing of what was typed: there are passwords.
impl std::fmt::Debug for NetworkPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkPane").finish_non_exhaustive()
    }
}

/// A part of the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Station {
    id: ItemId,
    part: String,
    title: String,
    /// Its chip, as a run names it.
    chip: String,
    settings: PageSettings,
}

/// How the Wi-Fi of a chip stands, in words.
pub fn network_text(network: &simf_net::Status) -> String {
    let mut said = Vec::new();
    if let Some((name, joining)) = &network.access_point {
        let how = match joining {
            Joining::Asked => "SimF is joining it".to_string(),
            Joining::NeedsPassword => "it has a password: type it here to join".to_string(),
            Joining::Refused(why) => format!("SimF could not join it: {why}"),
            Joining::Joined => "SimF has joined it".to_string(),
        };
        said.push(format!("Access point \"{name}\": {how}"));
    }
    if let Some(name) = &network.station {
        said.push(format!("The chip has joined \"{name}\""));
    }
    if said.is_empty() {
        return "The program has started no network and joined none yet".into();
    }
    said.push(match network.address {
        Some(address) => format!("The chip is at {address}"),
        None => "Its address is not known yet".into(),
    });
    said.join(" · ")
}

/// `bytes` as a person reads it.
fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} bytes"),
        1000..1_000_000 => format!("{:.1} kB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

impl SimfApp {
    /// The schematic's parts with an ESP32 or an ESP32-C3 (of a part with several, the first), in
    /// schematic order. None for a netlist open as text.
    fn stations(&self) -> Vec<Station> {
        if self.text.is_some() {
            return Vec::new();
        }
        let parts = self.document.schematic().parts.iter();
        let found = parts.filter_map(|part| {
            let simf_schematic::PartKind::Component(name) = &part.kind else {
                return None;
            };
            let def = self.catalog.component(name).ok()?;
            let line = chip_lines(&def).into_iter().find(|l| {
                [simf_esp32::SERIAL_LINES[0], simf_esp32c3::SERIAL_LINES[0]]
                    .contains(&l.line.as_str())
            })?;
            Some(Station {
                id: part.id,
                part: part.name.clone(),
                title: def.title.clone(),
                chip: format!("{}:{}", part.netlist_name(), line.chip),
                settings: PageSettings::from_map(&part.settings).0,
            })
        });
        found.collect()
    }

    fn station(&self, part: &str) -> Option<Station> {
        let mut all = self.stations().into_iter();
        all.find(|s| s.part.eq_ignore_ascii_case(part))
    }

    pub(super) fn has_network_tab(&self) -> bool {
        !self.stations().is_empty()
    }

    /// What of the parts' network settings could not be read.
    pub(super) fn network_problems(&self) -> Vec<(ItemId, String)> {
        let mut found = Vec::new();
        for s in self.stations() {
            if let Some(part) = self.document.schematic().part(s.id) {
                let problems = PageSettings::from_map(&part.settings).1;
                found.extend(
                    problems
                        .into_iter()
                        .map(|p| (s.id, format!("{}: {p}", s.part))),
                );
            }
        }
        found
    }

    /// How the network of `s`'s chip stands in the live run.
    fn network_of(&self, s: &Station) -> Option<ChipNetwork> {
        let networks = self.live.as_ref()?.job.networks();
        networks
            .into_iter()
            .find(|n| n.chip.eq_ignore_ascii_case(&s.chip))
    }

    /// What the Network tab says of part `part`'s Wi-Fi.
    pub fn network_says(&self, part: &str) -> Option<String> {
        self.station(part).map(|s| self.says(&s))
    }

    fn says(&self, s: &Station) -> String {
        match (self.live_status(), self.network_of(s)) {
            (None, _) => "Press Play: the chip's Wi-Fi shows here".into(),
            (Some(status), None) if status.state == State::Starting => "The run is starting".into(),
            (Some(_), None) => "The program does not use Wi-Fi".into(),
            (Some(_), Some(network)) => network_text(&network.network),
        }
    }

    /// The address of part `part`'s page on this computer, while its port is open.
    pub fn page_address(&self, part: &str) -> Option<String> {
        let page = self.network_of(&self.station(part)?)?.page?;
        Some(format!("http://127.0.0.1:{}/", page.port))
    }

    /// Opens a port of this computer for part `part`'s page ([`SimfApp::page_address`]), as
    /// Open in browser does before it.
    pub fn open_page(&mut self, part: &str) -> Result<(), String> {
        let s = self
            .station(part)
            .ok_or_else(|| format!("`{part}` has no chip with Wi-Fi"))?;
        let live = self.live.as_ref().ok_or("Press Play to open the page")?;
        let here = self.network.parts.get(&s.id).and_then(|p| p.here);
        live.job.open_page(&s.chip, s.settings.port, here)
    }

    /// Closes that port.
    pub fn close_page(&mut self, part: &str) {
        if let (Some(s), Some(live)) = (self.station(part), &self.live) {
            let _ = live.job.close_page(&s.chip);
        }
    }

    /// Sets the port and the address of part `part`'s page: saved with the schematic, no
    /// step of undo. Whether it has one.
    pub fn set_page_settings(&mut self, part: &str, settings: PageSettings) -> bool {
        let Some(s) = self.station(part) else {
            return false;
        };
        let Some(found) = self.document.schematic().part(s.id) else {
            return false;
        };
        let map = settings.written(&found.settings);
        self.document.set_settings(s.id, map);
        self.send_network(&Station { settings, ..s });
        true
    }

    /// Tells the live run what is set of every chip's network: at its start. What was
    /// asked of the run before is over.
    pub(super) fn send_networks(&mut self) {
        for ui in self.network.parts.values_mut() {
            ui.then = None;
        }
        for s in self.stations() {
            self.send_network(&s);
        }
    }

    fn send_network(&self, s: &Station) {
        let Some(live) = &self.live else {
            return;
        };
        let typed = self.network.parts.get(&s.id).cloned().unwrap_or_default();
        let settings = typed.settings(s.settings.address);
        // (A run that has ended has no network to set.)
        let _ = live.job.set_network(&s.chip, settings);
        if self.network_of(s).is_some_and(|n| n.page.is_some()) {
            let _ = live.job.open_page(&s.chip, s.settings.port, None);
        }
    }

    /// Does what was asked for once a page's port is open.
    pub(super) fn poll_pages(&mut self, ctx: &egui::Context) {
        for s in self.stations() {
            let page = self.network_of(&s).and_then(|n| n.page);
            let Some(ui) = self.network.parts.get_mut(&s.id) else {
                continue;
            };
            let Some(page) = page else {
                continue;
            };
            ui.here = Some(page.port);
            let address = format!("http://127.0.0.1:{}/", page.port);
            match ui.then.take() {
                Some(Then::Browse) => ctx.open_url(egui::OpenUrl::new_tab(address)),
                Some(Then::Show) => self.show_page(&s.part),
                Some(Then::Copy) => ctx.copy_text(address),
                None => {}
            }
        }
    }

    /// The Network tab.
    pub(super) fn network_ui(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for s in self.stations() {
                    pane_frame(&theme::of(ui.ctx())).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.push_id(("network", s.id), |ui| self.station_ui(ui, &s));
                    });
                }
            });
    }

    fn station_ui(&mut self, ui: &mut egui::Ui, s: &Station) {
        let colors = theme::of(ui.ctx());
        let network = self.network_of(s);
        let protected = network.as_ref().is_some_and(|n| {
            let joining = n.network.access_point.as_ref().map(|(_, j)| j);
            matches!(joining, Some(Joining::NeedsPassword | Joining::Refused(_)))
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(&s.part).strong());
            ui.label(RichText::new(&s.title).color(colors.weak));
        });
        ui.add(egui::Label::new(self.says(s)).wrap());

        let mut typed = self.network.parts.get(&s.id).cloned().unwrap_or_default();
        let mut settings = s.settings;
        let (mut changed, mut clicked) = (false, false);
        ui.horizontal_wrapped(|ui| {
            let found = network.as_ref().and_then(|n| n.network.address);
            let hint = found.map_or("found by itself".to_string(), |a| a.to_string());
            let set = s.settings.address.map_or(String::new(), |a| a.to_string());
            if let Some(text) = field(ui, "Chip's address", &mut typed.address, set, &hint, 130.0) {
                match address_of(&text) {
                    Some(address) => settings.address = Some(address),
                    None if text.trim().is_empty() => settings.address = None,
                    None => self.status = Some(format!("`{text}` is not a chip's address")),
                }
            }
            let set = s.settings.port.to_string();
            if let Some(text) = field(ui, "Port", &mut typed.port, set, "", 60.0) {
                match port_of(&text) {
                    Some(port) => settings.port = port,
                    None => self.status = Some(format!("`{text}` is not a port, 1 to 65535")),
                }
            }
        });
        if protected || !typed.password.is_empty() {
            ui.horizontal_wrapped(|ui| {
                changed |= secret(ui, "Access point's password", &mut typed.password);
            });
        }
        ui.horizontal_wrapped(|ui| {
            let can = network.is_some();
            let page = network.as_ref().and_then(|n| n.page);
            let hint = "Opens a port on this computer, for this computer only, that goes to \
                        the chip's port, until Stop";
            let mut open = |ui: &mut egui::Ui, name: &str, then: Then| {
                let button = ui.add_enabled(can, egui::Button::new(name));
                if button.on_hover_text(hint).clicked() {
                    typed.then = Some(then);
                    clicked = true;
                }
            };
            open(ui, "Open in browser", Then::Browse);
            if self.has_web_page() {
                open(ui, "Show here", Then::Show);
            }
            open(ui, "Copy address", Then::Copy);
            if let Some(page) = page {
                if ui
                    .button("Close")
                    .on_hover_text("Closes the port")
                    .clicked()
                {
                    self.close_page(&s.part);
                }
                let n = page.connections;
                ui.label(RichText::new(format!("http://127.0.0.1:{}/", page.port)).monospace());
                ui.label(
                    RichText::new(format!(
                        "{n} connection{} · {}",
                        if n == 1 { "" } else { "s" },
                        size(page.bytes)
                    ))
                    .color(colors.weak),
                );
            }
        });
        egui::CollapsingHeader::new("The network around the chip")
            .default_open(!typed.name.is_empty())
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "A program that joins a network finds one of the name it looks for, \
                         and any password is right. Type a name to have only that one, with \
                         its password (none: an open network). It has no internet. Neither \
                         is saved.",
                    )
                    .color(colors.weak),
                );
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label("Network's name");
                    let edit = egui::TextEdit::singleline(&mut typed.name)
                        .hint_text("any")
                        .desired_width(140.0);
                    changed |= ui.add(edit).labelled_by(label.id).lost_focus();
                    changed |= secret(ui, "Password", &mut typed.name_password);
                });
            });

        self.network.parts.insert(s.id, typed);
        if settings != s.settings {
            self.set_page_settings(&s.part, settings);
        } else if changed {
            self.send_network(s);
        }
        // (The field just left counts.)
        if clicked
            && network.is_some_and(|n| n.page.is_none())
            && let Err(e) = self.open_page(&s.part)
        {
            self.status = Some(e);
        }
    }
}

/// A field that is set once it is left: its new text then. `typed` holds what is being
/// typed, in place of what is `set`.
fn field(
    ui: &mut egui::Ui,
    name: &str,
    typed: &mut Option<String>,
    set: String,
    hint: &str,
    width: f32,
) -> Option<String> {
    let mut text = typed.clone().unwrap_or_else(|| set.clone());
    let label = ui.label(name);
    let edit = ui
        .add(
            egui::TextEdit::singleline(&mut text)
                .hint_text(hint)
                .desired_width(width),
        )
        .labelled_by(label.id);
    if edit.lost_focus() {
        *typed = None;
        return (text != set).then_some(text);
    }
    *typed = edit.has_focus().then_some(text);
    None
}

/// A password's field: whether it was left just now.
fn secret(ui: &mut egui::Ui, name: &str, text: &mut String) -> bool {
    let label = ui.label(name);
    let edit = egui::TextEdit::singleline(text)
        .password(true)
        .desired_width(140.0);
    ui.add(edit).labelled_by(label.id).lost_focus()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_field_sets_nothing() {
        let set = |password: &str, name: &str, name_password: &str| {
            let typed = PartUi {
                password: password.into(),
                name: name.into(),
                name_password: name_password.into(),
                ..PartUi::default()
            };
            let s = typed.settings(None);
            (s.password, s.around)
        };
        let some = |text: &str| Some(text.to_string());
        assert_eq!(set("", "", ""), (None, None));
        // A password with no network's name says nothing.
        assert_eq!(set("a", "", "b"), (some("a"), None));
        assert_eq!(set("", "home", ""), (None, Some(("home".into(), None))));
        assert_eq!(
            set("", "home", "b"),
            (None, Some(("home".into(), some("b"))))
        );
    }

    #[test]
    fn the_tab_says_how_the_wifi_stands() {
        let status = |access_point: Option<Joining>, station: Option<&str>, known: bool| {
            network_text(&simf_net::Status {
                access_point: access_point.map(|j| ("here".to_string(), j)),
                station: station.map(str::to_string),
                address: known.then(|| std::net::Ipv4Addr::new(192, 168, 4, 1)),
            })
        };
        assert_eq!(
            status(None, None, false),
            "The program has started no network and joined none yet"
        );
        assert_eq!(
            status(Some(Joining::Joined), None, true),
            "Access point \"here\": SimF has joined it · The chip is at 192.168.4.1"
        );
        assert_eq!(
            status(Some(Joining::NeedsPassword), None, false),
            "Access point \"here\": it has a password: type it here to join · Its address \
             is not known yet"
        );
        assert_eq!(
            status(
                Some(Joining::Refused("the password is wrong".into())),
                Some("home"),
                false
            ),
            "Access point \"here\": SimF could not join it: the password is wrong · The chip \
             has joined \"home\" · Its address is not known yet"
        );
        assert_eq!(size(999), "999 bytes");
        assert_eq!(size(12_340), "12.3 kB");
        assert_eq!(size(1_000_000), "1.0 MB");
    }
}
