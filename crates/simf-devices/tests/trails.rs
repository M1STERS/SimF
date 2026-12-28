//! What a large part with diodes and transistors did after the edges before, used again
//! (`simf-core`, `analysis/trails.rs`), against runs with much smaller tolerances and steps and
//! against what the circuit has to do.

use simf_core::elements::{Capacitor, DigitalDriver, Resistor, VoltageSource};
use simf_core::{
    AcSolution, Circuit, Complex64, Dataset, DriverOutput, NodeId, Segment, Settling, SimError,
    SimOptions, Simulator, Solution, Statistics, Subsystem, Transient, Watch,
};
use simf_devices::{Bjt, BjtModel, BjtPolarity, Diode, DiodeModel};

const GND: NodeId = NodeId::GROUND;
const VDD: f64 = 5.0;
const ROUT: f64 = 25.0;

/// (When, which output, high or low), in order.
type Changes = Vec<(f64, usize, bool)>;

/// A chip that sets its outputs at given times.
#[derive(Debug)]
struct Player {
    drivers: Vec<DriverOutput>,
    changes: Changes,
    next: usize,
    due: Vec<(usize, Segment)>,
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

fn level(start: f64, high: bool) -> Segment {
    Segment {
        start,
        ..Segment::constant(f64::from(u8::from(high)), 1.0 / ROUT)
    }
}

/// A circuit on a 5 V supply, `vdd`, being made: with a chip whose outputs, all low at first,
/// are the nodes `pins`.
struct Bench {
    c: Circuit,
    vdd: NodeId,
    pins: Vec<NodeId>,
    parts: usize,
}

impl Bench {
    fn new(outputs: usize) -> Self {
        let mut c = Circuit::new();
        let vdd = c.node("vdd");
        c.add_device(VoltageSource::new("V1", vdd, GND, VDD).unwrap())
            .unwrap();
        let mut driver = DigitalDriver::new("U1", GND).supplied_by(vdd);
        let pins: Vec<NodeId> = (0..outputs).map(|k| c.node(&format!("p{k}"))).collect();
        for &pin in &pins {
            let output = driver.add_output(pin, 0.0).unwrap();
            driver.push(output, level(0.0, false));
        }
        c.add_device(driver).unwrap();
        let mut bench = Self {
            c,
            vdd,
            pins,
            parts: 0,
        };
        // (A second part: a circuit that is all one part is solved as a whole.)
        let half = bench.c.node("half");
        bench.ohms(vdd, half, 1e9);
        bench.ohms(half, GND, 1e9);
        bench
    }

    fn name(&mut self, letter: char) -> String {
        self.parts += 1;
        format!("{letter}{}", self.parts)
    }

    fn ohms(&mut self, p: NodeId, n: NodeId, ohms: f64) {
        let name = self.name('R');
        self.c
            .add_device(Resistor::new(name, p, n, ohms).unwrap())
            .unwrap();
    }

    fn farads(&mut self, p: NodeId, n: NodeId, farads: f64) {
        let name = self.name('C');
        self.c
            .add_device(Capacitor::new(name, p, n, farads).unwrap())
            .unwrap();
    }

    fn led(&mut self, p: NodeId, n: NodeId) {
        let model = DiodeModel {
            is: 1e-18,
            n: 1.8,
            rs: 3.0,
            cjo: 25e-12,
            ..DiodeModel::default()
        };
        let name = self.name('D');
        self.c
            .add_device(Diode::new(name, p, n, model, 1.0).unwrap())
            .unwrap();
    }

    fn npn(&mut self, collector: NodeId, base: NodeId, emitter: NodeId) {
        let model = BjtModel {
            is: 1e-14,
            bf: 200.0,
            vaf: 100.0,
            cje: 20e-12,
            cjc: 8e-12,
            tf: 400e-12,
            tr: 50e-9,
            ..BjtModel::new(BjtPolarity::Npn)
        };
        let name = self.name('Q');
        self.c
            .add_device(Bjt::new(name, (collector, base, emitter), None, model, 1.0).unwrap())
            .unwrap();
    }

