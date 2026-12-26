//! The themes and the Appearance panel, worked as a person does: by the names on the
//! buttons, the pointer and the keys. The files are in folders of the tests' own, never
//! the user's.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, Event, Key, Modifiers, PointerButton, Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::appearance::Appearance;
use simf_gui::settings::Grid;
use simf_schematic::Document;

#[path = "common/views.rs"]
mod views;

const SHIPPED: [&str; 5] = [
    "simf",
    "simf-light",
    "blueprint",
    "graphite",
    "high-contrast",
];

fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("themes-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const RC: &str = "format = 1\n[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [4, 0]\n\
                  value = \"1k\"\n[[wire]]\nfrom = [0, 0]\nto = [4, 0]\n";

/// A window on a small circuit, its look kept in `dir`, tall enough for the panel.
fn window(dir: &Path) -> Harness<'static, SimfApp> {
    let path = dir.join("circuit.simf");
    std::fs::write(&path, RC).unwrap();
    let mut app = SimfApp::new(Document::open(&path).unwrap(), Vec::new());
    app.use_appearance(Appearance::in_folder(dir));
    let mut h = Harness::builder()
        .with_size(Vec2::new(1200.0, 2600.0))
        .with_max_steps(40)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

fn open_panel(h: &mut Harness<'_, SimfApp>) {
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run();
    assert!(h.state().appearance_open());
}

fn press(h: &mut Harness<'_, SimfApp>, button: &str) {
    h.get_by_label(button).click();
    h.run();
}

/// Every colour the window painted in its last frame.
fn painted(h: &Harness<'_, SimfApp>) -> HashSet<Color32> {
    let shapes = h.output().shapes.clone();
    let mut colors = HashSet::new();
    for primitive in h.ctx.tessellate(shapes, h.ctx.pixels_per_point()) {
        if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
            colors.extend(mesh.vertices.iter().map(|v| v.color));
        }
    }
    colors
}

/// Those it painted on the sheet.
fn on_the_sheet(h: &Harness<'_, SimfApp>) -> HashSet<Color32> {
    let sheet = h.state().canvas_rect().unwrap();
    let mut colors = HashSet::new();
    for primitive in h.ctx.tessellate(h.output().shapes.clone(), 1.0) {
        if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
            let on = mesh.vertices.iter().filter(|v| sheet.contains(v.pos));
            colors.extend(on.map(|v| v.color));
        }
    }
    colors
}

/// The colours of the theme `id`, by their names in its file.
fn palette(h: &Harness<'_, SimfApp>, id: &str) -> impl Fn(&str) -> Color32 + use<> {
    let p = h.state().appearance().palette_of(id).unwrap();
    move |key: &str| match key {
        "sheet" => p.sheet,
        "chrome" => p.chrome,
        "raised" => p.raised,
        "text" => p.text,
        "weak" => p.weak,
        "ink" => p.ink,
        "wire" => p.wire,
        "touch" => p.touch,
        "told" => p.told,
        "line" => p.line,
        "field_line" => p.field_line,
        "grid" => p.grid,
        "code_keyword" => p.code_keyword,
        "code_type" => p.code_type,
        "code_string" => p.code_string,
        _ => panic!("{key}"),
    }
}

const SOME: [&str; 15] = [
    "sheet",
    "chrome",
    "raised",
    "text",
    "weak",
    "ink",
    "wire",
    "touch",
    "told",
    "line",
    "field_line",
    "grid",
    "code_keyword",
    "code_type",
    "code_string",
];

fn current(h: &Harness<'_, SimfApp>) -> String {
    h.state().appearance().current().to_string()
}

/// Opened in SimF's own look and then given another, no view keeps a colour of the first:
/// not in what was laid out before (the code), nor in an instrument.
fn no_view_keeps_simf_s_colours(which: std::ops::Range<usize>) {
    for name in &views::VIEWS[which] {
        let mut h = views::open(name);
        let simf = palette(&h, "simf");
        let before = painted(&h);
        assert!(before.contains(&simf("chrome")), "{name}: its own panels");
        for id in ["graphite", "blueprint"] {
            h.state_mut().appearance_mut().choose(id);
            for _ in 0..6 {
                h.step();
            }
            let theme = palette(&h, id);
            let its: HashSet<Color32> = SOME.iter().map(|k| theme(k)).collect();
            let now = painted(&h);
            assert!(now.contains(&theme("chrome")), "{name} in {id}");
            for key in SOME {
                let old = simf(key);
                assert!(
                    its.contains(&old) || !now.contains(&old),
                    "{name} in {id} still paints SimF's `{key}`, {old:?}"
                );
            }
        }
    }
}

