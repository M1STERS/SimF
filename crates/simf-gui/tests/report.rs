//! Help › Report a bug…: the text is shown first, and goes to a new report on GitHub, or to the
//! clipboard. Nothing of the circuit or the user is in it.

use eframe::egui::{Key, OutputCommand, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_schematic::Document;

fn window() -> Harness<'static, SimfApp> {
    let dir = std::env::temp_dir().join(format!("simf-report-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("my secret lamp.simf");
    std::fs::write(&file, "format = 1\ntitle = \"my secret lamp\"\n").unwrap();
    let app = SimfApp::new(Document::open(&file).unwrap(), Vec::new());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 768.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run_steps(3);
    h.get_by_label("Help").click();
    h.run_steps(3);
    h.get_by_label("Report a bug…").click();
    h.run_steps(3);
    h
}

/// The text has the versions and three headings, and nothing else.
fn is_the_text(text: &str) {
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let [versions, rest @ ..] = &lines[..] else {
        panic!("{text}");
    };
    let own = format!("SimF {} on ", env!("CARGO_PKG_VERSION"));
    let system = versions.strip_prefix(&own).expect(versions);
    // A name, then numbers: no name of a person, a computer or a file.
    let known = [
        "Windows",
        "Windows 10 (",
        "Windows 11 (",
        "linux (",
        "macos (",
    ];
    assert!(known.iter().any(|k| system.starts_with(k)), "{system}");
    assert!(system.len() < 40, "{system}");
    assert_eq!(
        rest,
        ["### What I did", "### What I expected", "### What happened"]
    );
}

#[test]
fn the_text_is_shown_then_opened_on_github() {
    let mut h = window();
    h.get_by_label_contains("everyone can read the reports");
    h.get_by_label_contains("You need a GitHub account");
    h.get_by_label_contains("### What I expected");
    h.get_by_label("Open GitHub").click();
    h.step();
    let commands = &h.output().platform_output.commands;
    let opened = commands.iter().find_map(|c| match c {
        OutputCommand::OpenUrl(o) => Some(o.url.clone()),
        _ => None,
    });
    let body = opened.unwrap();
    let body = body
        .strip_prefix("https://github.com/M1STERS/SimF/issues/new?body=")
        .unwrap();
    let mut bytes = body.bytes();
    let mut text = Vec::new();
    while let Some(byte) = bytes.next() {
        text.push(if byte == b'%' {
            let two = [bytes.next().unwrap(), bytes.next().unwrap()];
            u8::from_str_radix(std::str::from_utf8(&two).unwrap(), 16).unwrap()
        } else {
            byte
        });
    }
    is_the_text(&String::from_utf8(text).unwrap());
    h.run_steps(2);
    assert!(h.query_by_label("Open GitHub").is_none());
}

#[test]
fn it_can_be_copied_or_left() {
    let mut h = window();
    h.get_by_label("Copy").click();
    h.step();
    let commands = &h.output().platform_output.commands;
    let copied = commands.iter().find_map(|c| match c {
        OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    });
    is_the_text(&copied.unwrap());
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.step();
    let commands = &h.output().platform_output.commands;
    let open = |c: &OutputCommand| matches!(c, OutputCommand::OpenUrl(_));
    assert!(!commands.iter().any(open));
    h.run_steps(2);
    assert!(h.query_by_label("Open GitHub").is_none());
}
