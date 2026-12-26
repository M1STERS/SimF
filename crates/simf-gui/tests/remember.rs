//! What a window leaves for the next one: its size, the panels hidden and the panels'
//! sizes, kept in the settings folder when it closes.

use std::path::{Path, PathBuf};

use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Rect, Vec2, ViewportId};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::appearance::Appearance;
use simf_gui::{Drawer, SimfApp};

fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("remember-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A window of `size` that keeps its choices in `dir`.
fn window(dir: &Path, size: Vec2) -> Harness<'static, SimfApp> {
    window_on(dir, size, "rc_filter.simf")
}

fn window_on(dir: &Path, size: Vec2, example: &str) -> Harness<'static, SimfApp> {
    let sheet = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/schematics")
        .join(example);
    let mut app = SimfApp::from_path(&sheet, Vec::new()).unwrap();
    app.use_appearance(Appearance::in_folder(dir));
    let mut h = Harness::builder()
        .with_size(size)
        .with_max_steps(40)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

const SIZE: Vec2 = Vec2::new(1400.0, 1000.0);

/// What `main` does when the window closes.
fn close(mut h: Harness<'_, SimfApp>) {
    h.state_mut().appearance_mut().keep_all();
}

/// Tells the window what the system would: its size in points, and whether it fills the
/// screen or is minimized.
fn placed(h: &mut Harness<'_, SimfApp>, size: Vec2, maximized: bool, minimized: bool) {
    let root = h.input_mut().viewports.entry(ViewportId::ROOT).or_default();
    root.inner_rect = Some(Rect::from_min_size(Pos2::new(40.0, 60.0), size));
    root.maximized = Some(maximized);
    root.minimized = Some(minimized);
    h.run();
}

fn choose(h: &mut Harness<'_, SimfApp>, path: &[&str]) {
    for name in path {
        h.get_all_by_label(name).last().unwrap().click();
        h.run();
    }
    h.key_press(eframe::egui::Key::Escape);
    h.run();
}

fn drag(h: &mut Harness<'_, SimfApp>, from: Pos2, by: Vec2) {
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.hover_at(from);
    h.run();
    h.event(button(from, true));
    h.run();
    for part in [0.5, 1.0] {
        h.hover_at(from + by * part);
        h.run();
    }
    h.event(button(from + by, false));
    h.run();
}

fn sheet(h: &Harness<'_, SimfApp>) -> Rect {
    h.state().canvas_rect().unwrap()
}

fn kept(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("settings.toml")).unwrap_or_default()
}

#[test]
fn hidden_panels_stay_hidden() {
    let dir = folder("hidden");
    let mut h = window(&dir, SIZE);
    choose(&mut h, &["View", "Panels", "Parts list"]);
    choose(&mut h, &["View", "Panels", "Property pane"]);
    let wide = sheet(&h).width();
    assert!(wide > SIZE.x - 20.0, "{wide}");
    close(h);
    let mut h = window(&dir, SIZE);
    assert_eq!(sheet(&h).width(), wide);
    // Shown again, they come back too.
    choose(&mut h, &["View", "Panels", "Parts list"]);
    close(h);
    let h = window(&dir, SIZE);
    assert!(h.query_by_label("Resistor").is_some());
    assert!((sheet(&h).width() - (wide - 250.0)).abs() < 3.0);
}

#[test]
fn panels_keep_the_sizes_they_were_given() {
    let dir = folder("sizes");
    let mut h = window(&dir, SIZE);
    h.state_mut().show_drawer(Drawer::Netlist);
    h.run();
    let before = sheet(&h);
    drag(&mut h, before.left_center() - Vec2::X, Vec2::new(80.0, 0.0));
    drag(
        &mut h,
        before.right_center() + Vec2::X,
        Vec2::new(-60.0, 0.0),
    );
    drag(
        &mut h,
        before.center_bottom() + Vec2::Y,
        Vec2::new(0.0, -90.0),
    );
    let after = sheet(&h);
    assert!((after.left() - before.left() - 80.0).abs() < 3.0);
    assert!((after.right() - before.right() + 60.0).abs() < 3.0);
    assert!((after.bottom() - before.bottom() + 90.0).abs() < 3.0);
    // Nothing is written while the window is in use: only when it closes.
    assert!(!kept(&dir).contains("[window"), "{}", kept(&dir));
    close(h);

    let mut h = window(&dir, SIZE);
    h.state_mut().show_drawer(Drawer::Netlist);
    h.run();
    let again = sheet(&h);
    for (a, b) in [
        (again.left(), after.left()),
        (again.right(), after.right()),
        (again.bottom(), after.bottom()),
    ] {
        assert!((a - b).abs() <= 1.0, "{again:?}, not {after:?}");
    }
    close(h);

    // The Serial monitor has a height of its own, which nobody changed.
    let uno = |dir: &Path, tab| {
        let mut h = window_on(dir, SIZE, "uno_pot_led.simf");
        h.state_mut().show_drawer(tab);
        h.run();
        h
    };
    let mut h = uno(&dir, Drawer::Serial);
    let serial = sheet(&h).bottom();
    let fresh = uno(&folder("sizes-fresh"), Drawer::Serial);
    assert_eq!(serial, sheet(&fresh).bottom());
    // Changed, it comes back, and the other tabs' stays as it was.
    let edge = sheet(&h).center_bottom() + Vec2::Y;
    drag(&mut h, edge, Vec2::new(0.0, 70.0));
    let lower = sheet(&h).bottom();
    assert!((lower - serial - 70.0).abs() < 3.0, "{serial} to {lower}");
    close(h);
    for (tab, bottom) in [(Drawer::Serial, lower), (Drawer::Netlist, after.bottom())] {
        let again = sheet(&uno(&dir, tab)).bottom();
        assert!(
            (again - bottom).abs() <= 1.0,
            "{tab:?}: {again}, not {bottom}"
        );
    }
}

