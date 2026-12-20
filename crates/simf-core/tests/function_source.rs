//! A function generator's source (`Waveform::Function`) in a transient: a sine holds
//! the steps to a 64th of its period, and `Simulator::retune` changes the generator at
//! the run's time with the phase going on.

use std::f64::consts::PI;

use simf_core::elements::{CurrentSource, Resistor, VoltageSource};
use simf_core::waveform::{Function, FunctionSettings, Shape, Sine, SourceValue, Waveform};
use simf_core::{Circuit, Dataset, NodeId, Progress, SimError, Simulator, Transient, TransientRun};

const GND: NodeId = NodeId::GROUND;

fn sine(frequency: f64) -> FunctionSettings {
    FunctionSettings {
        shape: Shape::Sine,
        frequency,
        amplitude: 2.0,
        offset: 0.5,
        duty: 0.5,
        symmetry: 0.5,
        rise: 10e-9,
    }
}

/// `V1 in 0` driven by `wave`, `R1 in out 1k`, `R2 out 0 1k`, and `V2 dc 0 3`.
fn circuit(wave: Waveform) -> Circuit {
    let mut circuit = Circuit::new();
    let (input, out, dc) = (circuit.node("in"), circuit.node("out"), circuit.node("dc"));
    circuit
        .add_device(
            VoltageSource::with_value("V1", input, GND, SourceValue::waveform(wave)).unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R2", out, GND, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(VoltageSource::with_value("V2", dc, GND, SourceValue::dc(3.0)).unwrap())
        .unwrap();
    circuit
}

fn generator(settings: FunctionSettings) -> Circuit {
    circuit(Waveform::Function(Function::new(settings)))
}

fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

fn values<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name).unwrap().values
}

fn largest_gap(t: &[f64]) -> f64 {
    t.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max)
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

#[test]
fn a_sine_holds_the_steps_to_a_64th_of_its_period() {
    // Nothing else limits the steps: `.tran 0 10m` would take 0.2 ms steps, five a
    // period, as it does for the SIN source.
    let spec = Transient::new(0.0, 10e-3);
    let sin = Waveform::Sine(Sine {
        offset: 0.5,
        amplitude: 1.0,
        frequency: 1e3,
        delay: 0.0,
        damping: 0.0,
        phase: 0.0,
        cycles: None,
    });
    let plain = Simulator::new(circuit(sin))
        .unwrap()
        .transient(&spec)
        .unwrap();
    assert!(largest_gap(times(&plain)) > 1e-4);

    let ds = Simulator::new(generator(sine(1e3)))
        .unwrap()
        .transient(&spec)
        .unwrap();
    let limit = 1e-3 / 64.0;
    assert!(largest_gap(times(&ds)) <= limit * (1.0 + 1e-9));
    assert!(times(&ds).len() >= 640);
    for (&t, &v) in times(&ds).iter().zip(values(&ds, "V(in)")) {
        let expected = 0.5 + (2.0 * PI * 1e3 * t).sin();
        assert!((v - expected).abs() < 1e-12, "V(in) = {v} at {t}");
    }
    // A smaller `tmax` still wins: the smallest limit is taken.
    let mut fine = spec.clone();
    fine.tmax = Some(5e-6);
    let ds = Simulator::new(generator(sine(1e3)))
        .unwrap()
        .transient(&fine)
        .unwrap();
    assert!(largest_gap(times(&ds)) <= 5e-6 * (1.0 + 1e-9));
    // A current source's generator limits the steps too.
    let mut c = Circuit::new();
    let n = c.node("n");
    let wave = SourceValue::waveform(Waveform::Function(Function::new(sine(2e3))));
    c.add_device(CurrentSource::with_value("I1", GND, n, wave).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", n, GND, 1e3).unwrap())
        .unwrap();
    let ds = Simulator::new(c).unwrap().transient(&spec).unwrap();
    assert!(largest_gap(times(&ds)) <= 0.5e-3 / 64.0 * (1.0 + 1e-9));
}

#[test]
fn a_retuned_generator_goes_on_from_its_phase_at_the_runs_time() {
    let spec = Transient::new(0.0, 10e-3);
    let mut sim = Simulator::new(generator(sine(1e3))).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut points = run.take_points();
    sim.advance(&mut run, 2.6e-3).unwrap();
    append(&mut points, run.take_points());
    let now = run.time();
    let before = {
        let t = times(&points);
        t[t.len() - 1] - t[t.len() - 2]
    };
    let faster = sine(2e3);
    sim.retune(&mut run, "v1", &faster).unwrap();
    let events = run.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].time, now);
    assert_eq!(events[0].what, "V1 = sine 2 kHz 2 Vpp offset 500 mV");
    // The settings it has are no change: no event.
    sim.retune(&mut run, "V1", &faster).unwrap();
    assert!(run.take_events().is_empty());

    assert_eq!(sim.advance(&mut run, 10e-3).unwrap(), Progress::Finished);
    append(&mut points, run.take_points());
    let t = times(&points);
    let v = values(&points, "V(in)");
    let phase = 1e3 * now;
    for (&time, &volts) in t.iter().zip(v) {
        let cycles = if time <= now {
            1e3 * time
        } else {
            phase + 2e3 * (time - now)
        };
        let expected = 0.5 + (2.0 * PI * cycles).sin();
        assert!((volts - expected).abs() < 1e-9, "V(in) = {volts} at {time}");
    }
    let k = t.iter().position(|&x| x == now).unwrap();
    // The value goes on: the step after the change is short (as after any change),
    // and the wave moves no more than its slope allows across it.
    assert!(t[k + 1] - now <= 0.1 * before * (1.0 + 1e-12));
    let slope = 2.0 * PI * 2e3;
    assert!((v[k + 1] - v[k]).abs() <= slope * (t[k + 1] - now) * (1.0 + 1e-9));
    // From the change on, the steps follow the new period.
    assert!(largest_gap(&t[k..]) <= 0.5e-3 / 64.0 * (1.0 + 1e-9));
    assert!(largest_gap(&t[..=k]) > 0.5e-3 / 64.0 * 1.5);
}

