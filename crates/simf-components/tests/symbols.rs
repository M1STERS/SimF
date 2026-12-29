//! The `[symbol]` table of component files, and symbol files of their own.

use simf_components::{
    Align, ComponentDef, SHIPPED, SHIPPED_SYMBOLS, Shape, SymbolDef, shipped_symbol,
};

const HEADER: &str = r#"format = 1

[component]
name = "thing"
pins = ["a", "b", "c"]

[[resistor]]
name = "r1"
between = ["a", "b"]
value = 1

[[resistor]]
name = "r2"
between = ["b", "c"]
value = 1
"#;

fn component(symbol: &str) -> Result<ComponentDef, String> {
    ComponentDef::parse(&format!("{HEADER}\n{symbol}"), "thing.toml").map_err(|e| e.to_string())
}

/// The line of `needle` (looked for in `symbol` only) in the component file
/// `component(symbol)` reads.
fn line_of(symbol: &str, needle: &str) -> usize {
    let header_lines = format!("{HEADER}\n").lines().count();
    header_lines
        + symbol
            .lines()
            .position(|l| l.contains(needle))
            .expect("needle in the symbol")
        + 1
}

const GOOD: &str = r#"[symbol]
pins = [
  { name = "a", at = [0, 0] },
  { name = "b", at = [2, 2], label = "B" },
  { name = "c", at = [0, 4] },
]
lines = [[[0, 0], [0, 1.5]], [[0, 2.5], [0, 4]]]
polygons = [{ points = [[-0.5, 1.5], [0.5, 1.5], [0, 2.5]], fill = true }]
circles = [{ center = [0, 2], radius = 1.25 }]
arcs = [{ center = [0, 1], radius = 0.5, from = 270, to = 90 }]
texts = [{ at = [1, 2], text = "+", size = 0.6, align = "right" }]
name = { at = [1.5, 1] }
value = { at = [1.5, 3], align = "center" }
pin_labels = true
"#;

#[test]
fn a_symbol_is_read_whole() {
    let def = component(GOOD).unwrap();
    let symbol = def.symbol.expect("a symbol");
    let pins: Vec<(&str, &str, i32, i32)> = symbol
        .pins
        .iter()
        .map(|p| (p.name.as_str(), p.label.as_str(), p.x, p.y))
        .collect();
    assert_eq!(pins, [("a", "a", 0, 0), ("b", "B", 2, 2), ("c", "c", 0, 4)]);
    assert_eq!(
        symbol.shapes,
        [
            Shape::Line {
                points: vec![[0.0, 0.0], [0.0, 1.5]]
            },
            Shape::Line {
                points: vec![[0.0, 2.5], [0.0, 4.0]]
            },
            Shape::Polygon {
                points: vec![[-0.5, 1.5], [0.5, 1.5], [0.0, 2.5]],
                fill: true
            },
            Shape::Circle {
                center: [0.0, 2.0],
                radius: 1.25,
                fill: false
            },
            Shape::Arc {
                center: [0.0, 1.0],
                radius: 0.5,
                from: 270.0,
                to: 90.0
            },
            Shape::Text {
                at: [1.0, 2.0],
                text: "+".into(),
                size: 0.6,
                align: Align::Right,
                from: None,
            },
        ]
    );
    let name = symbol.name.expect("a place for the name");
    assert_eq!((name.at, name.align), ([1.5, 1.0], Align::Left));
    let value = symbol.value.expect("a place for the value");
    assert_eq!((value.at, value.align), ([1.5, 3.0], Align::Center));
    assert!(symbol.pin_labels);
}

