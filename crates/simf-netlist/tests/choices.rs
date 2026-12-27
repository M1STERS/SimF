//! A component's parameter chosen from a list of names: `X1 a 0 demo color=green`.

use std::path::PathBuf;

use simf_components::Library;
use simf_netlist::{check_parameters, parse_with, simulate};

const DEMO: &str = r#"format = 1
[component]
name = "demo"
pins = ["a", "b"]
[parameters]
color = { default = "green", choices = ["red", "green", "blue"] }
twice = "2 * color"
[[resistor]]
name = "r"
between = ["a", "b"]
value = "table(color, color_red, 1k, color_green, 2k, color_blue, 4k)"
[[resistor]]
name = "extra"
between = ["a", "b"]
value = "1k"
when = "color == color_blue"
"#;

const OUTER: &str = r#"format = 1
[component]
name = "outer"
pins = ["a", "b"]
[parameters]
which = 2
[[subcomponent]]
name = "inner"
component = "demo"
connect = { a = "a", b = "b" }
parameters = { color = "which" }
"#;

fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-choices-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("demo.toml"), DEMO).unwrap();
    std::fs::write(dir.join("outer.toml"), OUTER).unwrap();
    dir
}

/// The resistance of `X1 a 0 <part>`.
fn resistance(dir: &std::path::Path, part: &str) -> Result<f64, String> {
    let text = format!("x\n.param k=1\n.param red=2\nI1 0 a 1m\nX1 a 0 {part}\n.op\n.end\n");
    let netlist = parse_with(&text, dir, &Default::default()).map_err(|e| e.message)?;
    let simulation = simulate(&netlist).unwrap();
    Ok(simulation.runs[0].datasets[0]
        .signal("V(a)")
        .unwrap()
        .values[0]
        / 1e-3)
}

#[test]
fn an_instance_gives_a_choice_by_its_name() {
    let dir = folder("name");
    for (part, want) in [
        ("demo", 2e3),
        ("demo color=red", 1e3),
        ("demo color=GREEN", 2e3),
        ("demo color=\"red\"", 1e3),
        // `when` compares it: 4 k beside 1 k.
        ("demo color=blue", 800.0),
        // Or by its place in the list, as a formula: a stepped parameter, for one.
        ("demo color={k+1}", 800.0),
        ("demo color=0", 1e3),
        // A step such as 0.1 does not add up to exactly whole places.
        // (A little above 2, and a little below 1.)
        ("demo color={(0.1+0.1+0.1)*10-1}", 800.0),
        ("demo color={(1-0.9)*10}", 2e3),
        ("outer", 800.0),
        ("outer which=0", 1e3),
    ] {
        let r = resistance(&dir, part).unwrap_or_else(|e| panic!("{part}: {e}"));
        assert!(
            (r - want).abs() < 1e-6 * want,
            "{part}: {r}, expected {want}"
        );
    }
}

#[test]
fn what_is_not_a_choice_is_told_the_list() {
    let dir = folder("wrong");
    let def = Library::new(vec![dir.clone()])
        .load("demo")
        .unwrap()
        .unwrap();
    for given in ["pink", "3", "-1", "0.5", "\"pink\""] {
        let error = resistance(&dir, &format!("demo color={given}")).unwrap_err();
        assert!(
            error.contains("one of red, green, blue"),
            "{given}: {error}"
        );
        // The properties pane says the same.
        let problems = check_parameters(
            "X1",
            &def,
            &[("color".into(), given.into())],
            &[],
            &dir,
            &[],
        );
        assert_eq!(problems.len(), 1, "{given}: {problems:?}");
        assert_eq!(problems[0].message, error);
        assert_eq!(problems[0].parameter.as_deref(), Some("color"));
    }
    // A formula that cannot be worked out says why too.
    let error = resistance(&dir, "demo color={nope+1}").unwrap_err();
    assert!(
        error.contains("one of red, green, blue") && error.contains("`nope`"),
        "{error}"
    );
    // Nor one that a component gives to a part of its own.
    for which in ["7", "0.5"] {
        let error = resistance(&dir, &format!("outer which={which}")).unwrap_err();
        assert!(
            error.contains("one of red, green, blue"),
            "{which}: {error}"
        );
    }
}