// (In three parts, which run at the same time.)
#[test]
fn no_view_keeps_a_colour_of_the_theme_before_1() {
    no_view_keeps_simf_s_colours(0..6);
}

#[test]
fn no_view_keeps_a_colour_of_the_theme_before_2() {
    no_view_keeps_simf_s_colours(6..11);
}

#[test]
fn no_view_keeps_a_colour_of_the_theme_before_3() {
    no_view_keeps_simf_s_colours(11..views::VIEWS.len());
}

#[test]
fn a_theme_changes_nothing_but_the_look() {
    let mut h = views::open("live-generator");
    let status = |h: &Harness<'_, SimfApp>| {
        let s = h.state().live_status().unwrap();
        (s.time, s.state, h.state().document().revision())
    };
    let before = status(&h);
    let read = h.state().values().to_vec();
    for id in SHIPPED {
        h.state_mut().appearance_mut().choose(id);
        for _ in 0..4 {
            h.step();
        }
        assert_eq!(status(&h), before, "{id}");
        assert_eq!(h.state().values(), read, "{id}");
    }
    assert!(!h.state().document().is_dirty());
}

#[test]
fn a_window_made_by_a_test_has_no_files() {
    let mut app = SimfApp::new(Document::default(), Vec::new());
    assert!(app.appearance().unread().is_empty());
    assert_eq!(app.appearance().current(), "simf");
    // Its own themes last as long as it does.
    app.appearance_mut().copy();
    assert_eq!(app.appearance().themes().last().unwrap().1, "My SimF");
}

/// The exit test of the panel: a theme is made, changed, kept, given away and got back.
#[test]
fn a_theme_is_made_kept_and_shared_without_leaving_the_window() {
    let dir = folder("whole");
    let mut h = window(&dir);
    open_panel(&mut h);
    press(&mut h, "Blueprint");
    assert_eq!(current(&h), "blueprint");
    press(&mut h, "Customize");
    let id = current(&h);
    assert_eq!(id, "themes/theme-my-blueprint.toml");

    // Its name, typed.
    let name = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Name");
    name.focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("Night shift".into()));
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(
        h.state().appearance().current_own().unwrap().name,
        "Night shift"
    );

    // The wires' colour, typed as a number: used at once.
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Wires");
    field.focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("#FFAA88".into()));
    h.run();
    h.key_press(Key::Enter);
    h.run();
    let wire = Color32::from_rgb(0xFF, 0xAA, 0x88);
    assert_eq!(palette(&h, &id)("wire"), wire);
    assert!(
        on_the_sheet(&h).contains(&wire),
        "the wire on the sheet is drawn in it"
    );
    // The theme it started from is as it was.
    assert_ne!(palette(&h, "blueprint")("wire"), wire);

    // Started again: the same theme.
    let whole = h.state().appearance().palette_of(&id).unwrap();
    drop(h);
    let mut h = window(&dir);
    assert_eq!(current(&h), id);
    assert_eq!(h.state().appearance().palette_of(&id), Some(whole));
    assert!(on_the_sheet(&h).contains(&wire));

    // Exported, and imported by someone else.
    let file = dir.join("given.toml");
    h.state_mut().appearance_mut().export(&file);
    h.run();
    assert!(h.state().status().unwrap().contains("Exported"));
    let other = folder("whole-other");
    let mut h = window(&other);
    h.state_mut().appearance_mut().import(&file);
    h.run();
    let got = current(&h);
    assert_eq!(h.state().appearance().palette_of(&got), Some(whole));
    assert_eq!(
        h.state().appearance().current_own().unwrap().name,
        "Night shift"
    );
    assert!(h.state().status().unwrap().contains("Imported"));
    // Twice: another of its own, under another name.
    h.state_mut().appearance_mut().import(&file);
    h.run();
    assert_ne!(current(&h), got);
    assert_eq!(
        h.state().appearance().current_own().unwrap().name,
        "Night shift 2"
    );
    assert_eq!(std::fs::read_dir(other.join("themes")).unwrap().count(), 2);
}