/// Pins are matched in any case and keep the component's spelling; a concave outline
/// is fine unfilled, and arcs may go up to two turns either way.
#[test]
fn pins_keep_the_components_spelling() {
    let def = component(
        r#"[symbol]
pins = [{ name = "A", at = [0, 0] }, { name = "B", at = [0, 1] }, { name = "C", at = [0, 2] }]
polygons = [{ points = [[0, 0], [2, 0], [2, 1], [1, 1], [1, 2], [0, 2]] }]
arcs = [{ center = [0, 0], radius = 1, from = -720, to = 720 }]
"#,
    )
    .unwrap();
    let symbol = def.symbol.unwrap();
    let pins: Vec<(&str, &str)> = symbol
        .pins
        .iter()
        .map(|p| (p.name.as_str(), p.label.as_str()))
        .collect();
    assert_eq!(pins, [("a", "a"), ("b", "b"), ("c", "c")]);
}

#[test]
fn a_file_without_a_symbol_has_none() {
    assert_eq!(component("").unwrap().symbol, None);
}

#[test]
fn the_defaults_of_a_symbol() {
    let def = component(
        r#"[symbol]
pins = [{ name = "a", at = [0, 0] }, { name = "b", at = [0, 1] }, { name = "c", at = [0, 2] }]
texts = [{ at = [1, 2], text = "x" }]
"#,
    )
    .unwrap();
    let symbol = def.symbol.unwrap();
    assert_eq!(symbol.name, None);
    assert_eq!(symbol.value, None);
    assert!(!symbol.pin_labels);
    assert_eq!(
        symbol.shapes,
        [Shape::Text {
            at: [1.0, 2.0],
            text: "x".into(),
            size: 0.8,
            align: Align::Center,
            from: None,
        }]
    );
}

