//! Parameters chosen from a list of names (`choices`), and a `[glow]` whose colour goes
//! by one.

use simf_components::{ComponentDef, GlowColor, LightShape, Shape};

/// A component with pins `a` and `b`; `parameters` is the body of its `[parameters]`
/// table (from line 7 on), then a resistor of `value` (line 12 for one parameter line),
/// then `rest`.
fn with(parameters: &str, value: &str, rest: &str) -> String {
    format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"b\"]\n\n[parameters]\n\
         {parameters}\n\n[[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"b\"]\nvalue = \"{value}\"\n{rest}"
    )
}

fn parse(text: &str) -> ComponentDef {
    ComponentDef::parse(text, "demo.toml").unwrap_or_else(|e| panic!("{e}\n--- in ---\n{text}"))
}

fn fails(text: &str, line: usize, needle: &str) {
    let shown = ComponentDef::parse(text, "demo.toml")
        .unwrap_err()
        .to_string();
    assert!(
        shown.starts_with(&format!("demo.toml line {line}: ")) && shown.contains(needle),
        "expected line {line} and `{needle}`: {shown}\n--- in ---\n{text}"
    );
}

const COLOR: &str = "color = { default = \"Red\", choices = [\"red\", \"green\", \"warm_white\"] }";

#[test]
fn a_parameter_may_be_chosen_from_a_list() {
    let def = parse(&with(
        COLOR,
        "table(color, color_red, 1, COLOR_GREEN, 2, color_warm_white, 3)",
        "",
    ));
    let color = def.parameter("color").unwrap();
    assert_eq!(color.choices, ["red", "green", "warm_white"]);
    // The default is kept in the list's spelling.
    assert_eq!(color.default.as_ref().unwrap().text, "red");
    assert_eq!(color.choice("GREEN"), Some(1));
    assert_eq!(color.choice("blue"), None);
    assert_eq!(def.choice_constant("Color_Green"), Some(1));
    assert_eq!(def.choice_constant("color_blue"), None);
    assert_eq!(def.choice_constant("color"), None);
}

#[test]
fn a_list_of_choices_is_checked() {
    let one = |body: &str| with(&format!("color = {{ {body} }}"), "1", "");
    fails(
        &one("default = \"pink\", choices = [\"red\", \"blue\"]"),
        7,
        "red, blue",
    );
    fails(&one("choices = [\"red\", \"blue\"]"), 7, "default");
    fails(&one("default = \"red\", choices = [\"red\"]"), 7, "two");
    fails(
        &one("default = \"red\", choices = [\"red\", \"RED\"]"),
        7,
        "twice",
    );
    fails(
        &one("default = \"red\", choices = [\"red\", \"dark green\"]"),
        7,
        "dark green",
    );
    fails(
        &one("default = \"red\", choices = [\"red\", \"2nd\"]"),
        7,
        "2nd",
    );
    for key in [
        "min = 0",
        "max = 1",
        "unit = \"V\"",
        "live = true",
        "type = \"text\"",
    ] {
        fails(
            &one(&format!(
                "default = \"red\", choices = [\"red\", \"blue\"], {key}"
            )),
            7,
            "choices",
        );
    }
    // The names of its choices are names of the file's formulas.
    fails(&with(COLOR, "color_blue", ""), 12, "color_blue");
    fails(
        &with(&format!("{COLOR}\ncolor_red = 1"), "1", ""),
        8,
        "color_red",
    );
    fails(
        &with(&format!("color_red = 1\n{COLOR}"), "1", ""),
        8,
        "color_red",
    );
    fails(
        &with(COLOR, "1", "[state]\ncolor_red = 0\n"),
        14,
        "color_red",
    );
    // A default's formula may use them.
    parse(&with(&format!("{COLOR}\nr = \"1 + color_green\""), "r", ""));
}

#[test]
fn a_glow_may_take_its_colour_from_a_choice() {
    let glow = |color: &str| {
        with(
            COLOR,
            "1",
            &format!("\n[glow]\npin = \"a\"\nfull = \"20m\"\ncolor = {color}\n"),
        )
    };
    let def = parse(&glow(
        "{ by = \"COLOR\", red = \"#ff0000\", warm_white = \"#fff0e0\", Green = \"#00ff00\" }",
    ));
    // In the order of the choices.
    assert_eq!(
        def.glow.unwrap().color,
        GlowColor::By {
            parameter: "color".into(),
            colors: vec![[255, 0, 0], [0, 255, 0], [255, 240, 224]],
        }
    );
    let line = 17;
    fails(&glow("{ by = \"nope\", red = \"#ff0000\" }"), line, "nope");
    fails(&glow("{ red = \"#ff0000\" }"), line, "by");
    fails(
        &glow("{ by = \"color\", red = \"#ff0000\", green = \"#00ff00\" }"),
        line,
        "warm_white",
    );
    fails(
        &glow("{ by = \"color\", red = \"#ff0000\", green = \"#00ff00\", warm_white = \"white\" }"),
        line,
        "#rrggbb",
    );
    fails(
        &glow(
            "{ by = \"color\", red = \"#ff0000\", green = \"#00ff00\", warm_white = \"#ffffff\", blue = \"#0000ff\" }",
        ),
        line,
        "blue",
    );
    fails(&glow("7"), line, "color");
}

