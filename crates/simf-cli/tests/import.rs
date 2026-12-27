//! `simf import`: a schematic of KiCad's on the command line.

#[path = "../../simf-kicad/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::{File, folder};

fn simf(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simf"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("simf runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `VCC` over `R1` and a chip that SimF does not know, both to ground.
fn board() -> File {
    let mut f = File::new();
    f.part("Device:R", "R1", "1k", 0, 0);
    f.power("VCC", 0, -3).power("GND", 0, 3);
    f.part("T:CHIP", "U1", "FOO123", 20, 0);
    f.power("VCC", 16, 0).power("GND", 20, 4);
    f.label("label", "out", 24, 0);
    f.part("Device:R", "R2", "10k", 40, 0);
    f.label("label", "out", 40, -3).power("GND", 40, 3);
    f
}

#[test]
fn import_asks_with_the_options_that_answer_and_writes_when_all_is_said() {
    let dir = folder("cli");
    board().write(&dir, "b.kicad_sch");

    let asked = simf(&dir, &["import", "b.kicad_sch"]);
    assert!(!asked.status.success());
    let said = text(&asked.stderr);
    for want in [
        "U1: FOO123",
        "1 FOO, 2 gnd, 3 OUT",
        "--leave-out U1",
        "--supply VCC=VOLTS",
    ] {
        assert!(said.contains(want), "{want}: {said}");
    }
    assert!(!dir.join("b.simf").exists(), "nothing is written before");

    // The pin that has no match by name is asked next.
    let half = [
        "import",
        "b.kicad_sch",
        "--part",
        "U1=lm35",
        "--supply",
        "VCC=5",
    ];
    let said = text(&simf(&dir, &half).stderr);
    assert!(said.contains("1 (`FOO`)"), "{said}");

    let whole = [&half[..], &["--pins", "U1:1=vs"]].concat();
    let done = simf(&dir, &whole);
    assert!(done.status.success(), "{}", text(&done.stderr));
    // The source it added is said.
    assert!(text(&done.stderr).contains("a source of 5 V feeds VCC"));
    let netlist = text(&simf(&dir, &["netlist", "b.simf"]).stdout);
    assert!(
        netlist.contains("1k") && netlist.contains("lm35"),
        "{netlist}"
    );

    // It does not write over a schematic that is there.
    let before = std::fs::read(dir.join("b.simf")).unwrap();
    let again = simf(
        &dir,
        &[
            "import",
            "b.kicad_sch",
            "--leave-out",
            "U1",
            "--supply",
            "VCC=5",
        ],
    );
    assert!(!again.status.success());
    assert!(text(&again.stderr).contains("--replace"));
    assert_eq!(std::fs::read(dir.join("b.simf")).unwrap(), before);

    let without = [
        "import",
        "b.kicad_sch",
        "--leave-out",
        "U1",
        "--supply",
        "VCC=none",
        "--replace",
    ];
    let done = simf(&dir, &without);
    assert!(done.status.success());
    assert!(text(&done.stderr).contains("left out: U1 (FOO123)"));
    let netlist = text(&simf(&dir, &["netlist", "b.simf"]).stdout);
    assert!(!netlist.contains("lm35"), "{netlist}");
}

#[test]
fn a_wrong_option_says_how_to_write_it() {
    let dir = folder("cli-options");
    board().write(&dir, "b.kicad_sch");
    for (args, want) in [
        (["--part", "U1"], "U3=lm358"),
        (["--pins", "U1:1=vs"], "--part U1="),
        (["--supply", "VCC=five"], "not a voltage"),
    ] {
        let said = simf(&dir, &[&["import", "b.kicad_sch"], &args[..]].concat());
        assert!(!said.status.success());
        assert!(text(&said.stderr).contains(want), "{}", text(&said.stderr));
    }
    let said = simf(&dir, &["import", "nowhere.kicad_sch"]);
    assert!(text(&said.stderr).contains("nowhere.kicad_sch"));
}
