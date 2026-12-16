//! A `RunControl` watches a run and stops it: every analysis ends with `Stopped` once
//! it is stopped, its progress follows the run, and a control that never stops changes
//! nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::{Pulse, SourceValue, Waveform};
use simf_core::{
    AcScale, AcSweep, Circuit, Dataset, DcSweep, NodeId, Progress, RunControl, SimError, Simulator,
    Transient,
};

const GND: NodeId = NodeId::GROUND;

/// A pulse into an RC low-pass filter.
fn rc() -> Simulator {
    let mut circuit = Circuit::new();
    let (input, out) = (circuit.node("in"), circuit.node("out"));
    let pulse = Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 1.0,
        delay: 1e-4,
        rise: 1e-6,
        fall: 1e-6,
        width: 5e-4,
        period: 1e-3,
        cycles: None,
    });
    let value = SourceValue::waveform(pulse).with_ac(1.0, 0.0);
    circuit
        .add_device(VoltageSource::with_value("V1", input, GND, value).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", out, GND, 100e-9).unwrap())
        .unwrap();
    Simulator::new(circuit).unwrap()
}

fn sweep(points: usize) -> DcSweep {
    DcSweep {
        source: "V1".into(),
        start: 0.0,
        stop: points as f64 - 1.0,
        step: 1.0,
    }
}

fn decades(points: usize) -> AcSweep {
    AcSweep {
        scale: AcScale::Decade,
        points,
        start: 1.0,
        stop: 1e6,
    }
}

fn tran() -> Transient {
    Transient::new(1e-5, 3e-3)
}

fn bits(dataset: &Dataset) -> Vec<Vec<u64>> {
    dataset
        .axis
        .iter()
        .chain(&dataset.signals)
        .map(|s| s.values.iter().map(|v| v.to_bits()).collect())
        .collect()
}

fn watched(control: &Arc<RunControl>) -> Simulator {
    let mut sim = rc();
    sim.set_control(Some(control.clone()));
    sim
}

#[test]
fn a_stopped_control_ends_every_analysis() {
    let control = Arc::new(RunControl::new());
    control.stop();
    let mut sim = watched(&control);
    assert_eq!(sim.op().unwrap_err(), SimError::Stopped);
    assert_eq!(sim.dc_sweep(&sweep(5)).unwrap_err(), SimError::Stopped);
    assert_eq!(sim.ac(&decades(5)).unwrap_err(), SimError::Stopped);
    assert_eq!(sim.transient(&tran()).unwrap_err(), SimError::Stopped);
    // Without the control, the same simulator runs again.
    sim.set_control(None);
    assert!(sim.transient(&tran()).is_ok());
}

#[test]
fn progress_reaches_one_at_the_end() {
    let control = Arc::new(RunControl::new());
    let mut sim = watched(&control);
    sim.dc_sweep(&sweep(7)).unwrap();
    assert_eq!(control.fraction(), 1.0);
    sim.op().unwrap();
    assert_eq!(
        control.fraction(),
        0.0,
        "an operating point has no fraction"
    );
    sim.ac(&decades(5)).unwrap();
    assert_eq!(control.fraction(), 1.0);
    sim.op().unwrap();
    sim.transient(&tran()).unwrap();
    assert_eq!(control.fraction(), 1.0);
}

#[test]
fn a_transient_in_pieces_reports_its_time_and_stops_between_them() {
    let control = Arc::new(RunControl::new());
    let mut sim = watched(&control);
    let spec = tran();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut before = 0.0;
    for k in 1..=10 {
        let until = spec.tstop * k as f64 / 20.0;
        let Progress::Running { time } = sim.advance(&mut run, until).unwrap() else {
            panic!("finished early");
        };
        assert_eq!(control.fraction(), time / spec.tstop);
        assert!(control.fraction() > before);
        before = control.fraction();
    }
    let kept = run.take_points();
    assert!(kept.len() > 10);
    control.stop();
    assert_eq!(
        sim.advance(&mut run, spec.tstop).unwrap_err(),
        SimError::Stopped
    );
    assert!(run.is_finished());
    assert!(run.take_points().is_empty(), "no point after the stop");
}

/// Stops the control from another thread as soon as the run reports progress, and
/// returns the result of `analysis`, which must be long enough to be caught midway.
fn stopped_midway<T: Send + 'static>(
    analysis: impl FnOnce(&mut Simulator) -> Result<T, SimError> + Send + 'static,
) -> Result<T, SimError> {
    let control = Arc::new(RunControl::new());
    // Set when the analysis has returned, so that a run that never reports progress
    // fails the test below instead of leaving the watcher waiting for ever.
    let done = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (control, done) = (control.clone(), done.clone());
        thread::spawn(move || {
            while control.fraction() == 0.0 && !done.load(Ordering::Relaxed) {
                std::hint::spin_loop();
            }
            control.stop();
        })
    };
    let mut sim = watched(&control);
    let result = analysis(&mut sim);
    done.store(true, Ordering::Relaxed);
    watcher.join().unwrap();
    assert!(control.fraction() < 1.0, "the run ended before the stop");
    result
}

#[test]
fn sweeps_and_transients_stop_midway() {
    let result = stopped_midway(|sim| sim.dc_sweep(&sweep(200_000)));
    assert_eq!(result.unwrap_err(), SimError::Stopped);
    let result = stopped_midway(|sim| sim.ac(&decades(40_000)));
    assert_eq!(result.unwrap_err(), SimError::Stopped);
    let result = stopped_midway(|sim| sim.transient(&Transient::new(1e-8, 1.0)));
    assert_eq!(result.unwrap_err(), SimError::Stopped);
}

#[test]
fn a_control_that_never_stops_changes_nothing() {
    let control = Arc::new(RunControl::new());
    let (mut plain, mut sim) = (rc(), watched(&control));
    assert_eq!(bits(&plain.op().unwrap()), bits(&sim.op().unwrap()));
    assert_eq!(
        bits(&plain.dc_sweep(&sweep(9)).unwrap()),
        bits(&sim.dc_sweep(&sweep(9)).unwrap())
    );
    assert_eq!(
        bits(&plain.ac(&decades(10)).unwrap()),
        bits(&sim.ac(&decades(10)).unwrap())
    );
    assert_eq!(
        bits(&plain.transient(&tran()).unwrap()),
        bits(&sim.transient(&tran()).unwrap())
    );
}