#[test]
fn a_file_that_is_not_a_theme_is_not_imported() {
    let dir = folder("bad-import");
    let mut h = window(&dir);
    let file = dir.join("bad.toml");
    for (text, said) in [
        (
            "format = 1\n[colors]\nsheet = \"navy\"\n".to_string(),
            "line 3",
        ),
        ("a list\n".into(), "line 1"),
        (
            format!("format = 1\n#{}\n", "x".repeat(70_000)),
            "too large",
        ),
    ] {
        std::fs::write(&file, text).unwrap();
        h.state_mut().appearance_mut().import(&file);
        h.run();
        let status = h.state().status().unwrap();
        assert!(status.contains("bad.toml was not imported"), "{status}");
        assert!(status.contains(said), "{status}");
    }
    assert_eq!(current(&h), "simf");
    assert!(!dir.join("themes").exists());
}

#[test]
fn a_damaged_theme_gives_simf_s_own_and_says_why() {
    let dir = folder("damaged");
    let mut h = window(&dir);
    h.state_mut().appearance_mut().copy();
    h.run();
    let id = current(&h);
    std::fs::write(dir.join(&id), "format = 1\n[colors]\ntext = 5\n").unwrap();
    let mut h = window(&dir);
    assert_eq!(current(&h), "simf");
    assert!(h.state().status().unwrap().contains("cannot be read"));
    open_panel(&mut h);
    h.get_by_label_contains("theme-my-simf.toml was not read: line 3");
    // The file is left as it is, to be put right.
    let text = std::fs::read_to_string(dir.join(&id)).unwrap();
    assert!(text.contains("text = 5"));
    // And a new copy does not write over it.
    h.state_mut().appearance_mut().copy();
    h.run();
    assert_eq!(current(&h), "themes/theme-my-simf-2.toml");
    assert_eq!(std::fs::read_to_string(dir.join(&id)).unwrap(), text);
}

#[test]
fn simf_s_own_themes_cannot_be_changed() {
    let dir = folder("own");
    let mut h = window(&dir);
    open_panel(&mut h);
    assert!(h.query_by_label("Main colours").is_none());
    assert!(h.query_by_label("Delete theme…").is_none());
    let look = h.state_mut().appearance_mut();
    let before = look.palette_of("simf");
    look.set_color("sheet", Color32::RED);
    look.rename("Mine");
    look.delete();
    look.reset_colors();
    assert_eq!(look.palette_of("simf"), before);
    assert_eq!(look.themes().len(), 5);
    assert_eq!(look.themes()[0].1, "SimF");
}

#[test]
fn a_theme_all_white_can_be_repaired() {
    let dir = folder("white");
    let mut h = window(&dir);
    open_panel(&mut h);
    press(&mut h, "Customize");
    let id = current(&h);
    for key in [
        "sheet",
        "chrome",
        "grid",
        "text",
        "ink",
        "wire",
        "touch",
        "told",
        "current",
        "warn",
        "error",
        "running",
        "weak",
        "raised",
        "line",
        "button",
        "on_button",
    ] {
        h.state_mut()
            .appearance_mut()
            .set_color(key, Color32::WHITE);
        h.run();
    }
    assert_eq!(palette(&h, &id)("text"), Color32::WHITE);
    // The panel is in SimF's own colours: they are painted still.
    let simf = palette(&h, "simf");
    let now = painted(&h);
    for key in ["chrome", "text", "raised"] {
        assert!(now.contains(&simf(key)), "the panel's {key}");
    }
    press(&mut h, "Fix all");
    assert!(h.state().appearance().faults().is_empty());
    assert_ne!(palette(&h, &id)("text"), Color32::WHITE);
    assert_eq!(
        palette(&h, &id)("sheet"),
        Color32::WHITE,
        "only what is read moved"
    );
    // Or all of it at once; and that can be taken back.
    press(&mut h, "Reset colours");
    assert_eq!(palette(&h, &id)("sheet"), simf("sheet"));
    press(&mut h, "Undo change");
    assert_eq!(palette(&h, &id)("sheet"), Color32::WHITE);
    press(&mut h, "Redo change");
    assert_eq!(palette(&h, &id)("sheet"), simf("sheet"));
}

