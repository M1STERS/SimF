//! `check_parameters`: a component instance's values checked without parsing a whole
//! netlist, with the messages parsing would give.

use std::path::{Path, PathBuf};

use simf_components::Library;
use simf_netlist::{ParameterProblem, check_parameters, parse_with};

/// A fresh folder for a test's files.
fn folder(test: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("simf-netlist-check-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A gain stage: `gain` defaults to a formula of `k`, both with ranges, and a text
/// parameter without a default.
const STAGE: &str = r#"format = 1
[component]
name = "stage"
description = "A resistor whose value reads every parameter"
pins = ["a", "b"]
[parameters]
k = { default = 1, min = 0, max = 4 }
gain = { default = "2 * k", min = 0, max = 6 }
label = { type = "text", description = "A name" }
[[resistor]]
name = "r"
between = ["a", "b"]
value = "1k * gain"
"#;

/// The message parsing `X1 a 0 stage <given>` with `directives` gives.
fn parsed_message(dir: &Path, given: &str, directives: &[&str]) -> String {
    let text = format!(
        "check\nX1 a 0 stage {given}\nV1 a 0 1\n{}\n.op\n.end\n",
        directives.join("\n")
    );
    match parse_with(&text, dir, &Default::default()) {
        Ok(_) => panic!("`{given}` parsed"),
        Err(e) => e.message,
    }
}

fn checked(dir: &Path, given: &[(&str, &str)], directives: &[&str]) -> Vec<ParameterProblem> {
    let def = Library::new(vec![dir.to_path_buf()])
        .load("stage")
        .expect("found")
        .expect("read");
    let given: Vec<(String, String)> = given
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let directives: Vec<String> = directives.iter().map(|d| d.to_string()).collect();
    check_parameters("X1", &def, &given, &directives, dir, &[])
}

/// What the line gives, as text and as pairs, the directives, and the parameter the
/// first problem is about.
type Case<'a> = (
    &'a str,
    &'a [(&'a str, &'a str)],
    &'a [&'a str],
    Option<&'a str>,
);

#[test]
fn each_mistake_has_the_message_of_the_netlist() {
    let dir = folder("same");
    std::fs::write(dir.join("stage.toml"), STAGE).unwrap();
    // (given on the line, as pairs, directives, the parameter the problem is about)
    std::fs::write(dir.join("top.lib"), ".param top=4\n").unwrap();
    let cases: [Case; 11] = [
        // A stepped parameter whose first value reads a formula: the formulas that
        // read the stepped parameter see its first value.
        (
            "label=x k={b}",
            &[("label", "x"), ("k", "{b}")],
            &[".param a=1", ".param b=a+3", ".step param a list {b} 1"],
            Some("k"),
        ),
        // A `.param` of an included file.
        (
            "label=x gain={top*3}",
            &[("label", "x"), ("gain", "{top*3}")],
            &[".include top.lib"],
            Some("gain"),
        ),
        // A subcircuit's `.param` stays inside it.
        (
            "label=x gain={top*3}",
            &[("label", "x"), ("gain", "{top*3}")],
            &[
                ".subckt sub a b",
                ".param top=1",
                "R1 a b 1k",
                ".ends",
                ".param top=4",
            ],
            Some("gain"),
        ),
        // A value above the maximum, given.
        ("label=x k=5", &[("label", "x"), ("k", "5")], &[], Some("k")),
        // Below the minimum.
        (
            "label=x k=-1",
            &[("label", "x"), ("k", "-1")],
            &[],
            Some("k"),
        ),
        // A default that reads a given value goes out of its range.
        (
            "label=x k=4",
            &[("label", "x"), ("k", "4")],
            &[],
            Some("gain"),
        ),
        // A formula of a `.param` of the netlist.
        (
            "label=x gain={top*3}",
            &[("label", "x"), ("gain", "{top*3}")],
            &[".param top=4"],
            Some("gain"),
        ),
        // A stepped parameter has its first value.
        (
            "label=x k={s}",
            &[("label", "x"), ("k", "{s}")],
            &[".step param s list 7 1"],
            Some("k"),
        ),
        // A formula that cannot be evaluated.
        (
            "label=x k={nope}",
            &[("label", "x"), ("k", "{nope}")],
            &[],
            Some("k"),
        ),
        // A number in quotes.
        (
            "label=x k=\"2\"",
            &[("label", "x"), ("k", "\"2\"")],
            &[],
            Some("k"),
        ),
        // A text parameter without a default, not given.
        ("k=1", &[("k", "1")], &[], Some("label")),
    ];
    for (line, given, directives, parameter) in cases {
        let expected = parsed_message(&dir, line, directives);
        let problems = checked(&dir, given, directives);
        // Parsing stops at the first mistake; the check lists it first.
        assert!(!problems.is_empty(), "{line}");
        assert_eq!(problems[0].message, expected, "{line}");
        assert_eq!(problems[0].parameter.as_deref(), parameter, "{line}");
    }
}

