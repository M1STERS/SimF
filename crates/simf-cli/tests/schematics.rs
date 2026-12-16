//! `.simf` schematics on the command line: `simf run`, `simf netlist`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn simf(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simf"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("simf runs")
}

fn folder(test: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("simf-cli-schematic-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// An RC low-pass driven by a pulse; R1 and C1 meet on the wire labelled `out`.
const RC: &str = r#"format = 1
title = "RC low-pass"

[simulation]
command = ".tran 0 3m"

[[part]]
name = "V1"
element = "V"
at = [0, 0]
value = "PULSE(0 1 0 1u 1u 1 2)"

[[part]]
name = "R1"
element = "R"
at = [4, -4]
rotation = 270
value = "1k"

[[part]]
name = "C1"
element = "C"
at = [10, 0]
value = "1u"

[[wire]]
from = [0, 0]
to = [4, -4]

[[wire]]
from = [8, -4]
to = [10, -4]

[[wire]]
from = [10, -4]
to = [10, 0]

[[label]]
name = "out"
at = [10, -2]

[[ground]]
at = [0, 4]

[[ground]]
at = [10, 4]
"#;

#[test]
fn a_schematic_runs_as_its_exported_netlist() {
    let dir = folder("run");
    std::fs::write(dir.join("rc.simf"), RC).unwrap();

    let printed = simf(&dir, &["netlist", "rc.simf"]);
    assert!(printed.status.success(), "{}", text(&printed.stderr));
    let netlist = text(&printed.stdout);
    assert_eq!(
        netlist,
        "RC low-pass\n\
         * Written by SimF from a schematic: change the schematic, not this file.\n\
         V1 n1 0 PULSE(0 1 0 1u 1u 1 2)\n\
         R1 n1 out 1k\n\
         C1 out 0 1u\n\
         .tran 0 3m\n\
         .end\n"
    );
    assert_eq!(text(&printed.stderr), "");

    let written = simf(&dir, &["netlist", "rc.simf", "-o", "rc.cir"]);
    assert!(written.status.success(), "{}", text(&written.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.join("rc.cir")).unwrap(),
        netlist
    );

    let from_schematic = simf(&dir, &["run", "rc.simf", "-q", "--csv", "a.csv"]);
    assert!(
        from_schematic.status.success(),
        "{}",
        text(&from_schematic.stderr)
    );
    let from_netlist = simf(&dir, &["run", "rc.cir", "-q", "--csv", "b.csv"]);
    assert!(
        from_netlist.status.success(),
        "{}",
        text(&from_netlist.stderr)
    );
    let a = std::fs::read(dir.join("a.csv")).unwrap();
    assert!(a.len() > 1000);
    assert_eq!(a, std::fs::read(dir.join("b.csv")).unwrap());
}

#[test]
fn warnings_go_to_stderr_and_mistakes_fail_naming_the_part() {
    let dir = folder("mistakes");
    // C1 moved off the wire: its top pin is unconnected.
    let loose = RC.replace(
        "at = [10, 0]\nvalue = \"1u\"",
        "at = [12, 0]\nvalue = \"1u\"",
    );
    std::fs::write(dir.join("loose.simf"), &loose).unwrap();
    let out = simf(&dir, &["netlist", "loose.simf"]);
    assert!(out.status.success());
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("warning: loose.simf: pin `p` of C1 is not connected"),
        "{stderr}"
    );

    let renamed = RC.replace("name = \"C1\"", "name = \"R2\"");
    std::fs::write(dir.join("renamed.simf"), &renamed).unwrap();
    for command in ["netlist", "run"] {
        let out = simf(&dir, &[command, "renamed.simf"]);
        assert!(!out.status.success(), "{command}");
        let stderr = text(&out.stderr);
        assert!(
            stderr.contains("renamed.simf")
                && stderr.contains("part `R2`: its name must start with C"),
            "{command}: {stderr}"
        );
    }

    let bad_value = RC.replace("value = \"1k\"", "value = \"1k 2k 3k\"");
    std::fs::write(dir.join("value.simf"), &bad_value).unwrap();
    let out = simf(&dir, &["run", "value.simf"]);
    assert!(!out.status.success());
    let stderr = text(&out.stderr);
    assert!(stderr.contains("part `R1`: "), "{stderr}");

    let broken = "format = 1\n[[wire]]\nfrom = [0, 0]\n";
    std::fs::write(dir.join("broken.simf"), broken).unwrap();
    let out = simf(&dir, &["run", "broken.simf"]);
    assert!(!out.status.success());
    let stderr = text(&out.stderr);
    assert!(stderr.contains("line 2: missing field `to`"), "{stderr}");

    std::fs::write(dir.join("plain.cir"), "t\nR1 a 0 1\n.op\n.end\n").unwrap();
    let out = simf(&dir, &["netlist", "plain.cir"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("is not a schematic"));
}

/// Whether arduino-cli is installed; if not, the test says it was skipped (or, with
/// SIMF_REQUIRE_ARDUINO_CLI set, fails).
fn arduino_cli(test: &str) -> bool {
    match simf_netlist::arduino::Lookup::system(None).find() {
        Ok(_) => true,
        Err(e) if std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_some() => {
            panic!("{test}: SIMF_REQUIRE_ARDUINO_CLI is set, but {e}")
        }
        Err(_) => {
            eprintln!("skipped {test}: arduino-cli is not installed");
            false
        }
    }
}

/// The Uno example, run for 20 ms: the sketch reads the wiper (half of 5 V) and drives
/// the LED with PWM on D9, so about half the time the LED has its full current.
#[test]
fn the_uno_example_runs_its_sketch() {
    if !arduino_cli("the_uno_example_runs_its_sketch") {
        return;
    }
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics");
    let dir = folder("uno");
    std::fs::create_dir_all(dir.join("pot_led")).unwrap();
    std::fs::copy(
        examples.join("pot_led/pot_led.ino"),
        dir.join("pot_led/pot_led.ino"),
    )
    .unwrap();
    let schematic = std::fs::read_to_string(examples.join("uno_pot_led.simf"))
        .unwrap()
        .replace(".tran 0 100m", ".tran 0 20m");
    std::fs::write(dir.join("uno.simf"), schematic).unwrap();
    let out = simf(&dir, &["run", "uno.simf", "-q", "--csv", "uno.csv"]);
    assert!(out.status.success(), "{}", text(&out.stderr));

    let csv = std::fs::read_to_string(dir.join("uno.csv")).unwrap();
    let mut lines = csv.lines();
    let header: Vec<&str> = lines.next().unwrap().split(',').map(str::trim).collect();
    let column = |name: &str| {
        header
            .iter()
            .position(|h| h.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("no {name} in {header:?}"))
    };
    let (t, a0, d9, anode) = (
        column("time"),
        column("V(a0)"),
        column("V(d9)"),
        column("V(anode)"),
    );
    let rows: Vec<Vec<f64>> = lines
        .map(|l| l.split(',').map(|v| v.trim().parse().unwrap()).collect())
        .collect();
    let last = rows.last().unwrap();
    assert!((last[a0] - 2.5).abs() < 0.01, "A0 at {}", last[a0]);
    // Over the last 10 ms (five PWM periods): the LED's mean current, and the share of
    // time D9 is high.
    let (mut charge, mut high, mut span) = (0.0, 0.0, 0.0);
    for pair in rows.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a[t] < 10e-3 {
            continue;
        }
        let dt = b[t] - a[t];
        let current = |r: &Vec<f64>| (r[d9] - r[anode]) / 220.0;
        charge += 0.5 * (current(a) + current(b)) * dt;
        if a[d9] > 2.5 {
            high += dt;
        }
        span += dt;
    }
    let duty = high / span;
    let mean = charge / span;
    // analogRead gives 511 or 512, /4 is 127: a duty of 127/255.
    assert!((duty - 127.0 / 255.0).abs() < 0.02, "duty {duty}");
    // On, the LED has (5 V - about 1.8 V) / 220 Ω, about 14.5 mA.
    assert!(mean > 6.5e-3 && mean < 7.8e-3, "mean current {mean}");
}
