//! The keys a program running the circuit reads to let it be worked: a live parameter's
//! `control`, a text parameter's `file`, and the `[glow]` and `[serial]` tables.

use simf_components::{ComponentDef, Control, Glow, GlowColor, Library, SerialLine};

/// A component with pins `a` and `b`; `parameters` is the body of its `[parameters]`
/// table (from line 7 on), `rest` follows the resistor.
fn with(parameters: &str, rest: &str) -> String {
    format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"b\"]\n\n[parameters]\n\
         {parameters}\n\n[[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"b\"]\nvalue = 1\n{rest}"
    )
}

fn parse(text: &str) -> ComponentDef {
    ComponentDef::parse(text, "demo.toml").unwrap_or_else(|e| panic!("{e}\n--- in ---\n{text}"))
}

/// Checks that reading `text` fails at `line` with a message containing `needle`.
fn fails(text: &str, line: usize, needle: &str) {
    let error = ComponentDef::parse(text, "demo.toml").unwrap_err();
    let shown = error.to_string();
    assert!(
        shown.starts_with(&format!("demo.toml line {line}: ")),
        "expected line {line}: {shown}\n--- in ---\n{text}"
    );
    assert!(
        shown.contains(needle),
        "`{shown}` should mention `{needle}`\n--- in ---\n{text}"
    );
}

#[test]
fn a_live_parameter_says_how_it_is_worked() {
    let def = parse(&with(
        "k = { default = 0.5, min = 0, max = 1, live = true }\n\
         p = { default = 0, min = 0, max = 1, live = true, control = \"press\" }\n\
         t = { default = 1, min = 0, max = 1, live = true, control = \"toggle\" }\n\
         n = { default = 2, min = 1, max = 3, live = true, control = \"knob\" }\n\
         fixed = 3",
        "",
    ));
    let control = |name: &str| def.parameter(name).unwrap().control;
    // A live parameter without `control` is a knob.
    assert_eq!(control("k"), Some(Control::Knob));
    assert_eq!(control("p"), Some(Control::Press));
    assert_eq!(control("t"), Some(Control::Toggle));
    assert_eq!(control("n"), Some(Control::Knob));
    assert_eq!(control("fixed"), None);
}

#[test]
fn controls_are_checked() {
    // Line 7 is the parameter's.
    fails(
        &with(
            "k = { default = 0, min = 0, max = 1, control = \"knob\" }",
            "",
        ),
        7,
        "only a live parameter",
    );
    fails(
        &with(
            "k = { default = 0, min = 0, max = 1, live = true, control = \"slider\" }",
            "",
        ),
        7,
        "\"knob\", \"press\" or \"toggle\"",
    );
    // A knob turns between its ends, so it needs both.
    fails(
        &with("k = { default = 0, min = 0, live = true }", ""),
        7,
        "needs `min` and `max`",
    );
    fails(
        &with(
            "k = { default = 0, max = 1, live = true, control = \"knob\" }",
            "",
        ),
        7,
        "needs `min` and `max`",
    );
    // A button or a switch is 0 or 1, so its range must hold both.
    fails(
        &with(
            "p = { default = 0, live = true, min = 0, max = 0.5, control = \"press\" }",
            "",
        ),
        7,
        "0 and 1",
    );
    fails(
        &with(
            "t = { default = 1, live = true, min = 0.5, control = \"toggle\" }",
            "",
        ),
        7,
        "0 and 1",
    );
    // Without min or max a press or toggle is fine.
    parse(&with(
        "t = { default = 1, live = true, control = \"toggle\" }",
        "",
    ));
}

#[test]
fn a_text_parameter_may_name_a_file() {
    let def = parse(&with(
        "firmware = { type = \"text\", file = true }\nnote = { type = \"text\", default = \"x\" }",
        "",
    ));
    assert!(def.parameter("firmware").unwrap().file);
    assert!(!def.parameter("note").unwrap().file);
    fails(
        &with("r = { default = 1, file = true }", ""),
        7,
        "only a text parameter",
    );
}