#[test]
fn large_panels_leave_a_smaller_window_its_sheet() {
    let dir = folder("small");
    std::fs::write(
        dir.join("settings.toml"),
        "[window.panels]\nparts = 900\nproperties = 900\ndrawer = 1200\n",
    )
    .unwrap();
    let mut h = window(&dir, Vec2::new(800.0, 500.0));
    h.state_mut().show_drawer(Drawer::Netlist);
    h.run();
    let left = sheet(&h);
    assert!(left.width() >= 150.0 && left.height() >= 90.0, "{left:?}");
    // Not dragged, they are as they were in a large window.
    close(h);
    let text = kept(&dir) + "appearance = 520\n";
    assert!(text.contains("[window.panels]"), "{text}");
    std::fs::write(dir.join("settings.toml"), &text).unwrap();
    let mut h = window(&dir, Vec2::new(800.0, 500.0));
    h.state_mut().show_appearance(true);
    h.run();
    let left = sheet(&h);
    assert!(left.width() >= 150.0, "{left:?}");
    close(h);
    let text = kept(&dir);
    assert!(
        text.contains("parts = 900") && text.contains("drawer = 1200"),
        "{text}"
    );
}

#[test]
fn the_window_s_size_comes_back() {
    let dir = folder("window");
    let look = Appearance::in_folder(&dir);
    assert_eq!(look.viewport().inner_size, Some(Vec2::new(1200.0, 800.0)));
    let mut h = window(&dir, SIZE);
    placed(&mut h, Vec2::new(1010.0, 640.0), false, false);
    // Minimized, it has no size of its own; filling the screen, not one to go back to.
    placed(&mut h, Vec2::ZERO, false, true);
    placed(&mut h, Vec2::new(1920.0, 1000.0), true, false);
    // Minimized from there, it still goes back to the whole screen.
    placed(&mut h, Vec2::ZERO, false, true);
    close(h);
    let look = Appearance::in_folder(&dir).viewport();
    assert_eq!(look.inner_size, Some(Vec2::new(1010.0, 640.0)));
    assert_eq!(look.maximized, Some(true));
    assert_eq!(look.min_inner_size, Some(Vec2::new(800.0, 500.0)));
    // Wherever it was, the system chooses a place on a screen that is there.
    assert_eq!(look.position, None);
}

#[test]
fn the_size_is_the_window_s_whatever_the_interface_s() {
    let dir = folder("zoom");
    let mut h = window(&dir, SIZE);
    h.state_mut().appearance_mut().set_size(2.0);
    h.run();
    assert_eq!(h.ctx.zoom_factor(), 2.0);
    // Half as many points, each twice as large.
    placed(&mut h, Vec2::new(550.0, 450.0), false, false);
    close(h);
    let look = Appearance::in_folder(&dir).viewport();
    assert_eq!(look.inner_size, Some(Vec2::new(1100.0, 900.0)));

    // The one frame that takes up another size still has the window's in the old points.
    let mut h = window(&dir, SIZE);
    h.state_mut().appearance_mut().set_size(1.0);
    h.run();
    placed(&mut h, Vec2::new(1000.0, 700.0), false, false);
    h.state_mut().appearance_mut().set_size(1.5);
    // It is asked for in one frame and there in the next.
    h.step();
    h.step();
    assert_eq!(h.ctx.zoom_factor(), 1.5);
    close(h);
    let look = Appearance::in_folder(&dir).viewport();
    assert_eq!(look.inner_size, Some(Vec2::new(1000.0, 700.0)));
}

#[test]
fn two_windows_do_not_undo_each_other_s_choices() {
    let dir = folder("two");
    let mut first = window(&dir, SIZE);
    let mut second = window(&dir, SIZE);
    choose(&mut first, &["View", "Panels", "Parts list"]);
    second.state_mut().appearance_mut().choose("graphite");
    second.run();
    // The first closes last: its panels are kept, and the theme chosen in the other.
    close(second);
    close(first);
    let look = Appearance::in_folder(&dir);
    assert_eq!(look.current(), "graphite");
    let h = window(&dir, SIZE);
    assert!(h.query_by_label("Resistor").is_none());
}

#[test]
fn a_settings_file_put_right_while_the_window_is_open_stays() {
    let dir = folder("repaired");
    let path = dir.join("settings.toml");
    let typo = "[appearance]\ntheme = \"graphite\n";
    let good = "[appearance]\ntheme = \"graphite\"\n";
    std::fs::write(&path, typo).unwrap();
    let mut h = window(&dir, SIZE);
    placed(&mut h, Vec2::new(1010.0, 640.0), false, false);
    std::fs::write(&path, good).unwrap();
    close(h);
    assert_eq!(Appearance::in_folder(&dir).current(), "graphite");
    let size = Appearance::in_folder(&dir).viewport().inner_size;
    assert_eq!(size, Some(Vec2::new(1010.0, 640.0)));
    assert!(!dir.join("settings.bad.toml").exists());

    // Not put right, it stays as it is, to be told of again: nothing was chosen.
    std::fs::write(&path, typo).unwrap();
    let mut h = window(&dir, SIZE);
    placed(&mut h, Vec2::new(1010.0, 640.0), false, false);
    close(h);
    assert_eq!(kept(&dir), typo);
    assert!(!dir.join("settings.bad.toml").exists());
}
