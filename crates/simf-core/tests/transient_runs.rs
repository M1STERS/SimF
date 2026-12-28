//! A transient run in pieces (`Simulator::begin_transient` and `Simulator::advance`):
//! where the pieces are cut never changes the steps, an open-ended run goes on past
//! `tstop`, every event comes out once, and an error ends the run.

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::subsystem::{DriverOutput, Watch};
use simf_core::waveform::{Pulse, SourceValue, Waveform};
use simf_core::{
    AcSolution, Circuit, Dataset, Event, NodeId, Progress, Segment, Settling, SimError, Simulator,
    Solution, Subsystem, Transient, TransientRun,
};

const GND: NodeId = NodeId::GROUND;

/// A subsystem without pins that makes a change every `period` (a breakpoint, so the
/// steps land on it), reports an event "tick" there and one "late" dated 0.3 periods
/// before it (as a part that tells of something after the fact), and fails at its
/// first change at or after `fail_at`.
#[derive(Debug)]
struct Ticker {
    period: f64,
    next: f64,
    fail_at: f64,
    events: Vec<(f64, String)>,
}

impl Ticker {
    fn new(period: f64, fail_at: f64) -> Self {
        Self {
            period,
            next: period,
            fail_at,
            events: Vec::new(),
        }
    }
}

impl Subsystem for Ticker {
    fn name(&self) -> &str {
        "ticker"
    }
    fn watches(&self) -> &[Watch] {
        &[]
    }
    fn drivers(&self) -> &[DriverOutput] {
        &[]
    }
    fn signals(&self) -> &[String] {
        &[]
    }
    fn reset(&mut self) {
        self.next = self.period;
        self.events.clear();
    }
    fn settle(&mut self, _: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        Ok(Vec::new())
    }
    fn start(&mut self, _: &[bool]) -> Result<(), SimError> {
        Ok(())
    }
    fn input_changed(&mut self, _: usize, _: bool, _: f64) {}
    fn next_event(&mut self) -> Option<f64> {
        Some(self.next)
    }
    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        while self.next <= time {
            if self.next >= self.fail_at {
                return Err(SimError::Subsystem(format!(
                    "ticker failed at {}",
                    self.next
                )));
            }
            self.events.push((self.next, "tick".into()));
            self.events
                .push((self.next - 0.3 * self.period, "late".into()));
            self.next += self.period;
        }
        Ok(false)
    }
    fn take_changes(&mut self, _: &mut Vec<(usize, Segment)>) {}
    fn take_events(&mut self, out: &mut Vec<(f64, String)>) {
        out.append(&mut self.events);
    }
    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}
    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<simf_core::Complex64>) {}
}

/// `V1 in 0 PULSE(0 1 0.2m 1u 1u 0.4m 1m); R1 in out 1k; C1 out 0 100n`, with a ticker
/// of period 0.37 ms that fails at `fail_at`.
fn circuit(fail_at: f64) -> Circuit {
    let pulse = Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 1.0,
        delay: 0.2e-3,
        rise: 1e-6,
        fall: 1e-6,
        width: 0.4e-3,
        period: 1e-3,
        cycles: None,
    });
    let mut circuit = Circuit::new();
    let (input, out) = (circuit.node("in"), circuit.node("out"));
    circuit
        .add_device(
            VoltageSource::with_value("V1", input, GND, SourceValue::waveform(pulse)).unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", out, GND, 100e-9).unwrap())
        .unwrap();
    circuit.add_subsystem(Box::new(Ticker::new(0.37e-3, fail_at)));
    circuit
}

/// Appends the points of `more` to `into`.
fn append(into: &mut Dataset, more: Dataset) {
    let axis = into.axis.as_mut().expect("a transient has a time axis");
    axis.values
        .extend(more.axis.expect("a transient has a time axis").values);
    assert_eq!(into.signals.len(), more.signals.len());
    for (signal, other) in into.signals.iter_mut().zip(more.signals) {
        assert_eq!(signal.name, other.name);
        signal.values.extend(other.values);
    }
}

/// The values of every signal as bits, so that two runs compare exactly.
fn bits(dataset: &Dataset) -> Vec<(String, Vec<u64>)> {
    dataset
        .axis
        .iter()
        .chain(&dataset.signals)
        .map(|s| {
            (
                s.name.clone(),
                s.values.iter().map(|v| v.to_bits()).collect(),
            )
        })
        .collect()
}

/// Events in time order, those of the same time in the order they came: what the
/// batch run lists.
fn in_time_order(mut events: Vec<Event>) -> Vec<Event> {
    events.sort_by(|a, b| a.time.total_cmp(&b.time));
    events
}

