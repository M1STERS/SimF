//! Firmware from the window: Browse… and Edit beside the parameters that name a file,
//! and a sketch that does not compile, its compiler's lines listed in Problems.

use std::path::PathBuf;

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_netlist::arduino::Lookup;
use simf_schematic::Document;

/// A folder of its own for a test, with `sheet.simf` holding `text` and `files`.
fn sheet(test: &str, text: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-firmware-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, body) in files {
        std::fs::write(dir.join(name), body).unwrap();
    }
    let path = dir.join("sheet.simf");
    std::fs::write(&path, text).unwrap();
    path
}

fn window(path: &std::path::Path) -> Harness<'static, SimfApp> {
    let app = SimfApp::new(Document::open(path).unwrap(), Vec::new());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

fn uno(firmware: &str) -> String {
    format!(
        r#"format = 1

[simulation]
command = ".tran 0 1m"

[[part]]
name = "XUNO"
component = "arduino_uno"
at = [0, 0]
parameters = {{ firmware = "{firmware}", lfuse = "0xDF" }}

[[ground]]
at = [10, 13]
"#
    )
}

fn count(h: &Harness<'_, SimfApp>, label: &str) -> usize {
    h.query_all_by_label(label).count()
}

#[test]
fn parameters_that_name_a_file_can_be_browsed_for_and_opened() {
    let path = sheet("buttons", &uno("blink.ino"), &[]);
    let mut h = window(&path);
    assert_eq!(count(&h, "Browse…"), 0);
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().document_mut().select([id]);
    h.run();
    // `firmware` and `eeprom` name files; `board`, the fuses and the clock do not.
    assert_eq!(count(&h, "Browse…"), 2);
    assert_eq!(count(&h, "Open outside"), 2);
    // The sketch is edited here too; the EEPROM's contents are not.
    assert_eq!(count(&h, "Edit code"), 1);
    // A sketch may be a folder; an EEPROM's contents may not.
    assert_eq!(count(&h, "Folder…"), 1);
}

#[test]
fn a_c3s_firmware_can_be_a_folder() {
    let text = uno("fw").replace("arduino_uno", "esp32c3_devkit");
    let path = sheet("c3-buttons", &text.replace(", lfuse = \"0xDF\"", ""), &[]);
    let mut h = window(&path);
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().document_mut().select([id]);
    h.run();
    assert_eq!(count(&h, "Browse…"), 1);
    assert_eq!(count(&h, "Folder…"), 1);
}

#[test]
fn a_sketch_that_does_not_compile_lists_its_errors_at_its_part() {
    if Lookup::system(None).find().is_err() {
        if std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_some() {
            panic!("SIMF_REQUIRE_ARDUINO_CLI is set, but arduino-cli is not installed");
        }
        eprintln!("skipped: arduino-cli is not installed");
        return;
    }
    let path = sheet(
        "broken",
        &uno("broken.ino"),
        &[(
            "broken.ino",
            "void setup() {\n  pinMode(13, OUTPUT)\n}\nvoid loop() {}\n",
        )],
    );
    let mut h = window(&path);
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().run();
    h.state_mut().wait_for_run();
    let problems = h.state().problems();
    assert!(problems.len() >= 2, "{problems:?}");
    assert!(
        problems[0].message.contains("could not compile"),
        "{problems:?}"
    );
    let error = problems
        .iter()
        .find(|p| {
            p.message
                .contains("broken.ino:3:1: error: expected ';' before '}' token")
        })
        .unwrap_or_else(|| panic!("{problems:?}"));
    assert!(error.items.contains(&id), "{error:?}");
    // The code gcc shows is under its error, not a problem of its own.
    assert!(
        !problems.iter().any(|p| p.message.starts_with([' ', '^'])),
        "{problems:?}"
    );
    // The status line says the first line only.
    let status = h.state().status().unwrap().to_string();
    assert!(!status.contains('\n'), "{status}");
}