#[test]
fn a_file_parameter_may_name_a_folder_instead() {
    let def = parse(&with(
        "firmware = { type = \"text\", file = true, folder = true }\nnote = { type = \"text\", file = true }",
        "",
    ));
    assert!(def.parameter("firmware").unwrap().folder);
    assert!(!def.parameter("note").unwrap().folder);
    fails(
        &with("note = { type = \"text\", folder = true }", ""),
        7,
        "cannot have `folder` without `file`",
    );
}

#[test]
fn the_shipped_chips_take_a_folder_for_their_firmware_only() {
    let library = Library::new(Vec::new());
    for chip in [
        "atmega328p",
        "atmega2560",
        "arduino_uno",
        "arduino_nano",
        "arduino_mega",
        "esp32",
        "esp32_devkit_v1",
        "esp32c3",
        "esp32c3_devkit",
    ] {
        let def = library.load(chip).unwrap().unwrap();
        let folders: Vec<&str> = def
            .parameters
            .iter()
            .filter(|p| p.folder)
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(folders, ["firmware"], "{chip}");
    }
}

#[test]
fn a_component_may_glow() {
    let def = parse(&with(
        "irated = { default = \"20m\", unit = \"A\", min = 0 }",
        "\n[glow]\npin = \"a\"\nfull = \"irated\"\ncolor = \"#E8231e\"\n",
    ));
    assert_eq!(
        def.glow,
        Some(Glow {
            pin: "a".into(),
            full: "irated".into(),
            color: GlowColor::Fixed([0xe8, 0x23, 0x1e]),
        })
    );
    // `full` may be a value; the pin is found in any case.
    let def = parse(&with(
        "x = 1",
        "\n[glow]\npin = \"B\"\nfull = \"5m\"\ncolor = \"#00ff00\"\n",
    ));
    let glow = def.glow.unwrap();
    assert_eq!((glow.pin.as_str(), glow.full.as_str()), ("b", "5m"));
    assert!(parse(&with("x = 1", "")).glow.is_none());
}

#[test]
fn glow_tables_are_checked() {
    // The [glow] table starts on line 16, its keys on 17 (pin), 18 (full), 19 (color).
    let glow = |body: &str| {
        with(
            "irated = \"20m\"\nname = { type = \"text\", default = \"x\" }\nformula = \"2 * irated\"",
            &format!("\n[glow]\n{body}"),
        )
    };
    fails(
        &glow("pin = \"c\"\nfull = \"irated\"\ncolor = \"#ff0000\""),
        17,
        "no pin `c`",
    );
    fails(
        &glow("pin = \"a\"\nfull = \"nope\"\ncolor = \"#ff0000\""),
        18,
        "number parameter or a value",
    );
    fails(
        &glow("pin = \"a\"\nfull = \"name\"\ncolor = \"#ff0000\""),
        18,
        "number parameter or a value",
    );
    // A parameter whose default is a formula: the window reads values, not formulas.
    fails(
        &glow("pin = \"a\"\nfull = \"formula\"\ncolor = \"#ff0000\""),
        18,
        "plain value",
    );
    fails(
        &glow("pin = \"a\"\nfull = \"0\"\ncolor = \"#ff0000\""),
        18,
        "above 0",
    );
    fails(
        &glow("pin = \"a\"\nfull = \"irated\"\ncolor = \"red\""),
        19,
        "#rrggbb",
    );
    fails(
        &glow("pin = \"a\"\nfull = \"irated\"\ncolor = \"#ff00\""),
        19,
        "#rrggbb",
    );
    fails(
        &glow("pin = \"a\"\nfull = \"irated\""),
        16,
        "missing key `color`",
    );
    fails(
        &glow("pin = \"a\"\nfull = \"irated\"\ncolor = \"#ff0000\"\nshine = 1"),
        20,
        "unknown key `shine`",
    );
}

