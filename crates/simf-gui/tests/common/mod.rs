//! The test circuits of `tests/circuits` for the window's tests.

// Each test file uses a part of this.
#![allow(dead_code)]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The vendor models some circuits need: the user downloads them (`library/third-party`).
const VENDOR_MODELS: [&str; 2] = ["UA741.301", "lmx58b_lm2904b.lib"];

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The folders of the model files the circuits name.
pub fn libraries() -> Vec<PathBuf> {
    vec![
        repository().join("tests/models"),
        repository().join("library/third-party"),
    ]
}

/// The netlist of the test circuit `name`.
pub fn circuit(name: &str) -> PathBuf {
    repository()
        .join("tests/circuits")
        .join(name)
        .join("circuit.cir")
}

/// The names of the test circuits, in order, without those whose vendor model is not
/// installed.
pub fn circuits() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(repository().join("tests/circuits"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert!(names.len() >= 87, "{} circuits", names.len());
    names.retain(|name| {
        let text = std::fs::read_to_string(circuit(name)).unwrap();
        VENDOR_MODELS.iter().all(|model| {
            !text.contains(&format!(".lib {model}"))
                || repository()
                    .join("library/third-party")
                    .join(model)
                    .is_file()
        })
    });
    assert!(names.len() >= 79, "{} circuits to run", names.len());
    names
}

/// A `.raw` file, `<name>.raw`, of the test circuit `name`'s first analysis, as
/// `simf run --raw` writes it.
pub fn raw(name: &str) -> PathBuf {
    static WRITTEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(env!("CARGO_CRATE_NAME"));
    let path = folder.join(format!("{name}.raw"));
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if written.get_or_insert_default().insert(name.to_string()) {
        std::fs::create_dir_all(&folder).unwrap();
        let netlist = simf_netlist::parse_file_with_libraries(circuit(name), &libraries()).unwrap();
        let simulation = simf_netlist::simulate(&netlist).unwrap();
        let plot = simf_netlist::raw_plot(&simulation, 0, name).unwrap();
        simf_io::write_raw_file(&plot, &path).unwrap();
    }
    path
}
