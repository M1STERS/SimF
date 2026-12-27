//! Vendors' models in the window: Play tells that one is missing, Get the model… says where
//! it is and takes the ZIP file dropped on the window, and the circuit plays. And a part made
//! of any other model file. The archives and the models are the test's own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, OutputCommand, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::appearance::Appearance;
use simf_gui::run::{ManualClock, State};
use simf_gui::{SimfApp, Tool};
use simf_schematic::{Document, Element, Part, PartKind, Point};

/// Our own op amp under the UA741's names: a gain of a million, and nothing else.
const STAND_IN: &str = "* ours
.subckt UA741 1 2 3 4 5
E1 5 0 1 2 1e6
R1 1 2 1meg
R2 3 4 1meg
.ends
";

const TWO: &str = "* two\n.subckt HALF IN+ OUT\nR1 IN+ OUT 1k\nR2 OUT 0 1k\n.ends\n.subckt OTHER 1 2 3\nR1 1 2 1k\nR2 2 3 1k\n.ends\n";

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// An archive with one file, stored (APPNOTE.TXT 6.3.10, sections 4.3.7, 4.3.12, 4.3.16).
fn zip(name: &str, contents: &str) -> Vec<u8> {
    // CRC-32 as section 4.4.7 defines it, a bit at a time.
    let crc = !contents.bytes().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1))
        })
    });
    let size = (contents.len() as u32).to_le_bytes();
    let common = [
        &[20, 0, 0, 0, 0, 0, 0, 0, 0, 0][..],
        &crc.to_le_bytes(),
        &size,
        &size,
        &(name.len() as u16).to_le_bytes(),
        &[0, 0],
    ]
    .concat();
    let file = [
        b"PK\x03\x04",
        &common[..],
        name.as_bytes(),
        contents.as_bytes(),
    ]
    .concat();
    let list = [
        b"PK\x01\x02\x14\x00",
        &common[..],
        &[0; 14],
        name.as_bytes(),
    ]
    .concat();
    let end = [
        b"PK\x05\x06\0\0\0\0\x01\0\x01\0",
        &(list.len() as u32).to_le_bytes()[..],
        &(file.len() as u32).to_le_bytes(),
        &[0, 0],
    ]
    .concat();
    [file, list, end].concat()
}