#[test]
fn the_shipped_parts_say_how_they_are_worked() {
    let library = Library::new(Vec::new());
    let load = |name: &str| library.load(name).unwrap().unwrap();
    let control = |part: &str, parameter: &str| load(part).parameter(parameter).unwrap().control;
    assert_eq!(control("potentiometer", "position"), Some(Control::Knob));
    assert_eq!(control("push_button", "pressed"), Some(Control::Press));
    assert_eq!(control("toggle_switch", "on"), Some(Control::Toggle));
    let led = load("led");
    let glow = led.glow.as_ref().expect("the LED glows");
    assert_eq!((glow.pin.as_str(), glow.full.as_str()), ("a", "irated"));
    for part in [
        "atmega328p",
        "atmega2560",
        "arduino_uno",
        "arduino_nano",
        "arduino_mega",
    ] {
        let def = load(part);
        for parameter in ["firmware", "eeprom"] {
            assert!(def.parameter(parameter).unwrap().file, "{part}.{parameter}");
        }
        assert!(!def.parameter("board").unwrap().file, "{part}.board");
    }
    assert_eq!(
        load("arduino_uno").serial,
        Some(SerialLine {
            pin: "d0".into(),
            r: "1k".into(),
            v: "5".into(),
            only_if_free: false,
            channel: "USART0".into(),
            baud: 9600,
        })
    );
    // A bare chip's adapter, on its RXD pin while nothing else is wired to it.
    assert_eq!(
        load("atmega328p").serial,
        Some(SerialLine {
            pin: "pd0".into(),
            r: "1k".into(),
            v: "5".into(),
            only_if_free: true,
            channel: "USART0".into(),
            baud: 9600,
        })
    );
    // An ESP32-C3's UART0 RX (GPIO20) at 115200 Bd: a bare chip's adapter, and the
    // DevKit's USB-to-UART bridge behind its 100 Ω.
    assert_eq!(
        load("esp32c3").serial,
        Some(SerialLine {
            pin: "gpio20".into(),
            r: "1k".into(),
            v: "3.3".into(),
            only_if_free: true,
            channel: "UART0".into(),
            baud: 115_200,
        })
    );
    assert_eq!(
        load("esp32c3_devkit").serial,
        Some(SerialLine {
            pin: "rx".into(),
            r: "100".into(),
            v: "3.3".into(),
            only_if_free: false,
            channel: "UART0".into(),
            baud: 115_200,
        })
    );
    // An ESP32's UART0 RX (GPIO3), printed RX0 on the board.
    for (part, pin, r, only_if_free) in [
        ("esp32", "gpio3", "1k", true),
        ("esp32_devkit_v1", "rx0", "100", false),
    ] {
        let serial = load(part).serial.clone().unwrap();
        assert_eq!((&*serial.pin, &*serial.r, &*serial.v), (pin, r, "3.3"));
        assert_eq!((&*serial.channel, serial.baud), ("UART0", 115_200));
        assert_eq!(serial.only_if_free, only_if_free);
    }
    for part in ["led", "potentiometer"] {
        assert!(load(part).serial.is_none(), "{part}");
    }
}

