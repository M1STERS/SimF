//! Inputs changed while a transient runs in pieces: a state set from outside
//! (`Simulator::set_state`), and points added to a source's PWL waveform
//! (`Simulator::append_waveform`). Both act at the run's time, never before it.

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{Circuit, Dataset, NodeId, Progress, SimError, Simulator, Transient, TransientRun};

const GND: NodeId = NodeId::GROUND;

/// `V1 in 0 PWL(0 0 1m 1); R1 in out 1k; C1 out 0 100n; V2 dc 0 3`, and a state `s`
/// (initially 0) that nothing reads.
fn circuit() -> Circuit {
    let pwl = Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 0.0), (1e-3, 1.0)],
    });
    let mut circuit = Circuit::new();
    let (input, out, dc) = (circuit.node("in"), circuit.node("out"), circuit.node("dc"));
    circuit
        .add_device(
            VoltageSource::with_value("V1", input, GND, SourceValue::waveform(pwl)).unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", out, GND, 100e-9).unwrap())
        .unwrap();
    circuit
        .add_device(VoltageSource::with_value("V2", dc, GND, SourceValue::dc(3.0)).unwrap())
        .unwrap();
    circuit.add_state("s", 0.0).unwrap();
    circuit
}

fn values<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name).unwrap().values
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

/// A run of `circuit()` to 5 ms, begun and advanced to `at`.
fn run_to(at: f64) -> (Simulator, TransientRun, Dataset) {
    let mut sim = Simulator::new(circuit()).unwrap();
    let mut run = sim.begin_transient(&Transient::new(0.0, 5e-3)).unwrap();
    let mut points = run.take_points();
    sim.advance(&mut run, at).unwrap();
    append(&mut points, run.take_points());
    (sim, run, points)
}

fn finish(sim: &mut Simulator, run: &mut TransientRun, points: &mut Dataset) {
    assert_eq!(sim.advance(run, 5e-3).unwrap(), Progress::Finished);
    append(points, run.take_points());
}

#[test]
fn a_state_set_during_a_run_changes_at_the_runs_time_with_a_short_step_after() {
    let (mut sim, mut run, mut points) = run_to(2e-3);
    let at = run.time();
    let before = {
        let t = &points.axis.as_ref().unwrap().values;
        t[t.len() - 1] - t[t.len() - 2]
    };
    sim.set_state(&mut run, "s", 1.0).unwrap();
    assert_eq!(sim.states(), &[1.0]);
    let events = run.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].time, at);
    assert_eq!(events[0].what, "s = 1");
    assert!(sim.events().is_empty(), "the run's events were kept twice");
    // Setting it again to the value it has is no change: no event, no short step.
    sim.set_state(&mut run, "S", 1.0).unwrap();
    assert!(run.take_events().is_empty());

    finish(&mut sim, &mut run, &mut points);
    let t = &points.axis.as_ref().unwrap().values;
    let k = t.iter().position(|&x| x == at).unwrap();
    // The circuit may have changed there, as after a rule firing: the next step is a
    // tenth of the one before at most.
    assert!(
        t[k + 1] - at <= 0.1 * before * (1.0 + 1e-12),
        "{} vs {before}",
        t[k + 1] - at
    );
    // The states start again from their initial values in the next analysis.
    sim.op().unwrap();
    assert_eq!(sim.states(), &[0.0]);
}

#[test]
fn a_state_cannot_be_set_to_nothing_or_after_the_run() {
    let (mut sim, mut run, _) = run_to(1e-3);
    let unknown = sim.set_state(&mut run, "t", 1.0).unwrap_err();
    assert!(
        matches!(&unknown, SimError::LiveInput { what, reason } if what == "t" && reason.contains("no state")),
        "{unknown}"
    );
    let infinite = sim.set_state(&mut run, "s", f64::NAN).unwrap_err();
    assert!(matches!(&infinite, SimError::LiveInput { reason, .. } if reason.contains("finite")));
    assert_eq!(sim.states(), &[0.0]);
    sim.advance(&mut run, 5e-3).unwrap();
    let finished = sim.set_state(&mut run, "s", 1.0).unwrap_err();
    assert!(matches!(&finished, SimError::LiveInput { reason, .. } if reason.contains("finished")));
}