/// The test's folder, empty, and the models folder in it, not made yet.
fn folders(test: &str) -> (PathBuf, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("models-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let models = dir.join("models");
    (dir, models)
}

fn window(app: SimfApp, size: Vec2) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(size)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

fn drop_file(h: &mut Harness<'_, SimfApp>, path: PathBuf) {
    h.input_mut().dropped_files.push(Arc::new(Dropped(path)));
    h.run();
}

fn press(h: &mut Harness<'_, SimfApp>, name: &str) {
    h.get_by_label(name).click();
    h.run();
}

/// 2 V into a UA741 whose output goes back to its − input, supplied with ±15 V, and a meter
/// at the output.
fn follower() -> Document {
    let mut document = Document::default();
    document.change("follower", |s| {
        let supply = |name: &str, x, value: &str| {
            let mut v = Part::new(
                name,
                PartKind::Element(Element::VoltageSource),
                Point::new(x, 0),
            );
            v.value = value.into();
            v
        };
        for (name, x, value, net) in [
            ("V1", 0, "2", "in"),
            ("V2", 6, "15", "plus"),
            ("V3", 12, "-15", "minus"),
        ] {
            s.add_part(supply(name, x, value));
            s.add_label(net, Point::new(x, 0));
            s.add_ground(Point::new(x, 4));
        }
        let part = |name: &str, component: &str, x, y| {
            Part::new(
                name,
                PartKind::Component(component.into()),
                Point::new(x, y),
            )
        };
        s.add_part(part("U1", "ua741", 20, 4));
        for (net, x, y) in [
            ("in", 20, 4),
            ("out", 20, 6),
            ("plus", 23, 2),
            ("minus", 23, 8),
            ("out", 26, 5),
        ] {
            s.add_label(net, Point::new(x, y));
        }
        s.add_part(part("VM1", "dc_voltmeter", 30, 3));
        s.add_label("out", Point::new(30, 5));
        s.add_ground(Point::new(38, 5));
    });
    document
}

fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "never: {what} ({:?}, {:?})",
            h.state().status(),
            h.state().problems()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Play says what is missing; its button, the vendor's page, the file dropped; Play again.
/// In the smallest window, in the light theme.
#[test]
fn a_missing_model_is_got_and_the_circuit_plays() {
    let (dir, models) = folders("got");
    let mut look = Appearance::default();
    look.choose("simf-light");
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(follower(), Vec::new());
    app.use_appearance(look);
    app.set_live_clock(clock.clone());
    app.set_models_folder(models.clone());
    let mut h = window(app, Vec2::new(816.0, 516.0));

    h.state_mut().play();
    until(&mut h, "the error", |app| !app.problems().is_empty());
    h.run();
    assert_eq!(h.state().problems()[0].items.len(), 1, "it is of U1");
    press(&mut h, "Get the model…");
    h.get_by_label_contains("Get the UA741 model");
    h.get_by_label_contains("non-commercial");

    // The browser is the user's; SimF only opens the page.
    h.get_by_label("Open the vendor's page").click();
    let mut opened = Vec::new();
    for _ in 0..3 {
        h.step();
        for command in &h.output().platform_output.commands {
            if let OutputCommand::OpenUrl(url) = command {
                opened.push(url.url.clone());
            }
        }
    }
    assert_eq!(opened, ["https://www.ti.com/product/UA741"]);

    // A key does nothing behind the dialog.
    h.key_press(Key::W);
    h.run();
    assert_eq!(h.state().tool(), &Tool::Select);

    // Not it: the dialog says so, and waits for another.
    let wrong = dir.join("wrong.zip");
    std::fs::write(&wrong, zip("two.lib", TWO)).unwrap();
    drop_file(&mut h, wrong.clone());
    h.get_by_label_contains("there is no UA741.301 in it");
    // Another model that SimF knows is not the one asked for.
    std::fs::write(&wrong, zip("lmx58b_lm2904b.lib", STAND_IN)).unwrap();
    drop_file(&mut h, wrong.clone());
    h.get_by_label_contains("there is no UA741.301 in it");
    let whole = zip("pspice/UA741.301", STAND_IN);
    std::fs::write(&wrong, &whole[..whole.len() - 9]).unwrap();
    drop_file(&mut h, wrong);
    h.get_by_label_contains("the ZIP file is damaged");
    h.get_by_label("Get the UA741 model");
    assert!(!models.exists());

    let archive = dir.join("SLOJ138.ZIP");
    std::fs::write(&archive, whole).unwrap();
    drop_file(&mut h, archive);
    // Ours is not TI's file: SimF asks.
    h.get_by_label_contains("another version than the one SimF was tested with");
    assert!(!models.exists());
    press(&mut h, "Add");
    assert!(!h.state().model_dialog_open());
    assert_eq!(
        std::fs::read_to_string(models.join("UA741.301")).unwrap(),
        STAND_IN
    );
    assert!(h.state().problems().is_empty(), "it is solved");
    let status = h.state().status().unwrap();
    assert!(
        status.contains("another version than SimF was tested with"),
        "{status}"
    );

    h.state_mut().play();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    for k in 1..=4 {
        let t = 0.05 * f64::from(k);
        clock.set(t);
        until(&mut h, "the run follows its clock", |app| {
            app.live_status().is_some_and(|s| s.time >= t)
        });
    }
    h.run_steps(6);
    let reading: Vec<String> = h
        .state()
        .meter_faces()
        .values()
        .map(|f| f.text.clone())
        .collect();
    // The gain only takes 2 µV of the 2 V.
    assert_eq!(reading, ["2 V"]);

    // Not while it runs.
    drop_file(&mut h, models.join("UA741.301"));
    assert!(!h.state().model_dialog_open());
    assert_eq!(h.state().status(), Some("Stop Play (Esc) to add a model"));
}

/// From the start page too, where a file can be dropped as anywhere.
#[test]
fn any_model_file_becomes_a_part() {
    let (dir, models) = folders("any");
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_models_folder(models.clone());
    app.show_start_page();
    let mut h = window(app, Vec2::new(1000.0, 700.0));
    let file = dir.join("two.lib");
    std::fs::write(&file, TWO).unwrap();
    drop_file(&mut h, file.clone());
    h.get_by_label("Add a model");
    h.get_by_label("INp (IN+), OUT");
    h.key_press(Key::Escape);
    h.run();
    assert!(!h.state().model_dialog_open());
    assert!(!models.exists());

    press(&mut h, "New circuit");
    drop_file(&mut h, file.clone());
    // The other subcircuit of the file.
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Model")
        .click();
    h.run();
    press(&mut h, "OTHER of two.lib");
    h.get_by_label("p1 (1), p2 (2), p3 (3)");
    press(&mut h, "Add");
    assert!(!h.state().model_dialog_open(), "{:?}", h.state().status());
    let kind = PartKind::Component("other".into());
    match h.state().tool() {
        Tool::Place { kind: k, .. } => assert_eq!(k, &kind),
        other => panic!("{other:?}"),
    }
    assert!(models.join("other.toml").is_file());
    h.key_press(Key::Escape);
    h.run();
    // It is in the parts list, once a search or a scroll shows it.
    h.get_by_label("Added models");

    // The file changed, and its part is asked for again.
    std::fs::write(&file, TWO.replace("1k", "2k")).unwrap();
    drop_file(&mut h, file);
    press(&mut h, "Add");
    h.get_by_label_contains("Your models folder has another two.lib");
    assert_eq!(
        std::fs::read_to_string(models.join("two.lib")).unwrap(),
        TWO
    );
    press(&mut h, "Replace");
    assert!(!h.state().model_dialog_open());
    assert!(models.join("half.toml").is_file());
    assert!(
        std::fs::read_to_string(models.join("two.lib"))
            .unwrap()
            .contains("2k")
    );
}

/// Both ways to delete: from the parts list, and from the Place menu.
#[test]
fn an_added_model_is_deleted() {
    let (dir, models) = folders("deleted");
    let mut document = Document::default();
    document.change("a part", |s| {
        s.add_part(Part::new(
            "U7",
            PartKind::Component("other".into()),
            Point::new(4, 4),
        ));
    });
    let mut app = SimfApp::new(document, Vec::new());
    app.set_models_folder(models.clone());
    let mut h = window(app, Vec2::new(1000.0, 700.0));
    // Nothing to delete yet.
    press(&mut h, "Place");
    press(&mut h, "Delete a model");
    assert!(h.query_by_label_contains("(half)").is_none());
    h.key_press(Key::Escape);
    h.run();
    h.key_press(Key::Escape);
    h.run();

    let file = dir.join("two.lib");
    std::fs::write(&file, TWO).unwrap();
    drop_file(&mut h, file.clone());
    press(&mut h, "Add");
    drop_file(&mut h, file.clone());
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Model")
        .click();
    h.run();
    press(&mut h, "OTHER of two.lib");
    press(&mut h, "Add");
    h.key_press(Key::Escape);
    h.run();
    let there = |name: &str| models.join(name).is_file();
    assert!(there("half.toml") && there("other.toml") && there("two.lib"));

    // From the parts list, and not at once: Cancel, and Enter, delete nothing.
    let ask = |h: &mut Harness<'_, SimfApp>| {
        h.get_by_label("OTHER").click_secondary();
        h.run();
        press(h, "Delete this part…");
    };
    h.get_by_role(egui::accesskit::Role::TextInput).focus();
    h.run();
    h.get_by_role(egui::accesskit::Role::TextInput)
        .type_text("other");
    h.run();
    ask(&mut h);
    h.get_by_label("Delete the OTHER?");
    h.get_by_label_contains("SimF deletes other.toml from");
    h.get_by_label_contains("two.lib stays: half may use it");
    h.get_by_label("This circuit uses it: U7.");
    h.key_press(Key::Enter);
    h.run();
    assert!(there("other.toml"));
    press(&mut h, "Cancel");
    assert!(!h.state().model_dialog_open() && there("other.toml"));
    ask(&mut h);
    press(&mut h, "Delete the model");
    assert!(!h.state().model_dialog_open());
    assert!(!there("other.toml") && there("half.toml") && there("two.lib"));
    assert_eq!(h.state().status(), Some("Deleted `other.toml`"));
    assert!(h.query_by_label("OTHER").is_none(), "it left the list");

    // The last that uses the file takes it along.
    press(&mut h, "Place");
    press(&mut h, "Delete a model");
    press(&mut h, "HALF (half)…");
    assert!(h.query_by_label_contains("This circuit uses it").is_none());
    press(&mut h, "Delete the model");
    assert!(!there("half.toml") && !there("two.lib"));
    // The file the user downloaded is theirs.
    assert!(file.is_file());
}