#[test]
fn a_colour_set_beside_the_others_goes_back_to_following_them() {
    let dir = folder("follow");
    let mut h = window(&dir);
    open_panel(&mut h);
    press(&mut h, "Customize");
    let id = current(&h);
    press(&mut h, "All the other colours");
    let was = palette(&h, &id)("weak");
    h.state_mut()
        .appearance_mut()
        .set_color("weak", Color32::YELLOW);
    h.run();
    press(&mut h, "Secondary text: follow the others again");
    assert_eq!(palette(&h, &id)("weak"), was);
    assert!(
        h.query_by_label("Secondary text: follow the others again")
            .is_none()
    );
}

#[test]
fn the_picker_changes_the_colour_and_a_drag_is_one_step_back() {
    let dir = folder("picker");
    let mut h = window(&dir);
    open_panel(&mut h);
    press(&mut h, "Customize");
    let id = current(&h);
    let was = palette(&h, &id)("sheet");
    press(&mut h, "Pick Sheet");
    let square = h.get_by_label("Strength and brightness").rect();
    let from = square.center();
    h.hover_at(from);
    h.run();
    let button = |pressed, pos| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(button(true, from));
    h.step();
    let mut seen = Vec::new();
    for k in 1..=5 {
        h.event(Event::PointerMoved(
            from + egui::vec2(12.0 * k as f32, -6.0 * k as f32),
        ));
        h.step();
        seen.push(palette(&h, &id)("sheet"));
        // Not written while the pointer is down.
        let text = std::fs::read_to_string(dir.join(&id)).unwrap();
        assert!(!text.contains("sheet"), "{text}");
    }
    let to = from + egui::vec2(60.0, -30.0);
    h.event(button(false, to));
    h.run();
    assert!(
        seen.windows(2).all(|w| w[0] != w[1]),
        "each move shows: {seen:?}"
    );
    let text = std::fs::read_to_string(dir.join(&id)).unwrap();
    assert!(text.contains("sheet = \"#"), "{text}");
    press(&mut h, "Undo change");
    assert_eq!(palette(&h, &id)("sheet"), was);
    assert!(!h.state().appearance().can_undo());
}

#[test]
fn deleting_asks_first() {
    let dir = folder("delete");
    let mut h = window(&dir);
    open_panel(&mut h);
    press(&mut h, "Graphite");
    press(&mut h, "Customize");
    let file = dir.join(current(&h));
    assert!(file.exists());
    press(&mut h, "Delete theme…");
    press(&mut h, "Keep it");
    assert!(file.exists());
    press(&mut h, "Delete theme…");
    press(&mut h, "Delete the theme");
    assert!(!file.exists());
    // The one it was made from is worn, and is again after a restart.
    assert_eq!(current(&h), "graphite");
    let h = window(&dir);
    assert_eq!(current(&h), "graphite");
    assert_eq!(h.state().appearance().themes().len(), 5);
}

#[test]
fn the_view_menu_chooses_a_theme_and_opens_the_panel() {
    let dir = folder("menu");
    let mut h = window(&dir);
    press(&mut h, "View");
    press(&mut h, "Theme");
    press(&mut h, "SimF Light");
    assert_eq!(current(&h), "simf-light");
    h.key_press(Key::Escape);
    h.run();
    press(&mut h, "View");
    h.get_by_label_contains("Appearance…").click();
    h.run();
    assert!(h.state().appearance_open());
    press(&mut h, "Close Appearance");
    assert!(!h.state().appearance_open());
}

#[test]
fn the_start_page_opens_the_panel_too() {
    let mut h = views::open("start");
    press(&mut h, "Appearance…");
    assert!(h.state().appearance_open() && h.state().start_page_shown());
    press(&mut h, "Graphite");
    assert_eq!(current(&h), "graphite");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run();
    assert!(!h.state().appearance_open());
}

#[test]
fn what_is_typed_in_the_property_pane_is_kept_when_the_panel_takes_its_place() {
    let dir = folder("typed");
    let mut h = window(&dir);
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("R1")
        .unwrap()
        .id;
    h.state_mut().document_mut().select([id]);
    h.run();
    let sheet = h.state().canvas_rect().unwrap();
    let field = h
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .find(|n| n.value().as_deref() == Some("1k"))
        .unwrap();
    field.focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("47k".into()));
    h.run();
    open_panel(&mut h);
    let part = h.state().document().schematic().part_named("R1").unwrap();
    assert_eq!(part.value, "47k");
    // The sheet has as much room as before, about.
    let now = h.state().canvas_rect().unwrap();
    assert!(
        (now.width() - sheet.width()).abs() < 80.0,
        "{sheet:?} {now:?}"
    );
}