/// Runs `spec` in pieces, each up to the time `next_until` gives for the run's time
/// and the piece's number, and returns the points and the events taken after each.
fn in_pieces(
    sim: &mut Simulator,
    spec: &Transient,
    mut next_until: impl FnMut(f64, usize) -> f64,
) -> (Dataset, Vec<Event>) {
    let mut run = sim.begin_transient(spec).unwrap();
    let mut points = run.take_points();
    let mut events = run.take_events();
    let mut piece = 0;
    loop {
        let until = next_until(run.time(), piece);
        piece += 1;
        let progress = sim.advance(&mut run, until).unwrap();
        append(&mut points, run.take_points());
        events.extend(run.take_events());
        if progress == Progress::Finished {
            break;
        }
        assert!(piece < 10_000_000, "the run does not end");
    }
    (points, events)
}

/// A simple deterministic sequence in [0, 1).
fn lcg(seed: &mut u64) -> f64 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*seed >> 11) as f64 / (1u64 << 53) as f64
}

const TSTOP: f64 = 4e-3;

#[test]
fn a_run_cut_into_pieces_gives_the_batch_results() {
    let spec = Transient::new(0.0, TSTOP);
    let batch = Simulator::new(circuit(f64::INFINITY))
        .unwrap()
        .transient(&spec)
        .unwrap();
    assert!(batch.len() > 100);
    assert!(batch.events.iter().any(|e| e.what == "late"));

    // One piece, to tstop and far past it.
    for until in [TSTOP, 1.0] {
        let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
        let (points, events) = in_pieces(&mut sim, &spec, |_, _| until);
        assert_eq!(bits(&points), bits(&batch), "one piece to {until}");
        assert_eq!(in_time_order(events), batch.events, "one piece to {until}");
    }

    // One step at a time: each piece ends just after the run's time.
    let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
    let (points, events) = in_pieces(&mut sim, &spec, |t, _| t.next_up());
    assert_eq!(bits(&points), bits(&batch), "one step at a time");
    assert_eq!(in_time_order(events), batch.events, "one step at a time");
    // The run gave its events; the simulator kept none of them.
    assert!(sim.events().is_empty(), "{:?}", sim.events());

    // Cut by the caller after each number of steps, whatever the time.
    for steps in [1, 7] {
        let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
        let mut run = sim.begin_transient(&spec).unwrap();
        let mut points = run.take_points();
        let mut events = run.take_events();
        let mut pieces = 0;
        loop {
            pieces += 1;
            let mut left = steps;
            let progress = sim
                .advance_while(&mut run, f64::INFINITY, &mut || {
                    left -= 1;
                    left >= 0
                })
                .unwrap();
            append(&mut points, run.take_points());
            events.extend(run.take_events());
            if progress == Progress::Finished {
                break;
            }
            assert_eq!(left, -1, "a piece asks before each step, and ends at a no");
        }
        assert!(pieces > 100 / steps, "{pieces} pieces of {steps}");
        assert_eq!(bits(&points), bits(&batch), "{steps} steps at a time");
        assert_eq!(in_time_order(events), batch.events, "{steps} at a time");
    }

    // The batch transient ends at tstop, open-ended or not.
    let mut open = spec.clone();
    open.open_ended = true;
    let ended = Simulator::new(circuit(f64::INFINITY))
        .unwrap()
        .transient(&open)
        .unwrap();
    assert_eq!(
        bits(&ended),
        bits(&batch),
        "a batch transient marked open-ended"
    );

    // Pieces ending exactly on the pulse's corners and the ticker's changes, and on
    // times between them.
    let corners: Vec<f64> = (0..4)
        .flat_map(|k| {
            let start = 0.2e-3 + k as f64 * 1e-3;
            [start, start + 1e-6, start + 0.401e-3, start + 0.402e-3]
        })
        .chain((1..10).map(|k| k as f64 * 0.37e-3))
        .collect();
    let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
    let (points, events) = in_pieces(&mut sim, &spec, |_, piece| {
        corners.get(piece).copied().unwrap_or(TSTOP)
    });
    assert_eq!(bits(&points), bits(&batch), "pieces ending on corners");
    assert_eq!(
        in_time_order(events),
        batch.events,
        "pieces ending on corners"
    );

    // Random pieces, from tiny to long.
    for mut seed in [1u64, 2, 3] {
        let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
        let (points, events) = in_pieces(&mut sim, &spec, |t, _| {
            t + TSTOP * 10f64.powf(-6.0 + 6.0 * lcg(&mut seed)) * 0.2
        });
        assert_eq!(bits(&points), bits(&batch), "random pieces, seed {seed}");
        assert_eq!(in_time_order(events), batch.events, "random pieces");
    }
}

