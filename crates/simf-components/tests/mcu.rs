//! Text parameters and microcontrollers (`[[mcu]]`): how a file gives them, what the
//! reader checks, and the shipped ATmega328P.

use simf_components::{ComponentDef, Library, ParameterKind, PartKind};

const BOARD: &str = r#"format = 1

[component]
name = "board"
description = "A microcontroller and its program"
pins = ["vcc", "gnd", "out"]
nodes = ["reset"]

[parameters]
firmware = { type = "text", description = "The program" }
fuse = { type = "text", default = "0xC0", description = "The low fuse byte" }
clock = { default = "8Meg", type = "number", unit = "Hz" }

[[mcu]]
name = "u1"
model = "atmega328p"
connect = { pb5 = "out", pc6 = "reset" }
parameters = { firmware = "firmware", lfuse = "fuse", clock = "clock * 2" }

[[resistor]]
name = "r1"
between = ["reset", "vcc"]
value = "10k"
"#;

fn parse(text: &str) -> ComponentDef {
    ComponentDef::parse(text, "board.toml").unwrap_or_else(|e| panic!("{e}"))
}

/// The error reading `text`, as "line: message".
fn error(text: &str) -> String {
    let e = ComponentDef::parse(text, "board.toml").unwrap_err();
    format!("{}: {}", e.line, e.message)
}

#[test]
fn a_text_parameter_has_a_default_or_must_be_given() {
    let def = parse(BOARD);
    let firmware = def.parameter("firmware").unwrap();
    assert_eq!(firmware.kind, ParameterKind::Text);
    assert!(firmware.default.is_none());
    assert_eq!(firmware.description.as_deref(), Some("The program"));
    let fuse = def.parameter("fuse").unwrap();
    assert_eq!(fuse.kind, ParameterKind::Text);
    let default = fuse.default.as_ref().unwrap();
    assert_eq!((default.text.as_str(), default.line), ("0xC0", 11));
    // A number, with `type` or without.
    let clock = def.parameter("clock").unwrap();
    assert_eq!(clock.kind, ParameterKind::Number);
    assert_eq!(clock.default.as_ref().unwrap().text, "8Meg");
    let short = parse(&BOARD.replace(
        "clock = { default = \"8Meg\", type = \"number\", unit = \"Hz\" }",
        "clock = \"8Meg\"",
    ));
    assert_eq!(
        short.parameter("clock").unwrap().kind,
        ParameterKind::Number
    );
}

#[test]
fn only_a_text_parameters_default_may_be_empty() {
    // An empty text: "none", for a model's optional file such as the ATmega328P's
    // `eeprom`.
    let empty = parse(&BOARD.replace("default = \"0xC0\"", "default = \"\""));
    let default = empty.parameter("fuse").unwrap().default.clone().unwrap();
    assert_eq!((default.text.as_str(), default.line), ("", 11));
    // A number's is still refused, short or in a table.
    for number in [
        "clock = { default = \"\", type = \"number\", unit = \"Hz\" }",
        "clock = \"\"",
    ] {
        let text = BOARD.replace(
            "clock = { default = \"8Meg\", type = \"number\", unit = \"Hz\" }",
            number,
        );
        assert_eq!(
            error(&text),
            "12: the default of the parameter `clock` is empty",
            "{number}"
        );
    }
}

#[test]
fn an_mcu_part_names_its_model_its_connections_and_its_parameters() {
    let def = parse(BOARD);
    let part = &def.parts[0];
    assert_eq!((part.name.as_str(), part.line), ("u1", 14));
    let PartKind::Mcu {
        model,
        connect,
        parameters,
    } = &part.kind
    else {
        panic!("{:?}", part.kind);
    };
    assert_eq!(model, "atmega328p");
    assert_eq!(
        connect,
        &[
            ("pb5".to_string(), "out".to_string()),
            ("pc6".to_string(), "reset".to_string())
        ]
    );
    // Values as written, in file order: a name of a text parameter passes its text, the
    // others are formulas.
    let values: Vec<(&str, &str)> = parameters
        .iter()
        .map(|(k, v)| (k.as_str(), v.text.as_str()))
        .collect();
    assert_eq!(
        values,
        [
            ("firmware", "firmware"),
            ("lfuse", "fuse"),
            ("clock", "clock * 2")
        ]
    );
    assert_eq!(part.kind.description(), "a microcontroller");
    // `connect` and `parameters` may be left out.
    let bare = parse(&BOARD.replace(
        "connect = { pb5 = \"out\", pc6 = \"reset\" }\nparameters = { firmware = \"firmware\", lfuse = \"fuse\", clock = \"clock * 2\" }\n",
        "",
    ));
    let PartKind::Mcu {
        connect,
        parameters,
        ..
    } = &bare.parts[0].kind
    else {
        panic!();
    };
    assert!(connect.is_empty() && parameters.is_empty());
}

#[test]
fn a_subcomponent_passes_a_text_parameter_on() {
    let text = r#"format = 1
[component]
name = "outer"
pins = ["vcc", "gnd", "out"]
[parameters]
program = { type = "text", default = "blink.hex", description = "The program" }
[[subcomponent]]
name = "b1"
component = "board"
connect = { vcc = "vcc", gnd = "gnd", out = "out" }
parameters = { firmware = "program" }
"#;
    let def = parse(text);
    let PartKind::Subcomponent { parameters, .. } = &def.parts[0].kind else {
        panic!();
    };
    assert_eq!(parameters[0].1.text, "program");
}