#[test]
fn the_look_follows_the_system_s() {
    let dir = folder("system");
    let mut h = window(&dir);
    open_panel(&mut h);
    let system = |h: &mut Harness<'_, SimfApp>, theme| {
        h.input_mut().system_theme = Some(theme);
        h.run();
    };
    system(&mut h, Theme::Light);
    assert_eq!(current(&h), "simf", "not asked to follow it");
    press(&mut h, "Same as the system");
    assert_eq!(current(&h), "simf-light");
    system(&mut h, Theme::Dark);
    assert_eq!(current(&h), "simf");
    // A theme chosen now is the one for a dark system.
    press(&mut h, "Graphite");
    assert_eq!(current(&h), "graphite");
    system(&mut h, Theme::Light);
    assert_eq!(current(&h), "simf-light");
    system(&mut h, Theme::Dark);
    assert_eq!(current(&h), "graphite");
    // Off: what is on the screen stays.
    press(&mut h, "Same as the system");
    system(&mut h, Theme::Light);
    assert_eq!(current(&h), "graphite");
}

#[test]
fn the_instruments_screens_are_dark_on_a_light_theme_unless_asked() {
    let mut h = views::open("live-scope");
    let glass = palette(&h, "simf")("sheet");
    // (The word on the Resume button has that colour too, whatever the screens have.)
    let has_glass = |h: &Harness<'_, SimfApp>| {
        let resume = h.get_by_label("Resume").rect();
        let shapes = h.output().shapes.clone();
        h.ctx
            .tessellate(shapes, 1.0)
            .iter()
            .any(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(m) => {
                    let mut of_glass = m.vertices.iter().filter(|v| v.color == glass);
                    of_glass.any(|v| !resume.contains(v.pos))
                }
                _ => false,
            })
    };
    h.state_mut().appearance_mut().choose("simf-light");
    h.run_steps(4);
    assert!(has_glass(&h));
    h.state_mut().appearance_mut().set_screens_as_theme(true);
    h.run_steps(4);
    assert!(!has_glass(&h));
}

#[test]
fn the_grid_is_dots_lines_or_nothing() {
    let dir = folder("grid");
    let mut h = window(&dir);
    open_panel(&mut h);
    let grid = palette(&h, "simf")("grid");
    // (How many corners are painted in the grid's colour: a dot has many, a line four.)
    let corners = |h: &Harness<'_, SimfApp>| {
        let shapes = h.output().shapes.clone();
        let sheet = h.state().canvas_rect().unwrap();
        let mut n = 0;
        for p in h.ctx.tessellate(shapes, 1.0) {
            if let egui::epaint::Primitive::Mesh(m) = p.primitive {
                n += m
                    .vertices
                    .iter()
                    .filter(|v| v.color == grid && sheet.contains(v.pos))
                    .count();
            }
        }
        n
    };
    let dots = corners(&h);
    press(&mut h, "Lines");
    let lines = corners(&h);
    press(&mut h, "No grid");
    let none = corners(&h);
    assert!(
        dots > 4 * lines && lines > 20 && none == 0,
        "{dots} {lines} {none}"
    );
    let h = window(&dir);
    assert_eq!(h.state().appearance().settings().grid, Grid::None);
}

#[test]
fn the_interface_s_size_is_kept_and_has_its_limits() {
    let dir = folder("size");
    let mut h = window(&dir);
    assert_eq!(h.ctx.zoom_factor(), 1.0);
    // Ctrl + and the panel's buttons are the same thing.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Plus);
    h.run();
    assert_eq!(h.state().appearance().settings().size, 1.1);
    open_panel(&mut h);
    h.get_by_label_contains("Larger").click();
    h.run();
    assert_eq!(h.ctx.zoom_factor(), 1.2);
    let mut h = window(&dir);
    h.run_steps(3);
    assert_eq!(h.ctx.zoom_factor(), 1.2);
    for _ in 0..12 {
        h.key_press_modifiers(Modifiers::COMMAND, Key::Plus);
        h.run();
    }
    assert_eq!(h.ctx.zoom_factor(), 2.0);
    for _ in 0..20 {
        h.key_press_modifiers(Modifiers::COMMAND, Key::Minus);
        h.run();
    }
    assert_eq!(h.ctx.zoom_factor(), 0.8);
}