#[test]
fn a_piece_that_ends_before_the_runs_time_takes_no_step() {
    let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
    let mut run = sim.begin_transient(&Transient::new(0.0, TSTOP)).unwrap();
    assert_eq!(run.time(), 0.0);
    assert_eq!(run.take_points().len(), 1, "the operating point");
    assert_eq!(
        sim.advance(&mut run, 0.0).unwrap(),
        Progress::Running { time: 0.0 }
    );
    assert_eq!(
        sim.advance(&mut run, -1.0).unwrap(),
        Progress::Running { time: 0.0 }
    );
    assert!(run.take_points().is_empty());

    let progress = sim.advance(&mut run, 1e-3).unwrap();
    let time = run.time();
    assert!(
        time >= 1e-3,
        "the last step ends at or after the piece's end"
    );
    assert_eq!(progress, Progress::Running { time });
    let taken = run.take_points();
    assert_eq!(taken.axis.unwrap().values.last(), Some(&time));
    assert_eq!(
        sim.advance(&mut run, 0.5e-3).unwrap(),
        Progress::Running { time }
    );
    assert!(run.take_points().is_empty());

    // Once finished, a run takes no more steps.
    assert_eq!(sim.advance(&mut run, TSTOP).unwrap(), Progress::Finished);
    assert_eq!(run.time(), TSTOP);
    assert!(run.is_finished());
    run.take_points();
    assert_eq!(sim.advance(&mut run, 1.0).unwrap(), Progress::Finished);
    assert!(run.take_points().is_empty());
}

#[test]
fn an_open_ended_run_goes_on_past_tstop() {
    // tstop is not on a corner of the pulse, so a point at it would be a breakpoint.
    let tstop = 0.47e-3;
    let spec = Transient {
        open_ended: true,
        ..Transient::new(0.0, tstop)
    };
    let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut points = run.take_points();
    for until in [10.0 * tstop, 100.0 * tstop, 1000.0 * tstop] {
        let progress = sim.advance(&mut run, until).unwrap();
        assert!(matches!(progress, Progress::Running { time } if time >= until));
        assert!(!run.is_finished());
        append(&mut points, run.take_points());
    }
    let times = &points.axis.as_ref().unwrap().values;
    assert!(times.windows(2).all(|w| w[1] > w[0]));
    assert!(
        !times.contains(&tstop),
        "tstop is not a breakpoint of an open-ended run"
    );
    // The pulse's corners are still time points, late in the run too.
    for k in [3usize, 100, 400] {
        let rise = 0.2e-3 + k as f64 * 1e-3;
        assert!(
            times.iter().any(|&t| (t - rise).abs() < 1e-15),
            "no time point at the rise {rise}"
        );
    }
    // The steps keep the scale tstop gives (at most tstop/50).
    let largest = times.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
    assert!(
        largest <= tstop / 50.0 * (1.0 + 1e-12),
        "largest step {largest}"
    );
}

#[test]
fn an_error_comes_out_once_then_the_run_is_finished() {
    let spec = Transient::new(0.0, TSTOP);
    let fail_at = 5.0 * 0.37e-3;
    let batch = Simulator::new(circuit(fail_at)).unwrap().transient(&spec);
    let Err(SimError::Subsystem(message)) = batch else {
        panic!("expected the ticker's error, got {batch:?}");
    };

    let mut sim = Simulator::new(circuit(fail_at)).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let error = sim.advance(&mut run, TSTOP).unwrap_err();
    assert_eq!(error, SimError::Subsystem(message));
    assert!(run.is_finished());
    // The events of the four ticks before it were kept too.
    assert_eq!(run.take_events().len(), 8);
    // The points before the error were kept.
    let points = run.take_points();
    let last = *points.axis.unwrap().values.last().unwrap();
    assert!(last > 4.0 * 0.37e-3 && last <= fail_at, "last point {last}");
    assert_eq!(sim.advance(&mut run, TSTOP).unwrap(), Progress::Finished);
    assert!(run.take_points().is_empty());
}

#[test]
fn a_run_ends_when_the_simulator_runs_another_analysis() {
    let mut sim = Simulator::new(circuit(f64::INFINITY)).unwrap();
    let mut run = sim.begin_transient(&Transient::new(0.0, TSTOP)).unwrap();
    sim.advance(&mut run, 1e-3).unwrap();
    sim.op().unwrap();
    let error = sim.advance(&mut run, 2e-3).unwrap_err();
    assert!(
        matches!(&error, SimError::InvalidTransient(m) if m.contains("another analysis")),
        "{error:?}"
    );
    // A run begun later is not affected by the one before.
    let mut second = sim.begin_transient(&Transient::new(0.0, TSTOP)).unwrap();
    assert_eq!(sim.advance(&mut second, TSTOP).unwrap(), Progress::Finished);
    // Like any run that failed, the first one is finished.
    assert!(run.is_finished());
    assert_eq!(sim.advance(&mut run, 3e-3).unwrap(), Progress::Finished);
}

#[test]
fn a_simulator_and_its_run_can_move_to_another_thread() {
    fn movable<T: Send + 'static>() {}
    movable::<Simulator>();
    movable::<TransientRun>();
}
