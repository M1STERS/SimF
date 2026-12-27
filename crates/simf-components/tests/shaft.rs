//! `[shaft]`: the part of a symbol that turns.

use simf_components::{ComponentDef, TurnedBy};

/// A component with this `[shaft]` table, which starts at line 9.
fn parse(shaft: &str) -> Result<ComponentDef, simf_components::ComponentError> {
    let text = format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\nnodes = [\"Spin\"]\n\
         [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}]\n\n[shaft]\n{shaft}"
    );
    ComponentDef::parse(&text, "demo.toml")
}

const DRAWN: &str = "center = [1, 2]\npolygons = [[[0, 0], [2, 0], [1, 3]]]\nreading = [4, 5]\n";

#[test]
fn a_shaft_turns_by_a_speed_or_an_angle() {
    let shaft = parse(&format!("speed = \"spin\"\n{DRAWN}"))
        .unwrap()
        .shaft
        .unwrap();
    // In the component's own spelling.
    assert_eq!(shaft.turned, TurnedBy::Speed("Spin".into()));
    assert!(shaft.clockwise);
    assert_eq!(shaft.center, [1.0, 2.0]);
    assert_eq!(shaft.reading, [4.0, 5.0]);
    assert_eq!(shaft.polygons, [vec![[0.0, 0.0], [2.0, 0.0], [1.0, 3.0]]]);
    let shaft = parse(&format!("angle = \"spin\"\nclockwise = false\n{DRAWN}"))
        .unwrap()
        .shaft
        .unwrap();
    assert_eq!(shaft.turned, TurnedBy::Angle("Spin".into()));
    assert!(!shaft.clockwise);
}

#[test]
fn a_wrong_shaft_is_refused_at_its_line() {
    let dent = "center = [1, 2]\npolygons = [[[0, 0], [4, 0], [1, 1], [0, 4]]]\nreading = [4, 5]\n";
    for (shaft, line, needle) in [
        (
            format!("speed = \"gone\"\n{DRAWN}"),
            10,
            "no internal node `gone`",
        ),
        (
            format!("angle = \"a\"\n{DRAWN}"),
            10,
            "no internal node `a`",
        ),
        (DRAWN.to_string(), 9, "`speed`"),
        (
            format!("speed = \"spin\"\nangle = \"spin\"\n{DRAWN}"),
            9,
            "`angle`",
        ),
        (format!("speed = \"spin\"\n{dent}"), 12, "convex"),
    ] {
        let error = parse(&shaft).unwrap_err().to_string();
        assert!(
            error.contains(needle) && error.contains(&format!("line {line}")),
            "{error}"
        );
    }
    let without = "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\n[shaft]\nspeed = \"a\"\ncenter = [0, 0]\npolygons = []\nreading = [0, 0]\n";
    let error = ComponentDef::parse(without, "demo.toml")
        .unwrap_err()
        .to_string();
    assert!(error.contains("[symbol]"), "{error}");
}
