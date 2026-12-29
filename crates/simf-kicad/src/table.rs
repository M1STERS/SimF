//! Which of SimF's parts a KiCad symbol becomes.
//!
//! Pins are matched by the names KiCad's symbol gives them, since a transistor's package
//! numbers them differently from one maker to the next. Numbers are used in two cases only: a
//! pin that has no name, and a chip whose numbers are its package's (a 74HC00, a 555), whose
//! supply pins must then have the numbers SimF's part gives them.

use crate::nets::NetName;

/// How the pins of a symbol are matched with a component's.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Match {
    /// By name. These pairs come first: a KiCad pin's name as [`clean`] gives it, or `#` and
    /// its number for a pin without a name; then a pin of SimF's with the same name.
    Names(Vec<(String, &'static str)>),
    /// Pin 1 is the component's first, and so on, for a package of as many pins as it has.
    Package,
    /// By number, for a symbol whose pins share their names.
    Numbers(Vec<(&'static str, &'static str)>),
}

/// A component for a symbol.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub component: String,
    pub pins: Match,
    pub parameters: Vec<(&'static str, String)>,
    /// What the user must know of it.
    pub note: Option<String>,
}

/// A pin's number and its name.
pub(crate) type Pin<'a> = (&'a str, &'a str);

/// A pin's name without KiCad's marks (`~{RESET}`, `V_{OUT}`), in lower case.
pub(crate) fn clean(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '~' | '{' | '}' | '_' | '.' | ' ' | '(' | ')'))
        .collect::<String>()
        .to_lowercase()
}

/// Whether a pin has no name of its own: empty, `~`, or its number again.
pub(crate) fn nameless(number: &str, name: &str) -> bool {
    name.is_empty() || name == "~" || name == number
}

