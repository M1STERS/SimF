//! The components shipped with SimF: every file of `library/components` is built into
//! the program, and loads.

use std::path::{Path, PathBuf};

use simf_components::{Library, Origin, SHIPPED};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/components")
}

#[test]
fn every_file_of_the_library_folder_is_built_in() {
    let mut files: Vec<String> = std::fs::read_dir(folder())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".toml"))
        .collect();
    files.sort();
    let mut shipped: Vec<&str> = SHIPPED.iter().map(|s| s.file).collect();
    shipped.sort_unstable();
    assert_eq!(
        shipped, files,
        "list every file of library/components in SHIPPED"
    );
    for file in SHIPPED {
        let text = std::fs::read_to_string(folder().join(file.file)).unwrap();
        assert_eq!(file.text, text, "{} is built in as it is", file.file);
    }
}

#[test]
fn every_shipped_component_loads_and_describes_itself() {
    let (components, errors) = Library::new(Vec::new()).list();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(components.len(), SHIPPED.len());
    for component in &components {
        assert_eq!(component.origin, Origin::Shipped);
        assert!(!component.description.is_empty(), "{}", component.name);
        for parameter in &component.parameters {
            assert!(
                parameter.description.is_some(),
                "{}: `{}` has no description",
                component.name,
                parameter.name
            );
        }
    }
}

#[test]
fn the_meters_are_instruments() {
    use simf_components::{InstrumentKind, Meter, MeterMode};
    let library = Library::new(Vec::new());
    for (name, voltmeter, mode) in [
        ("dc_voltmeter", true, MeterMode::Dc),
        ("ac_voltmeter", true, MeterMode::Ac),
        ("dc_ammeter", false, MeterMode::Dc),
        ("ac_ammeter", false, MeterMode::Ac),
    ] {
        let def = library.load(name).unwrap_or_else(|| panic!("{name}"));
        let def = def.as_ref().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(def.category, "Instruments", "{name}");
        let instrument = def.instrument.as_ref().unwrap_or_else(|| panic!("{name}"));
        let meter = Meter {
            mode,
            window: "window".into(),
        };
        let expected = if voltmeter {
            InstrumentKind::Voltmeter {
                plus: "p".into(),
                minus: "n".into(),
                meter,
            }
        } else {
            InstrumentKind::Ammeter {
                sense: "sense".into(),
                meter,
            }
        };
        assert_eq!(instrument.kind, expected, "{name}");
        let window = def.parameter("window").unwrap();
        assert_eq!(window.default.as_ref().unwrap().text, "100m", "{name}");
        assert_eq!(window.max, Some(10.0), "{name}");
        let rin = def.parameter("rin").unwrap();
        assert_eq!(rin.default.as_ref().unwrap().text, "0", "{name}");
    }
}

#[test]
fn the_oscilloscope_is_an_instrument_that_puts_nothing_in_the_circuit() {
    use simf_components::InstrumentKind;
    let library = Library::new(Vec::new());
    let def = library.load("oscilloscope").expect("shipped");
    let def = def.as_ref().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(def.category, "Instruments");
    assert_eq!(def.title, "Oscilloscope");
    assert!(def.parts.is_empty(), "an ideal scope has no parts");
    assert!(
        def.parameters.is_empty(),
        "its knobs are settings, not parameters"
    );
    let instrument = def.instrument.as_ref().expect("an instrument");
    assert_eq!(
        instrument.kind,
        InstrumentKind::Oscilloscope {
            channels: vec!["a".into(), "b".into(), "c".into(), "d".into()],
        }
    );
    assert_eq!(instrument.meter(), None);
}

