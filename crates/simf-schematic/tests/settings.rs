//! A part's settings (an instrument's knobs): kept and saved with the schematic, never in
//! its netlist, carried by copy and paste, and no step of undo.

use std::collections::{BTreeMap, BTreeSet};

use simf_schematic::{Catalog, Document, Point, Rotation, Schematic, copy_items, generate, paste};

const FILE: &str = "format = 1\n\n\
                    [[part]]\nname = \"X1\"\ncomponent = \"dc_voltmeter\"\nat = [0, 0]\n\
                    parameters = { window = \"20m\" }\n\
                    settings = { a_vdiv = \"2\", tdiv = \"1m\", \"trigger level\" = 2.5 }\n\n\
                    [[part]]\nname = \"R1\"\nelement = \"R\"\nat = [10, 0]\nvalue = \"1k\"\n";

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn settings_are_read_and_written_after_the_parameters() {
    let s = Schematic::parse(FILE).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        s.parts[0].settings,
        map(&[("a_vdiv", "2"), ("tdiv", "1m"), ("trigger level", "2.5")])
    );
    assert!(s.parts[1].settings.is_empty());
    let written = s.to_file_text();
    assert!(
        written.contains(
            "parameters = { window = \"20m\" }\n\
             settings = { a_vdiv = \"2\", tdiv = \"1m\", \"trigger level\" = \"2.5\" }\n"
        ),
        "{written}"
    );
    // A part without settings writes none.
    assert_eq!(written.matches("settings").count(), 1, "{written}");
    let again = Schematic::parse(&written).unwrap();
    assert_eq!(again, s);
    assert_eq!(again.to_file_text(), written);
}

#[test]
fn settings_of_the_wrong_type_are_refused_with_their_line() {
    let text = FILE.replace("tdiv = \"1m\"", "tdiv = [1]");
    let error = Schematic::parse(&text).unwrap_err();
    assert_eq!(error.line, 8, "{error}");
}

#[test]
fn settings_are_not_in_the_netlist() {
    let catalog = Catalog::new(Vec::new());
    let with = Schematic::parse(FILE).unwrap();
    let mut without = with.clone();
    without.parts[0].settings.clear();
    let a = generate(&with, &catalog, "t").unwrap_or_else(|e| panic!("{e:?}"));
    let b = generate(&without, &catalog, "t").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(a.text, b.text);
    assert!(!a.text.contains("tdiv"), "{}", a.text);
}

#[test]
fn copy_and_paste_carry_settings() {
    let mut s = Schematic::parse(FILE).unwrap();
    let id = s.parts[0].id;
    let text = copy_items(&s, &BTreeSet::from([id])).unwrap();
    let pasted = paste(&mut s, &text, Point::new(30, 30)).unwrap();
    let copy = s.part(pasted[0]).unwrap();
    assert_ne!(copy.name, "X1");
    assert_eq!(copy.settings, s.parts[0].settings);
}

/// A document read from a file (so saved), with its path.
fn opened(name: &str) -> (Document, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!("simf_settings_{name}.simf"));
    std::fs::write(&path, FILE).unwrap();
    let document = Document::open(&path).unwrap_or_else(|e| panic!("{e}"));
    (document, path)
}

#[test]
fn a_settings_change_is_unsaved_but_no_step_of_undo() {
    let (mut d, path) = opened("no_step");
    let id = d.schematic().parts[0].id;
    let revision = d.revision();
    assert!(!d.is_dirty());
    // The same settings again change nothing.
    let same = d.schematic().parts[0].settings.clone();
    assert!(!d.set_settings(id, same));
    assert!(!d.is_dirty());
    assert!(d.set_settings(id, map(&[("tdiv", "2m")])));
    assert_eq!(d.schematic().parts[0].settings, map(&[("tdiv", "2m")]));
    assert!(d.is_dirty());
    assert_eq!(d.undo_label(), None);
    assert_eq!(d.revision(), revision);
    // A part that is not there.
    assert!(!d.set_settings(simf_schematic::ItemId(999_999), map(&[("x", "1")])));
    d.save().unwrap();
    assert!(!d.is_dirty());
    let reopened = Document::open(&path).unwrap();
    assert_eq!(
        reopened.schematic().parts[0].settings,
        map(&[("tdiv", "2m")])
    );
    std::fs::remove_file(path).ok();
}

#[test]
fn undo_and_redo_keep_the_settings_as_they_are_now() {
    let (mut d, path) = opened("undo");
    let id = d.schematic().parts[0].id;
    assert!(d.change("Turn", |s| s.part_mut(id).unwrap().rotation = Rotation::R90));
    assert!(d.set_settings(id, map(&[("tdiv", "5m")])));
    assert!(d.undo());
    assert_eq!(d.schematic().part(id).unwrap().rotation, Rotation::R0);
    assert_eq!(
        d.schematic().part(id).unwrap().settings,
        map(&[("tdiv", "5m")])
    );
    assert!(d.set_settings(id, map(&[("tdiv", "10m")])));
    assert!(d.redo());
    assert_eq!(d.schematic().part(id).unwrap().rotation, Rotation::R90);
    assert_eq!(
        d.schematic().part(id).unwrap().settings,
        map(&[("tdiv", "10m")])
    );
    std::fs::remove_file(path).ok();
}

#[test]
fn undoing_back_to_the_saved_state_keeps_a_settings_change_unsaved() {
    let (mut d, path) = opened("saved_state");
    let id = d.schematic().parts[0].id;
    assert!(d.change("Turn", |s| s.part_mut(id).unwrap().rotation = Rotation::R90));
    assert!(d.undo());
    assert!(!d.is_dirty());
    assert!(d.set_settings(id, map(&[("tdiv", "5m")])));
    assert!(d.redo());
    assert!(d.undo());
    // The revision is the saved one again, but the file has other settings.
    assert!(d.is_dirty());
    std::fs::remove_file(path).ok();
}
