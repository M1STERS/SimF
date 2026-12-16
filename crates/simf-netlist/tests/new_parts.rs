//! The parts added for the schematic editor: the LED, the push button, the toggle switch
//! and the Arduino Uno board, from the components shipped with SimF.

use std::path::{Path, PathBuf};

use simf_core::Dataset;
use simf_netlist::{ParseOptions, RunSettings, parse, parse_file, parse_with, prepare, simulate};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A fresh folder with the hex files `hex` copied from `tests/sketches/<case>/`.
fn folder(test: &str, hex: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-new-parts-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (case, file) in hex {
        std::fs::copy(
            repository().join("tests/sketches").join(case).join(file),
            dir.join(file),
        )
        .unwrap();
    }
    dir
}

fn op(netlist: &str, signal: &str) -> f64 {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    let simulation = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    simulation.runs[0].datasets[0]
        .signal(signal)
        .unwrap_or_else(|| panic!("no {signal}"))
        .values[0]
}

/// The LED's forward voltage at each current read from Fig. 5 of Vishay's TLHR5400
/// datasheet (document 83012, rev. 2.7), within the tolerance fixed before the fit:
/// 2 % of the reading, at least 20 mV.
#[test]
fn the_led_follows_its_datasheet_curve() {
    let readings = [
        (0.1e-3, 1.49),
        (1e-3, 1.58),
        (2e-3, 1.60),
        (5e-3, 1.69),
        (10e-3, 1.79),
        (20e-3, 1.92),
        (30e-3, 2.00),
        (50e-3, 2.2),
    ];
    for (current, read) in readings {
        let v = op(&format!("led\nI1 0 a {current}\nX1 a 0 led\n.op\n"), "V(a)");
        let tolerance = f64::max(0.02 * read, 0.020);
        assert!(
            (v - read).abs() <= tolerance,
            "at {current} A: {v} V, read {read} V (±{tolerance})"
        );
    }
    // Backwards it passes only its saturation current, far past the datasheet's VR of
    // 6 V: no breakdown is modeled.
    let reverse = op("led\nV1 a 0 -20\nX1 a 0 led\n.op\n", "I(V1)").abs();
    assert!(reverse < 1e-9, "{reverse}");
}

/// A button and a switch: open, they pass `roff`'s current; closed, `ron`'s.
#[test]
fn buttons_and_switches_open_and_close() {
    let divider = |part: &str| format!("x\nV1 a 0 5\nX1 a b {part}\nR1 b 0 1k\n.op\n");
    let closed = 5.0 * 1e3 / (1e3 + 0.1);
    let open = 5.0 * 1e3 / (1e3 + 1e12);
    for (part, expected) in [
        ("push_button", open),
        ("push_button pressed=0", open),
        ("push_button pressed=1", closed),
        ("toggle_switch", open),
        ("toggle_switch on=1", closed),
        ("toggle_switch on=1 ron=1", 5.0 * 1e3 / 1001.0),
    ] {
        let v = op(&divider(part), "V(b)");
        assert!(
            (v - expected).abs() <= 1e-9 * expected.max(1e-9),
            "{part}: {v}, expected {expected}"
        );
    }
}

/// Pressed and released during a run, the button's contact follows at once.
#[test]
fn a_button_is_pressed_and_released_during_a_run() {
    let dir = folder("button", &[]);
    for (part, name) in [("push_button", "x1.pressed"), ("toggle_switch", "x1.on")] {
        let text = format!("x\nV1 a 0 5\nX1 a b {part}\nR1 b 0 1k\n.tran 0 3m\n");
        let options = ParseOptions {
            live: vec![name.to_string()],
            ..ParseOptions::default()
        };
        let netlist = parse_with(&text, &dir, &options).unwrap();
        let live = netlist.live_parameter(name).unwrap();
        let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
        let mut run = sim.begin_transient(&netlist.transient().unwrap()).unwrap();
        let mut points = run.take_points();
        let mut changes = Vec::new();
        for (until, value) in [(1e-3, 1.0), (2e-3, 0.0)] {
            sim.advance(&mut run, until).unwrap();
            append(&mut points, run.take_points());
            changes.push(run.time());
            live.set(&mut sim, &mut run, value).unwrap();
        }
        sim.advance(&mut run, 1.0).unwrap();
        append(&mut points, run.take_points());
        let t = &points.axis.as_ref().unwrap().values;
        let vb = &points.signal("V(b)").unwrap().values;
        for (&time, &v) in t.iter().zip(vb) {
            let closed = time > changes[0] && time <= changes[1];
            if closed {
                assert!(
                    (v - 5.0 * 1e3 / 1000.1).abs() < 1e-9,
                    "{part} at {time}: {v}"
                );
            } else {
                assert!(v.abs() < 1e-6, "{part} at {time}: {v}");
            }
        }
        // A value outside 0..1 is refused.
        assert!(live.set(&mut sim, &mut run, 2.0).is_err());
    }
}