#[test]
fn a_theme_asked_for_at_the_start_lasts_for_the_session() {
    let dir = folder("session");
    let mut h = window(&dir);
    h.state_mut().appearance_mut().choose("graphite");
    h.run();
    drop(h);
    let mut look = Appearance::in_folder(&dir);
    let error = look.wear_for_session("neon").unwrap_err();
    assert!(
        error.contains("neon") && error.contains("simf-light"),
        "{error}"
    );
    look.wear_for_session("SimF").unwrap();
    assert_eq!(look.current(), "simf");
    let mut h = window(&dir);
    h.state_mut().use_appearance(look);
    h.run();
    assert_eq!(current(&h), "simf");
    // Not kept…
    assert_eq!(Appearance::in_folder(&dir).current(), "graphite");
    // …until one is chosen.
    h.state_mut().appearance_mut().choose("blueprint");
    h.run();
    assert_eq!(current(&h), "blueprint");
    assert_eq!(Appearance::in_folder(&dir).current(), "blueprint");
}

#[test]
fn the_panel_shows_whole_numbers_and_leaves_the_toolbar_its_width() {
    let dir = folder("room");
    let mut h = window(&dir);
    let play = h.get_by_label("Play").rect();
    open_panel(&mut h);
    assert_eq!(h.get_by_label("Play").rect(), play);
    press(&mut h, "Customize");
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Sheet");
    let font = egui::TextStyle::Monospace.resolve(&h.ctx.global_style());
    let margin = 2.0 * h.ctx.global_style().spacing.button_padding.x;
    let painter = h.ctx.debug_painter();
    let text = painter.layout_no_wrap("#0C1017".into(), font, Color32::WHITE);
    assert!(
        field.rect().width() >= text.size().x + margin,
        "{} for {}",
        field.rect().width(),
        text.size().x
    );
}

#[test]
fn the_picker_stays_under_the_pointer_while_a_colour_gets_hard_to_read() {
    let dir = folder("still");
    let mut h = window(&dir);
    open_panel(&mut h);
    press(&mut h, "Customize");
    press(&mut h, "All the other colours");
    press(&mut h, "Pick Secondary text");
    let place = h.get_by_label("Strength and brightness").rect();
    let button = |pressed, pos| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.hover_at(place.center());
    h.run();
    h.event(button(true, place.center()));
    h.step();
    let dark = place.center_bottom() - egui::vec2(0.0, 4.0);
    h.event(Event::PointerMoved(dark));
    h.run_steps(3);
    assert!(!h.state().appearance().faults().is_empty());
    assert_eq!(h.get_by_label("Strength and brightness").rect(), place);
    assert!(h.query_by_label("Hard to read").is_none());
    h.event(button(false, dark));
    h.run();
    h.get_by_label("Hard to read");
    h.get_by_label("Fix Secondary text");
}

#[test]
fn what_a_newer_simf_wrote_in_a_theme_is_kept_when_it_is_changed() {
    let dir = folder("newer");
    std::fs::create_dir_all(dir.join("themes")).unwrap();
    let file = dir.join("themes/later.toml");
    std::fs::write(
        &file,
        "format = 2\nname = \"Later\"\nbase = \"neon\"\nshine = true\n\
         [colors]\nsheet = \"#101010\"\nsparkle = \"rainbow\"\n[sounds]\nclick = 3\n",
    )
    .unwrap();
    let mut h = window(&dir);
    h.state_mut().appearance_mut().choose("themes/later.toml");
    h.state_mut()
        .appearance_mut()
        .set_color("wire", Color32::from_rgb(1, 2, 3));
    h.run();
    let kept: toml::Table = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(kept["colors"]["wire"].as_str(), Some("#010203"));
    assert_eq!(kept["colors"]["sheet"].as_str(), Some("#101010"));
    assert_eq!(kept["format"].as_integer(), Some(2));
    assert_eq!(kept["base"].as_str(), Some("neon"));
    assert_eq!(kept["shine"].as_bool(), Some(true));
    assert_eq!(kept["colors"]["sparkle"].as_str(), Some("rainbow"));
    assert_eq!(kept["sounds"]["click"].as_integer(), Some(3));
}

