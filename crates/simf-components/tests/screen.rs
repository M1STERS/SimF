//! `[[chip]]` and `[screen]`: a chip with logic of its own, and what its display is drawn on.

use simf_components::{ComponentDef, ComponentError, GlowColor, PartKind};

/// A component with a chip and this `[screen]` table, which starts at line 13.
fn parse(screen: &str) -> Result<ComponentDef, ComponentError> {
    let text = format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\n\
         [[chip]]\nname = \"Lcd\"\nmodel = \"hd44780\"\nconnect = {{ e = \"a\" }}\n\
         parameters = {{ rows = 2 }}\n\
         [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}]\n\n[screen]\n{screen}"
    );
    ComponentDef::parse(&text, "demo.toml")
}

#[test]
fn a_chip_and_its_screen_are_read() {
    let def = parse("chip = \"lcd\"\narea = [[1, 2], [5, 4]]\ncolor = \"#102030\"\n").unwrap();
    let screen = def.screen.as_ref().unwrap();
    assert_eq!(screen.chip, "lcd");
    assert_eq!(screen.area, [[1.0, 2.0], [5.0, 4.0]]);
    assert_eq!(screen.color, GlowColor::Fixed([0x10, 0x20, 0x30]));
    let PartKind::Chip {
        model,
        connect,
        parameters,
    } = &def.parts[0].kind
    else {
        panic!("{:?}", def.parts[0]);
    };
    assert_eq!(model, "hd44780");
    assert_eq!(connect, &[("e".to_string(), "a".to_string())]);
    assert_eq!(
        (parameters[0].0.as_str(), parameters[0].1.text.as_str()),
        ("rows", "2")
    );
    // It is no microcontroller.
    assert!(def.mcus().is_empty());
}

#[test]
fn a_wrong_screen_is_refused_at_its_line() {
    let area = "area = [[1, 2], [5, 4]]\ncolor = \"#102030\"\n";
    for (screen, line, needle) in [
        (format!("chip = \"gone\"\n{area}"), 14, "no [[chip]] `gone`"),
        (
            format!("chip = \"lcd:inner\"\n{area}"),
            14,
            "no [[chip]] `lcd:inner`",
        ),
        (
            "chip = \"lcd\"\narea = [[5, 2], [1, 4]]\ncolor = \"#102030\"\n".into(),
            15,
            "`area`",
        ),
        (
            "chip = \"lcd\"\narea = [[1, 2]]\ncolor = \"#102030\"\n".into(),
            15,
            "`area`",
        ),
    ] {
        let error = parse(&screen).unwrap_err().to_string();
        assert!(
            error.contains(needle) && error.contains(&format!("line {line}")),
            "{error}"
        );
    }
}
