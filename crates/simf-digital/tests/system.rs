//! The digital engine inside a circuit (`DigitalSystem`): parts that follow their
//! supply, tri-state outputs on analog nodes, and digital nets reported from a supply.
//! The circuits are built as the netlist builds them.

use simf_core::elements::{DigitalDriver, Resistor, VoltageSource};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{AcScale, AcSweep, Circuit, Dataset, NodeId, Simulator, Transient};
use simf_digital::{
    Conductances, DigitalSystem, Function, Gate, NetId, Part, SupplyTiming, Timing,
};

const NS: f64 = 1e-9;

fn pwl(points: &[(f64, f64)]) -> SourceValue {
    SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: points.to_vec(),
    }))
}

fn source(c: &mut Circuit, name: &str, node: NodeId, value: SourceValue) {
    c.add_device(VoltageSource::with_value(name, node, NodeId::GROUND, value).unwrap())
        .unwrap();
}

fn resistor(c: &mut Circuit, name: &str, a: NodeId, b: NodeId, ohms: f64) {
    c.add_device(Resistor::new(name, a, b, ohms).unwrap())
        .unwrap();
}

/// The same conductance whatever the output drives.
fn ohms(r: f64) -> Conductances {
    Conductances {
        low: 1.0 / r,
        high: 1.0 / r,
        unknown: 1.0 / r,
    }
}

/// A driver device `name` on `node`, supplied by `vcc` if given, and its engine net.
fn output(
    c: &mut Circuit,
    system: &mut DigitalSystem,
    name: &str,
    node: NodeId,
    vcc: Option<NodeId>,
    conductances: Conductances,
) -> NetId {
    let mut driver = DigitalDriver::new(name, NodeId::GROUND);
    if let Some(vcc) = vcc {
        driver = driver.supplied_by(vcc);
    }
    driver.add_output(node, 0.0).unwrap();
    c.add_device(driver).unwrap();
    system.driver(name, 0, name, conductances)
}

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

