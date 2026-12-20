//! The Messages tab: one line for a part's unconnected pins, and a Show button on each
//! line about a part or a wire, which selects it and centres the sheet on it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eframe::egui::{Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::{Drawer, SimfApp};
use simf_schematic::{Catalog, ItemId};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A folder of its own for a test, with `circuit.simf` holding `text`.
fn file(test: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-messages-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("circuit.simf");
    std::fs::write(&path, text).unwrap();
    path
}

fn window(path: &Path) -> Harness<'static, SimfApp> {
    let app = SimfApp::from_path(path, Vec::new()).unwrap();
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h.state_mut().show_drawer(Drawer::Messages);
    h.run();
    h
}

fn id(h: &Harness<'_, SimfApp>, name: &str) -> ItemId {
    h.state()
        .document()
        .schematic()
        .part_named(name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .id
}

fn selection(h: &Harness<'_, SimfApp>) -> Vec<ItemId> {
    h.state().document().selection().iter().copied().collect()
}

/// Where the sheet point `p` (in grid units) is on the screen.
fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h
        .state()
        .screen_point(simf_schematic::Point::new(0, 0))
        .unwrap();
    let b = h
        .state()
        .screen_point(simf_schematic::Point::new(1, 1))
        .unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

/// Whether the middle of the items `items` is in the middle of the sheet.
fn centred_on(h: &Harness<'_, SimfApp>, items: &[ItemId]) -> bool {
    let catalog = Catalog::for_folder(&h.state().document().folder(), &[]);
    let set: BTreeSet<ItemId> = items.iter().copied().collect();
    let (low, high) =
        simf_schematic::bounds(h.state().document().schematic(), &catalog, Some(&set)).unwrap();
    let middle = screen(
        h,
        [(low.x + high.x) as f32 / 2.0, (low.y + high.y) as f32 / 2.0],
    );
    let canvas = h.state().canvas_rect().unwrap();
    (middle - canvas.center()).length() < 1.0
}

/// Moves the sheet's view away: a drag with the middle button.
fn pan_away(h: &mut Harness<'_, SimfApp>) {
    use eframe::egui::{Event, Modifiers, PointerButton};
    let from = h.state().canvas_rect().unwrap().center();
    let to = from + Vec2::new(300.0, 200.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Middle,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(from));
    h.run();
    h.event(button(from, true));
    h.run();
    for k in 1..=10 {
        h.event(Event::PointerMoved(from + (to - from) * k as f32 / 10.0));
        h.run();
    }
    h.event(button(to, false));
    h.run();
}

#[test]
fn the_uno_example_gives_one_line_and_show_finds_the_board() {
    let path = repository().join("examples/schematics/uno_pot_led.simf");
    let mut h = window(&path);
    let messages = h.state().messages();
    let texts: Vec<&str> = messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(
        texts,
        ["warning: 20 pins of XUNO are not connected: `D0`, `D1`, `D2` and 17 more"]
    );
    assert!(messages[0].can_show());
    let uno = id(&h, "XUNO");
    pan_away(&mut h);
    assert!(!centred_on(&h, &[uno]), "the view moved away first");
    h.get_by_label("Show").click();
    h.run();
    assert_eq!(selection(&h), [uno]);
    assert!(centred_on(&h, &[uno]));
}

#[test]
fn show_selects_the_part_of_an_error_and_of_a_setting_warning() {
    // Two LEDs whose names give one netlist name, and a scope with a setting it cannot
    // read; both LEDs' pins and the scope's channels on one net with V1, so nothing
    // else is said.
    let text = "format = 1\n\n\
        [[part]]\nname = \"R1\"\ncomponent = \"led\"\nat = [0, 0]\n\n\
        [[part]]\nname = \"XR1\"\ncomponent = \"led\"\nat = [20, 0]\n\n\
        [[part]]\nname = \"Scope1\"\ncomponent = \"oscilloscope\"\nat = [40, 0]\n\
        settings = { time = \"fast\" }\n";
    let mut h = window(&file("error", text));
    let messages = h.state().messages();
    let error = messages
        .iter()
        .position(|m| m.text.contains("would both be `XR1`"))
        .unwrap_or_else(|| panic!("{messages:#?}"));
    let setting = messages
        .iter()
        .position(|m| m.text.starts_with("warning: Scope1: "))
        .unwrap_or_else(|| panic!("{messages:#?}"));
    assert!(messages[error].text.starts_with("error: "));
    assert!(messages[error].can_show() && messages[setting].can_show());
    // Each line with a part has its Show, in the order of the lines.
    let shows = messages.iter().filter(|m| m.can_show()).count();
    assert_eq!(h.get_all_by_label("Show").count(), shows);
    let nth = |k: usize| messages[..k].iter().filter(|m| m.can_show()).count();
    h.get_all_by_label("Show").nth(nth(error)).unwrap().click();
    h.run();
    assert_eq!(selection(&h), [id(&h, "XR1")]);
    h.get_all_by_label("Show")
        .nth(nth(setting))
        .unwrap()
        .click();
    h.run();
    assert_eq!(selection(&h), [id(&h, "Scope1")]);
    assert!(centred_on(&h, &[id(&h, "Scope1")]));
    // The same through the call scripts use.
    h.state_mut().show_message(error);
    assert_eq!(selection(&h), [id(&h, "XR1")]);
}

#[test]
fn an_error_at_a_line_of_a_netlist_open_as_text_has_a_show_button() {
    let dir = std::env::temp_dir().join(format!("simf-gui-messages-text-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bad.cir");
    std::fs::write(&path, "bad value\nV1 a 0 5\nR1 a 0 xyz\n.op\n.end\n").unwrap();
    let mut app = SimfApp::from_path(&path, Vec::new()).unwrap();
    app.run();
    app.wait_for_run();
    let messages = app.messages();
    let error = messages.iter().find(|m| !m.warning).expect("an error");
    // It names nothing on a sheet (there is none), but it points at line 3.
    assert!(error.items.is_empty(), "{error:?}");
    assert!(error.can_show(), "{error:?}");
}
