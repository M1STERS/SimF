//! Operating points that need the pseudo-transient, and `.options steps=strict`.

use std::path::Path;

use simf_core::{Dataset, DcStrategy, Simulator};
use simf_netlist::{ParseOptions, RunSettings, parse, parse_with, prepare, simulate};

fn simulator(source: &str) -> Simulator {
    prepare(&parse(source).unwrap(), &RunSettings::default()).unwrap()
}

fn value(data: &Dataset, signal: &str) -> f64 {
    data.signal(signal).unwrap().values[0]
}

/// A tunnel diode (the usual closed form of its current: a peak of 100 mA at 100 mV, then
/// a valley and the exponential of a diode) behind 5 Ω, biased past its peak. The circuit
/// has one operating point, but as the source rises, or as gmin falls, the voltage has to
/// jump from the peak to it.
#[test]
fn a_tunnel_diode_past_its_peak_needs_the_pseudo_transient() {
    let current =
        |v: f64| 0.1 * (v / 0.1) * (1.0 - v / 0.1).exp() + 1e-6 * ((v / 0.05).exp() - 1.0);
    // The diode's current grows and the resistor's falls between these, by bisection.
    let (mut lo, mut hi) = (0.3f64, 1.0);
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if current(mid) < (1.0 - mid) / 5.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    // It is the only one: the resistor's line is above the diode's current before it.
    assert!((0..3000).all(|k| {
        let v = lo * f64::from(k) / 3000.0;
        current(v) < (1.0 - v) / 5.0
    }));
    for (iterations, needed) in [(100, false), (5, true)] {
        // The source's waveform does not matter to an operating point.
        let mut sim = simulator(&format!(
            "tunnel
V1 in 0 DC 1 PULSE(0 9 1 1 1 1 9)
R1 in a 5
B1 a 0 I=0.1*(V(a)/0.1)*exp(1-V(a)/0.1)+1e-6*(exp(V(a)/0.05)-1)
.op
.options itl1={iterations} reltol=1e-9
"
        ));
        let op = sim.op().unwrap();
        let v = value(&op, "V(a)");
        assert!(
            (v - lo).abs() < 1e-7,
            "itl1={iterations}: {v} instead of {lo}"
        );
        if needed {
            assert_eq!(sim.last_dc_strategy(), Some(DcStrategy::PseudoTransient));
        }
    }
}

/// A thyristor of two transistors, latched on by its trigger resistor.
#[test]
fn a_triggered_thyristor_latches() {
    let op = |iterations: usize| {
        let mut sim = simulator(&format!(
            "thyristor
V1 in 0 50
R1 in a 10
Q1 b g a PM
Q2 g b 0 NM
R2 a g 1k
R3 b 0 1k
RT in b 10k
C1 a 0 1u
L1 a a2 1m
RL a2 0 1meg
.model NM NPN(BF=200 IS=1e-15)
.model PM PNP(BF=100 IS=1e-15)
.op
.options itl1={iterations} reltol=1e-6
"
        ));
        (sim.op().unwrap(), sim.last_dc_strategy().unwrap())
    };
    let (reference, _) = op(100);
    let (found, strategy) = op(5);
    assert_eq!(strategy, DcStrategy::PseudoTransient);
    // On: one junction and a saturated transistor across it, so nearly 5 A.
    let v = value(&found, "V(a)");
    assert!((0.7..1.3).contains(&v), "{v}");
    assert!((value(&found, "I(R1)") - (50.0 - v) / 10.0).abs() < 1e-9);
    for signal in &reference.signals {
        let (a, b) = (value(&found, &signal.name), signal.values[0]);
        assert!(
            (a - b).abs() <= 1e-5 * b.abs() + 1e-9,
            "{}: {a} vs {b}",
            signal.name
        );
    }
}

/// A transient may start at a point only the pseudo-transient finds, and then stays there:
/// the capacitors' charges are those of the operating point.
#[test]
fn a_transient_starts_where_the_pseudo_transient_ends() {
    let mut sim = simulator(
        "tunnel
V1 in 0 1
R1 in a 5
C1 a 0 1n
B1 a 0 I=0.1*(V(a)/0.1)*exp(1-V(a)/0.1)+1e-6*(exp(V(a)/0.05)-1)
.tran 1u
.options itl1=5 reltol=1e-6
",
    );
    let run = simf_core::Transient::new(0.0, 1e-6);
    let data = sim.transient(&run).unwrap();
    assert_eq!(sim.last_dc_strategy(), Some(DcStrategy::PseudoTransient));
    let v = &data.signal("V(a)").unwrap().values;
    assert!(v[0] > 0.3);
    assert!(v.iter().all(|x| (x - v[0]).abs() < 1e-5), "{v:?}");
}