#[test]
fn a_generator_turned_to_a_square_no_longer_limits_the_steps() {
    let spec = Transient::new(0.0, 10e-3);
    let mut sim = Simulator::new(generator(sine(1e3))).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut points = run.take_points();
    sim.advance(&mut run, 2e-3).unwrap();
    append(&mut points, run.take_points());
    let now = run.time();
    let square = FunctionSettings {
        shape: Shape::Square,
        ..sine(1e3)
    };
    sim.retune(&mut run, "V1", &square).unwrap();
    sim.advance(&mut run, 10e-3).unwrap();
    append(&mut points, run.take_points());
    let t = times(&points);
    let k = t.iter().position(|&x| x == now).unwrap();
    // Resistors only: the steps grow to `tmax` between the square's corners, which
    // are all time points.
    assert!(largest_gap(&t[k..]) > 1e-4);
    let mut same = Function::new(sine(1e3));
    same.retune(now, &square).unwrap();
    let same = Waveform::Function(same);
    let mut corner = now;
    let mut corners = 0;
    while let Some(next) = same.next_breakpoint(corner).filter(|&c| c < 10e-3) {
        assert!(t.contains(&next), "no point at {next}");
        corner = next;
        corners += 1;
    }
    // From just after 2 ms: 4 corners a period, the first period's maybe passed.
    assert!(corners >= 4 * 7 + 2, "{corners} corners");
    // The next analysis has the generator the circuit was built with.
    let again = sim.transient(&spec).unwrap();
    let built = Simulator::new(generator(sine(1e3)))
        .unwrap()
        .transient(&spec)
        .unwrap();
    assert_eq!(again.axis, built.axis);
    assert_eq!(values(&again, "V(in)"), values(&built, "V(in)"));
}

/// `I1` from ground into `n`, driven by a generator set to `settings`, through
/// `R1 n 0 1k`.
fn current_generator(settings: FunctionSettings) -> Circuit {
    let mut c = Circuit::new();
    let n = c.node("n");
    let wave = SourceValue::waveform(Waveform::Function(Function::new(settings)));
    c.add_device(CurrentSource::with_value("I1", GND, n, wave).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", n, GND, 1e3).unwrap())
        .unwrap();
    c
}

#[test]
fn a_current_source_s_generator_is_retuned_for_its_run_only() {
    let spec = Transient::new(0.0, 4e-3);
    let mut sim = Simulator::new(current_generator(sine(1e3))).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    sim.advance(&mut run, 1.3e-3).unwrap();
    sim.retune(&mut run, "I1", &sine(2e3)).unwrap();
    sim.advance(&mut run, 4e-3).unwrap();
    // The next analysis starts with the generator the circuit was built with.
    let again = sim.transient(&spec).unwrap();
    let built = Simulator::new(current_generator(sine(1e3)))
        .unwrap()
        .transient(&spec)
        .unwrap();
    assert_eq!(again.axis, built.axis);
    assert_eq!(values(&again, "V(n)"), values(&built, "V(n)"));
}

#[test]
fn only_a_running_generator_can_be_retuned() {
    let spec = Transient::new(0.0, 5e-3);
    let mut sim = Simulator::new(generator(sine(1e3))).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    sim.advance(&mut run, 1e-3).unwrap();
    let wrong =
        |sim: &mut Simulator, run: &mut TransientRun, source: &str, settings: &FunctionSettings| {
            match sim.retune(run, source, settings) {
                Err(SimError::LiveInput { what, reason }) => {
                    assert_eq!(what, source);
                    reason
                }
                other => panic!("expected an error, got {other:?}"),
            }
        };
    assert!(wrong(&mut sim, &mut run, "V9", &sine(2e3)).contains("no device"));
    assert!(wrong(&mut sim, &mut run, "R1", &sine(2e3)).contains("source"));
    assert!(wrong(&mut sim, &mut run, "V2", &sine(2e3)).contains("function generator"));
    assert!(wrong(&mut sim, &mut run, "V1", &sine(-1.0)).contains("frequency"));
    assert!(run.take_events().is_empty());
    sim.advance(&mut run, 5e-3).unwrap();
    assert!(wrong(&mut sim, &mut run, "V1", &sine(2e3)).contains("finished"));

    let mut sim = Simulator::new(generator(sine(1e3))).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    sim.advance(&mut run, 1e-3).unwrap();
    sim.op().unwrap();
    let stale = sim.retune(&mut run, "V1", &sine(2e3)).unwrap_err();
    assert!(
        matches!(&stale, SimError::LiveInput { reason, .. } if reason.contains("another analysis")),
        "{stale}"
    );
}

#[test]
fn a_generators_dc_value_is_its_wave_at_zero_unless_one_is_given() {
    let wave = Waveform::Function(Function::new(sine(1e3)));
    let op = Simulator::new(generator(sine(1e3))).unwrap().op().unwrap();
    assert_eq!(values(&op, "V(in)"), &[0.5]);
    // A square starts its cycle at the bottom of its first edge.
    let c = generator(FunctionSettings {
        shape: Shape::Square,
        ..sine(1e3)
    });
    let op = Simulator::new(c).unwrap().op().unwrap();
    assert_eq!(values(&op, "V(in)"), &[-0.5]);
    let both = SourceValue {
        dc: Some(0.5),
        waveform: Some(wave),
        ac: None,
    };
    assert_eq!(both.dc_value(), 0.5);
}
