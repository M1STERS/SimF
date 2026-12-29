//! A live run played from stored waveforms, as the viewer keeps it: its tables have only the
//! lowest and the highest values of what was played, and yet every reading is that of all the
//! run's points.

use simf_core::elements::{Capacitor, DigitalDriver, Resistor, VoltageSource};
use simf_core::{
    AcSolution, Circuit, Complex64, Dataset, DriverOutput, NodeId, Segment, Settling, SimError,
    Simulator, Solution, Subsystem, Tape, Transient, Watch,
};
use simf_gui::waves::load::Lines;
use simf_gui::waves::{Extremes, Run, Viewer, Waves};

/// A chip whose two outputs change at the times `changes`: which, and high or low.
#[derive(Debug)]
struct Player {
    drivers: Vec<DriverOutput>,
    changes: Vec<(f64, usize, bool)>,
    next: usize,
    due: Vec<(usize, Segment)>,
}

fn level(start: f64, high: bool) -> Segment {
    Segment {
        start,
        ..Segment::constant(f64::from(u8::from(high)), 1.0 / 50.0)
    }
}

impl Subsystem for Player {
    fn name(&self) -> &str {
        "player"
    }
    fn watches(&self) -> &[Watch] {
        &[]
    }
    fn drivers(&self) -> &[DriverOutput] {
        &self.drivers
    }
    fn signals(&self) -> &[String] {
        &[]
    }
    fn reset(&mut self) {
        self.next = 0;
        self.due.clear();
    }
    fn settle(&mut self, _: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        Ok(Vec::new())
    }
    fn start(&mut self, _: &[bool]) -> Result<(), SimError> {
        Ok(())
    }
    fn input_changed(&mut self, _: usize, _: bool, _: f64) {}
    fn next_event(&mut self) -> Option<f64> {
        self.changes.get(self.next).map(|c| c.0)
    }
    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        while let Some(&(at, output, high)) = self.changes.get(self.next).filter(|c| c.0 <= time) {
            self.due.push((output, level(at, high)));
            self.next += 1;
        }
        Ok(false)
    }
    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        out.append(&mut self.due);
    }
    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}
    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<Complex64>) {}
}

/// Two outputs on 5 V, each with a resistor and a capacitor: one a pulse of 11 µs every 37 µs,
/// `count` of them, the other a slower one that overlaps with some, or only once.
fn circuit(count: usize, once: bool) -> Simulator {
    let ground = NodeId::GROUND;
    let mut c = Circuit::new();
    let vdd = c.node("vdd");
    c.add_device(VoltageSource::new("V1", vdd, ground, 5.0).unwrap())
        .unwrap();
    let mut driver = DigitalDriver::new("U1", ground).supplied_by(vdd);
    let mut drivers = Vec::new();
    for (k, farads) in [10e-9, 4e-9].into_iter().enumerate() {
        let (pin, a) = (c.node(&format!("p{k}")), c.node(&format!("a{k}")));
        let output = driver.add_output(pin, 0.0).unwrap();
        driver.push(output, level(0.0, false));
        drivers.push(DriverOutput {
            device: "U1".into(),
            output,
        });
        c.add_device(Resistor::new(format!("R{k}"), pin, a, 950.0).unwrap())
            .unwrap();
        c.add_device(Capacitor::new(format!("C{k}"), a, ground, farads).unwrap())
            .unwrap();
    }
    c.add_device(driver).unwrap();
    let mut changes = Vec::new();
    for k in 0..count {
        let at = 10e-6 + 37e-6 * k as f64;
        changes.extend([(at, 0, true), (at + 11e-6, 0, false)]);
        if k % 5 == 0 && (k == 0 || !once) {
            changes.extend([(at + 3e-6, 1, true), (at + 73e-6, 1, false)]);
        }
    }
    changes.sort_by(|a, b| a.0.total_cmp(&b.0));
    c.add_subsystem(Box::new(Player {
        drivers,
        changes,
        next: 0,
        due: Vec::new(),
    }));
    Simulator::new(c).unwrap()
}

/// A run of `count` pulses: its pieces as a live run hands them over, and all its points.
fn run(count: usize, once: bool) -> (Vec<Tape>, Dataset) {
    let end = 37e-6 * count as f64;
    let spec = Transient::new(1e-3, end);
    let mut sim = circuit(count, once);
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut tapes = vec![run.take_tape()];
    for k in 1..=20 {
        sim.advance(&mut run, end * f64::from(k) / 20.0).unwrap();
        tapes.push(run.take_tape());
    }
    (tapes, circuit(count, once).transient(&spec).unwrap())
}

fn viewer(tapes: Vec<Tape>) -> Viewer {
    let mut tapes = tapes.into_iter();
    let mut viewer = Viewer::new(Waves::live_from(tapes.next().unwrap(), "x"));
    viewer.feed(tapes).unwrap();
    viewer.settle().unwrap();
    viewer
}