#[test]
fn a_run_cannot_be_changed_after_another_analysis() {
    let (mut sim, mut run, _) = run_to(1e-3);
    sim.op().unwrap();
    let stale = sim.set_state(&mut run, "s", 1.0).unwrap_err();
    assert!(
        matches!(&stale, SimError::LiveInput { reason, .. } if reason.contains("another analysis")),
        "{stale}"
    );
    let stale = sim
        .append_waveform(&mut run, "V1", &[(2e-3, 1.0)])
        .unwrap_err();
    assert!(
        matches!(&stale, SimError::LiveInput { reason, .. } if reason.contains("another analysis")),
        "{stale}"
    );
    assert_eq!(sim.states(), &[0.0]);
}

#[test]
fn points_appended_to_a_pwl_apply_from_the_runs_time_on() {
    // At 2 ms the PWL ended (at 1 ms, 1 V) in the past: it holds 1 V until the run's
    // time, then ramps to the first new point (2 V), not from where it ended.
    let (mut sim, mut run, mut points) = run_to(2e-3);
    let now = run.time();
    let (ramp_start, ramp_end) = (now + 0.5e-3, now + 1e-3);
    sim.append_waveform(&mut run, "v1", &[(ramp_start, 2.0), (ramp_end, 2.0)])
        .unwrap();
    finish(&mut sim, &mut run, &mut points);
    let t = &points.axis.as_ref().unwrap().values;
    let v = values(&points, "V(in)");
    for (&time, &volts) in t.iter().zip(v) {
        let expected = if time <= 1e-3 {
            time / 1e-3
        } else if time <= now {
            1.0
        } else if time < ramp_start {
            1.0 + (time - now) / (ramp_start - now)
        } else {
            2.0
        };
        assert!(
            (volts - expected).abs() < 1e-12,
            "V(in) = {volts} at {time}, not {expected}"
        );
    }
    // The new corners are time points.
    for corner in [ramp_start, ramp_end] {
        assert!(t.contains(&corner), "no time point at {corner}");
    }
    // The next analysis has the waveform the circuit was built with.
    let spec = Transient::new(0.0, 5e-3);
    let again = sim.transient(&spec).unwrap();
    let built = Simulator::new(circuit()).unwrap().transient(&spec).unwrap();
    assert_eq!(values(&again, "V(in)"), values(&built, "V(in)"));
    assert_eq!(again.axis, built.axis);
}

#[test]
fn appended_points_start_at_the_runs_time_and_do_not_change_it() {
    let (mut sim, mut run, _) = run_to(2e-3);
    let now = run.time();
    let wrong = |sim: &mut Simulator,
                 run: &mut TransientRun,
                 source: &str,
                 points: &[(f64, f64)]| {
        match sim.append_waveform(run, source, points) {
            Err(SimError::LiveInput { reason, .. }) => reason,
            other => panic!("expected an error, got {other:?}"),
        }
    };
    assert!(wrong(&mut sim, &mut run, "V1", &[(now - 1e-6, 1.0)]).contains("before"));
    // At the run's time a point must have the value the waveform has there.
    assert!(wrong(&mut sim, &mut run, "V1", &[(now, 3.0)]).contains("value"));
    // Nor jump there, after a first point that has it.
    assert!(wrong(&mut sim, &mut run, "V1", &[(now, 1.0), (now, 3.0)]).contains("value"));
    sim.append_waveform(&mut run, "V1", &[(now, 1.0), (now + 1e-3, 1.5)])
        .unwrap();
    // Times may not go back, even after the run's time.
    assert!(wrong(&mut sim, &mut run, "V1", &[(now + 0.5e-3, 1.0)]).contains("before"));
    assert!(wrong(&mut sim, &mut run, "V1", &[(now + 2e-3, f64::INFINITY)]).contains("finite"));
    assert!(wrong(&mut sim, &mut run, "V2", &[(now + 1e-3, 1.0)]).contains("PWL"));
    assert!(wrong(&mut sim, &mut run, "R1", &[(now + 1e-3, 1.0)]).contains("source"));
    assert!(wrong(&mut sim, &mut run, "V9", &[(now + 1e-3, 1.0)]).contains("no device"));
    sim.advance(&mut run, 5e-3).unwrap();
    assert!(wrong(&mut sim, &mut run, "V1", &[(6e-3, 1.0)]).contains("finished"));
}
