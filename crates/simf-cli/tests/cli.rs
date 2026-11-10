//! End-to-end tests of the `simf` binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn simf(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simf"))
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
