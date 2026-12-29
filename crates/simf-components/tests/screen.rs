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

/// A component with a chip and this `[pixels]` table, which starts at line 13.
fn pixels(table: &str) -> Result<ComponentDef, ComponentError> {
    let text = format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\n\
         [[chip]]\nname = \"Leds\"\nmodel = \"ws2812\"\nconnect = {{ din = \"a\" }}\n\
         parameters = {{ count = 2 }}\n\
         [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}]\n\n[pixels]\n{table}"
    );
    ComponentDef::parse(&text, "demo.toml")
}

#[test]
fn the_places_of_lights_are_read() {
    let def = pixels("chip = \"leds\"\nsize = 1.5\nplaces = [[1, 2], [3, 2]]\n").unwrap();
    let read = def.pixels.unwrap();
    assert_eq!(read.chip, "leds");
    let at: Vec<_> = read.places.iter().map(|p| (p.at, p.turn, p.size)).collect();
    let size = [1.5, 1.5];
    assert_eq!(at, [([1.0, 2.0], 0.0, size), ([3.0, 2.0], 0.0, size)]);
    // The chip's lights in turn, each in the colour it says.
    assert_eq!((&read.lights, &read.color), (&None, &None));
    assert_eq!(read.lit(&['a', 'b']).map(|l| l.1).collect::<String>(), "ab");
    // One may be turned, counter-clockwise: the corner at the left top goes down.
    let turned = pixels("chip = \"leds\"\nsize = 2\nplaces = [[1, 2, 30], [3, 2]]\n").unwrap();
    let [x, y] = turned.pixels.unwrap().places[0].corners(0.0)[0];
    assert!(
        (x + 0.366_025).abs() < 1e-5 && (y - 1.633_975).abs() < 1e-5,
        "{x} {y}"
    );
    // One with a width and a height of its own needs no `size`; a tenth of its shorter side is
    // taken from each side.
    let segment = "places = [[4, 2, 0, 2, 1], [6, 2, 0, 1, 3]]\nchip = \"leds\"\n\
                   lights = [1, 1]\ncolor = \"#ff2010\"\n";
    let read = pixels(segment).unwrap().pixels.unwrap();
    assert_eq!(read.places[0].corners(0.0)[0], [3.0, 1.5]);
    assert_eq!(read.places[0].corners(0.1)[2], [4.9, 2.4]);
    assert_eq!(read.color, Some(GlowColor::Fixed([255, 32, 16])));
    // Both show the second light, and nothing where the chip has told of one only.
    assert_eq!(read.lit(&['a', 'b']).map(|l| l.1).collect::<String>(), "bb");
    assert_eq!(read.lit(&['a']).count(), 0);
    for (table, line, needle) in [
        (
            "chip = \"no\"\nsize = 1\nplaces = [[1, 2]]\n",
            14,
            "no [[chip]] `no`",
        ),
        (
            "chip = \"leds\"\nsize = 0\nplaces = [[1, 2]]\n",
            15,
            "`size` is above 0",
        ),
        (
            "chip = \"leds\"\nsize = 1\nplaces = []\n",
            16,
            "from 1 to 256",
        ),
        (
            "chip = \"leds\"\nsize = 1\nplaces = [[1, 2], [3]]\n",
            16,
            "[x, y, degrees]",
        ),
        (
            "chip = \"leds\"\nsize = 1\nplaces = [[1, 2, 400]]\n",
            16,
            "from -360 to 360",
        ),
        (
            "chip = \"leds\"\nplaces = [[1, 2, 0, 1, 1], [3, 2]]\n",
            15,
            "has no size",
        ),
        (
            "chip = \"leds\"\nplaces = [[1, 2, 0, 1, 0]]\n",
            15,
            "width, height",
        ),
        (
            "chip = \"leds\"\nsize = 1\nplaces = [[1, 2], [3, 2]]\nlights = [0]\n",
            17,
            "1 numbers, and `places` has 2 places",
        ),
        (
            "chip = \"leds\"\nsize = 1\nplaces = [[1, 2]]\ncolor = \"red\"\n",
            17,
            "#rrggbb",
        ),
    ] {
        let error = pixels(table).unwrap_err().to_string();
        assert!(
            error.contains(needle) && error.contains(&format!("line {line}")),
            "{error}"
        );
    }
}

#[test]
fn a_screen_and_pixels_are_refused_together() {
    let table = "chip = \"leds\"\nsize = 1\nplaces = [[1, 2]]\n\
                 [screen]\nchip = \"leds\"\narea = [[1, 2], [5, 4]]\ncolor = \"#102030\"\n";
    let error = pixels(table).unwrap_err().to_string();
    assert!(error.contains("not both"), "{error}");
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
