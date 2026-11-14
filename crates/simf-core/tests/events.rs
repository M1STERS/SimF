//! States and events: state variables, the rules that set them, and what reads them.

use simf_core::elements::{
    Behavioral, Capacitor, PolyOutput, Resistor, StateSwitch, VoltageSource,
};
use simf_core::waveform::SourceValue;
use simf_core::{
    AcScale, AcSweep, Circuit, Condition, DcSweep, Formula, NodeId, Rule, SimError, SimOptions,
    Simulator, Transient,
};
use simf_expr::{Draws, Names};

const GND: NodeId = NodeId::GROUND;

struct NoParameters;

impl Names for NoParameters {
    fn parameter(&self, _name: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

fn expr(text: &str, states: &[&str]) -> simf_expr::Expr {
    let states: Vec<String> = states.iter().map(|s| s.to_string()).collect();
    simf_expr::formula(text, &NoParameters, &Draws::new(0, 0), &states)
        .unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// `text` as a formula of `circuit` that may read `states`.
fn formula(circuit: &mut Circuit, text: &str, states: &[&str]) -> Formula {
    Formula::from_expr(&expr(text, states), circuit).unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// `text`, a comparison, as a condition of `circuit` that may read `states`.
fn condition(circuit: &mut Circuit, text: &str, states: &[&str]) -> Condition {
    Condition::from_expr(&expr(text, states), circuit).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn add_dc(circuit: &mut Circuit, name: &str, p: &str, volts: f64) {
    let p = circuit.node(p);
    circuit
        .add_device(VoltageSource::new(name, p, GND, volts).unwrap())
        .unwrap();
}

fn add_resistor(circuit: &mut Circuit, name: &str, a: &str, b: &str, ohms: f64) {
    let (a, b) = (circuit.node(a), circuit.node(b));
    circuit
        .add_device(Resistor::new(name, a, b, ohms).unwrap())
        .unwrap();
}

/// A voltage source from `p` to ground whose value is `text`.
fn add_behavioral(circuit: &mut Circuit, name: &str, p: &str, text: &str, states: &[&str]) {
    let value = formula(circuit, text, states);
    let p = circuit.node(p);
    let (tape, quantities) = value.into_parts();
    circuit
        .add_device(Behavioral::new(name, (p, GND), PolyOutput::Voltage, tape, quantities).unwrap())
        .unwrap();
}

fn rule(circuit: &mut Circuit, name: &str, trigger: &str, set: &[(&str, &str)], states: &[&str]) {
    let trigger = condition(circuit, trigger, states);
    let mut rule = Rule::new(name, trigger).unwrap();
    for &(state, value) in set {
        rule = rule.with_assignment(state, formula(circuit, value, states));
    }
    circuit.add_rule(rule).unwrap();
}

fn value_at(dataset: &simf_core::Dataset, signal: &str, index: usize) -> f64 {
    dataset
        .signal(signal)
        .unwrap_or_else(|| panic!("no {signal}"))
        .values[index]
}

#[test]
fn a_behavioral_source_reads_a_state() {
    let mut circuit = Circuit::new();
    circuit.add_state("q", 2.5).unwrap();
    add_behavioral(&mut circuit, "B1", "out", "2*q", &["q"]);
    add_resistor(&mut circuit, "R1", "out", "0", 1e3);
    let op = Simulator::new(circuit).unwrap().op().unwrap();
    assert_eq!(value_at(&op, "V(out)", 0), 5.0);
}

/// A 10 V source, 1k to `b`, and a switch from `b` to ground: 1k closed, 1G open.
fn switched_divider(on: f64) -> f64 {
    let mut circuit = Circuit::new();
    circuit.add_state("on", on).unwrap();
    add_dc(&mut circuit, "V1", "a", 10.0);
    add_resistor(&mut circuit, "R1", "a", "b", 1e3);
    let closed = formula(&mut circuit, "on > 0.5", &["on"]);
    let b = circuit.node("b");
    circuit
        .add_device(StateSwitch::new("S1", (b, GND), closed, 1e3, 1e9).unwrap())
        .unwrap();
    let op = Simulator::new(circuit).unwrap().op().unwrap();
    value_at(&op, "V(b)", 0)
}

#[test]
fn a_state_switch_is_closed_while_its_formula_holds() {
    assert!((switched_divider(1.0) - 5.0).abs() < 1e-12);
    assert!((switched_divider(0.0) - 10.0 * 1e9 / (1e9 + 1e3)).abs() < 1e-9);
}

#[test]
fn a_switch_formula_may_read_only_states() {
    let mut circuit = Circuit::new();
    let closed = formula(&mut circuit, "V(a) > 1", &[]);
    let b = circuit.node("b");
    let error = StateSwitch::new("S1", (b, GND), closed, 1.0, 1e9).unwrap_err();
    assert!(
        error.to_string().contains("only state variables"),
        "{error}"
    );
}

/// A comparator with hysteresis: `hi` goes to 1 above 3 V and back to 0 below 2 V, and
/// the output is 5 V times `hi`.
fn schmitt(input: f64) -> Circuit {
    let mut circuit = Circuit::new();
    circuit.add_state("hi", 0.0).unwrap();
    add_dc(&mut circuit, "VIN", "in", input);
    add_resistor(&mut circuit, "RIN", "in", "0", 1e3);
    add_behavioral(&mut circuit, "BOUT", "out", "5*hi", &["hi"]);
    add_resistor(&mut circuit, "RL", "out", "0", 1e3);
    rule(&mut circuit, "rise", "V(in) > 3", &[("hi", "1")], &["hi"]);
    rule(&mut circuit, "fall", "V(in) < 2", &[("hi", "0")], &["hi"]);
    circuit
}

#[test]
fn the_operating_point_applies_rules_until_nothing_changes() {
    let mut circuit = schmitt(4.0);
    // A second state that follows the first one: it settles one round later.
    circuit.add_state("seen", 0.0).unwrap();
    rule(
        &mut circuit,
        "follow",
        "hi > 0.5",
        &[("seen", "1")],
        &["hi", "seen"],
    );
    add_behavioral(&mut circuit, "BSEEN", "seen", "seen", &["seen"]);
    add_resistor(&mut circuit, "RSEEN", "seen", "0", 1e3);
    let op = Simulator::new(circuit).unwrap().op().unwrap();
    assert_eq!(value_at(&op, "V(out)", 0), 5.0);
    assert_eq!(value_at(&op, "V(seen)", 0), 1.0);
}

#[test]
fn rules_that_never_settle_are_an_error() {
    let mut circuit = Circuit::new();
    circuit.add_state("q", 0.0).unwrap();
    add_dc(&mut circuit, "V1", "a", 2.0);
    add_resistor(&mut circuit, "R1", "a", "0", 1e3);
    rule(
        &mut circuit,
        "toggle",
        "V(a) > 1",
        &[("q", "1 - q")],
        &["q"],
    );
    let error = Simulator::new(circuit).unwrap().op().unwrap_err();
    assert!(matches!(error, SimError::EventCycle { .. }), "{error:?}");
    assert!(error.to_string().contains("toggle"), "{error}");
}

#[test]
fn rules_fired_together_are_applied_in_order_and_the_last_one_wins() {
    let mut circuit = Circuit::new();
    circuit.add_state("q", 0.0).unwrap();
    add_dc(&mut circuit, "V1", "a", 2.0);
    add_resistor(&mut circuit, "R1", "a", "0", 1e3);
    rule(&mut circuit, "first", "V(a) > 1", &[("q", "1")], &["q"]);
    rule(&mut circuit, "second", "V(a) > 1", &[("q", "2")], &["q"]);
    add_behavioral(&mut circuit, "B1", "out", "q", &["q"]);
    add_resistor(&mut circuit, "R2", "out", "0", 1e3);
    let op = Simulator::new(circuit).unwrap().op().unwrap();
    assert_eq!(value_at(&op, "V(out)", 0), 2.0);
}

#[test]
fn an_assignment_to_an_unknown_state_is_an_error() {
    let mut circuit = Circuit::new();
    circuit.add_state("q", 0.0).unwrap();
    add_dc(&mut circuit, "V1", "a", 2.0);
    rule(&mut circuit, "r", "V(a) > 1", &[("nope", "1")], &["q"]);
    let error = Simulator::new(circuit).unwrap_err();
    assert!(error.to_string().contains("nope"), "{error}");
}

#[test]
fn a_dc_sweep_carries_the_states_and_shows_hysteresis() {
    let sweep = |start: f64, stop: f64, step: f64| {
        let mut sim = Simulator::new(schmitt(0.0)).unwrap();
        let dc = sim
            .dc_sweep(&DcSweep {
                source: "VIN".into(),
                start,
                stop,
                step,
            })
            .unwrap();
        let input = dc.axis.as_ref().unwrap().values.clone();
        let output = dc.signal("V(out)").unwrap().values.clone();
        input.into_iter().zip(output).collect::<Vec<_>>()
    };
    // Up: the output stays low until the input is above 3 V.
    for (vin, out) in sweep(0.0, 5.0, 0.25) {
        let expected = if vin > 3.0 { 5.0 } else { 0.0 };
        assert_eq!(out, expected, "up, at {vin} V");
    }
    // Down: it starts low, goes high at 5 V, and stays high until below 2 V.
    for (vin, out) in sweep(5.0, 0.0, -0.25) {
        let expected = if vin < 2.0 { 0.0 } else { 5.0 };
        assert_eq!(out, expected, "down, at {vin} V");
    }
}

#[test]
fn the_results_of_an_analysis_list_its_events() {
    // In a DC sweep, each event says at which value of the source it fired. Down from
    // 5 V: the first point raises the output, and it falls below 2 V, at 1 V.
    let mut sim = Simulator::new(schmitt(0.0)).unwrap();
    let dc = sim
        .dc_sweep(&DcSweep {
            source: "VIN".into(),
            start: 5.0,
            stop: 0.0,
            step: -1.0,
        })
        .unwrap();
    let fired: Vec<(&str, f64, Option<f64>)> = dc
        .events
        .iter()
        .map(|e| (e.rule.as_str(), e.time, e.sweep))
        .collect();
    assert_eq!(fired, [("rise", 0.0, Some(5.0)), ("fall", 0.0, Some(1.0))]);
    assert_eq!(dc.events, sim.events());

    // An operating point lists the rules that settled it, outside any sweep.
    let op = Simulator::new(schmitt(4.0)).unwrap().op().unwrap();
    let fired: Vec<(&str, Option<f64>)> = op
        .events
        .iter()
        .map(|e| (e.rule.as_str(), e.sweep))
        .collect();
    assert_eq!(fired, [("rise", None)]);
}

/// A 1 V step into R and C from rest; the rule fires when V(c) passes 0.5 V, at
/// `RC·ln 2`. The event is located to 1e-9 of the run, so the simulated V(c) is 0.5 V
/// there; what remains against the formula is the trapezoidal rule's own error (8e-8 at
/// 1 us steps, 8e-6 at 10 us steps).
#[test]
fn an_event_is_located_at_the_crossing() {
    let tau = 1e-3;
    let mut circuit = Circuit::new();
    circuit.add_state("done", 0.0).unwrap();
    add_dc(&mut circuit, "V1", "in", 1.0);
    add_resistor(&mut circuit, "R1", "in", "c", 1e3);
    let c = circuit.node("c");
    circuit
        .add_device(Capacitor::new("C1", c, GND, tau / 1e3).unwrap())
        .unwrap();
    rule(
        &mut circuit,
        "half",
        "V(c) > 0.5",
        &[("done", "1")],
        &["done"],
    );
    let mut sim = Simulator::new(circuit).unwrap();
    let mut spec = Transient::new(1e-6, 2e-3);
    spec.uic = true;
    let tran = sim.transient(&spec).unwrap();
    let events = sim.events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].rule, "half");
    assert_eq!(events[0].sweep, None);
    // The transient's results list it too.
    assert_eq!(tran.events, events);
    let at = events[0].time;
    let point = tran
        .axis
        .as_ref()
        .unwrap()
        .values
        .iter()
        .position(|&t| t == at);
    let v = value_at(&tran, "V(c)", point.expect("the event is a time point"));
    assert!((0.0..1e-8).contains(&(v - 0.5)), "V(c) = {v} at the event");
    let expected = tau * 2f64.ln();
    let error = (at - expected).abs() / expected;
    assert!(error < 1e-6, "event at {at} s, expected {expected} s");
    assert_eq!(sim.stats().events, 1);
}

/// An astable multivibrator: an output of ±5 V charges C through R, and switches when
/// V(c) reaches ±β·5 V. Its period is `2RC·ln((1+β)/(1−β))`.
#[test]
fn a_relaxation_oscillator_has_its_analytic_period() {
    let (r, c, beta, vs): (f64, f64, f64, f64) = (1e3, 1e-6, 0.5, 5.0);
    let mut circuit = Circuit::new();
    circuit.add_state("q", 1.0).unwrap();
    add_behavioral(&mut circuit, "BOUT", "out", "5*(2*q - 1)", &["q"]);
    add_resistor(&mut circuit, "R1", "out", "c", r);
    let node = circuit.node("c");
    circuit
        .add_device(Capacitor::new("C1", node, GND, c).unwrap())
        .unwrap();
    let states = &["q"];
    let fall = condition(&mut circuit, &format!("V(c) > {}", beta * vs), states);
    let high = condition(&mut circuit, "q > 0.5", states);
    let to_low = formula(&mut circuit, "0", states);
    circuit
        .add_rule(
            Rule::new("fall", fall)
                .unwrap()
                .with_guard(high)
                .with_assignment("q", to_low),
        )
        .unwrap();
    let rise = condition(&mut circuit, &format!("V(c) < {}", -beta * vs), states);
    let low = condition(&mut circuit, "q < 0.5", states);
    let to_high = formula(&mut circuit, "1", states);
    circuit
        .add_rule(
            Rule::new("rise", rise)
                .unwrap()
                .with_guard(low)
                .with_assignment("q", to_high),
        )
        .unwrap();
    let period = 2.0 * r * c * ((1.0 + beta) / (1.0 - beta)).ln();
    let options = SimOptions {
        reltol: 1e-6,
        ..SimOptions::default()
    };
    let mut sim = Simulator::with_options(circuit, options).unwrap();
    let mut spec = Transient::new(period / 200.0, 6.0 * period);
    spec.uic = true;
    sim.transient(&spec).unwrap();
    let falls: Vec<f64> = sim
        .events()
        .iter()
        .filter(|e| e.rule == "fall")
        .map(|e| e.time)
        .collect();
    assert!(falls.len() >= 5, "{:?}", sim.events());
    for pair in falls.windows(2) {
        let measured = pair[1] - pair[0];
        assert!(
            (measured - period).abs() < 1e-5 * period,
            "period {measured} s, expected {period} s"
        );
    }
    // The rules alternate.
    for pair in sim.events().windows(2) {
        assert_ne!(pair[0].rule, pair[1].rule, "{:?}", sim.events());
    }
}

/// A rule whose trigger reads only a state fires at the same instant as the rule that
/// set it.
#[test]
fn rules_cascade_at_an_event() {
    let mut circuit = Circuit::new();
    circuit.add_state("q", 0.0).unwrap();
    circuit.add_state("r", 0.0).unwrap();
    let states = &["q", "r"];
    add_dc(&mut circuit, "V1", "in", 1.0);
    add_resistor(&mut circuit, "R1", "in", "c", 1e3);
    let c = circuit.node("c");
    circuit
        .add_device(Capacitor::new("C1", c, GND, 1e-6).unwrap())
        .unwrap();
    rule(&mut circuit, "first", "V(c) > 0.5", &[("q", "1")], states);
    rule(&mut circuit, "second", "q > 0.5", &[("r", "1")], states);
    let mut sim = Simulator::new(circuit).unwrap();
    let mut spec = Transient::new(1e-5, 2e-3);
    spec.uic = true;
    sim.transient(&spec).unwrap();
    let events = sim.events();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(
        (events[0].rule.as_str(), events[1].rule.as_str()),
        ("first", "second")
    );
    assert_eq!(events[0].time, events[1].time);
}

/// `.ac` linearizes around the operating point, with the states it settled at.
#[test]
fn ac_uses_the_states_of_the_operating_point() {
    let mut circuit = Circuit::new();
    circuit.add_state("gain", 1.0).unwrap();
    let input = circuit.node("in");
    circuit
        .add_device(
            VoltageSource::with_value("V1", input, GND, SourceValue::dc(2.0).with_ac(1.0, 0.0))
                .unwrap(),
        )
        .unwrap();
    add_resistor(&mut circuit, "R1", "in", "0", 1e3);
    rule(
        &mut circuit,
        "more",
        "V(in) > 1",
        &[("gain", "3")],
        &["gain"],
    );
    add_behavioral(&mut circuit, "B1", "out", "gain*V(in)", &["gain"]);
    add_resistor(&mut circuit, "R2", "out", "0", 1e3);
    let mut sim = Simulator::new(circuit).unwrap();
    let ac = sim
        .ac(&AcSweep {
            scale: AcScale::Decade,
            points: 1,
            start: 1e3,
            stop: 1e3,
        })
        .unwrap();
    let out = ac.signal("V(out)").unwrap();
    assert!((out.values[0] - 3.0).abs() < 1e-12, "{}", out.values[0]);
}