#[test]
fn the_signal_generator_is_an_instrument_set_as_a_bench_generator_is() {
    use simf_components::{Control, InstrumentKind, ParameterKind};
    let library = Library::new(Vec::new());
    let def = library.load("signal_generator").expect("shipped");
    let def = def.as_ref().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(def.category, "Instruments");
    assert_eq!(def.title, "Signal generator");
    assert_eq!(def.pins, ["p", "n"]);
    let instrument = def.instrument.as_ref().expect("an instrument");
    assert_eq!(
        instrument.kind,
        InstrumentKind::Generator {
            source: "out".into(),
            output: "output".into(),
        }
    );
    // Each parameter: its default and its range, as a bench generator's.
    for (name, default, min, max) in [
        ("frequency", "1k", Some(1e-3), Some(10e6)),
        ("amplitude", "1", Some(0.0), Some(20.0)),
        ("offset", "0", Some(-10.0), Some(10.0)),
        ("duty", "50", Some(1.0), Some(99.0)),
        ("symmetry", "50", Some(0.0), Some(100.0)),
        ("rise", "10n", Some(0.0), Some(1e-3)),
        ("rout", "0", Some(0.0), None),
        ("output", "1", Some(0.0), Some(1.0)),
    ] {
        let p = def.parameter(name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(p.default.as_ref().unwrap().text, default, "{name}");
        assert_eq!((p.min, p.max), (min, max), "{name}");
        assert_eq!(p.live, name == "output", "{name}");
    }
    let shape = def.parameter("shape").unwrap();
    assert_eq!(shape.kind, ParameterKind::Text);
    assert_eq!(shape.default.as_ref().unwrap().text, "sine");
    assert_eq!(
        def.parameter("output").unwrap().control,
        Some(Control::Toggle)
    );
    let names: Vec<(&str, &str)> = def
        .parts
        .iter()
        .map(|p| (p.name.as_str(), p.kind.description()))
        .collect();
    assert_eq!(
        names,
        [("out", "a function generator"), ("relay", "a switch")]
    );
}

#[test]
fn every_shipped_component_names_its_new_parts() {
    let library = Library::new(Vec::new());
    let (components, _) = library.list();
    for component in &components {
        let expected = match component.name.as_str() {
            n if n.starts_with("74hc") => "U",
            "timer555" | "lm358" | "ua741" | "atmega328p" | "atmega2560" | "esp32" | "esp32c3" => {
                "U"
            }
            "arduino_uno" => "Uno",
            "arduino_nano" => "Nano",
            "arduino_mega" => "Mega",
            "esp32c3_devkit" | "esp32_devkit_v1" => "DevKit",
            "dc_voltmeter" | "ac_voltmeter" => "VM",
            "dc_ammeter" | "ac_ammeter" => "AM",
            "oscilloscope" => "Scope",
            "signal_generator" => "Gen",
            "led" => "LED",
            "ws2812" | "ws2812_strip_8" | "ws2812_ring_16" | "ws2812_matrix_8x8" => "LED",
            "oled_128x64" => "OLED",
            "potentiometer" => "POT",
            "push_button" | "toggle_switch" | "slide_switch" => "SW",
            "keypad_4x4" | "keypad_4x3" => "KEY",
            "2n2222" => "Q",
            "dht11" | "dht22" | "ds18b20" | "bmp280" | "bme280" | "mpu6050" | "hx711"
            | "ina219" | "ds1307" | "ds3231" => "U",
            "load_cell" => "CELL",
            "lm35" | "sharp_ir" | "opamp" | "lm358_simple" | "lm741_simple" | "adc0808"
            | "l298n" | "uln2003a" | "pcf8574" => "U",
            "l298n_module" | "uln2003_module" => "DRV",
            "hc_sr04" => "US",
            "level_converter" => "LC",
            "lcd_16x2" | "lcd_20x4" | "lcd_16x2_i2c" | "lcd_20x4_i2c" => "LCD",
            "dc_motor" | "stepper_bipolar" | "stepper_unipolar" | "stepper_28byj48" => "M",
            "servo" | "sg90" => "SV",
            "seven_segment" | "seven_segment_4" => "DS",
            "relay" => "RL",
            "ntc" => "NTC",
            "ldr" => "LDR",
            "max7219_matrix" | "rgb_led" => "LED",
            "tm1637_display" => "DS",
            "ir_receiver" => "IR",
            "pir_sensor" => "PIR",
            "joystick" => "JOY",
            "rotary_encoder" => "ENC",
            "dip_switch_8" => "SW",
            "led_bar_10" => "BAR",
            "buzzer_active" | "buzzer_passive" => "BZ",
            "relay_module" => "RL",
            "a4988" => "DRV",
            "l293d" | "flame_sensor" | "sound_sensor" | "obstacle_sensor" | "line_sensor"
            | "soil_sensor" => "U",
            "1n4007" | "1n4148" | "1n5819" | "zener" => "D",
            "bc547" | "bc557" | "2n3904" | "2n3906" | "tip120" | "2n7000" | "irlz44n"
            | "irf540n" => "Q",
            "pc817" | "lm7805" | "ams1117_33" | "lm317" | "lm393" | "lm339" => "U",
            other => panic!("no prefix chosen for `{other}`: add it here"),
        };
        assert_eq!(component.prefix, expected, "{}", component.name);
    }
}
