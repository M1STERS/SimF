//! End-to-end tests of the `simf` binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn simf(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simf"))
        // Never the models of whoever runs the tests.
        .env(
            "SIMF_MODELS_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/no-models"),
        )
        .args(args)
        .output()
        .expect("simf runs")
}

fn scratch_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-cli-test-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn prints_the_operating_point() {
    let dir = scratch_dir("op");
    let netlist = write(
        &dir,
        "divider.cir",
        "divider\nV1 in 0 10\nR1 in out 1k\nR2 out 0 2k\n.op\n",
    );
    let out = simf(&["run", &netlist]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("Operating point"), "{stdout}");
    assert!(stdout.contains("V(out)  6.66667 V"), "{stdout}");
    assert!(stdout.contains("I(V1)   -3.33333 mA"), "{stdout}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn records_pin_currents_on_request() {
    let dir = scratch_dir("pin-current");
    let netlist = write(
        &dir,
        "half.cir",
        "half\n.subckt half in out\nR1 in out 1k\nR2 out 0 1k\n.ends\nV1 in 0 4\nX1 in out half\n.op\n",
    );
    let out = simf(&["run", "--pin-current", "x1.in", &netlist]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("I(X1:in)"), "{stdout}");
    assert!(stdout.contains("2 mA"), "{stdout}");
    let out = simf(&["run", "--pin-current", "x1.q", &netlist]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(stderr.contains("`X1` has no pin `q`"), "{stderr}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn prints_statistics_on_request() {
    let dir = scratch_dir("stats");
    let netlist = write(
        &dir,
        "divider.cir",
        "divider\nV1 in 0 10\nR1 in out 1k\nR2 out 0 2k\n.op\n",
    );
    let out = simf(&["run", "-q", "--stats", &netlist]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    // On stderr, so stdout keeps only results (none here, with -q).
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(stderr.contains("Statistics"), "{stderr}");
    assert!(stderr.contains("Newton iterations  1"), "{stderr}");
    assert!(stderr.contains("simulating"), "{stderr}");

    // Without the flag, nothing is printed about it.
    let out = simf(&["run", "-q", &netlist]);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("Statistics"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saves_raw_and_csv_files() {
    let dir = scratch_dir("files");
    let netlist = write(
        &dir,
        "sweep.cir",
        "sweep\nV1 in 0 0\nR1 in out 1k\nR2 out 0 3k\n.dc V1 0 4 1\n.op\n",
    );
    let raw = dir.join("out.raw");
    let csv = dir.join("out.csv");
    let out = simf(&[
        "run",
        "-q",
        &netlist,
        "--raw",
        raw.to_str().unwrap(),
        "--csv",
        csv.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stdout.is_empty(), "--quiet prints nothing");

    // Two analyses, so each file gets an analysis tag.
    let dc = simf_io::read_raw_file(dir.join("out.dc.raw"))
        .unwrap()
        .remove(0);
    assert_eq!(dc.plotname, "DC transfer characteristic");
    let v_out = dc.real("V(out)").unwrap();
    assert_eq!(v_out.len(), 5);
    for (v, expected) in v_out.iter().zip([0.0, 0.75, 1.5, 2.25, 3.0]) {
        assert!((v - expected).abs() < 1e-12, "{v_out:?}");
    }
    let op = simf_io::read_raw_file(dir.join("out.op.raw"))
        .unwrap()
        .remove(0);
    assert_eq!(op.real("V(out)").unwrap(), &[0.0]);

    let csv = std::fs::read_to_string(dir.join("out.dc.csv")).unwrap();
    assert!(
        csv.starts_with("V1,V(in),V(out),I(V1),I(R1),I(R2)\n"),
        "{csv}"
    );
    assert_eq!(csv.lines().count(), 6);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ac_analysis_prints_magnitude_and_phase_and_saves_complex_files() {
    let dir = scratch_dir("ac");
    // An RC low-pass with its corner at 1 kHz.
    let netlist = write(
        &dir,
        "lowpass.cir",
        "lowpass\nV1 in 0 AC 1\nR1 in out 1k\nC1 out 0 {1/(2*pi*1k*1k)}\n.ac dec 1 100 10k\n",
    );
    let raw = dir.join("out.raw");
    let csv = dir.join("out.csv");
    let out = simf(&[
        "run",
        &netlist,
        "--raw",
        raw.to_str().unwrap(),
        "--csv",
        csv.to_str().unwrap(),
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("AC Analysis (3 points)"), "{stdout}");
    let corner = stdout
        .lines()
        .find(|line| line.trim_start().starts_with("1 kHz"))
        .unwrap_or_else(|| panic!("no row at 1 kHz in {stdout}"));
    assert!(corner.contains("1 V @ 0.00 deg"), "{corner}");
    assert!(corner.contains("707.107 mV @ -45.00 deg"), "{corner}");
    assert!(corner.contains("707.107 uA @ 45.00 deg"), "{corner}");

    let plot = simf_io::read_raw_file(&raw).unwrap().remove(0);
    assert_eq!(plot.plotname, "AC Analysis");
    assert!(plot.has_flag("complex") && plot.has_flag("log"));
    let v_out = plot.complex("V(out)").unwrap();
    assert_eq!(v_out.len(), 3);
    assert!((v_out[1].re - 0.5).abs() < 1e-12 && (v_out[1].im + 0.5).abs() < 1e-12);
    assert_eq!(plot.complex("frequency").unwrap()[2].im, 0.0);

    let csv = std::fs::read_to_string(&csv).unwrap();
    assert!(
        csv.starts_with("frequency,Re(V(in)),Im(V(in)),Re(V(out)),Im(V(out)),"),
        "{csv}"
    );
    assert_eq!(csv.lines().count(), 4);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reports_errors_with_line_numbers() {
    let dir = scratch_dir("error");
    let netlist = write(&dir, "bad.cir", "bad\nV1 in 0 10\nR1 in out 1.2.3\n.op\n");
    let out = simf(&["run", &netlist]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("line 3: expected a number for the resistance, found `1.2.3`"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saves_transients_as_raw_and_csv() {
    let dir = scratch_dir("tran");
    let netlist = write(
        &dir,
        "rc.cir",
        "rc\nV1 in 0 PULSE(0 1 0 1u 1u 1 2)\nR1 in out 1k\nC1 out 0 1u\n.tran 0 5m 0 10u\n",
    );
    let raw = dir.join("rc.raw");
    let csv = dir.join("rc.csv");
    let out = simf(&[
        "run",
        &netlist,
        "--raw",
        raw.to_str().unwrap(),
        "--csv",
        csv.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Transient Analysis ("), "{stdout}");

    let plot = simf_io::read_raw_file(&raw).unwrap().remove(0);
    assert_eq!(plot.plotname, "Transient Analysis");
    let time = plot.real("time").unwrap();
    assert_eq!(time[0], 0.0);
    assert_eq!(*time.last().unwrap(), 5e-3);
    let v_out = plot.real("V(out)").unwrap();
    let expected = 1.0 - (-(5e-3 - 0.5e-6) / 1e-3f64).exp();
    assert!((v_out.last().unwrap() - expected).abs() < 1e-3);

    let csv = std::fs::read_to_string(&csv).unwrap();
    assert!(
        csv.starts_with("time,V(in),V(out),I(V1),I(R1),I(C1)\n"),
        "{csv}"
    );
    assert_eq!(csv.lines().count(), time.len() + 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn prints_warnings() {
    let dir = scratch_dir("warning");
    let netlist = write(
        &dir,
        "ic.cir",
        "ic\nV1 in 0 5\nR1 in out 1k\nC1 out 0 1u ic=2\n.tran 0 1m\n",
    );
    let out = simf(&["run", &netlist]);
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning: `C1`: ic= only applies"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn capacitor_only_nodes_are_a_clear_error() {
    let dir = scratch_dir("no-dc-path");
    let netlist = write(
        &dir,
        "caps.cir",
        "caps\nV1 in 0 10\nC1 in mid 1\nC2 mid 0 3\n.op\n",
    );
    let out = simf(&["run", &netlist]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("line 5:") && stderr.contains("`mid`") && stderr.contains("rshunt"),
        "{stderr}"
    );
    // The message is printed once, not repeated as its own cause.
    assert_eq!(stderr.matches("no DC path").count(), 1, "{stderr}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn included_files_are_found_next_to_the_netlist_and_in_library_folders() {
    let dir = scratch_dir("include");
    let library = dir.join("vendor");
    std::fs::create_dir_all(&library).unwrap();
    let netlist = write(
        &dir,
        "main.cir",
        "main\nV1 in 0 10\n.include divider.inc\n.lib load.lib\nX1 in out divider\nX2 out load\n.op\n",
    );
    write(
        &dir,
        "divider.inc",
        ".subckt divider a b\nR1 a b {r}\nR2 b 0 {r}\n.ends\n.param r=1k\n",
    );
    write(&library, "load.lib", ".subckt load a\nR1 a 0 1k\n.ends\n");

    // Without the library folder, the error says which file is missing and where.
    let out = simf(&["run", &netlist]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("line 4: cannot find the file `load.lib`"),
        "{stderr}"
    );

    // The files are found whatever the working directory is.
    let out = simf(&["run", &netlist, "--lib", &library.to_string_lossy()]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("V(out)    3.33333 V"), "{stdout}");
    assert!(stdout.contains("I(X1:R1)  6.66667 mA"), "{stdout}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn runs_every_step_and_saves_them_as_ltspice_does() {
    let dir = scratch_dir("step-op");
    let netlist = write(
        &dir,
        "stepped.cir",
        "stepped\nV1 in 0 1\nR1 in out {ra}\nR2 out 0 {rb}\n.step param ra list 1k 2k\n.step param rb list 1k 3k\n.op\n",
    );
    let raw = dir.join("out.raw");
    let csv = dir.join("out.csv");
    let out = simf(&[
        "run",
        &netlist,
        "--jobs",
        "2",
        "--raw",
        raw.to_str().unwrap(),
        "--csv",
        csv.to_str().unwrap(),
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // One block per run, the first step changing fastest.
    let headers: Vec<&str> = stdout.lines().filter(|l| l.starts_with("Step ")).collect();
    assert_eq!(
        headers,
        [
            "Step ra=1000 rb=1000",
            "Step ra=2000 rb=1000",
            "Step ra=1000 rb=3000",
            "Step ra=2000 rb=3000"
        ]
    );
    assert_eq!(stdout.matches("Operating point").count(), 4, "{stdout}");

    // A stepped operating point: the first step is the first column, and the other
    // step makes the runs, as in the files LTspice writes.
    let plot = simf_io::read_raw_file(&raw).unwrap().remove(0);
    assert!(plot.has_flag("stepped"));
    assert_eq!(plot.variables[0].name, "ra");
    assert_eq!(plot.variables[0].kind, "param");
    assert_eq!(plot.real("ra").unwrap(), [1e3, 2e3, 1e3, 2e3]);
    assert_eq!(plot.runs(), [0..2, 2..4]);
    let v_out = plot.real("V(out)").unwrap();
    for (v, expected) in v_out.iter().zip([0.5, 1.0 / 3.0, 0.75, 0.6]) {
        assert!((v - expected).abs() < 1e-12, "{v_out:?}");
    }

    let csv = std::fs::read_to_string(&csv).unwrap();
    assert!(csv.starts_with("ra,rb,V(in),V(out),"), "{csv}");
    assert_eq!(csv.lines().count(), 5);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_stepped_transient_is_saved_as_consecutive_runs() {
    let dir = scratch_dir("step-tran");
    let netlist = write(
        &dir,
        "rc.cir",
        "rc\nV1 in 0 PULSE(0 1 0 1u 1u 1 2)\nR1 in out 1k\nC1 out 0 {c}\n.step dec param c 1n 10n 1\n.tran 0 10u\n",
    );
    let raw = dir.join("out.raw");
    let out = simf(&["run", "-q", &netlist, "--raw", raw.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plot = simf_io::read_raw_file(&raw).unwrap().remove(0);
    assert!(plot.has_flag("stepped"));
    assert_eq!(plot.variables[0].name, "time");
    let runs = plot.runs();
    assert_eq!(runs.len(), 2);
    let out = plot.real("V(out)").unwrap();
    // The smaller capacitor charges faster.
    assert!(out[runs[0].end - 1] > out[runs[1].end - 1]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn jobs_must_be_a_positive_number() {
    let dir = scratch_dir("jobs");
    let netlist = write(&dir, "d.cir", "d\nV1 a 0 1\nR1 a 0 1k\n.op\n");
    let out = simf(&["run", &netlist, "--jobs", "0"]);
    assert!(!out.status.success());
    let _ = std::fs::remove_dir_all(dir);
}

/// Runs `simf` in `dir`.
fn simf_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simf"))
        // Never the models of whoever runs the tests.
        .env(
            "SIMF_MODELS_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/no-models"),
        )
        .args(args)
        .current_dir(dir)
        .output()
        .expect("simf runs")
}

#[test]
fn shows_a_microcontroller_with_its_text_parameters() {
    let dir = scratch_dir("atmega328p");
    let out = simf_in(&dir, &["components", "atmega328p"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A text parameter with no default must be given; the others show their default.
    assert!(
        stdout.contains(
            "usage: Xname pc6 pd0 pd1 pd2 pd3 pd4 vcc gnd pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 \
             pb4 pb5 avcc aref gnd2 pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware=<text> \
             [board=arduino:avr:uno] [clock=16Meg] [tosc=32.768k] [lfuse=0xFF] [hfuse=0xDF] [efuse=0xFD]"
        ),
        "{stdout}"
    );
    let row = |name: &str| {
        stdout
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("{name} ")))
            .unwrap_or_else(|| panic!("no row {name}: {stdout}"))
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(row("firmware"), "firmware (text,");
    assert_eq!(row("board"), "board arduino:avr:uno");
    assert_eq!(row("lfuse"), "lfuse 0xFF");
    assert_eq!(row("tosc"), "tosc 32.768k");
    assert!(stdout.contains("(text, required)"), "{stdout}");
}

#[test]
fn lists_and_shows_component_files() {
    let dir = scratch_dir("components");
    let library = dir.join("parts");
    std::fs::create_dir_all(&library).unwrap();
    write(
        &library,
        "divider.toml",
        "format = 1\n[component]\nname = \"divider\"\ndescription = \"Two resistors\"\n\
         pins = [\"top\", \"bottom\"]\nnodes = [\"mid\"]\n[parameters]\n\
         r = { default = \"1k\", unit = \"ohm\", min = 1, description = \"The total resistance\" }\n\
         ratio = { default = 0.5, min = 0, max = 1 }\n\
         [[resistor]]\nname = \"upper\"\nbetween = [\"top\", \"mid\"]\nvalue = \"r * (1 - ratio)\"\n\
         [[resistor]]\nname = \"lower\"\nbetween = [\"mid\", \"bottom\"]\nvalue = \"r * ratio\"\n",
    );
    write(
        &dir,
        "lamp.toml",
        "format = 1\n[component]\nname = \"lamp\"\npins = [\"a\", \"b\"]\n",
    );
    write(
        &library,
        "broken.toml",
        "format = 1\n[component]\nname = \"broken\"\n",
    );
    let lib = library.to_string_lossy().into_owned();

    // The list: the working folder, then the library folders.
    let out = simf_in(&dir, &["components", "--lib", &lib]);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout
            .lines()
            .any(|l| l.starts_with("divider ") && l.ends_with("  Two resistors")),
        "{stdout}"
    );
    assert!(stdout.contains("lamp"), "{stdout}");
    // And those shipped with SimF.
    assert!(stdout.contains("timer555 "), "{stdout}");
    assert!(
        stdout.find("divider") < stdout.find("lamp"),
        "sorted by name: {stdout}"
    );
    assert!(
        stderr.contains("warning: ")
            && stderr.contains("broken.toml line 2: missing key `pins` in [component]"),
        "{stderr}"
    );

    // One component in detail.
    let out = simf_in(&dir, &["components", "DIVIDER", "--lib", &lib]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for needle in [
        "divider: Two resistors",
        "divider.toml",
        "Xname top bottom divider [r=1k] [ratio=0.5]",
        "pins: top bottom",
        "The total resistance",
        "ohm",
        ">= 1",
        "0 to 1",
    ] {
        assert!(stdout.contains(needle), "`{needle}` in\n{stdout}");
    }

    let out = simf_in(&dir, &["components", "nothing", "--lib", &lib]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("there is no component `nothing`"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn prints_the_events_of_each_analysis_on_request() {
    let dir = scratch_dir("events");
    let netlist = write(
        &dir,
        "relay.cir",
        "relay\nV1 coil 0 PULSE(0 12 100u 1n 1n 10m)\nX1 coil 0 com no nc relay\nV2 com 0 5\n\
         Rno no 0 1k\nRnc nc 0 1k\n.tran 10u 20m\n.dc V1 0 12 1\n",
    );
    let out = simf(&["run", "-q", "--events", &netlist]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The transient: when each rule fired. The sweep: at which value of the source.
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "Events", "{stdout}");
    assert!(lines[1].ends_with(" ms  X1:pull_in"), "{stdout}");
    assert!(lines[2].ends_with(" ms  X1:drop_out"), "{stdout}");
    assert_eq!(lines[3], "", "{stdout}");
    assert_eq!(lines[4], "Events", "{stdout}");
    assert_eq!(lines[5], "  V1 = 10 V  X1:pull_in", "{stdout}");
    assert_eq!(lines.len(), 6, "{stdout}");

    // Without the flag, nothing is said about events.
    let out = simf(&["run", "-q", &netlist]);
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// An ATmega328P's `X` line (its I/O pins on nodes of their names, 5 V) with
/// `parameters`.
fn chip_line(parameters: &str) -> String {
    const PINS: [&str; 28] = [
        "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "0", "pb6", "pb7", "pd5", "pd6", "pd7",
        "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "vcc", "aref", "0", "pc0", "pc1", "pc2", "pc3",
        "pc4", "pc5",
    ];
    format!("X1 {} atmega328p {parameters}\n", PINS.join(" "))
}

#[test]
fn a_missing_arduino_cli_given_is_an_error() {
    let dir = scratch_dir("missing-cli");
    write(&dir, "blink.ino", "void setup() {}\nvoid loop() {}\n");
    let netlist = write(
        &dir,
        "main.cir",
        &format!(
            "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
            chip_line("firmware=blink.ino")
        ),
    );
    let missing = dir.join("nowhere").join("arduino-cli");
    let missing = missing.to_string_lossy();
    for command in ["run", "build"] {
        let out = simf(&[command, &netlist, "--arduino-cli", &missing]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{command}: {stderr}");
        assert!(
            stderr.contains(&format!(
                "the firmware `blink.ino`: `--arduino-cli` names `{missing}`, which does not exist"
            )),
            "{command}: {stderr}"
        );
    }
    // A source given to `simf build` directly.
    let out = simf(&[
        "build",
        &dir.join("blink.ino").to_string_lossy(),
        "--arduino-cli",
        &missing,
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(&format!(
            "`--arduino-cli` names `{missing}`, which does not exist"
        )),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn build_says_that_a_hex_firmware_needs_no_build() {
    let dir = scratch_dir("build-hex");
    let blink = Path::new(env!("CARGO_MANIFEST_DIR")).join("../simf-netlist/tests/avr/blink.hex");
    std::fs::copy(blink, dir.join("blink.hex")).unwrap();
    let netlist = write(
        &dir,
        "main.cir",
        &format!(
            "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
            chip_line("firmware=blink.hex")
        ),
    );
    let out = simf(&["build", &netlist]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains(&format!(
            "X1:chip runs `{}`, which needs no build",
            dir.join("blink.hex").display()
        )),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn build_needs_a_microcontroller_and_takes_no_board_for_a_netlist() {
    let dir = scratch_dir("build-errors");
    let divider = write(
        &dir,
        "divider.cir",
        "divider\nV1 in 0 10\nR1 in 0 1k\n.op\n",
    );
    let out = simf(&["build", &divider]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("has no microcontroller to build firmware for"),
        "{stderr}"
    );
    let out = simf(&["build", &divider, "--board", "arduino:avr:nano"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("--board is for source code given directly"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A run that must succeed: its standard output and what it warned of.
fn succeeds(args: &[&str]) -> (String, String) {
    let out = simf(args);
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{stderr}");
    (String::from_utf8_lossy(&out.stdout).into_owned(), stderr)
}

/// The transfer function of a divider, by hand: a gain of 2/3, 3 kΩ seen by the source
/// and 2/3 kΩ at the output.
#[test]
fn prints_a_transfer_function() {
    let dir = scratch_dir("tf");
    let netlist = write(
        &dir,
        "divider.cir",
        "divider\nV1 in 0 10\nR1 in out 1k\nR2 out 0 2k\n.tf V(out) V1\n",
    );
    let (stdout, _) = succeeds(&["run", &netlist]);
    assert_eq!(
        stdout,
        "Transfer function
  Transfer_function           0.666667
  V1#Input_impedance          3 kΩ
  output_impedance_at_V(out)  666.667 Ω
"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// 1 kΩ at 27 °C: √(4·k·T·R) = 4.07137 nV/√Hz, and over 10 kHz 0.407137 µV; an RC filter
/// far wider than its bandwidth gives √(k·T/C) = 2.0357 µV for 1 nF.
#[test]
fn prints_the_noise_and_its_total() {
    let dir = scratch_dir("noise");
    let netlist = write(
        &dir,
        "noise.cir",
        "noise\nV1 in 0 0\nR1 in out 1k\n.noise V(out) V1 lin 2 1 10001\n",
    );
    let (stdout, _) = succeeds(&["run", &netlist]);
    assert!(
        stdout.starts_with("Noise Spectral Density (2 points)\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("total V(onoise): 407.137 nV rms from 1 Hz to 10.001 kHz"),
        "{stdout}"
    );
    assert!(stdout.contains("4.07137 nV/√Hz"), "{stdout}");
    let netlist = write(
        &dir,
        "ktc.cir",
        "kT/C\nV1 in 0 0\nR1 in out 1k\nC1 out 0 1n\n.noise V(out) V1 dec 200 1m 1T\n",
    );
    let (stdout, _) = succeeds(&["run", &netlist]);
    let total: f64 = stdout
        .split_once("total V(onoise): ")
        .and_then(|(_, rest)| rest.split_once(" uV rms"))
        .unwrap()
        .0
        .parse()
        .unwrap();
    assert!((total / 2.035_69 - 1.0).abs() < 1e-4, "{stdout}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn prints_the_fourier_components() {
    let dir = scratch_dir("four");
    // The third harmonic is 10 % of the first, a quarter of a turn ahead.
    let netlist = write(
        &dir,
        "four.cir",
        "four\nV1 a 0 SIN(0.5 2 1k)\nV2 b a SIN(0 0.2 3k 0 0 90)\nR1 b 0 1k\n.tran 0 2m 0 1u\n.four 1k 3 V(b)\n",
    );
    let (stdout, _) = succeeds(&["run", &netlist]);
    for expected in [
        "Fourier components of V(b) at 1 kHz",
        "mean value: 500",
        "  100.0000 %    0.00 deg",
        "90.00 deg",
        // Joined by straight lines, a sine with N points a cycle keeps 1 - (π/N)²/3 of
        // its amplitude: 3.3e-6 less for the first, nine times that for the third.
        "total harmonic distortion: 9.9997 %",
    ] {
        assert!(stdout.contains(expected), "{expected}: {stdout}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The results file holds everything the run gave, exactly as the library gives it.
#[test]
fn saves_everything_in_one_results_file() {
    let dir = scratch_dir("simr");
    let source = "all of it\n.param r=1k\nV1 in 0 SIN(0 1 1k) AC 1\nR1 in out {r}\nC1 out 0 100n ic=0\n.op\n.tran 0 1m 0 10u\n.ac dec 3 10 10k\n.noise V(out) V1 list 1 1k\n.tf V(out) V1\n.four 1k 2 V(out)\n.step param r list 1k 3k\n";
    let netlist = write(&dir, "all.cir", source);
    let target = dir.join("all.simr");
    let (stdout, _) = succeeds(&["run", "-q", "--simr", &target.to_string_lossy(), &netlist]);
    assert_eq!(stdout, "");
    let read = simf_io::read_results_file(&target).unwrap();
    assert_eq!(read.runs.len(), 2);
    assert_eq!(read.runs[1].step, [("r".to_string(), 3e3)]);
    assert_eq!(read.runs[0].datasets.len(), 5);
    assert_eq!(read.runs[0].fourier.len(), 1);
    assert!(
        read.warnings[0].contains("`C1`: ic="),
        "{:?}",
        read.warnings
    );
    let simulation = simf_netlist::simulate(&simf_netlist::parse(source).unwrap()).unwrap();
    assert_eq!(read, simulation.into_results("all.cir"));

    // With several analyses, each has its own .raw.
    let raw = dir.join("all.raw");
    succeeds(&["run", "-q", "--raw", &raw.to_string_lossy(), &netlist]);
    for (tag, plot) in [
        ("noise", "Noise Spectral Density"),
        ("tf", "Transfer Function"),
    ] {
        let plots = simf_io::read_raw_file(dir.join(format!("all.{tag}.raw"))).unwrap();
        assert_eq!(plots[0].plotname, plot);
        assert_eq!(plots[0].points(), if tag == "tf" { 2 } else { 4 });
    }
    let _ = std::fs::remove_dir_all(dir);
}
