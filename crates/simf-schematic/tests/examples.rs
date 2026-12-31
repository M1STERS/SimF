//! The example schematics in `examples/schematics`: each reads, is written back to the
//! same bytes, and gives its netlist; those without a chip simulate.

use std::path::{Path, PathBuf};

use simf_netlist::{ParseOptions, simulate};
use simf_schematic::{Catalog, Schematic, generate, parse, relative_paths};

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics")
}

fn read(name: &str) -> (Schematic, String) {
    let text = std::fs::read_to_string(examples().join(name)).unwrap();
    let schematic = Schematic::parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
    (schematic, text)
}

#[test]
fn every_example_is_written_as_simf_writes_it() {
    let mut count = 0;
    for entry in std::fs::read_dir(examples()).unwrap() {
        let path = entry.unwrap().path();
        if !simf_schematic::is_schematic(&path) {
            continue;
        }
        count += 1;
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (schematic, text) = read(&name);
        // Compared without carriage returns: a checkout on Windows may add them.
        assert_eq!(
            schematic.to_file_text(),
            text.replace("\r\n", "\n"),
            "{name}"
        );
        let catalog = Catalog::for_folder(&examples(), &[]);
        generate(&schematic, &catalog, &name).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
    assert_eq!(count, 27);
}

#[test]
fn the_rc_filter_settles_at_its_input() {
    let (schematic, _) = read("rc_filter.simf");
    let catalog = Catalog::for_folder(&examples(), &[]);
    let parsed = parse(
        &schematic,
        &catalog,
        &examples(),
        "rc",
        &ParseOptions::default(),
    )
    .unwrap();
    assert!(
        parsed.generated.warnings.is_empty(),
        "{:?}",
        parsed.generated.warnings
    );
    let run = simulate(&parsed.netlist).unwrap();
    let out = run.runs[0].datasets[0].signal("V(out)").unwrap();
    // Five time constants: within 1 % of the 1 V step.
    let last = *out.values.last().unwrap();
    assert!((last - 1.0).abs() < 0.01, "{last}");
}

#[test]
fn the_divider_gives_the_arithmetic_value() {
    let (schematic, _) = read("divider_pot.simf");
    let catalog = Catalog::for_folder(&examples(), &[]);
    let parsed = parse(
        &schematic,
        &catalog,
        &examples(),
        "d",
        &ParseOptions::default(),
    )
    .unwrap();
    let run = simulate(&parsed.netlist).unwrap();
    let v = run.runs[0].datasets[0].signal("V(out)").unwrap().values[0];
    // 5 V over 1k + 10k; the wiper a quarter of the way up the track from ground.
    let expected = 5.0 * 10e3 / 11e3 * 0.25;
    assert!((v - expected).abs() < 1e-6, "{v} vs {expected}");
}

#[test]
fn the_chip_example_names_its_sketch_relative_to_its_folder() {
    let (schematic, _) = read("pot_led.simf");
    let catalog = Catalog::for_folder(&examples(), &[]);
    let g = generate(&schematic, &catalog, "pot_led.simf").unwrap();
    let chip = g.text.lines().find(|l| l.starts_with("XU1 ")).unwrap();
    assert!(
        chip.contains(" atmega328p firmware=\"pot_led/pot_led.ino\" lfuse=\"0xDF\""),
        "{chip}"
    );
    // D9 (PB1) drives R1, A0 (PC0) is the wiper's net.
    let nodes: Vec<&str> = chip.split_whitespace().skip(1).take(28).collect();
    let r1 = g.text.lines().find(|l| l.starts_with("R1 ")).unwrap();
    assert_eq!(r1.split_whitespace().nth(1), Some(nodes[14]), "{r1}");
    let pot = g.text.lines().find(|l| l.starts_with("XPOT ")).unwrap();
    assert_eq!(pot.split_whitespace().nth(2), Some(nodes[22]), "{pot}");
    assert_eq!(
        (nodes[6], nodes[7], nodes[19], nodes[21]),
        ("vcc", "0", "vcc", "0"),
        "{chip}"
    );
    assert_eq!(
        relative_paths(&schematic, &catalog, &examples()),
        ["pot_led/pot_led.ino"]
    );
}

#[test]
fn the_uno_example_wires_its_header_pins() {
    let (schematic, _) = read("uno_pot_led.simf");
    let catalog = Catalog::for_folder(&examples(), &[]);
    let g = generate(&schematic, &catalog, "uno_pot_led.simf").unwrap();
    let uno = g.text.lines().find(|l| l.starts_with("XUNO ")).unwrap();
    let nodes: Vec<&str> = uno.split_whitespace().skip(1).take(24).collect();
    // D9 drives R1 into the LED, A0 is the wiper's net, 5V feeds the track, GND is ground.
    assert_eq!(
        (nodes[9], nodes[14], nodes[20], nodes[21]),
        ("d9", "a0", "vusb", "0"),
        "{uno}"
    );
    assert!(
        uno.ends_with(" arduino_uno firmware=\"pot_led/pot_led.ino\" lfuse=\"0xDF\""),
        "{uno}"
    );
    let lines: Vec<&str> = g.text.lines().collect();
    assert!(lines.contains(&"R1 d9 anode 220"), "{}", g.text);
    assert!(lines.contains(&"XLED anode 0 led"), "{}", g.text);
    assert!(
        lines.contains(&"XPOT vusb a0 0 potentiometer position=0.5 r=10k"),
        "{}",
        g.text
    );
}

#[test]
fn the_nano_and_mega_examples_wire_their_header_pins() {
    let line = |file: &str, part: &str| -> Vec<String> {
        let (schematic, _) = read(file);
        let catalog = Catalog::for_folder(&examples(), &[]);
        let g = generate(&schematic, &catalog, file).unwrap();
        let line = g.text.lines().find(|l| l.starts_with(&format!("{part} ")));
        let words = line.unwrap_or_else(|| panic!("no {part} in {}", g.text));
        words.split_whitespace().map(str::to_string).collect()
    };
    // The boards' pins in the order of their files: D0 to D13, A0 to A7, 5V, 3V3, GND.
    let nano = line("nano_knob.simf", "XNANO");
    assert_eq!((&*nano[1 + 3], &*nano[1 + 21]), ("d3", "a7"), "{nano:?}");
    assert_eq!((&*nano[1 + 22], &*nano[1 + 24]), ("vusb", "0"), "{nano:?}");
    assert_eq!(line("nano_knob.simf", "XLED")[1..3], ["anode", "0"]);
    // D0 to D53, A0 to A15, 5V, 3V3, GND: D18 is TX1, wired to the Uno's D0.
    let mega = line("mega_uno.simf", "XMEGA");
    let uno = line("mega_uno.simf", "XUNO");
    assert_eq!(
        (&*mega[1 + 18], &*uno[1]),
        ("tx1", "tx1"),
        "{mega:?} {uno:?}"
    );
    assert_eq!((&*mega[1 + 44], &*mega[1 + 69]), ("d44", "a15"), "{mega:?}");
    assert_eq!((&*mega[1 + 70], &*mega[1 + 72]), ("vusb", "0"), "{mega:?}");
    assert_eq!(uno[1 + 9], "d9", "{uno:?}");
    assert_eq!(line("mega_uno.simf", "R1")[1..3], ["d44", "anode1"]);
    assert_eq!(line("mega_uno.simf", "XLED1")[1..3], ["anode1", "0"]);
    assert_eq!(line("mega_uno.simf", "XLED2")[1..3], ["anode2", "0"]);
    assert_eq!(line("mega_uno.simf", "XPOT")[1..4], ["vusb", "a15", "0"]);
}

#[test]
fn the_esp32_example_wires_its_header_pins() {
    let (schematic, _) = read("esp32_knob.simf");
    let catalog = Catalog::for_folder(&examples(), &[]);
    let g = generate(&schematic, &catalog, "esp32_knob.simf").unwrap();
    let words = |start: &str| -> Vec<&str> {
        let line = g.text.lines().find(|l| l.starts_with(start));
        let words = line.unwrap_or_else(|| panic!("no {start} in {}", g.text));
        words.split_whitespace().collect()
    };
    // In the order of the board's file, down one side and up the other: EN, VP, VN, D34...
    // D26 is the ninth pin; GND the fourteenth; 3V3 the last of the 29.
    let board = words("XESP");
    let pot = words("XPOT");
    assert_eq!(board[14], "0", "{board:?}");
    assert_eq!(&pot[1..4], [board[29], board[4], "0"], "{board:?} {pot:?}");
    assert_eq!(words("R1")[1], board[9], "{board:?}");
}