fn only(waves: &Waves) -> &Run {
    &waves.plots[0].runs[0]
}

#[test]
fn a_closer_look_has_every_point_of_the_run() {
    let (tapes, all) = run(200, false);
    let viewer = viewer(tapes);
    let (live, whole) = (viewer.waves(), Waves::from_dataset(&all, "x"));
    let (live, whole) = (only(live), only(&whole));
    let end = whole.x_range().unwrap().1;
    assert_eq!(live.x_range(), whole.x_range());
    let (mut folded, mut closer) = (0, 0);
    for (column, signal) in all.signals.iter().enumerate() {
        let name = &signal.name;
        let (table, _) = live.table_of(column);
        folded += usize::from(table.has_merged(0.0, end));
        for (a, b) in [
            (0.0, end),
            (0.31 * end, 0.32 * end),
            (0.5 * end, 0.5 * end),
            (0.9 * end, 2.0 * end),
        ] {
            let close = live.lines(column, a, b);
            let exact = matches!(close, Lines::CloseUp(_));
            let (close, at) = close.table();
            assert!(!close.has_merged(a, b), "{name}");
            // Every point of the run is on its lines: exactly, if they were made again. (Where
            // a signal only moved along a line, the table has its ends.)
            let (points, place) = whole.table_of(column);
            let [low, high] =
                [f64::min, f64::max].map(|f| points.y(place).iter().copied().fold(0.0, f));
            let near = if exact { 0.0 } else { 1e-3 * (high - low) };
            let is = |a: f64, b: f64| (a - b).abs() <= near;
            for k in points.indices(a, b) {
                let (x, y) = (points.x()[k], points.y(place)[k]);
                let read = [close.value_entering(at, x), close.value_leaving(at, x)];
                let read = read.map(|read| read.is_some_and(|read| is(read, y)));
                assert!(read[0] || read[1], "{name} at {x} is not {y}");
            }
            let of = |e: Option<Extremes>| e.map(|e| [e.first, e.last, e.min, e.max]).unwrap();
            let (got, want) = (
                of(live.extremes(column, a, b)),
                of(points.extremes(place, a, b)),
            );
            assert!(
                got.into_iter().zip(want).all(|(a, b)| is(a, b)),
                "{name} {a} {b}: {got:?}, not {want:?}"
            );
            closer += usize::from(exact);
        }
    }
    // (Both nodes of each output and the capacitors' currents, and the supply's.)
    assert!(folded >= 6 && closer >= 18, "{folded}, {closer}");
}

#[test]
fn a_view_of_too_many_points_has_their_extremes() {
    let (tapes, all) = run(4000, false);
    let viewer = viewer(tapes);
    let (live, whole) = (viewer.waves(), Waves::from_dataset(&all, "x"));
    let (live, whole) = (only(live), only(&whole));
    let end = whole.x_range().unwrap().1;
    assert!(all.len() > 1 << 18, "{}", all.len());
    for (column, signal) in all.signals.iter().enumerate() {
        let (points, place) = whole.table_of(column);
        // Ends inside a pulse, so that only a part of it counts.
        for (a, b) in [(0.0, end), (10.0e-6 + 2.3e-6, end - 20.1e-6)] {
            let kept = live.lines(column, a, b).table().0.len();
            assert!(kept < points.len() / 2, "{}: {kept}", signal.name);
            let (got, want) = (
                live.extremes(column, a, b).unwrap(),
                points.extremes(place, a, b).unwrap(),
            );
            assert_eq!((got.first, got.last), (want.first, want.last));
            // (`reltol` of the largest value, as a line between recorded points may miss.)
            let near = 1e-3 * want.min.abs().max(want.max.abs());
            assert!(
                (got.min - want.min).abs() <= near && (got.max - want.max).abs() <= near,
                "{}: {got:?} {want:?}",
                signal.name
            );
        }
    }
}

#[test]
fn a_peak_only_at_the_end_of_a_view_of_too_many_points_counts() {
    // The second output falls once, at 83 µs, and then stays low.
    let (tapes, all) = run(9000, true);
    let viewer = viewer(tapes);
    let whole = Waves::from_dataset(&all, "x");
    let (live, whole) = (only(viewer.waves()), only(&whole));
    let end = whole.x_range().unwrap().1;
    let column = all.signals.iter().position(|s| s.name == "V(a1)").unwrap();
    // 4 µs into a fall whose time constant is 4 µs.
    let a = 87e-6;
    let (points, place) = whole.table_of(column);
    // (Of so many points the view has the kept ones.)
    assert!(matches!(live.lines(column, a, end), Lines::Kept(..)));
    let want = points.extremes(place, a, end).unwrap();
    assert!((1.5..2.2).contains(&want.max), "{want:?}");
    assert_eq!(live.extremes(column, a, end).unwrap().max, want.max);
}
