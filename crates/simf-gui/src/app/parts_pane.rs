//! The parts list: everything that can be placed, by category, with a search.

use std::collections::BTreeMap;
use std::sync::Arc;

use eframe::egui::{self, Align2, CornerRadius, FontId, Pos2, Rect, Role, Sense, Vec2, WidgetInfo};
use simf_components::ComponentDef;
use simf_schematic::{Element, PartKind, Rotation};

use super::SimfApp;
use crate::editor::Tool;
use crate::{canvas, icons, theme};

/// The categories in the order the list shows them, and whether each starts open.
/// A component file names its own (`category`); one it does not know is shown after
/// these, before [`OTHER`].
const CATEGORIES: [(&str, bool); 11] = [
    ("Basic", true),
    ("Lights and switches", true),
    ("Displays", true),
    ("Motors", true),
    ("Semiconductors", true),
    ("Power", true),
    ("Sensors", true),
    ("Integrated circuits", true),
    ("Logic ICs", false),
    ("Instruments", true),
    ("Boards and chips", true),
];

/// The category of components whose file names none.
const OTHER: &str = "Other parts";

/// The last category: the SPICE elements a beginner does not need.
const ADVANCED: &str = "Advanced: SPICE elements";

/// The category the list puts element `e` in.
fn element_category(e: Element) -> &'static str {
    match e {
        Element::Resistor | Element::Capacitor | Element::Inductor => "Basic",
        Element::Diode | Element::Bjt | Element::Mosfet => "Semiconductors",
        Element::VoltageSource | Element::CurrentSource => "Power",
        _ => ADVANCED,
    }
}

/// What the list calls element `e`: its description without the note on its value.
pub(crate) fn element_title(e: Element) -> &'static str {
    let d = e.description();
    d.split(" (").next().unwrap_or(d)
}

/// What one row of the list places.
#[derive(Debug, Clone, PartialEq)]
enum Placed {
    Part(PartKind),
    /// The ground tool: a ground is not a part, but beginners look for it here.
    Ground,
}

/// A row of the list.
#[derive(Debug, Clone)]
struct Entry {
    placed: Placed,
    /// The name it is listed by ("Resistor", "LED").
    title: String,
    /// What is written small beside it: the element's letter (a component's name is in
    /// its tooltip: it would crowd the title).
    aside: String,
    /// The name its netlist line uses: the letter, or the component's name.
    name: String,
    category: String,
    /// What else a search looks in, and the tooltip.
    description: String,
    /// The tooltip.
    hint: String,
    /// The component's file.
    file: String,
}

impl Entry {
    /// Whether a search for `query` (lowercase, trimmed) finds it.
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [&self.title, &self.name, &self.description, &self.category]
                .iter()
                .any(|t| starts_a_word(&t.to_lowercase(), query))
    }
}

/// Whether `query` is in `text` where a word starts: "led" finds "Red LED" but not
/// "controlled". Digits after letters start one too: "595" finds "74hc595".
fn starts_a_word(text: &str, query: &str) -> bool {
    let digit_first = query.starts_with(|c: char| c.is_ascii_digit());
    text.match_indices(query)
        .any(|(at, _)| match text[..at].chars().next_back() {
            None => true,
            Some(before) if !before.is_alphanumeric() => true,
            Some(before) => digit_first && before.is_alphabetic(),
        })
}

