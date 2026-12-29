//! `[sound]`: a part that sounds; and the colours of a light with several diodes.

use simf_components::{ComponentDef, ComponentError};

/// A component with a diode and these tables, which start at line 13.
fn parse(tables: &str) -> Result<ComponentDef, ComponentError> {
    let text = format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"b\"]\nnodes = [\"Hertz\"]\n\
         [[diode]]\nname = \"D1\"\nanode = \"a\"\ncathode = \"b\"\nmodel = {{ is = 1e-14 }}\n\
         [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}, {{ name = \"b\", at = [0, 2] }}]\n{tables}"
    );
    ComponentDef::parse(&text, "demo.toml")
}

fn refused(tables: &str, line: usize, needle: &str) {
    let error = parse(tables).unwrap_err().to_string();
    assert!(
        error.contains(needle) && error.contains(&format!("line {line}")),
        "{error}"
    );
}

#[test]
fn a_sound_names_its_node_and_its_places() {
    let sound = parse("[sound]\nfrequency = \"hertz\"\nat = [1, 2]\nreading = [3, 4]\n")
        .unwrap()
        .sound
        .unwrap();
    // In the component's own spelling.
    assert_eq!(sound.frequency, "Hertz");
    assert_eq!((sound.at, sound.reading), ([1.0, 2.0], [3.0, 4.0]));
    // A pin is no internal node.
    refused(
        "[sound]\nfrequency = \"a\"\nat = [1, 2]\nreading = [3, 4]\n",
        14,
        "no internal node `a`",
    );
    let bare = "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\nnodes = [\"hertz\"]\n\
                [sound]\nfrequency = \"hertz\"\nat = [1, 2]\nreading = [3, 4]\n";
    let error = ComponentDef::parse(bare, "demo.toml")
        .unwrap_err()
        .to_string();
    assert!(error.contains("[symbol]"), "{error}");
}

#[test]
fn a_light_has_a_colour_for_each_of_its_diodes() {
    let lights = |colors: &str| {
        format!(
            "[lights]\nfull = \"10m\"\ncolor = \"#ffffff\"\nshapes = [\n\
             {{ name = \"x\", diodes = [\"d1\"], center = [1, 1], radius = 1{colors} }},\n]\n"
        )
    };
    let shapes = |colors: &str| parse(&lights(colors)).unwrap().lights.unwrap().shapes;
    assert!(shapes("")[0].colors.is_empty());
    assert_eq!(
        shapes(", colors = [\"#102030\"]")[0].colors,
        [[0x10, 0x20, 0x30]]
    );
    for colors in [", colors = []", ", colors = [\"#102030\", \"#102030\"]"] {
        refused(&lights(colors), 17, "one for each of `diodes`");
    }
    refused(&lights(", colors = [\"red\"]"), 17, "#rrggbb");
}