/// Texas Instruments' LMx58B as a follower into 100 Ω on 5 V: nothing but the
/// pseudo-transient finds its operating point. Only where the user has the model.
#[test]
fn a_vendor_op_amp_with_a_heavy_load() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/third-party");
    if !folder.join("lmx58b_lm2904b.lib").is_file() {
        eprintln!("skipped: lmx58b_lm2904b.lib is not in library/third-party");
        return;
    }
    let op = |reltol: &str| {
        let source = format!(
            "follower\nVCC v5 0 5\nVIN in 0 2\nX1 in out v5 0 out LMX58B_LM2904B\nRL out 0 100\n.lib lmx58b_lm2904b.lib\n.op\n.options reltol={reltol}\n"
        );
        let netlist = parse_with(&source, &folder, &ParseOptions::default()).unwrap();
        let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
        let v = value(&sim.op().unwrap(), "V(out)");
        assert_eq!(sim.last_dc_strategy(), Some(DcStrategy::PseudoTransient));
        v
    };
    let (loose, tight) = (op("1e-3"), op("1e-6"));
    assert!((0.0..5.0).contains(&tight));
    assert!((loose - tight).abs() < 1e-3, "{loose} vs {tight}");
}

/// A rectifier that starts to conduct into its charged capacitor: SPICE's rule lets one
/// step of 0.5 ms go over the diode's turn-on. The reference is a run with a relative
/// tolerance of 1e-7.
#[test]
fn strict_steps_follow_a_diode_turning_on_more_closely() {
    let run = |options: &str| {
        let source = format!(
            "rectifier
V1 in 0 SIN(0 10 50)
D1 in out DPWR
C1 out 0 100u
R1 out 0 1k
.model DPWR D(IS=10n N=1.9 RS=0.03)
.tran 0 25m
.options {options}
"
        );
        let mut simulation = simulate(&parse(&source).unwrap()).unwrap();
        simulation.runs.remove(0).datasets.remove(0)
    };
    let at = |data: &Dataset, t: f64| {
        let (x, y) = (
            &data.axis.as_ref().unwrap().values,
            &data.signal("I(D1)").unwrap().values,
        );
        let i = x.partition_point(|&v| v < t).clamp(1, x.len() - 1);
        y[i - 1] + (y[i] - y[i - 1]) * (t - x[i - 1]) / (x[i] - x[i - 1])
    };
    let reference = run("reltol=1e-7");
    let error = |data: &Dataset| {
        (0..2500)
            .map(|k| f64::from(k) * 1e-5)
            .map(|t| (at(data, t) - at(&reference, t)).abs())
            .fold(0.0, f64::max)
    };
    let (default, tighter) = (run("reltol=1e-3"), run("reltol=1e-3 steps=strict"));
    assert_eq!(default, run("reltol=1e-3 steps=spice"));
    assert!(
        error(&tighter) < 0.25 * error(&default),
        "{} against {}",
        error(&tighter),
        error(&default)
    );

    let bad = parse("t\nR1 a 0 1\n.op\n.options steps=fine\n").unwrap();
    assert_eq!(
        simulate(&bad).unwrap_err().to_string(),
        "line 4: option `steps` needs one of spice or strict"
    );
}

/// The transfer function of the same badly scaled model, as a follower into 1 kΩ,
/// against the slope between two operating points. Only where the user has the model.
#[test]
fn the_transfer_function_of_a_badly_scaled_model() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/third-party");
    if !folder.join("lmx58b_lm2904b.lib").is_file() {
        eprintln!("skipped: lmx58b_lm2904b.lib is not in library/third-party");
        return;
    }
    let run = |vin: f64, analysis: &str, signal: &str| {
        let source = format!(
            "follower\nVCC v5 0 5\nVIN in 0 {vin}\nX1 in out v5 0 out LMX58B_LM2904B\nRL out 0 1k\n.lib lmx58b_lm2904b.lib\n{analysis}\n.options reltol=1e-9\n"
        );
        let netlist = parse_with(&source, &folder, &ParseOptions::default()).unwrap();
        let result = simf_netlist::simulate(&netlist).unwrap();
        value(&result.runs[0].datasets[0], signal)
    };
    let slope = (run(2.01, ".op", "V(out)") - run(1.99, ".op", "V(out)")) / 0.02;
    let gain = run(2.0, ".tf V(out) VIN", "Transfer_function");
    assert!((gain - slope).abs() < 1e-5, "{gain} vs {slope}");
}
