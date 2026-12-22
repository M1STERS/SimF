//! A component's lamps (`[[lamp]]`), for a schematic editor: small round lights on its
//! symbol, lit by the voltage between two of its pins (a board's power LED), or showing
//! the colour an addressable LED's data on a pin sets (a board's RGB LED). The
//! simulation ignores them.

use simf_components::{ComponentDef, Lamp, LampShows};

/// A board with a symbol and `lamps`.
fn board(lamps: &str) -> Result<ComponentDef, String> {
    let text = format!(
        r#"format = 1

[component]
name = "board"
pins = ["v5", "io8", "gnd"]

[[resistor]]
name = "r1"
between = ["v5", "gnd"]
value = "1k"

[[resistor]]
name = "r2"
between = ["io8", "gnd"]
value = "1k"

[symbol]
pins = [{{ name = "v5", at = [0, 0] }}, {{ name = "io8", at = [0, 1] }}, {{ name = "gnd", at = [0, 2] }}]

{lamps}"#
    );
    ComponentDef::parse(&text, "board.toml").map_err(|e| e.to_string())
}

const BOTH: &str = r##"[[lamp]]
name = "power"
at = [2, 0.5]
label = "PWR"
between = ["V5", "gnd"]
above = 4
color = "#e8231e"

[[lamp]]
name = "rgb"
at = [3.5, 0.5]
label = "RGB"
between = ["io8", "gnd"]
above = "1.65"
decode = "sk68xx"
"##;

#[test]
fn lamps_are_read_in_order() {
    let def = board(BOTH).unwrap();
    assert_eq!(
        def.lamps,
        [
            Lamp {
                name: "power".into(),
                at: [2.0, 0.5],
                label: "PWR".into(),
                // The pins keep the component's spelling.
                between: ["v5".into(), "gnd".into()],
                above: 4.0,
                shows: LampShows::Level([0xe8, 0x23, 0x1e]),
            },
            Lamp {
                name: "rgb".into(),
                at: [3.5, 0.5],
                label: "RGB".into(),
                between: ["io8".into(), "gnd".into()],
                above: 1.65,
                shows: LampShows::Sk68xx,
            },
        ]
    );
    assert!(board("").unwrap().lamps.is_empty());
}

#[test]
fn lamp_mistakes_are_refused_at_their_line() {
    let lamp = |body: &str| format!("[[lamp]]\nname = \"power\"\nat = [2, 0.5]\n{body}\n");
    let cases = [
        (
            lamp("between = [\"v5\", \"vcc\"]\nabove = 4\ncolor = \"#ff0000\""),
            "[[lamp]] `power`: the component has no pin `vcc`",
        ),
        (
            lamp("between = [\"v5\", \"V5\"]\nabove = 4\ncolor = \"#ff0000\""),
            "[[lamp]] `power`: `between` names two different pins",
        ),
        (
            lamp("between = [\"v5\", \"gnd\"]\nabove = \"four\"\ncolor = \"#ff0000\""),
            "[[lamp]] `power`: `above` is a voltage, such as 4 or \"2.5\", not \"four\"",
        ),
        (
            lamp("between = [\"v5\", \"gnd\"]\nabove = 4"),
            "[[lamp]] `power`: give `color` (lit in one colour) or `decode` (the colour an LED's data sets)",
        ),
        (
            lamp(
                "between = [\"v5\", \"gnd\"]\nabove = 4\ncolor = \"#ff0000\"\ndecode = \"sk68xx\"",
            ),
            "[[lamp]] `power`: give `color` (lit in one colour) or `decode` (the colour an LED's data sets)",
        ),
        (
            lamp("between = [\"v5\", \"gnd\"]\nabove = 4\ndecode = \"ws2811\""),
            "[[lamp]] `power`: `decode` is \"sk68xx\", not \"ws2811\"",
        ),
        (
            lamp("between = [\"v5\", \"gnd\"]\nabove = 4\ncolor = \"red\""),
            "[[lamp]] `power`: `color` is written \"#rrggbb\" (hexadecimal), not \"red\"",
        ),
        (
            format!(
                "{}{}",
                lamp("between = [\"v5\", \"gnd\"]\nabove = 4\ncolor = \"#ff0000\""),
                lamp("between = [\"v5\", \"gnd\"]\nabove = 4\ncolor = \"#00ff00\"")
            ),
            "[[lamp]] `power` appears twice",
        ),
    ];
    for (lamps, message) in cases {
        let error = board(&lamps).unwrap_err();
        assert!(error.contains(message), "{lamps}\n→ {error}");
        assert!(error.contains("line "), "{error}");
    }
    // A lamp sits on the symbol: a component without one has none.
    let text = "format = 1\n\n[component]\nname = \"bare\"\npins = [\"a\", \"b\"]\n\n[[resistor]]\nname = \"r\"\nbetween = [\"a\", \"b\"]\nvalue = 1\n\n[[lamp]]\nname = \"on\"\nat = [1, 1]\nbetween = [\"a\", \"b\"]\nabove = 1\ncolor = \"#ffffff\"\n";
    let error = ComponentDef::parse(text, "bare.toml")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(
            "[[lamp]] `on`: a lamp is drawn on the component's [symbol], which it has not"
        ),
        "{error}"
    );
}