/// The value of `name` at `time`, interpolated linearly.
fn at(ds: &Dataset, name: &str, time: f64) -> f64 {
    let (t, v) = (&ds.axis.as_ref().unwrap().values, signal(ds, name));
    let k = t.partition_point(|&x| x < time).clamp(1, t.len() - 1);
    v[k - 1] + (v[k] - v[k - 1]) * (time - t[k - 1]) / (t[k] - t[k - 1])
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

#[test]
fn a_part_on_a_supply_takes_its_delay_and_drive_from_it() {
    // A buffer supplied by VCC, which steps from 2 V to 6 V at 500 ns. Its delay is 40 ns
    // at 2 V and 10 ns at 6 V, and its output resistance 100 Ω and 50 Ω, each sampled
    // when a change starts; its levels follow the supply at once. Its input switches at
    // half the supply, into a load of 1 kΩ.
    let mut c = Circuit::new();
    let (vcc, input, out) = (c.node("vcc"), c.node("in"), c.node("out"));
    source(
        &mut c,
        "VCC",
        vcc,
        pwl(&[(0.0, 2.0), (500.0 * NS, 2.0), (501.0 * NS, 6.0)]),
    );
    source(
        &mut c,
        "V1",
        input,
        pwl(&[
            (0.0, 0.0),
            (100.0 * NS, 0.0),
            (101.0 * NS, 6.0),
            (700.0 * NS, 6.0),
            (701.0 * NS, 0.0),
        ]),
    );
    resistor(&mut c, "RL", out, NodeId::GROUND, 1e3);
    let mut system = DigitalSystem::new();
    let a = system.watch(input, NodeId::GROUND, Some(vcc), 0.5, 0.5);
    let y = output(&mut c, &mut system, "A1", out, Some(vcc), ohms(100.0));
    let part = system
        .engine_mut()
        .add(
            Part::new("A1", Function::Gate(Gate::Buf))
                .inputs(&[a])
                .q(y)
                .levels(0.0, 1.0)
                .thresholds(0.5, 0.5),
        )
        .unwrap();
    system.timed(part, (vcc, NodeId::GROUND), |vs| {
        let td = if vs < 4.0 { 40.0 * NS } else { 10.0 * NS };
        SupplyTiming {
            timing: Timing {
                td,
                ten: td,
                tdis: td,
                trise: 0.0,
                tfall: 0.0,
            },
            conductances: ohms(if vs < 4.0 { 100.0 } else { 50.0 }),
            thresholds: (0.5, 0.5),
        }
    });
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let ds = sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
    // The input crosses 1 V at 100.17 ns and 3 V at 700.5 ns.
    let (rise, fall) = (100.0 * NS + NS / 6.0 + 40.0 * NS, 700.5 * NS + 10.0 * NS);
    let high_at_2v = 2.0 * 1e3 / 1.1e3;
    assert_eq!(at(&ds, "V(out)", rise - 0.1 * NS), 0.0);
    assert!(close(at(&ds, "V(out)", rise + 0.1 * NS), high_at_2v));
    // The supply steps while the output is high: the level follows it, through the
    // resistance sampled at the rise.
    assert!(close(at(&ds, "V(out)", 600.0 * NS), 6.0 * 1e3 / 1.1e3));
    assert!(close(at(&ds, "I(VCC)", 600.0 * NS), -6.0 / 1.1e3));
    assert!(close(at(&ds, "V(out)", fall - 0.1 * NS), 6.0 * 1e3 / 1.1e3));
    assert_eq!(at(&ds, "V(out)", fall + 0.1 * NS), 0.0);
}

/// The timing of a buffer with no delay and no ramp, whose trip points follow its supply
/// as a 74HC14's do: 0.6 and 0.3 of it below 4 V, 0.55 and 0.35 from 4 V up.
fn schmitt_timing(vs: f64) -> SupplyTiming {
    SupplyTiming {
        timing: Timing {
            td: 0.0,
            ten: 0.0,
            tdis: 0.0,
            trise: 0.0,
            tfall: 0.0,
        },
        conductances: ohms(1.0),
        thresholds: if vs < 4.0 { (0.6, 0.3) } else { (0.55, 0.35) },
    }
}

#[test]
fn an_input_s_thresholds_follow_the_supply() {
    // VCC steps from 2 V to 6 V at 450 ns. The input rises to the supply and falls back,
    // once at each supply: at 2 V it reads high from 1.2 V up and low from 0.6 V down; at
    // 6 V from 3.3 V and from 2.1 V. Its watch is its own: no other input shares it.
    let mut c = Circuit::new();
    let (vcc, input, out) = (c.node("vcc"), c.node("in"), c.node("out"));
    source(
        &mut c,
        "VCC",
        vcc,
        pwl(&[(0.0, 2.0), (450.0 * NS, 2.0), (451.0 * NS, 6.0)]),
    );
    source(
        &mut c,
        "V1",
        input,
        pwl(&[
            (0.0, 0.0),
            (200.0 * NS, 2.0),
            (400.0 * NS, 0.0),
            (500.0 * NS, 0.0),
            (700.0 * NS, 6.0),
            (900.0 * NS, 0.0),
        ]),
    );
    let mut system = DigitalSystem::new();
    let a = system.unshared_watch(input, NodeId::GROUND, Some(vcc), 0.6, 0.3);
    let y = output(&mut c, &mut system, "A1", out, Some(vcc), ohms(1.0));
    let part = system
        .engine_mut()
        .add(
            Part::new("A1", Function::Gate(Gate::Buf))
                .inputs(&[a])
                .q(y)
                .levels(0.0, 1.0)
                .thresholds(0.6, 0.3),
        )
        .unwrap();
    system.timed(part, (vcc, NodeId::GROUND), schmitt_timing);
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let ds = sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
    // The input crosses 1.2 V at 120 ns and 0.6 V at 340 ns; 3.3 V at 610 ns and 2.1 V
    // at 830 ns. The output has no load: it is the supply or 0.
    for (time, expected) in [
        (119.0, 0.0),
        (121.0, 2.0),
        (339.0, 2.0),
        (341.0, 0.0),
        (609.0, 0.0),
        (611.0, 6.0),
        (829.0, 6.0),
        (831.0, 0.0),
    ] {
        let v = at(&ds, "V(out)", time * NS);
        assert!(close(v, expected), "at {time} ns: {v}");
    }
}

#[test]
fn a_part_reads_a_digital_net_with_thresholds_from_its_supply() {
    // A1 ramps a digital net from 0 to the 6 V supply over 100 ns, from 100.5 ns; A2 reads
    // it from 0.55 of the supply up: at 155.5 ns. With its thresholds at 0 V (0.6), it
    // would switch at 160.5 ns.
    let mut c = Circuit::new();
    let (vcc, input, out) = (c.node("vcc"), c.node("in"), c.node("out"));
    source(&mut c, "VCC", vcc, SourceValue::dc(6.0));
    source(
        &mut c,
        "V1",
        input,
        pwl(&[(0.0, 0.0), (100.0 * NS, 0.0), (101.0 * NS, 6.0)]),
    );
    let mut system = DigitalSystem::new();
    let a = system.unshared_watch(input, NodeId::GROUND, Some(vcc), 0.5, 0.5);
    let mid = system.engine_mut().net("mid");
    let y = output(&mut c, &mut system, "A2", out, Some(vcc), ohms(1.0));
    system
        .engine_mut()
        .add(
            Part::new("A1", Function::Gate(Gate::Buf))
                .inputs(&[a])
                .q(mid)
                .levels(0.0, 1.0)
                .thresholds(0.5, 0.5)
                .ramps(100.0 * NS, 100.0 * NS),
        )
        .unwrap();
    let part = system
        .engine_mut()
        .add(
            Part::new("A2", Function::Gate(Gate::Buf))
                .inputs(&[mid])
                .q(y)
                .levels(0.0, 1.0)
                .thresholds(0.6, 0.3),
        )
        .unwrap();
    system.timed(part, (vcc, NodeId::GROUND), schmitt_timing);
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let ds = sim.transient(&Transient::new(0.0, 300.0 * NS)).unwrap();
    assert_eq!(at(&ds, "V(out)", 155.0 * NS), 0.0);
    assert_eq!(at(&ds, "V(out)", 156.0 * NS), 6.0);
}

#[test]
fn a_disabled_tristate_output_leaves_its_node_to_the_rest_of_the_circuit() {
    // Disabled, the output floats behind 1 TΩ: a 1 MΩ pull to 2 V sets the node. The
    // floating output alone on a node still leaves it a DC path.
    let mut c = Circuit::new();
    let (en, out, pull, lone) = (c.node("en"), c.node("out"), c.node("pull"), c.node("lone"));
    source(&mut c, "VEN", en, SourceValue::dc(0.0));
    source(&mut c, "VP", pull, SourceValue::dc(2.0));
    resistor(&mut c, "RP", out, pull, 1e6);
    let mut system = DigitalSystem::new();
    let enable = system.watch(en, NodeId::GROUND, None, 2.5, 2.5);
    let high = system.engine_mut().net("high");
    system.engine_mut().set(high, simf_digital::Logic::One);
    let y = output(&mut c, &mut system, "T1", out, None, ohms(10.0));
    let z = output(&mut c, &mut system, "T2", lone, None, ohms(10.0));
    for (name, net) in [("T1", y), ("T2", z)] {
        system
            .engine_mut()
            .add(
                Part::new(name, Function::Tristate)
                    .inputs(&[high, enable])
                    .q(net)
                    .levels(0.0, 5.0),
            )
            .unwrap();
    }
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let op = sim.op().unwrap();
    let v = |name: &str| signal(&op, name)[0];
    assert!((v("V(out)") - 2.0).abs() < 1e-5, "{}", v("V(out)"));
    // A floating output shows halfway between its levels.
    assert!((v("V(lone)") - 2.5).abs() < 1e-9, "{}", v("V(lone)"));
}

#[test]
fn a_digital_net_between_supplied_parts_is_reported_from_the_supply() {
    // Two buffers on one supply, with a digital net between them: its level is a
    // fraction of the supply, so it follows the supply in a transient and carries the
    // supply's small signal in an AC analysis.
    let mut c = Circuit::new();
    let (vcc, input, out) = (c.node("vcc"), c.node("in"), c.node("out"));
    source(
        &mut c,
        "VCC",
        vcc,
        pwl(&[(0.0, 4.0), (500.0 * NS, 4.0), (501.0 * NS, 6.0)]).with_ac(1.0, 0.0),
    );
    source(&mut c, "V1", input, SourceValue::dc(5.0));
    resistor(&mut c, "RL", out, NodeId::GROUND, 1e3);
    let mut system = DigitalSystem::new();
    let a = system.watch(input, NodeId::GROUND, Some(vcc), 0.5, 0.5);
    let mid = system.engine_mut().net("mid");
    system.report(mid, NodeId::GROUND, Some(vcc));
    let y = output(&mut c, &mut system, "A2", out, Some(vcc), ohms(1.0));
    for (name, from, to) in [("A1", a, mid), ("A2", mid, y)] {
        system
            .engine_mut()
            .add(
                Part::new(name, Function::Gate(Gate::Buf))
                    .inputs(&[from])
                    .q(to)
                    .levels(0.0, 1.0)
                    .thresholds(0.5, 0.5)
                    .delay(NS),
            )
            .unwrap();
    }
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let ds = sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
    assert!(close(signal(&ds, "V(mid)")[0], 4.0));
    assert!(close(*signal(&ds, "V(mid)").last().unwrap(), 6.0));
    let ac = sim
        .ac(&AcSweep {
            scale: AcScale::Linear,
            points: 1,
            start: 1e3,
            stop: 1e3,
        })
        .unwrap();
    let mid = ac.signal("V(mid)").unwrap().complex(0);
    assert!(
        (mid.re - 1.0).abs() < 1e-12 && mid.im.abs() < 1e-12,
        "{mid}"
    );
}