#[test]
fn a_theme_that_could_not_be_written_is_written_later() {
    let dir = folder("later");
    let mut h = window(&dir);
    // A file where the folder should be: nothing can be written there.
    std::fs::write(dir.join("themes"), "in the way").unwrap();
    h.state_mut().appearance_mut().copy();
    h.run();
    let status = h.state().status().unwrap().to_string();
    assert!(status.contains("is not kept"), "{status}");
    let id = current(&h);
    std::fs::remove_file(dir.join("themes")).unwrap();
    let start = std::time::Instant::now();
    while !dir.join(&id).exists() {
        assert!(start.elapsed().as_secs() < 20, "never written");
        std::thread::sleep(std::time::Duration::from_millis(50));
        h.step();
    }
    assert_eq!(Appearance::in_folder(&dir).current(), id);
}

#[test]
fn a_settings_file_that_cannot_be_read_is_put_aside_not_written_over() {
    let dir = folder("aside");
    let typo = "[appearance]\ntheme = \"graphite\ngrid = \"lines\"\n[later]\nx = 1\n";
    std::fs::write(dir.join("settings.toml"), typo).unwrap();
    let mut h = window(&dir);
    let status = h.state().status().unwrap_or_default().to_string();
    assert!(status.contains("settings.toml"), "{status}");
    h.state_mut().appearance_mut().choose("blueprint");
    h.run();
    assert_eq!(Appearance::in_folder(&dir).current(), "blueprint");
    let aside = std::fs::read_to_string(dir.join("settings.bad.toml")).unwrap();
    assert_eq!(aside, typo);
    // Another time: the first one stays too.
    std::fs::write(dir.join("settings.toml"), "again [").unwrap();
    let mut h = window(&dir);
    h.state_mut().appearance_mut().choose("graphite");
    h.run();
    assert_eq!(
        std::fs::read_to_string(dir.join("settings.bad.toml")).unwrap(),
        typo
    );
    let second = std::fs::read_to_string(dir.join("settings.bad-2.toml")).unwrap();
    assert_eq!(second, "again [");
}

#[test]
fn a_name_that_cannot_be_used_stays_in_sight() {
    let dir = folder("name");
    let mut h = window(&dir);
    let text = RC.to_string() + "[[part]]\nname = \"C1\"\nelement = \"C\"\nat = [9, 9]\n";
    std::fs::write(dir.join("circuit.simf"), text).unwrap();
    h.state_mut().open(&dir.join("circuit.simf"));
    h.run();
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("R1")
        .unwrap()
        .id;
    h.state_mut().document_mut().select([id]);
    h.run();
    h.get_all_by_role(egui::accesskit::Role::TextInput)
        .find(|n| n.value().as_deref() == Some("R1"))
        .unwrap()
        .focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("C1".into()));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run();
    assert!(!h.state().appearance_open());
    let status = h.state().status().unwrap_or_default();
    assert!(status.contains("cannot be used"), "{status}");
}

#[test]
fn a_theme_for_the_session_is_not_kept_by_the_system_s_box() {
    let dir = folder("session-system");
    let mut h = window(&dir);
    h.state_mut().appearance_mut().choose("graphite");
    h.state_mut().appearance_mut().follow_system(true);
    h.run();
    drop(h);
    let mut look = Appearance::in_folder(&dir);
    look.wear_for_session("high-contrast").unwrap();
    // It does not follow the system now, and is not said to.
    assert!(!look.follows_system());
    look.follow_system(false);
    assert_eq!(look.current(), "graphite", "nor kept");
}

#[test]
fn a_deleted_theme_is_worn_with_neither_look_of_the_system_s() {
    let dir = folder("delete-slots");
    let mut h = window(&dir);
    h.state_mut().appearance_mut().follow_system(true);
    h.input_mut().system_theme = Some(Theme::Light);
    h.run();
    h.state_mut().appearance_mut().copy();
    let id = current(&h);
    h.run();
    h.input_mut().system_theme = Some(Theme::Dark);
    h.run();
    h.state_mut().appearance_mut().choose(&id);
    h.run();
    assert_eq!(h.state().appearance().settings().light, id);
    h.state_mut().appearance_mut().delete();
    h.run();
    let settings = h.state().appearance().settings();
    assert_eq!(settings.light, "simf-light");
    assert_ne!(settings.dark, id);
}

#[test]
fn a_chosen_theme_that_is_gone_is_said_in_the_panel() {
    let dir = folder("gone");
    let mut h = window(&dir);
    h.state_mut().appearance_mut().copy();
    h.run();
    std::fs::remove_file(dir.join(current(&h))).unwrap();
    let mut h = window(&dir);
    open_panel(&mut h);
    h.get_by_label_contains("theme-my-simf.toml is not there");
}