    fn run(
        mut self,
        mut changes: Changes,
        spec: &Transient,
        options: SimOptions,
    ) -> (Dataset, Statistics) {
        changes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let driver = |output| DriverOutput {
            device: "U1".into(),
            output,
        };
        self.c.add_subsystem(Box::new(Player {
            drivers: (0..self.pins.len()).map(driver).collect(),
            changes,
            next: 0,
            due: Vec::new(),
        }));
        let mut sim = Simulator::with_options(self.c, options).unwrap();
        let data = sim.transient(spec).unwrap();
        (data, *sim.stats())
    }
}

fn times(data: &Dataset) -> &[f64] {
    &data.axis.as_ref().unwrap().values
}

/// The value of `name` at `t`, read off the line between its points.
fn read(data: &Dataset, name: &str, t: f64) -> f64 {
    let (times, v) = (times(data), &data.signal(name).unwrap().values);
    let k = times.partition_point(|&at| at < t);
    v[k - 1] + (v[k] - v[k - 1]) * (t - times[k - 1]) / (times[k] - times[k - 1])
}

const DIGITS: usize = 3;
const SEGMENTS: usize = 7;
const DWELL: f64 = 40e-6;
const ROUNDS: usize = 10;
/// The segments lit in each digit, as bits.
const LIT: [u8; DIGITS] = [0x5b, 0x06, 0x7f];

/// Digits of LEDs that share their segments, each switched on in turn by a transistor, as a
/// program does it: all off, the segments one after the other, the digit on.
fn display() -> Bench {
    let mut bench = Bench::new(SEGMENTS + DIGITS);
    let pins = bench.pins.clone();
    let commons: Vec<NodeId> = (0..DIGITS)
        .map(|d| bench.c.node(&format!("com{d}")))
        .collect();
    for (k, &pin) in pins[..SEGMENTS].iter().enumerate() {
        let segment = bench.c.node(&format!("s{k}"));
        bench.ohms(pin, segment, 220.0);
        for &common in &commons {
            bench.led(segment, common);
        }
    }
    for (d, &common) in commons.iter().enumerate() {
        let base = bench.c.node(&format!("b{d}"));
        bench.ohms(pins[SEGMENTS + d], base, 1e3);
        bench.npn(common, base, GND);
    }
    bench
}

fn multiplexed(rounds: usize) -> Changes {
    let mut changes = Vec::new();
    for k in 0..rounds * DIGITS {
        let (digit, from) = (k % DIGITS, 5e-6 + k as f64 * DWELL);
        changes.push((from, SEGMENTS + (digit + DIGITS - 1) % DIGITS, false));
        for s in 0..SEGMENTS {
            let at = from + (s + 1) as f64 * 0.5e-6;
            changes.push((at, s, LIT[digit] >> s & 1 == 1));
        }
        changes.push((from + 5e-6, SEGMENTS + digit, true));
    }
    changes
}

/// The largest differences between voltages, and between currents, at the points of `data` and
/// in `exact`, later than `after` after an edge.
fn errors(data: &Dataset, exact: &Dataset, (edges, after): (&[f64], f64)) -> (f64, f64) {
    let (mut volts, mut amperes) = (0.0f64, 0.0f64);
    for signal in &data.signals {
        let largest = if signal.name.starts_with("V(") {
            &mut volts
        } else {
            &mut amperes
        };
        let (at, all) = (times(exact), &exact.signal(&signal.name).unwrap().values);
        let mut k = 1;
        for (&t, &v) in times(data).iter().zip(&signal.values).skip(1) {
            let edge = edges.partition_point(|&e| e <= t);
            if edge > 0 && t - edges[edge - 1] < after {
                continue;
            }
            while at[k] < t && k + 1 < at.len() {
                k += 1;
            }
            let wanted = all[k - 1] + (all[k] - all[k - 1]) * (t - at[k - 1]) / (at[k] - at[k - 1]);
            *largest = largest.max((v - wanted).abs());
        }
    }
    (volts, amperes)
}

#[test]
fn a_multiplexed_display_is_as_exact_as_without() {
    let changes = multiplexed(ROUNDS);
    let edges: Vec<f64> = changes.iter().map(|c| c.0).collect();
    let tstop = (ROUNDS * DIGITS) as f64 * DWELL;
    let spec = Transient::new(1e-6, tstop);
    let strict = SimOptions {
        reltol: 1e-5,
        vntol: 1e-8,
        abstol: 1e-14,
        trtol: 0.07,
        ..SimOptions::default()
    };
    let fine = Transient {
        tmax: Some(0.1e-6),
        ..spec.clone()
    };
    let without = SimOptions {
        waveforms: false,
        ..SimOptions::default()
    };
    let (exact, stats) = display().run(
        changes.clone(),
        &fine,
        SimOptions {
            waveforms: false,
            ..strict
        },
    );
    assert_eq!((stats.steps_hinted, stats.steps_repeated), (0, 0));
    let (solved, stats) = display().run(changes.clone(), &spec, without);
    assert_eq!((stats.steps_hinted, stats.steps_repeated), (0, 0));
    let each = stats.newton_iterations as f64 / stats.accepted_steps as f64;
    let (data, stats) = display().run(changes, &spec, SimOptions::default());
    assert!(stats.steps_repeated > 1000, "{stats:?}");
    let hinted = stats.newton_iterations as f64 / stats.accepted_steps as f64;
    assert!(hinted < 0.6 * each, "{hinted}, not much less than {each}");
    // From where nothing jumps any more on; and once the charges have moved, where it is more
    // exact by far. (The points are others, so the error at the worst of them is not the same
    // either.)
    for after in [1e-12, 0.2e-6] {
        let [(volts, amperes), (most_volts, most_amperes)] =
            [&data, &solved].map(|data| errors(data, &exact, (&edges, after)));
        assert!(volts < 1.2 * most_volts, "{volts}, not {most_volts}");
        assert!(
            amperes < 1.2 * most_amperes,
            "{amperes}, not {most_amperes}"
        );
    }
}

#[test]
fn a_flip_flop_is_not_led_to_its_other_state() {
    // Two transistors that hold each other off or on. Output 0 sets it and output 1 resets it,
    // in turn; the edges of output 2, on a load it is coupled to, come in either state.
    let mut bench = Bench::new(3);
    let (vdd, pins) = (bench.vdd, bench.pins.clone());
    let nodes: Vec<NodeId> = ["q", "nq", "bq", "bnq"]
        .iter()
        .map(|n| bench.c.node(n))
        .collect();
    let [q, nq, bq, bnq] = nodes[..] else {
        unreachable!()
    };
    for (collector, base, other) in [(q, bq, nq), (nq, bnq, q)] {
        bench.ohms(vdd, collector, 1e3);
        bench.ohms(other, base, 1e4);
        bench.farads(collector, GND, 50e-12);
        bench.npn(collector, base, GND);
    }
    // High on output 0 turns the transistor of nq on, so that q goes high.
    bench.ohms(pins[0], bnq, 2e3);
    bench.ohms(pins[1], bq, 2e3);
    for k in 0..8 {
        let load = bench.c.node(&format!("load{k}"));
        bench.ohms(pins[2], load, 1e3);
        bench.led(load, GND);
        bench.farads(load, if k == 0 { q } else { GND }, 10e-12);
    }
    let period = 100e-6;
    let mut changes = Changes::new();
    for k in 0..40 {
        let from = 10e-6 + k as f64 * period;
        changes.push((from, k % 2, true));
        changes.push((from + 10e-6, k % 2, false));
        for pulse in 0..4 {
            let at = from + 20e-6 + pulse as f64 * 20e-6;
            changes.push((at, 2, true));
            changes.push((at + 10e-6, 2, false));
        }
    }
    // With 2 kΩ to ground at each base, the current that is left of 5 V over 11 kΩ still
    // saturates the transistor; the other is off.
    let spec = Transient::new(1e-6, 41.0 * period);
    let (data, stats) = bench.run(changes, &spec, SimOptions::default());
    for k in 0..40 {
        for after in [15e-6, 25e-6, 35e-6, 75e-6, 85e-6, 95e-6] {
            let t = 10e-6 + k as f64 * period + after;
            let (q, nq) = (read(&data, "V(q)", t), read(&data, "V(nq)", t));
            let set = k % 2 == 0;
            let (high, low) = if set { (q, nq) } else { (nq, q) };
            assert!(high > 4.0 && low < 0.3, "q {q}, nq {nq} at {t:e} s");
        }
    }
    assert!(stats.steps_repeated > 1000, "{stats:?}");
}
