//! Currents of subcircuit and component pins ([`ParseOptions::pin_currents`]): each
//! asked-for pin gets an ammeter, a 0 V source named `X1:a`, whose current is the
//! current flowing into the pin.

use std::path::Path;

use simf_core::Dataset;
use simf_netlist::{ElementKind, Netlist, ParseOptions, parse_with, simulate};

fn read(text: &str, pins: &[&str]) -> Result<Netlist, String> {
    let options = ParseOptions {
        pin_currents: pins.iter().map(|s| s.to_string()).collect(),
        ..ParseOptions::default()
    };
    parse_with(text, Path::new("."), &options).map_err(|e| e.to_string())
}

fn run(text: &str, pins: &[&str]) -> Vec<Dataset> {
    let netlist = read(text, pins).unwrap_or_else(|e| panic!("{e}"));
    simulate(&netlist).unwrap().runs.remove(0).datasets
}

fn value(dataset: &Dataset, name: &str) -> f64 {
    let signal = dataset
        .signal(name)
        .unwrap_or_else(|| panic!("no {name} in {:?}", names(dataset)));
    *signal.values.last().unwrap()
}

fn names(dataset: &Dataset) -> Vec<&str> {
    dataset.signals.iter().map(|s| s.name.as_str()).collect()
}

fn close(a: f64, b: f64, what: &str) {
    assert!(
        (a - b).abs() <= 1e-9 * a.abs().max(b.abs()) + 1e-15,
        "{what}: {a} vs {b}"
    );
}

const LED: &str = "led\nV1 in 0 5\nR1 in a 220\nX1 a 0 led\n.op\n";

#[test]
fn an_led_pin_current_is_the_current_into_it() {
    let op = &run(LED, &["x1.a", "X1.K"])[0];
    let into_a = value(op, "I(X1:a)");
    // R1's current flows from `in` to `a`, into the anode; the same leaves the cathode.
    close(into_a, value(op, "I(R1)"), "anode");
    close(value(op, "I(X1:k)"), -into_a, "cathode");
    // (5 V − about 2 V) / 220 Ω: about 14 mA.
    assert!((0.012..0.015).contains(&into_a), "{into_a}");
    // The node names of the circuit are the same; the ammeter's side is its own node.
    let plain = &run(LED, &[])[0];
    close(value(op, "V(a)"), value(plain, "V(a)"), "V(a)");
    close(value(op, "V(X1:a)"), value(plain, "V(a)"), "the pin's node");
    assert!(plain.signal("I(X1:a)").is_none());
}

#[test]
fn the_currents_of_all_pins_add_up_to_zero() {
    let text = "pot\nV1 top 0 5\nV2 low 0 1\nR1 w 0 1k\nX1 top w low potentiometer position=0.3\n.tran 1u 10u\n";
    let tran = &run(text, &["x1.a", "x1.wiper", "x1.b"])[0];
    let sum = value(tran, "I(X1:a)") + value(tran, "I(X1:wiper)") + value(tran, "I(X1:b)");
    assert!(sum.abs() < 1e-12, "{sum}");
    // The wiper's current is the one that leaves it through R1.
    close(-value(tran, "I(X1:wiper)"), value(tran, "I(R1)"), "wiper");
}

#[test]
fn subcircuit_pins_too_and_inside_subcircuits() {
    let text = "sub\n.subckt half in out\nR1 in out 1k\nR2 out 0 1k\n.ends\n\
                .subckt two in out\nXa in mid half\nXb mid out half\n.ends\n\
                V1 in 0 4\nX1 in out two\n.op\n";
    let op = &run(text, &["x1.in", "x1:xb.in"])[0];
    // 4 V into 1k + (1k ‖ (1k + 1k)) = 1.666… kΩ.
    close(value(op, "I(X1:in)"), 4.0 / (1e3 + 2e3 / 3.0), "X1 in");
    // Xb's input sees mid = 4·(2/3k)/(5/3k) = 1.6 V over 2 kΩ.
    close(value(op, "I(X1:Xb:in)"), 1.6 / 2e3, "Xb in");
}

#[test]
fn without_requests_the_netlist_is_unchanged() {
    let plain = read(LED, &[]).unwrap();
    let probed = read(LED, &["x1.a"]).unwrap();
    assert_eq!(probed.elements.len(), plain.elements.len() + 1);
    let ammeter = probed.elements.iter().find(|e| e.name == "X1:a").unwrap();
    match &ammeter.kind {
        ElementKind::VoltageSource { p, n, value } => {
            assert_eq!((p.as_str(), n.as_str()), ("a", "X1:a"));
            assert_eq!(value.dc, Some(0.0));
        }
        other => panic!("{other:?}"),
    }
    // A pin named twice gets one ammeter.
    let twice = read(LED, &["x1.a", "X1.A"]).unwrap();
    assert_eq!(twice.elements.len(), probed.elements.len());
}

#[test]
fn requests_that_name_nothing_are_errors() {
    let message = read(LED, &["x1.q"]).unwrap_err();
    assert!(
        message.contains("`x1.q`: `X1` has no pin `q`; its pins are a, k"),
        "{message}"
    );
    let message = read(LED, &["x9.a"]).unwrap_err();
    assert!(
        message.contains("`x9.a`: there is no instance `x9` of a subcircuit or component"),
        "{message}"
    );
    let message = read(LED, &["x1"]).unwrap_err();
    assert!(message.contains("written instance.pin"), "{message}");
}