#[test]
fn an_unknown_parameter_is_about_the_whole_instance() {
    let dir = folder("unknown");
    std::fs::write(dir.join("stage.toml"), STAGE).unwrap();
    let expected = parsed_message(&dir, "label=x gian=2", &[]);
    let problems = checked(&dir, &[("label", "x"), ("gian", "2")], &[]);
    assert_eq!(
        problems,
        [ParameterProblem {
            parameter: None,
            message: expected
        }]
    );
}

#[test]
fn good_values_have_no_problem_and_every_mistake_is_listed() {
    let dir = folder("good");
    std::fs::write(dir.join("stage.toml"), STAGE).unwrap();
    assert_eq!(checked(&dir, &[("label", "x"), ("k", "2")], &[]), []);
    assert_eq!(
        checked(
            &dir,
            &[("label", "\"x\""), ("gain", "{top}")],
            &[".param top=3"]
        ),
        []
    );
    // Parsing stops at the first; the check goes on: k too large, so is gain (its
    // default reads k), and the label is missing.
    let problems = checked(&dir, &[("k", "9")], &[]);
    let about: Vec<_> = problems.iter().map(|p| p.parameter.as_deref()).collect();
    assert_eq!(about, [Some("label"), Some("k"), Some("gain")]);
    assert!(
        problems[2].message.ends_with("(its default)"),
        "{problems:?}"
    );
    // A given value that cannot be evaluated is reported once: its default, which it
    // replaces, is not checked (here 2 * 4 = 8, above gain's maximum).
    let problems = checked(&dir, &[("label", "x"), ("k", "4"), ("gain", "{nope}")], &[]);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].parameter.as_deref(), Some("gain"));
    // A subcircuit's `.param` reading the subcircuit's own parameter is not evaluated
    // at the top, and a netlist line among the directives is no problem.
    let directives = [
        ".subckt half a b",
        ".param r={2*w}",
        "R1 a b {r}",
        ".ends",
        "R9 n 0 1k",
    ];
    assert_eq!(checked(&dir, &[("label", "x")], &directives), []);
    // A `.param` line that cannot be read.
    let problems = checked(&dir, &[("label", "x")], &[".param = 3"]);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].parameter, None);
}

#[test]
fn a_firmware_is_not_opened() {
    // The chip's firmware names a file that does not exist: parsing would fail, the
    // check does not read it.
    let def = Library::new(Vec::new())
        .load("atmega328p")
        .expect("shipped")
        .expect("read");
    let given = [("firmware".to_string(), "\"missing.ino\"".to_string())];
    assert_eq!(
        check_parameters("XU1", &def, &given, &[], Path::new("."), &[]),
        []
    );
}

#[test]
fn the_ends_of_a_range_are_in_it() {
    let def = Library::new(Vec::new())
        .load("potentiometer")
        .expect("shipped")
        .expect("read");
    for position in ["0", "1"] {
        let given = [("position".to_string(), position.to_string())];
        assert_eq!(
            check_parameters("X1", &def, &given, &[], Path::new("."), &[]),
            [],
            "{position}"
        );
        let text = format!("t\nX1 a w 0 potentiometer position={position}\nV1 a 0 1\n.op\n.end\n");
        parse_with(&text, Path::new("."), &Default::default()).unwrap();
    }
}

#[test]
fn the_potentiometer_position_is_checked() {
    let def = Library::new(Vec::new())
        .load("potentiometer")
        .expect("shipped")
        .expect("read");
    let given = [("position".to_string(), "1.5".to_string())];
    let problems = check_parameters("X1", &def, &given, &[], Path::new("."), &[]);
    let text = "t\nX1 a w 0 potentiometer position=1.5\nV1 a 0 1\n.op\n.end\n";
    let expected = parse_with(text, Path::new("."), &Default::default())
        .unwrap_err()
        .message;
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].message, expected);
    assert_eq!(
        expected,
        "the parameter `position` of `potentiometer` must be at most 1, got 1.5"
    );
}