/// Every row: the elements, the ground, then the components.
fn entries(components: &[Arc<ComponentDef>]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Element::ALL
        .iter()
        .map(|&e| Entry {
            placed: Placed::Part(PartKind::Element(e)),
            title: element_title(e).to_string(),
            aside: e.letter().to_string(),
            name: e.letter().to_string(),
            category: element_category(e).to_string(),
            description: e.description().to_string(),
            hint: format!(
                "{}\npins: {}\nclick, then click on the sheet to place",
                e.description(),
                e.pins().join(", ")
            ),
            file: String::new(),
        })
        .collect();
    out.push(Entry {
        placed: Placed::Ground,
        title: "Ground".into(),
        aside: String::new(),
        name: "0".into(),
        category: "Power".into(),
        description: "0 V: where every voltage is measured from".into(),
        hint: "Ground: where every voltage is measured from (G)".into(),
        file: String::new(),
    });
    out.extend(components.iter().map(|c| Entry {
        placed: Placed::Part(PartKind::Component(c.name.clone())),
        title: if c.title.is_empty() {
            c.name.clone()
        } else {
            c.title.clone()
        },
        aside: String::new(),
        name: c.name.clone(),
        category: if c.category.is_empty() {
            OTHER.to_string()
        } else {
            c.category.clone()
        },
        description: c.description.clone(),
        hint: format!(
            "{} ({})\npins: {}\nfrom: {}\nclick, then click on the sheet to place",
            c.description,
            c.name,
            c.pins.join(", "),
            c.file
        ),
        file: c.file.clone(),
    }));
    out
}

/// The rows `query` finds, by category, in the list's order: the known categories,
/// then others by name, then [`OTHER`], then [`ADVANCED`]. Empty categories are left
/// out.
fn grouped<'a>(entries: &'a [Entry], query: &str) -> Vec<(String, Vec<&'a Entry>)> {
    let query = query.trim().to_lowercase();
    let rank = |category: &str| -> (usize, String) {
        match CATEGORIES.iter().position(|(c, _)| *c == category) {
            Some(k) => (k, String::new()),
            None if category == OTHER => (CATEGORIES.len() + 1, String::new()),
            None if category == ADVANCED => (CATEGORIES.len() + 2, String::new()),
            None => (CATEGORIES.len(), category.to_lowercase()),
        }
    };
    let mut groups: BTreeMap<(usize, String), (String, Vec<&Entry>)> = BTreeMap::new();
    for e in entries.iter().filter(|e| e.matches(&query)) {
        groups
            .entry(rank(&e.category))
            .or_insert_with(|| (e.category.clone(), Vec::new()))
            .1
            .push(e);
    }
    groups.into_values().collect()
}

/// Whether `category` is open when the window starts.
fn open_at_start(category: &str) -> bool {
    CATEGORIES
        .iter()
        .find(|(c, _)| *c == category)
        .is_none_or(|(_, open)| *open)
        && category != ADVANCED
}

/// The list's own state.
#[derive(Debug, Default)]
pub(super) struct PartsPane {
    /// What is typed in the search box.
    search: String,
    /// The search box takes the keyboard in the next frame.
    pub(super) find: bool,
    /// The categories opened or closed by a click, by name.
    open: BTreeMap<String, bool>,
}

/// A row's height, and the side of its picture.
const ROW: f32 = 34.0;
const PICTURE: f32 = 26.0;