fn append(into: &mut Dataset, more: Dataset) {
    into.axis
        .as_mut()
        .unwrap()
        .values
        .extend(more.axis.unwrap().values);
    for (signal, other) in into.signals.iter_mut().zip(more.signals) {
        signal.values.extend(other.values);
    }
}

/// The Uno's header pins on nets named after the chip's port pins, as in the netlist of
/// the bare chip.
const UNO_PINS: &str = "pd0 pd1 pd2 pd3 pd4 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 \
                        pc0 pc1 pc2 pc3 pc4 pc5 vcc 0 aref pc6";

/// What the Uno is made of, written out: the USB supply, the reset pull-up and the chip,
/// its crystal pins on their own nodes.
const BARE_CHIP: &str = "VUSB vcc 0 5\n\
     RPULLUP pc6 vcc 10k\n\
     X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc 0 xtal1 xtal2 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 \
     vcc aref 0 pc0 pc1 pc2 pc3 pc4 pc5 atmega328p";

/// Every node voltage the two runs share, and their time points, bit for bit.
fn assert_same_bits(uno: &Dataset, bare: &Dataset) {
    let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(
        bits(&uno.axis.as_ref().unwrap().values),
        bits(&bare.axis.as_ref().unwrap().values),
        "time points"
    );
    let mut compared = 0;
    for signal in &bare.signals {
        if !signal.name.starts_with("V(") || signal.name.contains("xtal") {
            continue;
        }
        let other = uno
            .signal(&signal.name)
            .unwrap_or_else(|| panic!("the Uno's run has no {}", signal.name));
        assert_eq!(bits(&other.values), bits(&signal.values), "{}", signal.name);
        compared += 1;
    }
    // Every header net but ground (node 0, which has no voltage of its own).
    assert_eq!(compared, 23, "voltages compared");
}

fn run_both(test: &str, case: &str, hex: &str, rest: &str) -> (Dataset, Dataset) {
    let dir = folder(test, &[(case, hex)]);
    std::fs::write(
        dir.join("uno.cir"),
        format!("uno\nXU {UNO_PINS} arduino_uno firmware={hex} lfuse=0xC0\n{rest}"),
    )
    .unwrap();
    std::fs::write(
        dir.join("bare.cir"),
        format!("bare\n{BARE_CHIP} firmware={hex} lfuse=0xC0\n{rest}"),
    )
    .unwrap();
    let mut out = Vec::new();
    for file in ["uno.cir", "bare.cir"] {
        let netlist = parse_file(dir.join(file)).unwrap_or_else(|e| panic!("{e}"));
        let simulation = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
        out.push(simulation.runs[0].datasets[0].clone());
    }
    let bare = out.pop().unwrap();
    (out.pop().unwrap(), bare)
}

/// The Uno running fade is the bare chip running it, bit for bit: PWM on D5, D6, D9.
#[test]
fn the_uno_runs_as_its_chip_does() {
    let (uno, bare) = run_both(
        "fade",
        "fade",
        "fade.hex",
        "R5 pd5 0 10k\nR6 pd6 0 10k\nR9 pb1 0 10k\n.tran 0 3m\n",
    );
    assert_same_bits(&uno, &bare);
    // The chip ran: D9 (PB1) switched.
    let d9 = &uno.signal("V(pb1)").unwrap().values;
    assert!(d9.iter().any(|&v| v > 4.5) && d9.iter().any(|&v| v < 0.5));
    // RESET is held at 5 V by the pull-up.
    let reset = &uno.signal("V(pc6)").unwrap().values;
    assert!(reset.iter().all(|&v| (v - 5.0).abs() < 1e-3));
}