/// The model of one of SimF's own parts: the part stays, and lacks its model again.
#[test]
fn the_model_of_a_shipped_part_is_deleted() {
    let (_, models) = folders("known-deleted");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(models.join("UA741.301"), STAND_IN).unwrap();
    let mut app = SimfApp::new(follower(), Vec::new());
    app.set_models_folder(models.clone());
    let mut h = window(app, Vec2::new(1000.0, 700.0));
    press(&mut h, "Place");
    press(&mut h, "Delete a model");
    press(&mut h, "UA741 model…");
    h.get_by_label("Delete the UA741 model?");
    h.get_by_label("This circuit uses it: U1.");
    press(&mut h, "Delete the model");
    assert!(!models.join("UA741.301").exists());
    h.state_mut().play();
    until(&mut h, "the error", |app| !app.problems().is_empty());
}

#[test]
fn a_file_that_is_no_model_says_why() {
    let (dir, models) = folders("none");
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_models_folder(models);
    let mut h = window(app, Vec2::new(1000.0, 700.0));
    for (name, contents, says) in [
        ("empty.lib", "* nothing\n", "there is no model in it"),
        (
            "locked.lib",
            ".subckt A 1 2\n$CDNENCSTART\n",
            "encrypted for another simulator",
        ),
        ("open.lib", ".subckt A 1 2\nR1 1 2 1\n", "open.lib line 1"),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        drop_file(&mut h, path);
        h.get_by_label_contains(says);
        press(&mut h, "Close");
    }
    // One SimF reads but cannot run is told when it is added, and the dialog stays.
    let path = dir.join("m.lib");
    std::fs::write(&path, ".subckt A 1 2\nD1 1 2 DX\n.ends\n").unwrap();
    drop_file(&mut h, path);
    press(&mut h, "Add");
    h.get_by_label_contains("uses the model dx");
    assert!(h.state().model_dialog_open());
    // From the Place menu, without a missing one.
    press(&mut h, "Cancel");
    press(&mut h, "Place");
    press(&mut h, "Get a model");
    press(&mut h, "LM358 (Texas Instruments)");
    h.get_by_label("Get the LM358 model");
}