/// Each mistake is refused with a message that names it, at its line.
#[test]
fn mistakes_are_refused_at_their_line() {
    let three = |a: &str, b: &str, c: &str| {
        format!(
            "[symbol]\npins = [\n  {{ name = \"a\", at = {a} }},\n  {{ name = \"b\", at = {b} }},\n  {{ name = \"c\", at = {c} }},\n]\n"
        )
    };
    let cases: Vec<(String, &str, &str)> = vec![
        // A pin left out.
        (
            "[symbol]\npins = [{ name = \"a\", at = [0, 0] }, { name = \"b\", at = [0, 1] }]\n"
                .into(),
            "pins = [",
            "the pin `c` has no place in [symbol]",
        ),
        // A pin the component does not have.
        (
            three("[0, 0]", "[0, 1]", "[0, 2]").replace("\"c\"", "\"d\""),
            "name = \"d\"",
            "`d` is not a pin of the component",
        ),
        // A pin twice.
        (
            three("[0, 0]", "[0, 1]", "[0, 2]").replace("\"c\"", "\"A\""),
            "name = \"A\"",
            "the pin `A` appears twice in [symbol]",
        ),
        // Two pins at one point.
        (
            three("[0, 0]", "[0, 1]", "[0, 1]"),
            "name = \"c\"",
            "the pins `b` and `c` are at the same point",
        ),
        // A pin between grid points.
        (
            three("[0, 0]", "[0, 1.5]", "[0, 2]"),
            "name = \"b\"",
            "a pin is on a grid point: `at` must be whole numbers",
        ),
        // Too far out.
        (
            three("[0, 0]", "[0, 1]", "[0, 1001]"),
            "name = \"c\"",
            "within ±1000",
        ),
        (
            format!(
                "{}lines = [[[0, 0], [2000, 0]]]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "lines =",
            "within ±1000",
        ),
        // A shape that is not one.
        (
            format!(
                "{}circles = [{{ center = [0, 0], radius = 0 }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "circles =",
            "a circle's `radius` must be above 0",
        ),
        (
            format!(
                "{}arcs = [{{ center = [0, 0], radius = -1, from = 0, to = 90 }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "arcs =",
            "an arc's `radius` must be above 0",
        ),
        (
            format!(
                "{}polygons = [{{ points = [[0, 0], [1, 1]] }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "polygons =",
            "a polygon needs at least 3 points",
        ),
        (
            format!(
                "{}polygons = [{{ points = [[0, 0], [2, 0], [2, 1], [1, 1], [1, 2], [0, 2]], fill = true }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "polygons =",
            "a filled polygon must be convex",
        ),
        (
            format!(
                "{}arcs = [{{ center = [0, 0], radius = 1, from = 0, to = 721 }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "arcs =",
            "an arc's angles are within ±720 degrees, not 721",
        ),
        (
            format!(
                "{}arcs = [{{ center = [0, 0], radius = 1, from = -720.5, to = 0 }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "arcs =",
            "an arc's angles are within ±720 degrees, not -720.5",
        ),
        (
            format!(
                "{}lines = [[[0, 0]]]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "lines =",
            "a line needs at least 2 points",
        ),
        (
            format!(
                "{}texts = [{{ at = [0, 0], text = \"x\", align = \"middle\" }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "texts =",
            "`align` is \"left\", \"center\" or \"right\"",
        ),
        (
            format!(
                "{}texts = [{{ at = [0, 0], text = \"x\", size = 0 }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "texts =",
            "a text's `size` must be above 0",
        ),
        (
            format!(
                "{}texts = [{{ at = [0, 0], text = \"  \" }}]\n",
                three("[0, 0]", "[0, 1]", "[0, 2]")
            ),
            "texts =",
            "a text's `text` is empty",
        ),
        // Unknown keys are refused as everywhere else.
        (
            format!("{}colour = \"red\"\n", three("[0, 0]", "[0, 1]", "[0, 2]")),
            "colour",
            "unknown key `colour`",
        ),
    ];
    for (symbol, needle, message) in cases {
        let error = component(&symbol).unwrap_err();
        assert!(error.contains(message), "{message:?} not in {error:?}");
        let line = line_of(&symbol, needle);
        assert!(
            error.contains(&format!("line {line}:")),
            "line {line} not in {error:?}"
        );
    }
}

#[test]
fn a_symbol_file_of_its_own() {
    let text = r#"format = 1

[symbol]
pins = [{ name = "p", at = [0, 0] }, { name = "n", at = [0, 4] }]
lines = [[[0, 0], [0, 4]]]
"#;
    let symbol = SymbolDef::parse(text, "wire.toml").unwrap();
    assert_eq!(symbol.pins.len(), 2);
    assert_eq!(symbol.shapes.len(), 1);
    // Its pins are checked among themselves (the element's pins are the caller's).
    let twice = text.replace("\"n\"", "\"p\"");
    let error = SymbolDef::parse(&twice, "wire.toml")
        .unwrap_err()
        .to_string();
    assert!(error.contains("the pin `p` appears twice"), "{error}");
    let format = SymbolDef::parse(&text.replace("format = 1", "format = 2"), "wire.toml")
        .unwrap_err()
        .to_string();
    assert!(format.contains("format = 2"), "{format}");
    let other = SymbolDef::parse(&format!("{text}\n[component]\nname = \"x\"\n"), "wire.toml")
        .unwrap_err()
        .to_string();
    assert!(other.contains("unknown key `component`"), "{other}");
}

#[test]
fn every_shipped_symbol_and_component_reads() {
    for file in SHIPPED {
        ComponentDef::parse(file.text, file.file).unwrap_or_else(|e| panic!("{e}"));
    }
    let mut names: Vec<&str> = SHIPPED_SYMBOLS.iter().map(|s| s.file).collect();
    names.sort();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/symbols");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".toml"))
        .collect();
    on_disk.sort();
    assert_eq!(
        names, on_disk,
        "list every file of library/symbols in SHIPPED_SYMBOLS"
    );
    for file in SHIPPED_SYMBOLS {
        SymbolDef::parse(file.text, file.file).unwrap_or_else(|e| panic!("{e}"));
    }
    assert!(shipped_symbol("resistor").is_some());
    assert!(shipped_symbol("RESISTOR").is_some());
    assert!(shipped_symbol("no_such").is_none());
}

/// A component with two live buttons and a knob that is not live, for the control
/// areas of its symbol.
fn buttons(controls: &str) -> Result<ComponentDef, String> {
    let text = format!(
        r#"format = 1

[component]
name = "board"
pins = ["a", "b"]

[parameters]
boot = {{ default = 0, min = 0, max = 1, live = true, control = "press" }}
rst = {{ default = 0, min = 0, max = 1, live = true, control = "press" }}
gain = {{ default = 1 }}

[[switch]]
name = "s1"
between = ["a", "b"]
closed = "boot"
ron = 1
roff = 1e9

[symbol]
pins = [{{ name = "a", at = [0, 0] }}, {{ name = "b", at = [0, 4] }}]
{controls}
"#
    );
    ComponentDef::parse(&text, "board.toml").map_err(|e| e.to_string())
}

#[test]
fn a_symbol_gives_each_live_parameter_its_own_area() {
    let def = buttons(
        "controls = [\n  { parameter = \"boot\", from = [1, 1], to = [3, 2] },\n  { parameter = \"RST\", from = [3, 3.5], to = [1, 2.5] },\n]",
    )
    .unwrap();
    let symbol = def.symbol.unwrap();
    let areas: Vec<(&str, [f32; 2], [f32; 2])> = symbol
        .controls
        .iter()
        .map(|c| (c.parameter.as_str(), c.from, c.to))
        .collect();
    // The parameter keeps the component's spelling; the corners as written.
    assert_eq!(
        areas,
        [
            ("boot", [1.0, 1.0], [3.0, 2.0]),
            ("rst", [3.0, 3.5], [1.0, 2.5]),
        ]
    );
    // Without `controls`, none.
    assert!(buttons("").unwrap().symbol.unwrap().controls.is_empty());
}

#[test]
fn control_areas_name_live_parameters_once_and_have_room() {
    let cases = [
        (
            "controls = [{ parameter = \"nope\", from = [1, 1], to = [2, 2] }]",
            "`nope` is not a parameter of the component",
            21,
        ),
        (
            "controls = [{ parameter = \"gain\", from = [1, 1], to = [2, 2] }]",
            "the parameter `gain` is not live: only a live parameter (`live = true`) is worked during a run",
            21,
        ),
        (
            "controls = [\n  { parameter = \"boot\", from = [1, 1], to = [2, 2] },\n  { parameter = \"Boot\", from = [3, 3], to = [4, 4] },\n]",
            "the parameter `Boot` has two areas in [symbol]",
            23,
        ),
        (
            "controls = [{ parameter = \"boot\", from = [1, 1], to = [1, 2] }]",
            "a control's area needs a width and a height",
            21,
        ),
        // Once one live parameter has an area, each has one: the part is worked only on
        // its areas, so one without could not be worked at all.
        (
            "controls = [{ parameter = \"boot\", from = [1, 1], to = [2, 2] }]",
            "the live parameter `rst` has no area in [symbol]'s `controls`: give each live \
             parameter an area, or none",
            21,
        ),
    ];
    for (controls, message, line) in cases {
        let error = buttons(controls).unwrap_err();
        assert!(error.contains(message), "{controls}: {error}");
        assert!(error.contains(&format!("line {line}:")), "{error}");
    }
    // An element's symbol file has no live parameters: no areas.
    let text = "format = 1\n\n[symbol]\npins = [{ name = \"p\", at = [0, 0] }, { name = \"n\", at = [0, 4] }]\ncontrols = [{ parameter = \"x\", from = [1, 1], to = [2, 2] }]\n";
    let error = SymbolDef::parse(text, "wire.toml").unwrap_err().to_string();
    assert!(
        error.contains("only a component's symbol has control areas"),
        "{error}"
    );
}

/// `GOOD` for a component with a parameter `on`, with these `moves`.
fn moving(moves: &str) -> Result<ComponentDef, String> {
    component(&format!(
        "{GOOD}moves = [{moves}]\n[parameters]\n\
         on = {{ default = 1, min = 0, max = 1, live = true, control = \"toggle\" }}\n\
         far = {{ default = 0, min = 0, max = 5 }}\n"
    ))
}

#[test]
fn a_symbol_moves_with_its_parameter() {
    let line = "lines = [[[1, 0], [2, 0]]]";
    let def = moving(&format!(
        "{{ parameter = \"ON\", by = [0, 2], {line} }}, \
         {{ parameter = \"on\", turn = 90, around = [1, 0], {line} }}"
    ))
    .unwrap();
    let moves = def.symbol.unwrap().moves;
    assert_eq!((&*moves[0].parameter, moves[0].rest), ("on", 1.0));
    let ends = |k: usize, part: f32| match &moves[k].at(part)[..] {
        [Shape::Line { points }] => [points[0], points[1]],
        other => panic!("{other:?}"),
    };
    assert_eq!(ends(0, 0.0), [[1.0, 0.0], [2.0, 0.0]]);
    assert_eq!(ends(0, 0.5), [[1.0, 1.0], [2.0, 1.0]]);
    // Counter-clockwise on the sheet, whose y goes down: what was right is above.
    let [hinge, tip] = ends(1, 1.0);
    assert_eq!(hinge, [1.0, 0.0]);
    assert!((tip[0] - 1.0).abs() < 1e-6 && (tip[1] + 1.0).abs() < 1e-6);

    for (moves, needle) in [
        (
            "{ parameter = \"on\", by = [1, 0] }".into(),
            "needs `lines`",
        ),
        (format!("{{ parameter = \"on\", {line} }}"), "has `by`"),
        (
            format!("{{ parameter = \"on\", turn = 90, {line} }}"),
            "has `by`",
        ),
        (
            format!("{{ parameter = \"far\", by = [1, 0], {line} }}"),
            "`far` moves nothing",
        ),
        (
            format!("{{ parameter = \"none\", by = [1, 0], {line} }}"),
            "`none` moves nothing",
        ),
    ] {
        let error = moving(&moves).unwrap_err();
        assert!(error.contains(needle), "{error}");
    }
}

/// Closed, a button's bar and a switch's blade touch their contacts; open, they do not.
#[test]
fn levers_reach_their_contacts() {
    // The contact at (0, 1.3), of radius 0.12.
    let gap = |name: &str, part: f32| {
        let text = SHIPPED.iter().find(|s| s.file == name).unwrap().text;
        let symbol = ComponentDef::parse(text, name).unwrap().symbol.unwrap();
        let shapes = symbol.moves[0].at(part);
        let Shape::Line { points } = &shapes[0] else {
            panic!("{shapes:?}");
        };
        let (a, b) = (points[0], points[1]);
        let along = [b[0] - a[0], b[1] - a[1]];
        let to = [-a[0], 1.3 - a[1]];
        let length = along[0] * along[0] + along[1] * along[1];
        let t = ((to[0] * along[0] + to[1] * along[1]) / length).clamp(0.0, 1.0);
        (to[0] - t * along[0]).hypot(to[1] - t * along[1])
    };
    for name in ["push_button.toml", "toggle_switch.toml"] {
        assert!(gap(name, 0.0) > 0.35, "{name} open: {}", gap(name, 0.0));
        assert!(gap(name, 1.0) < 0.13, "{name} closed: {}", gap(name, 1.0));
    }

    // A slide switch's bar covers its middle contact and one of the others.
    let slide = SHIPPED
        .iter()
        .find(|s| s.file == "slide_switch.toml")
        .unwrap();
    let symbol = ComponentDef::parse(slide.text, slide.file)
        .unwrap()
        .symbol
        .unwrap();
    for (part, covered, free) in [(0.0, [0.0, 2.0], 4.0), (1.0, [2.0, 4.0], 0.0)] {
        let shapes = symbol.moves[0].at(part);
        let Shape::Line { points } = &shapes[0] else {
            panic!("{shapes:?}");
        };
        let bar = points[0][1].min(points[1][1])..=points[0][1].max(points[1][1]);
        assert!(covered.iter().all(|y| bar.contains(y)), "{bar:?}");
        assert!(!bar.contains(&free), "{bar:?}");
    }
}