fn entry(component: &str, pins: &[(&str, &'static str)]) -> Entry {
    Entry {
        component: component.to_string(),
        pins: Match::Names(pins.iter().map(|(a, b)| (a.to_string(), *b)).collect()),
        parameters: Vec::new(),
        note: None,
    }
}

fn package(component: &str) -> Entry {
    Entry {
        pins: Match::Package,
        ..entry(component, &[])
    }
}

/// The 74HC part of a logic chip's name: `SN74HC595N` and `74LS00` are `74hc595` and `74hc00`;
/// the second only stands in.
fn logic(name: &str) -> Option<(String, bool)> {
    let at = name.find("74")?;
    if at > 3 || !name[..at].chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let rest = &name[at + 2..];
    let family: String = rest.chars().take_while(char::is_ascii_alphabetic).collect();
    let number: String = rest[family.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let family = family.to_ascii_uppercase();
    let known = [
        "", "HC", "HCT", "LS", "ALS", "AS", "S", "F", "AC", "ACT", "AHC", "AHCT", "LV", "LVC",
    ];
    (number.len() >= 2 && known.contains(&family.as_str()))
        .then(|| (format!("74hc{number}"), family == "HC"))
}

/// The component for KiCad's symbol `id` (`library:name`) with these pins, if SimF has one of
/// its own.
pub(crate) fn component(id: &str, value: &str, pins: &[Pin]) -> Option<Entry> {
    let (library, name) = id.split_once(':').unwrap_or(("", id));
    let starts = |words: &[&str]| words.iter().any(|w| name.starts_with(w));
    let names: Vec<String> = pins.iter().map(|(_, n)| clean(n)).collect();
    let has = |wanted: &[&str]| wanted.iter().all(|w| names.iter().any(|n| n == w));

    if let Some((component, exact)) = logic(name).or_else(|| logic(value)) {
        let mut entry = package(&component);
        entry.note = (!exact).then(|| format!("SimF's {} stands in", component.to_uppercase()));
        return Some(entry);
    }
    let found = match name {
        "SW_Push" | "SW_Push_45deg" => entry("push_button", &[("#1", "a"), ("#2", "b")]),
        "SW_SPST" => entry("toggle_switch", &[]),
        // KiCad's `B` is the common contact.
        "SW_SPDT" => entry("slide_switch", &[("a", "a"), ("b", "com"), ("c", "b")]),
        "Relay_SPDT" => entry(
            "relay",
            &[
                ("#A1", "coil1"),
                ("#A2", "coil2"),
                ("#11", "com"),
                ("#12", "nc"),
                ("#14", "no"),
            ],
        ),
        "Arduino_UNO_R2" | "Arduino_UNO_R3" => entry("arduino_uno", &[("+5v", "v5")]),
        "Arduino_Nano_v2.x" | "Arduino_Nano_v3.x" => {
            entry("arduino_nano", &[("+5v", "v5"), ("3v3", "v3v3")])
        }
        "R_Photo" | "LDR03" | "LDR07" => entry("ldr", &[("#1", "a"), ("#2", "b")]),
        "Buzzer" => Entry {
            note: Some(
                "SimF's active buzzer stands in, which sounds by itself: choose the passive one \
                 if the program makes the tone"
                    .into(),
            ),
            ..entry("buzzer_active", &[("+", "p"), ("-", "n")])
        },
        "SW_DIP_x08" => entry(
            "dip_switch_8",
            &[
                ("#1", "a1"),
                ("#2", "a2"),
                ("#3", "a3"),
                ("#4", "a4"),
                ("#5", "a5"),
                ("#6", "a6"),
                ("#7", "a7"),
                ("#8", "a8"),
                ("#9", "b8"),
                ("#10", "b7"),
                ("#11", "b6"),
                ("#12", "b5"),
                ("#13", "b4"),
                ("#14", "b3"),
                ("#15", "b2"),
                ("#16", "b1"),
            ],
        ),
        "HDSP-4830" | "HDSP-4832" | "HDSP-4836" | "HDSP-4840" | "HDSP-4850" | "HDSP-4830_2"
        | "HDSP-4832_2" | "HDSP-4836_2" | "HDSP-4840_2" | "HDSP-4850_2" => Entry {
            pins: Match::Numbers(vec![
                ("1", "a1"),
                ("2", "a2"),
                ("3", "a3"),
                ("4", "a4"),
                ("5", "a5"),
                ("6", "a6"),
                ("7", "a7"),
                ("8", "a8"),
                ("9", "a9"),
                ("10", "a10"),
                ("11", "k10"),
                ("12", "k9"),
                ("13", "k8"),
                ("14", "k7"),
                ("15", "k6"),
                ("16", "k5"),
                ("17", "k4"),
                ("18", "k3"),
                ("19", "k2"),
                ("20", "k1"),
            ]),
            ..entry("led_bar_10", &[])
        },
        _ if name.starts_with("LED_") && has(&["a", "rk", "gk", "bk"]) => common(
            "anode",
            &[("a", "com"), ("rk", "r"), ("gk", "g"), ("bk", "b")],
        ),
        _ if name.starts_with("LED_") && has(&["k", "ra", "ga", "ba"]) => common(
            "cathode",
            &[("k", "com"), ("ra", "r"), ("ga", "g"), ("ba", "b")],
        ),
        _ if starts(&["WS2812B"]) => entry("ws2812", &[("vss", "gnd")]),
        "DHT11" => entry("dht11", &[("vdd", "vcc")]),
        "DS18B20" | "DS18B20U" | "DS18B20Z" => entry("ds18b20", &[]),
        "TSOP38238" => entry("ir_receiver", &[("vs", "vcc")]),
        // The chip alone: its other supply and its choice of bus are the module's.
        "BME280" | "BMP280" => module(
            &name.to_lowercase(),
            &[
                ("vdd", "vcc"),
                ("vddio", "vcc"),
                ("csb", "vcc"),
                ("sdi", "sda"),
                ("sck", "scl"),
            ],
        ),
        "MPU-6050" => module("mpu6050", &[("vdd", "vcc"), ("vlogic", "vcc")]),
        "DS1307+" | "DS1307N+" | "DS1307Z+" | "DS1307ZN+" => module("ds1307", &[]),
        "DS3231M" | "DS3231MZ" => module("ds3231", &[]),
        "L293D" => entry(
            "l293d",
            &[
                ("en1,2", "en12"),
                ("en3,4", "en34"),
                ("1a", "in1"),
                ("2a", "in2"),
                ("3a", "in3"),
                ("4a", "in4"),
                ("1y", "out1"),
                ("2y", "out2"),
                ("3y", "out3"),
                ("4y", "out4"),
            ],
        ),
        "Pololu_Breakout_A4988" => entry(
            "a4988",
            &[("1a", "a1"), ("1b", "a2"), ("2a", "b1"), ("2b", "b2")],
        ),
        "Motor_DC" | "Motor_DC_ALT" => entry("dc_motor", &[("+", "a"), ("-", "b")]),
        "Stepper_Motor_bipolar" => entry(
            "stepper_bipolar",
            // KiCad names its pin 2 `-`, and no other.
            &[("#1", "a1"), ("-", "a2"), ("#3", "b1"), ("#4", "b2")],
        ),
        "Stepper_Motor_unipolar_6pin" => entry(
            "stepper_unipolar",
            &[
                ("#1", "a"),
                ("#2", "com1"),
                ("-", "c"),
                ("#4", "b"),
                ("#5", "com2"),
                ("#6", "d"),
            ],
        ),
        "Thermistor_NTC" | "Thermistor_NTC_US" => entry("ntc", &[("#1", "a"), ("#2", "b")]),
        _ if name.starts_with("R_Potentiometer") && pins.len() == 3 => entry(
            "potentiometer",
            &[("#1", "a"), ("#2", "wiper"), ("#3", "b")],
        ),
        _ if name.starts_with("Motor_Servo") => {
            entry("servo", &[("pwm", "sig"), ("+", "vcc"), ("-", "gnd")])
        }
        _ if starts(&["ESP32-WROOM-32"]) => {
            let mut e = entry("esp32", &[("sensorvp", "gpio36"), ("sensorvn", "gpio39")]);
            // The module's own names of the pins its flash memory uses (Espressif,
            // ESP32-WROOM-32 datasheet, pin definitions).
            if let Match::Names(pins) = &mut e.pins {
                for (name, pin) in [
                    ("sd2", "gpio9"),
                    ("sd3", "gpio10"),
                    ("cmd", "gpio11"),
                    ("clk", "gpio6"),
                    ("sd0", "gpio7"),
                    ("sd1", "gpio8"),
                ] {
                    pins.push((name.to_string(), pin));
                }
            }
            e
        }
        _ if starts(&["ESP32-C3-WROOM-02", "ESP32-C3-MINI-1"]) => {
            entry("esp32c3", &[("3v3", "vdd")])
        }
        _ if starts(&["ATmega328P-", "ATmega328-"]) => entry("atmega328p", &[]),
        _ if starts(&["ULN2003"]) => entry(
            "uln2003a",
            &[
                ("i1", "in1"),
                ("i2", "in2"),
                ("i3", "in3"),
                ("i4", "in4"),
                ("i5", "in5"),
                ("i6", "in6"),
                ("i7", "in7"),
                ("o1", "out1"),
                ("o2", "out2"),
                ("o3", "out3"),
                ("o4", "out4"),
                ("o5", "out5"),
                ("o6", "out6"),
                ("o7", "out7"),
            ],
        ),
        _ if starts(&["L298"]) => entry("l298n", &[]),
        _ if starts(&["PCF8574"]) && !starts(&["PCF8574A"]) => {
            entry("pcf8574", &[("vdd", "vcc"), ("vss", "gnd")])
        }
        _ if starts(&["LM35-", "LM35D", "LM35C"]) || name == "LM35" => {
            entry("lm35", &[("+vs", "vs"), ("vout", "out")])
        }
        _ if starts(&["LM741", "UA741", "uA741"]) => entry(
            "ua741",
            &[
                ("+", "inp"),
                ("-", "inn"),
                ("v+", "vcc"),
                ("v-", "vee"),
                ("#6", "out"),
            ],
        ),
        "PC817" => entry(
            "pc817",
            &[("#1", "a"), ("#2", "k"), ("#3", "e"), ("#4", "c")],
        ),
        "L7805" | "LM7805_TO220" => entry("lm7805", &[("vi", "in"), ("vo", "out")]),
        "AMS1117-3.3" => entry("ams1117_33", &[("vi", "in"), ("vo", "out")]),
        _ if name == "LM317" || starts(&["LM317_"]) => {
            entry("lm317", &[("vi", "in"), ("vo", "out")])
        }
        _ if starts(&["LM393", "LM339"]) => entry(
            &name[..5].to_lowercase(),
            &[
                ("+", "inp"),
                ("-", "inn"),
                ("v+", "vcc"),
                ("v-", "vee"),
                ("#1", "out"),
                ("#2", "out"),
                ("#7", "out"),
                ("#13", "out"),
                ("#14", "out"),
            ],
        ),
        _ if starts(&["LM358"]) => entry(
            "lm358",
            &[
                ("+", "inp"),
                ("-", "inn"),
                ("v+", "vcc"),
                ("v-", "vee"),
                ("#1", "out"),
                ("#7", "out"),
            ],
        ),
        _ if starts(&[
            "NE555", "SE555", "NA555", "LM555", "TLC555", "LMC555", "ICM7555",
        ]) =>
        {
            let mut e = package("timer555");
            if starts(&["TLC", "LMC", "ICM"]) {
                e.note = Some("SimF's bipolar 555 stands in".into());
            }
            e
        }
        _ if has(&["trig", "echo", "vcc", "gnd"]) => entry("hc_sr04", &[]),
        _ if has(&["a", "b", "c", "d", "e", "f", "g"]) && library == "Display_Character" => {
            display(&names)?
        }
        _ if has(&["rs", "vss", "vdd", "vo"]) && (has(&["db4"]) || has(&["d4"])) => {
            let component = if name.contains("1602") || name == "LCD-016N002L" {
                "lcd_16x2"
            } else if name.contains("2004") || name.contains("204") {
                "lcd_20x4"
            } else {
                return None;
            };
            entry(
                component,
                &[
                    ("db0", "d0"),
                    ("db1", "d1"),
                    ("db2", "d2"),
                    ("db3", "d3"),
                    ("db4", "d4"),
                    ("db5", "d5"),
                    ("db6", "d6"),
                    ("db7", "d7"),
                    ("r/w", "rw"),
                    ("a/vee", "a"),
                    ("leda", "a"),
                    ("ledk", "k"),
                    ("led+", "a"),
                    ("led-", "k"),
                ],
            )
        }
        _ => return None,
    };
    Some(found)
}

/// A light of three colours, by what they share.
fn common(shared: &str, pins: &[(&str, &'static str)]) -> Entry {
    Entry {
        parameters: vec![("common", shared.into())],
        ..entry("rgb_led", pins)
    }
}

/// A chip whose part in SimF is the module that has it.
fn module(component: &str, pins: &[(&str, &'static str)]) -> Entry {
    Entry {
        note: Some(
            "SimF's part is the module, with what it has beside the chip (such as its pull-up \
             resistors)"
                .into(),
        ),
        ..entry(component, pins)
    }
}

/// A display of seven segments, by the names of its common pins.
fn display(names: &[String]) -> Option<Entry> {
    let any = |w: &str| names.iter().any(|n| n == w);
    let mut e = if any("ca") || any("cc") {
        entry(
            "seven_segment",
            &[("ca", "com"), ("cc", "com"), ("dpx", "dp")],
        )
    } else if any("ca4") || any("cc4") {
        entry(
            "seven_segment_4",
            &[
                ("ca1", "com1"),
                ("ca2", "com2"),
                ("ca3", "com3"),
                ("ca4", "com4"),
                ("cc1", "com1"),
                ("cc2", "com2"),
                ("cc3", "com3"),
                ("cc4", "com4"),
                ("dpx", "dp"),
            ],
        )
    } else {
        return None;
    };
    let anode = names.iter().any(|n| n.starts_with("ca"));
    e.parameters
        .push(("common", if anode { "anode" } else { "cathode" }.into()));
    Some(e)
}

/// The pin of a component (whose pins are `own`) for KiCad's pin, by name.
pub(crate) fn by_name(
    pairs: &[(String, &'static str)],
    own: &[String],
    (number, name): Pin,
) -> Option<String> {
    if nameless(number, name) {
        let wanted = format!("#{number}");
        return pairs
            .iter()
            .find(|(n, _)| *n == wanted)
            .map(|(_, p)| p.to_string());
    }
    let whole = clean(name);
    // `SDA/A4`, `~{RESET}/PC6`: any of its names.
    let words = std::iter::once(whole.as_str()).chain(whole.split('/'));
    for word in words.filter(|w| !w.is_empty()) {
        if let Some((_, pin)) = pairs.iter().find(|(n, _)| n == word) {
            return Some(pin.to_string());
        }
        let io = word.strip_prefix("io").map(|n| format!("gpio{n}"));
        let same = |p: &&String| {
            let own = p.to_lowercase().replace('_', "");
            own == word || Some(own) == io
        };
        if let Some(pin) = own.iter().find(same) {
            return Some(pin.clone());
        }
    }
    None
}

/// The pin of `entry`'s component (whose pins are `own`) for KiCad's.
pub(crate) fn pin_of(entry: &Entry, own: &[String], (number, name): Pin) -> Option<String> {
    let pairs = match &entry.pins {
        Match::Names(pairs) => pairs,
        Match::Numbers(pairs) => {
            let found = pairs.iter().find(|(n, _)| *n == number);
            return found.map(|(_, pin)| pin.to_string());
        }
        Match::Package => {
            let to = own.get(number.parse::<usize>().ok()?.checked_sub(1)?)?;
            // Another package of the same chip numbers its pins in another way.
            let supply = |n: &str| matches!(n, "gnd" | "vcc" | "vdd" | "vss");
            let name = clean(name);
            let right = (!supply(&name) && !supply(to))
                || matches!(
                    (name.as_str(), to.as_str()),
                    ("gnd" | "vss", "gnd") | ("vcc" | "vdd", "vcc")
                );
            return right.then(|| to.clone());
        }
    };
    by_name(pairs, own, (number, name))
}

/// Whether a component is one of several in its package.
pub(crate) fn is_one_of_several(component: &str) -> bool {
    matches!(component, "lm358" | "lm393" | "lm339")
}

/// SimF's diode or transistor of this name (`1N4148W`, `BC547B`), and its parameters.
pub(crate) fn semiconductor(name: &str) -> Option<(&'static str, Vec<(String, String)>)> {
    let name = name.trim().to_ascii_uppercase();
    let known = [
        "1n4007", "1n4148", "1n5819", "bc547", "bc557", "2n2222", "2n3904", "2n3906", "tip120",
        "2n7000", "irlz44n", "irf540n",
    ];
    let same = |own: &&str| {
        let rest = name.strip_prefix(own.to_ascii_uppercase().as_str());
        rest.is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_digit()))
    };
    if let Some(own) = known.into_iter().find(same) {
        return Some((own, Vec::new()));
    }
    // Vishay, "1N4728A to 1N4761A", document 85816, p. 2: the voltages, in the numbers' order.
    let volts = [
        "3.3", "3.6", "3.9", "4.3", "4.7", "5.1", "5.6", "6.2", "6.8", "7.5", "8.2", "9.1", "10",
        "11", "12", "13", "15", "16", "18", "20", "22", "24",
    ];
    let number: usize = name
        .strip_prefix("1N")?
        .trim_end_matches('A')
        .parse()
        .ok()?;
    let v = volts.get(number.checked_sub(4728)?)?;
    Some(("zener", vec![("voltage".into(), v.to_string())]))
}

/// Whether a component is a board or a module: it has fewer pins than the real one, and what
/// it does not have is no fault of the circuit.
pub(crate) fn is_board(component: &str) -> bool {
    ["arduino_", "esp32", "atmega"]
        .iter()
        .any(|b| component.starts_with(b))
        || ["ds1307", "ds3231", "mpu6050"].contains(&component)
}

/// Whether a symbol is something with no electrical part of its own in a simulation.
pub(crate) fn is_connector(id: &str, reference: &str) -> bool {
    let (library, name) = id.split_once(':').unwrap_or(("", id));
    let letters: String = reference
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    library.starts_with("Connector")
        || library.starts_with("Mechanical")
        || name.starts_with("TestPoint")
        || name.starts_with("MountingHole")
        || name.starts_with("Fiducial")
        || name.starts_with("CONN_")
        || matches!(letters.as_str(), "J" | "TP" | "MH" | "FID" | "H" | "CN")
}

/// Whether the name of a net is a ground's. A label is one only by a known name: `GND_SENSE`
/// is a signal.
pub(crate) fn is_ground(name: &NetName) -> bool {
    let text = name.text().to_ascii_uppercase();
    let known = [
        "0", "GND", "AGND", "DGND", "PGND", "SGND", "GNDA", "GNDD", "GNDPWR", "GNDREF", "GNDS",
        "EARTH",
    ];
    known.contains(&text.as_str())
        || name.is_supply() && (text.contains("GND") || text.starts_with("EARTH"))
}

/// The pins that SimF's own parts feed from the computer's USB: no source is needed there.
const FEEDS: [(&str, &str); 9] = [
    ("arduino_uno", "v5"),
    ("arduino_nano", "v5"),
    ("arduino_nano", "v3v3"),
    ("arduino_mega", "v5"),
    ("arduino_mega", "v3v3"),
    ("esp32_devkit_v1", "vin"),
    ("esp32_devkit_v1", "v3v3"),
    ("esp32c3_devkit", "v5"),
    ("esp32c3_devkit", "v3v3"),
];

pub(crate) fn feeds(component: &str, pin: &str) -> bool {
    FEEDS.contains(&(component, pin))
}

/// The colour of an LED, from any word of its symbol or its value.
pub(crate) fn colour(text: &str) -> Option<&'static str> {
    let text = text.to_ascii_lowercase();
    let mut words = text.split(|c: char| !c.is_alphabetic());
    // (`infrared` is no red.)
    words.find_map(|word| {
        ["red", "green", "yellow", "blue", "white"]
            .into_iter()
            .find(|c| *c == word)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logic_chips_are_found_in_any_family() {
        assert_eq!(logic("74HC00"), Some(("74hc00".into(), true)));
        assert_eq!(logic("SN74HC595N"), Some(("74hc595".into(), true)));
        assert_eq!(logic("74LS138"), Some(("74hc138".into(), false)));
        for name in ["LM358", "BC547", "1N4748", "74xGxx", "74HC", "RES274K"] {
            assert_eq!(logic(name), None, "{name}");
        }
    }

    #[test]
    fn pins_are_matched_by_any_of_their_names() {
        let own: Vec<String> = ["a4", "reset", "pc6", "gpio21", "en_a", "gnd"]
            .map(String::from)
            .to_vec();
        let of = |number: &str, name: &str| by_name(&[("#6".into(), "out")], &own, (number, name));
        assert_eq!(of("9", "SDA/A4").as_deref(), Some("a4"));
        assert_eq!(of("3", "~{RESET}").as_deref(), Some("reset"));
        assert_eq!(of("1", "~{MCLR}/PC6").as_deref(), Some("pc6"));
        assert_eq!(of("33", "IO21").as_deref(), Some("gpio21"));
        assert_eq!(of("6", "EnA").as_deref(), Some("en_a"));
        assert_eq!(of("6", "~").as_deref(), Some("out"));
        // Never by number alone when the pin has a name, and never by a likeness.
        assert_eq!(of("6", "NC"), None);
        assert_eq!(of("7", ""), None);
        assert_eq!(of("5", "GND2"), None);
    }

    #[test]
    fn a_switch_s_common_contact_is_kicad_s_b() {
        let e = component("Switch:SW_SPDT", "", &[("1", "A"), ("2", "B"), ("3", "C")]).unwrap();
        let Match::Names(pairs) = e.pins else {
            panic!()
        };
        let own: Vec<String> = ["a", "com", "b"].map(String::from).to_vec();
        assert_eq!(by_name(&pairs, &own, ("2", "B")).as_deref(), Some("com"));
        assert_eq!(by_name(&pairs, &own, ("3", "C")).as_deref(), Some("b"));
    }
}