/// A0 to A3 reach the ADC through the Uno's header: the program prints what it reads on
/// D1 (TX), the same bits as the bare chip with the same voltages on PC0 to PC3.
#[test]
fn the_uno_reads_its_analog_pins() {
    let (uno, bare) = run_both(
        "analog",
        "analog",
        "analog.hex",
        "VA0 pc0 0 1.6\nVA1 pc1 0 0.9\nVA2 pc2 0 4.5\nVA3 pc3 0 2.9\nRTX pd1 0 100k\n\
         .tran 0 6m\n",
    );
    assert_same_bits(&uno, &bare);
    // The program printed: TX left its idle high level.
    let tx = &uno.signal("V(pd1)").unwrap().values;
    assert!(tx.iter().any(|&v| v < 0.5));
}

/// Each D pin is the port pin the board's silkscreen says: follow copies port D to
/// port B, so D0–D5 driven with a pattern come back on D8–D13. Three patterns give each
/// pin a code of its own (D0 = 001 ... D5 = 110), so no two pins can be swapped unseen.
#[test]
fn the_uno_digital_pins_are_its_ports() {
    let dir = folder("follow", &[]);
    std::fs::copy(
        repository().join("crates/simf-netlist/tests/avr/follow.hex"),
        dir.join("follow.hex"),
    )
    .unwrap();
    for bit in 0..3 {
        let pattern: Vec<f64> = (1..=6)
            .map(|code| if code >> bit & 1 == 1 { 5.0 } else { 0.0 })
            .collect();
        follow_once(&dir, &pattern);
    }
}

fn follow_once(dir: &Path, pattern: &[f64]) {
    let mut text = String::from("uno digital\n");
    text.push_str(
        "XU d0 d1 d2 d3 d4 d5 d6 d7 d8 d9 d10 d11 d12 d13 a0 a1 a2 a3 a4 a5 vcc 0 aref reset \
         arduino_uno firmware=follow.hex lfuse=0xC0\n",
    );
    for (k, v) in pattern.iter().enumerate() {
        text.push_str(&format!("VD{k} d{k} 0 {v}\n"));
    }
    for k in 8..=13 {
        text.push_str(&format!("RL{k} d{k} 0 100k\n"));
    }
    text.push_str(".tran 0 100u\n");
    std::fs::write(dir.join("main.cir"), text).unwrap();
    let netlist = parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{e}"));
    let simulation = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    let ds = &simulation.runs[0].datasets[0];
    for (k, &v) in pattern.iter().enumerate() {
        let out = *ds
            .signal(&format!("V(d{})", k + 8))
            .unwrap()
            .values
            .last()
            .unwrap();
        assert!((out - v).abs() < 0.1, "D{} = {out}, D{k} = {v}", k + 8);
    }
    let supply = *ds.signal("V(vcc)").unwrap().values.last().unwrap();
    assert_eq!(supply, 5.0);
}

/// Every header pin on the chip pin the Uno's schematic (rev. 3) puts it on: D0–D7 on
/// PD0–PD7, D8–D13 on PB0–PB5, A0–A5 on PC0–PC5, RESET on PC6, 5V on VCC and AVCC;
/// the crystal pins on nodes of their own. The runs above check the pins they can
/// tell apart; this checks the rest (D6, D7, A2–A5) too.
#[test]
fn the_uno_header_is_wired_as_the_board_is() {
    use simf_components::{ComponentDef, PartKind, SHIPPED};
    let file = SHIPPED
        .iter()
        .find(|f| f.file == "arduino_uno.toml")
        .unwrap();
    let def = ComponentDef::parse(file.text, file.file).unwrap();
    let mut connect = def
        .parts
        .iter()
        .find_map(|p| match &p.kind {
            PartKind::Subcomponent {
                component, connect, ..
            } if component == "atmega328p" => Some(connect.clone()),
            _ => None,
        })
        .expect("the chip");
    let mut expected: Vec<(String, String)> = Vec::new();
    for k in 0..8 {
        expected.push((format!("pd{k}"), format!("d{k}")));
    }
    for k in 0..6 {
        expected.push((format!("pb{k}"), format!("d{}", k + 8)));
        expected.push((format!("pc{k}"), format!("a{k}")));
    }
    for (pin, node) in [
        ("pc6", "reset"),
        ("vcc", "v5"),
        ("avcc", "v5"),
        ("aref", "aref"),
        ("gnd", "gnd"),
        ("gnd2", "gnd"),
        ("pb6", "xtal1"),
        ("pb7", "xtal2"),
    ] {
        expected.push((pin.into(), node.into()));
    }
    connect.sort();
    expected.sort();
    assert_eq!(connect, expected);
}