#[test]
fn a_chip_or_a_board_holding_one_has_a_microcontroller() {
    let library = Library::new(Vec::new());
    let load = |name: &str| library.load(name).unwrap().unwrap();
    // Which chip, through a board's subcomponents too.
    for (part, model) in [
        ("atmega328p", Some("atmega328p")),
        ("arduino_uno", Some("atmega328p")),
        ("arduino_nano", Some("atmega328p_tqfp")),
        ("atmega2560", Some("atmega2560")),
        ("arduino_mega", Some("atmega2560")),
        ("esp32", Some("esp32")),
        ("esp32_devkit_v1", Some("esp32")),
        ("esp32c3", Some("esp32c3")),
        ("esp32c3_devkit", Some("esp32c3")),
        ("led", None),
        ("oscilloscope", None),
        ("timer555", None),
    ] {
        let def = load(part);
        let models: Vec<&str> = def.mcus().into_iter().map(|(_, m)| m).collect();
        assert_eq!(models, Vec::from_iter(model), "{part}");
    }
    // Every chip, by its path, and which of its pins are on a node.
    let uno = load("arduino_uno");
    let d0 = uno.mcu_pins("D0");
    assert_eq!(d0.len(), 1);
    assert_eq!((&*d0[0].path, &*d0[0].model), ("mcu:chip", "atmega328p"));
    assert_eq!(d0[0].pin, "pd0");
    assert!(load("led").mcu_pins("a").is_empty());
    let two = parse(&with(
        "x = 1",
        "\n[[mcu]]\nname = \"one\"\nmodel = \"m1\"\nconnect = { rx = \"a\" }\n\
         [[mcu]]\nname = \"two\"\nmodel = \"m2\"\nconnect = { a = \"b\", tx = \"A\" }\n",
    ));
    let mcus: Vec<(String, &str)> = two.mcus();
    assert_eq!(mcus, [("one".to_string(), "m1"), ("two".to_string(), "m2")]);
    // By `connect`, or by its name when `connect` does not name it.
    let on = |node: &str| -> Vec<String> {
        two.mcu_pins(node)
            .iter()
            .map(|p| format!("{} {}", p.path, p.pin))
            .collect()
    };
    assert_eq!(on("a"), ["one rx", "one a", "two tx"]);
    // A subcomponent not found (read alone, with no library) holds none that is known.
    let board = parse(&with(
        "x = 1",
        "\n[[subcomponent]]\nname = \"u\"\ncomponent = \"atmega328p\"\nconnect = { pd0 = \"a\" }\n",
    ));
    assert!(board.mcus().is_empty());
}

#[test]
fn a_board_may_have_a_serial_line() {
    let def = parse(&with("x = 1", "\n[serial]\npin = \"B\"\nr = \"1k\"\n"));
    assert_eq!(
        def.serial,
        Some(SerialLine {
            pin: "b".into(),
            r: "1k".into(),
            v: "5".into(),
            only_if_free: false,
            channel: "USART0".into(),
            baud: 9600,
        })
    );
    let def = parse(&with(
        "x = 1",
        "\n[serial]\npin = \"a\"\nr = \"2.2k\"\nonly_if_free = true\n",
    ));
    assert_eq!(
        def.serial,
        Some(SerialLine {
            pin: "a".into(),
            r: "2.2k".into(),
            v: "5".into(),
            only_if_free: true,
            channel: "USART0".into(),
            baud: 9600,
        })
    );
    assert!(parse(&with("x = 1", "")).serial.is_none());
    // The [serial] table starts on line 14, its keys on 15 (pin) and 16 (r).
    let serial = |body: &str| with("x = 1", &format!("\n[serial]\n{body}"));
    fails(&serial("pin = \"c\"\nr = \"1k\""), 15, "no pin `c`");
    fails(&serial("pin = \"a\"\nr = \"0\""), 16, "above 0");
    fails(&serial("pin = \"a\"\nr = \"x\""), 16, "not \"x\"");
    fails(&serial("pin = \"a\""), 14, "missing key `r`");
    fails(
        &serial("pin = \"a\"\nr = \"1k\"\nspeed = 9600"),
        17,
        "unknown key `speed`",
    );
    // An ESP32-C3's line: its UART0, at the 115200 Bd its ROM and esp-println use.
    let def = parse(&serial(
        "pin = \"a\"\nr = \"100\"\nchannel = \"UART0\"\nbaud = 115200",
    ));
    let line = def.serial.unwrap();
    assert_eq!((line.channel.as_str(), line.baud), ("UART0", 115_200));
    assert_eq!(line.v, "5");
    let def = parse(&serial("pin = \"a\"\nr = \"1k\"\nv = \" 3.3 \""));
    assert_eq!(def.serial.unwrap().v, "3.3");
    for v in ["0", "-3", "x"] {
        let text = serial(&format!("pin = \"a\"\nr = \"1k\"\nv = \"{v}\""));
        fails(&text, 17, "a voltage above 0");
    }
    fails(&serial("pin = \"a\"\nr = \"1k\"\nbaud = 0"), 17, "above 0");
    fails(
        &serial("pin = \"a\"\nr = \"1k\"\nchannel = \" \""),
        17,
        "names",
    );
    fails(
        &serial("pin = \"a\"\nr = \"1k\"\nonly_if_free = \"yes\""),
        17,
        "expected a boolean",
    );
}