#[test]
fn a_subcomponent_s_text_parameters_get_texts() {
    let dir = std::env::temp_dir().join(format!(
        "simf-components-text-parameters-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let inner = "format = 1\n[component]\nname = \"inner\"\npins = [\"a\"]\n[parameters]\n\
                 file = { type = \"text\" }\nn = 1\n";
    std::fs::write(dir.join("inner.toml"), inner).unwrap();
    let load = |parameters: &str| {
        let outer = format!(
            "format = 1\n[component]\nname = \"outer\"\npins = [\"a\"]\n[parameters]\n\
             path = {{ type = \"text\", default = \"x.hex\" }}\nk = 2\n[[subcomponent]]\n\
             name = \"s1\"\ncomponent = \"inner\"\nconnect = {{ a = \"a\" }}\n\
             parameters = {{ {parameters} }}\n"
        );
        std::fs::write(dir.join("outer.toml"), outer).unwrap();
        Library::new(vec![dir.clone()]).load("outer").unwrap()
    };
    assert!(load("file = \"path\", n = \"k * 2\"").is_ok());
    for (parameters, needle) in [
        (
            "file = \"k\"",
            "12: the parameter `file` of [[subcomponent]] `s1` is text: give it the name of a text parameter of `outer`",
        ),
        (
            "file = \"path\", n = \"path\"",
            "12: the parameter `n` of [[subcomponent]] `s1` is a number, but `path` is a text parameter",
        ),
        (
            "n = \"k\"",
            "8: [[subcomponent]] `s1` gives no value to the text parameter `file` of `inner`, which has no default; give it in `parameters`",
        ),
    ] {
        let e = load(parameters).unwrap_err();
        let shown = format!("{}: {}", e.line, e.message);
        assert!(shown.starts_with(needle), "{parameters}: {shown}");
    }
}

#[test]
fn what_the_reader_checks() {
    let cases: [(&str, &str, &str); 9] = [
        (
            "fuse = { type = \"text\", default = \"0xC0\", description = \"The low fuse byte\" }",
            "fuse = { type = \"string\", default = \"0xC0\" }",
            "11: the parameter `fuse`: `type` is \"number\" or \"text\", not \"string\"",
        ),
        (
            "firmware = { type = \"text\", description = \"The program\" }",
            "firmware = { type = \"text\", min = 0 }",
            "10: the text parameter `firmware` cannot have `min`, `max` or `unit`: they are for numbers",
        ),
        (
            "clock = { default = \"8Meg\", type = \"number\", unit = \"Hz\" }",
            "clock = { unit = \"Hz\" }",
            "12: the parameter `clock` needs a `default`; only a text parameter may have none",
        ),
        (
            "value = \"10k\"",
            "value = \"fuse * 2\"",
            "23: the `value` of [[resistor]] `r1`: `fuse` is a text parameter; formulas read numbers",
        ),
        (
            "clock = \"clock * 2\" }",
            "clock = \"firmware + 1\" }",
            "18: the parameter `clock` of [[mcu]] `u1`: `firmware` is a text parameter; formulas read numbers",
        ),
        (
            "connect = { pb5 = \"out\", pc6 = \"reset\" }",
            "connect = { pb5 = \"nowhere\" }",
            "17: the `connect` of [[mcu]] `u1`: `nowhere` is not a pin (vcc, gnd, out), an internal node (reset) or `0`",
        ),
        (
            "model = \"atmega328p\"\n",
            "",
            "14: missing key `model` in [[mcu]]",
        ),
        (
            "model = \"atmega328p\"",
            "model = \"\"",
            "16: `` is not a valid name",
        ),
        (
            "name = \"u1\"",
            "name = \"u1\"\nfirmware = \"blink.hex\"",
            "16: unknown key `firmware` in [[mcu]]",
        ),
    ];
    for (old, new, expected) in cases {
        assert!(BOARD.contains(old), "{old}");
        let message = error(&BOARD.replacen(old, new, 1));
        assert!(
            message.starts_with(expected),
            "{old} -> {new}:\n  got      {message}\n  expected {expected}"
        );
    }
}

#[test]
fn the_shipped_atmega328p_is_the_chip_in_dip_order() {
    let def = Library::new(Vec::new())
        .load("atmega328p")
        .expect("shipped")
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        def.pins,
        [
            "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "gnd", "pb6", "pb7", "pd5", "pd6",
            "pd7", "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "avcc", "aref", "gnd2", "pc0", "pc1",
            "pc2", "pc3", "pc4", "pc5"
        ]
    );
    let parameters: Vec<(&str, ParameterKind, Option<&str>)> = def
        .parameters
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                p.kind,
                p.default.as_ref().map(|d| d.text.as_str()),
            )
        })
        .collect();
    assert_eq!(
        parameters,
        [
            ("firmware", ParameterKind::Text, None),
            ("board", ParameterKind::Text, Some("arduino:avr:uno")),
            ("clock", ParameterKind::Number, Some("16Meg")),
            ("tosc", ParameterKind::Number, Some("32.768k")),
            ("lfuse", ParameterKind::Text, Some("0xFF")),
            ("hfuse", ParameterKind::Text, Some("0xDF")),
            ("efuse", ParameterKind::Text, Some("0xFD")),
            ("eeprom", ParameterKind::Text, Some("")),
        ]
    );
    let [part] = &def.parts[..] else {
        panic!("{:?}", def.parts);
    };
    let PartKind::Mcu { model, connect, .. } = &part.kind else {
        panic!("{:?}", part.kind);
    };
    // Its pins have the model's names, so `connect` gives none.
    assert_eq!(model, "atmega328p");
    assert!(connect.is_empty());
}