#[test]
fn a_symbol_s_text_may_be_a_word_of_a_parameter() {
    let symbol = |text: &str| {
        with(
            "labels = { type = \"text\", default = \"up down\" }\nn = 1",
            "1",
            &format!(
                "\n[symbol]\npins = [{{ name = \"a\", at = [0, 0] }}, {{ name = \"b\", at = [0, 4] }}]\ntexts = [\n  {text},\n]\n"
            ),
        )
    };
    let says = |text: &str| match &parse(&symbol(text)).symbol.unwrap().shapes[0] {
        Shape::Text { text, from, .. } => (text.clone(), from.clone()),
        other => panic!("{other:?}"),
    };
    let (text, from) = says("{ at = [0, 1], from = \"Labels\", word = 2 }");
    assert_eq!(text, "down");
    let from = from.unwrap();
    assert_eq!((from.parameter.as_str(), from.word), ("labels", 2));
    assert_eq!(from.of(" one   # three"), "#");
    // Fewer words than keys: the last ones say nothing.
    assert_eq!(says("{ at = [0, 1], from = \"labels\", word = 3 }").0, "");
    for (wrong, needle) in [
        ("{ at = [0, 1] }", "`text`"),
        ("{ at = [0, 1], from = \"labels\" }", "`word`"),
        ("{ at = [0, 1], text = \"x\", word = 1 }", "`from`"),
        ("{ at = [0, 1], from = \"labels\", word = 0 }", "from 1"),
        (
            "{ at = [0, 1], from = \"n\", word = 1 }",
            "`n` is not a text parameter",
        ),
        ("{ at = [0, 1], from = \"nope\", word = 1 }", "`nope`"),
    ] {
        fails(&symbol(wrong), 18, needle);
    }
}

#[test]
fn a_component_may_have_lit_shapes() {
    let lights = |shape: &str| {
        format!(
            "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"b\"]\n[[diode]]\nname = \"D1\"\nanode = \"a\"\ncathode = \"b\"\nmodel = {{}}\n\
             [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}, {{ name = \"b\", at = [0, 4] }}]\n\
             [lights]\nfull = \"10m\"\ncolor = \"#ff0000\"\nshapes = [\n  {{ name = \"one\", diodes = [\"d1\"], points = [[0, 0], [1, 0], [0, 1]] }},\n  {shape},\n]\n"
        )
    };
    let two = parse(&lights(
        "{ name = \"dot\", diodes = [\"D1\"], center = [2, 1], radius = 0.5 }",
    ))
    .lights
    .unwrap();
    assert_eq!(two.full, "10m");
    assert_eq!(two.color, GlowColor::Fixed([255, 0, 0]));
    assert_eq!(two.shapes[0].diodes, ["D1"]);
    assert_eq!(
        two.shapes[0].shape,
        LightShape::Polygon(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]])
    );
    assert_eq!(
        two.shapes[1].shape,
        LightShape::Circle {
            center: [2.0, 1.0],
            radius: 0.5
        }
    );
    for (wrong, needle) in [
        (
            "{ name = \"one\", diodes = [\"D1\"], center = [2, 1], radius = 0.5 }",
            "twice",
        ),
        (
            "{ name = \"two\", diodes = [\"D2\"], center = [2, 1], radius = 0.5 }",
            "`D2`",
        ),
        (
            "{ name = \"two\", diodes = [], center = [2, 1], radius = 0.5 }",
            "`diodes`",
        ),
        (
            "{ name = \"two\", diodes = [\"D1\"], center = [2, 1] }",
            "`radius`",
        ),
        (
            "{ name = \"two\", diodes = [\"D1\"], center = [2, 1], radius = 0 }",
            "above 0",
        ),
        (
            "{ name = \"two\", diodes = [\"D1\"], points = [[0, 0], [1, 1]] }",
            "convex",
        ),
        (
            "{ name = \"two\", diodes = [\"D1\"], points = [[0, 0], [2, 0], [2, 1], [1, 1], [1, 2], [0, 2]] }",
            "convex",
        ),
    ] {
        fails(&lights(wrong), 17, needle);
    }
}
