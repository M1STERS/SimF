//! `control = "stick"`: two live parameters worked together on one pad of the symbol.

use simf_components::{ComponentDef, ComponentError, Control};

/// A component with two sticks' parameters, a button, and these control areas (from line 13).
fn parse(controls: &str) -> Result<ComponentDef, ComponentError> {
    let text = format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\n[parameters]\n\
         X = {{ default = 0, min = -1, max = 1, live = true, control = \"stick\" }}\n\
         Y = {{ default = 0, min = -1, max = 1, live = true, control = \"stick\" }}\n\
         p = {{ default = 0, live = true, control = \"press\" }}\n\
         [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}]\n\n{controls}"
    );
    ComponentDef::parse(&text, "demo.toml")
}

const BUTTON: &str = "{ parameter = \"p\", from = [6, 0], to = [8, 1] }";

#[test]
fn a_stick_has_a_pad_for_its_two_parameters() {
    let def = parse(&format!(
        "controls = [{{ parameter = \"x\", vertical = \"y\", from = [1, 0], to = [5, 4] }}, {BUTTON}]\n"
    ))
    .unwrap();
    assert_eq!(def.parameters[0].control, Some(Control::Stick));
    let areas = def.symbol.unwrap().controls;
    // In the component's own spelling.
    assert_eq!(areas[0].parameter, "X");
    assert_eq!(areas[0].vertical.as_deref(), Some("Y"));
    assert_eq!(areas[1].vertical, None);
}

#[test]
fn a_stick_without_its_pad_is_refused() {
    let area = |names: &str| format!("{{ {names}, from = [1, 0], to = [5, 4] }}");
    for (areas, needle) in [
        // Each alone, one with the button, twice the same, one that is not there.
        (
            vec![area("parameter = \"x\""), area("parameter = \"y\"")],
            "`x`: a stick's pad",
        ),
        (
            vec![area("parameter = \"x\", vertical = \"p\"")],
            "`p`: a stick's pad",
        ),
        (
            vec![area("parameter = \"x\", vertical = \"x\"")],
            "`x` has two areas",
        ),
        (
            vec![area("parameter = \"x\", vertical = \"z\"")],
            "`z` is not a parameter",
        ),
        (vec![BUTTON.into()], "`X` has no area"),
    ] {
        let error = parse(&format!("controls = [{}]\n", areas.join(", ")))
            .unwrap_err()
            .to_string();
        assert!(error.contains(needle), "{error}");
    }
    // Nowhere to go.
    let error = ComponentDef::parse(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\n[parameters]\n\
         x = { default = 1, min = 1, max = 1, live = true, control = \"stick\" }\n",
        "demo.toml",
    );
    let error = error.unwrap_err().to_string();
    assert!(error.contains("cannot be the same"), "{error}");
    let error = parse("").unwrap_err().to_string();
    assert!(error.contains("`X` is a stick"), "{error}");
}
