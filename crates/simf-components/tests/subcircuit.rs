//! `[subcircuit]`: a component that is a vendor's subcircuit, read from the vendor's file.

use simf_components::ComponentDef;

const HEAD: &str = r#"format = 1
[component]
name = "opamp"
pins = ["inp", "inn", "vcc", "vee", "out"]
"#;

fn parse(rest: &str) -> Result<ComponentDef, String> {
    ComponentDef::parse(&format!("{HEAD}{rest}"), "opamp.toml").map_err(|e| e.to_string())
}

#[test]
fn a_subcircuit_names_its_file_and_its_pins() {
    let def = parse(
        r#"[subcircuit]
file = "UA741.301"
name = "UA741"
pins = ["INP", "inn", "vcc", "0", "out"]
"#,
    )
    .unwrap();
    let sub = def.subcircuit.expect("a subcircuit");
    assert_eq!(sub.file, "UA741.301");
    assert_eq!(sub.name, "UA741");
    // As the component declares them, whatever the case; ground is reached by any part.
    assert_eq!(sub.pins, ["inp", "inn", "vcc", "0", "out"]);
    assert_eq!((sub.file_line, sub.name_line, sub.pins_line), (6, 7, 8));
    assert!(def.parts.is_empty());
}

#[test]
fn a_component_without_one_has_none() {
    assert!(parse("").unwrap().subcircuit.is_none());
}

#[test]
fn mistakes_are_refused_at_their_line() {
    let table = "[subcircuit]\nfile = \"a.lib\"\nname = \"A\"\npins = [\"inp\"]\n";
    for (rest, expected) in [
        (
            "[subcircuit]\nfile = \" \"\nname = \"A\"\npins = [\"inp\"]\n".to_string(),
            "opamp.toml line 6: the `file` of [subcircuit] is empty",
        ),
        (
            "[subcircuit]\nfile = \"a.lib\"\nname = \"A B\"\npins = [\"inp\"]\n".to_string(),
            "opamp.toml line 7: the `name` of [subcircuit] must be one word, the name after `.subckt`, not `A B`",
        ),
        (
            "[subcircuit]\nfile = \"a.lib\"\nname = \"A\"\npins = []\n".to_string(),
            "opamp.toml line 8: the `pins` of [subcircuit] is empty; list the component's pin for each node of the `.subckt` line, in its order",
        ),
        (
            "[subcircuit]\nfile = \"a.lib\"\nname = \"A\"\npins = [\"inp\", \"vdd\"]\n".to_string(),
            "opamp.toml line 8: the `pins` of [subcircuit]: `vdd` is not a pin of the component (inp, inn, vcc, vee, out)",
        ),
        (
            format!("{table}[[resistor]]\nname = \"r\"\nbetween = [\"inp\", \"inn\"]\nvalue = 1\n"),
            "opamp.toml line 5: a component with [subcircuit] is the vendor's circuit alone; it cannot have the part `r` as well",
        ),
        (
            format!("{table}[state]\nq = 0\n"),
            "opamp.toml line 5: a component with [subcircuit] is the vendor's circuit alone; it cannot have the state `q` as well",
        ),
    ] {
        assert_eq!(parse(&rest).unwrap_err(), expected);
    }
    let nodes = HEAD.replace("pins = [", "nodes = [\"m\"]\npins = [");
    let e = ComponentDef::parse(&format!("{nodes}{table}"), "opamp.toml").unwrap_err();
    assert_eq!(
        e.to_string(),
        "opamp.toml line 6: a component with [subcircuit] is the vendor's circuit alone; it cannot have the node `m` as well"
    );
}
