//! `parse_with`: netlist text read as if it were a file in a given folder, as the GUI
//! reads the netlist it writes from a schematic.

use std::path::{Path, PathBuf};

use simf_core::Dataset;
use simf_netlist::{ParseOptions, parse_file_with, parse_with, simulate};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A fresh folder for a test's files.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "simf-netlist-parse-with-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bits(dataset: &Dataset) -> Vec<(String, Vec<u64>)> {
    dataset
        .axis
        .iter()
        .chain(&dataset.signals)
        .map(|s| {
            (
                s.name.clone(),
                s.values.iter().map(|v| v.to_bits()).collect(),
            )
        })
        .collect()
}

/// A netlist with an `.include`, a component file and a chip's firmware, all named
/// relative to its folder: read from text with that folder, it gives the run the file
/// gives, bit for bit; read from text with another folder, nothing is found.
#[test]
fn text_with_a_folder_reads_like_the_file_in_it() {
    let dir = folder("relative");
    std::fs::copy(
        repository().join("tests/sketches/fade/fade.hex"),
        dir.join("fade.hex"),
    )
    .unwrap();
    std::fs::write(dir.join("load.lib"), "R9 pb1 0 4.7k\n").unwrap();
    std::fs::write(
        dir.join("halves.toml"),
        "format = 1\n[component]\nname = \"halves\"\npins = [\"a\", \"b\"]\n\
         [[resistor]]\nname = \"r\"\nbetween = [\"a\", \"b\"]\nvalue = \"2k\"\n",
    )
    .unwrap();
    let text = "relative paths\n\
        VCC vcc 0 5\n\
        X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc 0 pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 vcc \
        aref 0 pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware=fade.hex lfuse=0xC0\n\
        X2 pd6 f6 halves\n\
        C6 f6 0 100n\n\
        .include load.lib\n\
        .tran 0 3m\n\
        .end\n";
    std::fs::write(dir.join("circuit.cir"), text).unwrap();
    let options = ParseOptions::default();

    let from_file = parse_file_with(dir.join("circuit.cir"), &options).unwrap();
    let from_text = parse_with(text, &dir, &options).unwrap();
    let file_run = simulate(&from_file).unwrap();
    let text_run = simulate(&from_text).unwrap();
    let file_bits = bits(&file_run.runs[0].datasets[0]);
    assert_eq!(file_bits, bits(&text_run.runs[0].datasets[0]));
    // The chip ran: the filter's node moved.
    let f6 = file_run.runs[0].datasets[0].signal("V(f6)").unwrap();
    assert!(f6.values.iter().any(|&v| v > 0.1), "V(f6) never rose");

    let elsewhere = folder("elsewhere");
    let error = parse_with(text, &elsewhere, &options).unwrap_err();
    // Looked for in `elsewhere`: the first file named, the include, is not there.
    assert_eq!(error.line, 6, "{error}");
    assert!(error.message.contains("load.lib"), "{error}");
}