impl SimfApp {
    /// The parts list.
    pub(super) fn parts_list(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Parts").font(theme::bold_font(17.0)));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            icons::paint(ui.painter(), rect, icons::Icon::Search, colors.weak);
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.parts.search)
                    .hint_text("Search parts")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.parts.find) {
                search.request_focus();
            }
        });
        ui.add_space(6.0);
        let all = entries(&self.components);
        let searching = !self.parts.search.trim().is_empty();
        let groups = grouped(&all, &self.parts.search);
        let mut chosen_now = None;
        let mut delete = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if groups.is_empty() {
                    ui.label(egui::RichText::new("No part matches the search.").color(colors.weak));
                }
                for (category, rows) in &groups {
                    let open = searching
                        || *self
                            .parts
                            .open
                            .get(category)
                            .unwrap_or(&open_at_start(category));
                    if icons::section(ui, category, Some(rows.len()), open) && !searching {
                        self.parts.open.insert(category.clone(), !open);
                    }
                    if !open {
                        continue;
                    }
                    for entry in rows {
                        let chosen = match (&entry.placed, &self.editor.tool) {
                            (Placed::Part(kind), Tool::Place { kind: k, .. }) => k == kind,
                            (Placed::Ground, Tool::Ground) => true,
                            _ => false,
                        };
                        let row = self.part_row(ui, entry, chosen);
                        if row.clicked() {
                            chosen_now = Some(entry.placed.clone());
                        }
                        if let Some(model) = self.installed_model(&entry.name, &entry.file) {
                            row.context_menu(|ui| {
                                let what = match model.component_file {
                                    Some(_) => "Delete this part…",
                                    None => "Delete its model…",
                                };
                                if ui.button(what).clicked() {
                                    delete = Some(model.clone());
                                    ui.close();
                                }
                            });
                        }
                    }
                    ui.add_space(4.0);
                }
                for e in &self.component_errors {
                    ui.colored_label(colors.error, e);
                }
            });
        if let Some(model) = delete {
            self.ask_delete_model(model);
        }
        match chosen_now {
            Some(Placed::Part(kind)) => self.editor.set_tool(Tool::Place {
                kind,
                rotation: Rotation::R0,
                mirror: false,
            }),
            Some(Placed::Ground) => self.editor.set_tool(Tool::Ground),
            None => {}
        }
    }

    /// One row: the part's symbol, its name, and its letter or file name.
    fn part_row(&self, ui: &mut egui::Ui, entry: &Entry, chosen: bool) -> egui::Response {
        let colors = theme::of(ui.ctx());
        let enabled = ui.is_enabled();
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(Role::Button, enabled, chosen, entry.title.as_str())
        });
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let fade = |c: egui::Color32| if enabled { c } else { c.gamma_multiply(0.4) };
            if chosen {
                painter.rect_filled(rect, CornerRadius::same(6), colors.touch_tint);
                painter.rect_filled(
                    Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())),
                    CornerRadius::same(1),
                    colors.touch,
                );
            } else if response.hovered() && enabled {
                painter.rect_filled(rect, CornerRadius::same(6), colors.raised);
            }
            let picture = Rect::from_min_size(
                Pos2::new(rect.min.x + 8.0, rect.center().y - PICTURE / 2.0),
                Vec2::splat(PICTURE),
            );
            let ink = fade(if chosen { colors.touch } else { colors.ink });
            let symbol = match &entry.placed {
                Placed::Part(kind) => self.catalog.symbol(kind),
                Placed::Ground => self.catalog.ground(),
            };
            if let Ok(symbol) = symbol {
                canvas::draw_thumbnail(painter, picture, &symbol, ink);
            }
            let aside = painter.layout_no_wrap(
                entry.aside.clone(),
                FontId::monospace(11.5),
                fade(colors.weak),
            );
            let aside_at = Pos2::new(rect.max.x - 8.0 - aside.size().x, rect.center().y);
            let title_left = picture.max.x + 10.0;
            let title = painter.layout(
                entry.title.clone(),
                FontId::proportional(14.0),
                fade(colors.text),
                (aside_at.x - 8.0 - title_left).max(20.0),
            );
            painter.galley(
                Align2::LEFT_CENTER
                    .anchor_size(Pos2::new(title_left, rect.center().y), title.size())
                    .min,
                title,
                fade(colors.text),
            );
            painter.galley(
                Align2::LEFT_CENTER.anchor_size(aside_at, aside.size()).min,
                aside,
                fade(colors.weak),
            );
        }
        response.on_hover_text(&entry.hint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(name: &str, title: &str, category: &str) -> Arc<ComponentDef> {
        let text = format!(
            "format = 1\n[component]\nname = \"{name}\"\ndescription = \"A {name}\"\n\
             title = \"{title}\"\ncategory = \"{category}\"\npins = [\"a\", \"b\"]\n\
             [[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"b\"]\nvalue = \"1k\"\n"
        );
        Arc::new(ComponentDef::parse(&text, "test.toml").unwrap_or_else(|e| panic!("{e}")))
    }

    fn names(groups: &[(String, Vec<&Entry>)]) -> Vec<String> {
        groups.iter().map(|(c, _)| c.clone()).collect()
    }

    #[test]
    fn categories_come_in_the_list_order_unknown_ones_before_other_parts() {
        let parts = [
            component("zz", "", ""),
            component("motor", "Motor", "Gadgets"),
            component("lamp", "Lamp", "Lights and switches"),
            component("chip", "Chip", "Boards and chips"),
        ];
        let all = entries(&parts);
        let groups = grouped(&all, "");
        assert_eq!(
            names(&groups),
            [
                "Basic",
                "Lights and switches",
                "Semiconductors",
                "Power",
                "Boards and chips",
                "Gadgets",
                OTHER,
                ADVANCED
            ]
        );
        // Basic: the three elements, in order.
        let basic: Vec<&str> = groups[0].1.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(basic, ["Resistor", "Capacitor", "Inductor"]);
        // Power: the sources, then the ground.
        let power: Vec<&str> = groups[3].1.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(power, ["Voltage source", "Current source", "Ground"]);
        // A component without a title is listed by its name.
        assert_eq!(groups[6].1[0].title, "zz");
        assert_eq!(groups[7].1.len(), 7, "B, E, G, F, H, S, W");
    }

    #[test]
    fn a_search_looks_in_titles_names_letters_and_descriptions() {
        let parts = [component("led", "Red LED", "Lights and switches")];
        let all = entries(&parts);
        let found = |q: &str| -> Vec<String> {
            grouped(&all, q)
                .into_iter()
                .flat_map(|(_, rows)| rows.into_iter().map(|e| e.title.clone()))
                .collect()
        };
        assert_eq!(found("red"), ["Red LED"], "by title, any case");
        assert_eq!(found(" LED "), ["Red LED"], "trimmed");
        assert_eq!(found("A led"), ["Red LED"], "by description");
        assert_eq!(found("mosfet"), ["MOSFET"]);
        assert_eq!(
            found("ed"),
            Vec::<String>::new(),
            "only where a word starts"
        );
        assert!(found("controlled").len() == 6, "E, G, F, H, S, W");
        assert!(found("nothing like it").is_empty());
        assert_eq!(found("").len(), Element::ALL.len() + 2);
    }

    #[test]
    fn a_part_number_is_found_by_its_digits() {
        assert!(starts_a_word("74hc595 shift register", "595"));
        assert!(starts_a_word("74hc595 shift register", "74hc"));
        assert!(starts_a_word("74hc595 shift register", "shift"));
        assert!(!starts_a_word("74hc595 shift register", "hift"));
        assert!(
            !starts_a_word("74hc595 shift register", "95"),
            "not inside a number"
        );
    }

    #[test]
    fn logic_ics_and_the_spice_elements_start_closed() {
        assert!(open_at_start("Basic"));
        assert!(open_at_start("Gadgets"), "an unknown category starts open");
        assert!(!open_at_start("Logic ICs"));
        assert!(!open_at_start(ADVANCED));
    }

    #[test]
    fn every_shipped_component_has_a_title_and_a_known_category() {
        let (components, errors) = simf_components::Library::new(Vec::new()).list();
        assert!(errors.is_empty(), "{errors:?}");
        assert!(components.len() >= 36);
        for c in &components {
            assert!(!c.title.is_empty(), "{}: no title", c.name);
            assert!(
                CATEGORIES.iter().any(|(known, _)| *known == c.category),
                "{}: category `{}` is not one the list knows",
                c.name,
                c.category
            );
        }
    }

    #[test]
    fn element_titles_leave_out_the_value_note() {
        assert_eq!(element_title(Element::Diode), "Diode");
        assert_eq!(element_title(Element::Resistor), "Resistor");
        assert_eq!(element_title(Element::Mosfet), "MOSFET");
    }
}
