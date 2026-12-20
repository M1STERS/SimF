//! The components shipped with SimF, checked against the equations they model.
//! They are written in TOML, with no Rust of their own.

use simf_core::{Dataset, Event};
use simf_netlist::{Simulation, parse, simulate};

fn run(netlist: &str) -> Simulation {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    simulate(&netlist).unwrap_or_else(|e| panic!("{e}"))
}

/// The values of `signal` in analysis `analysis` of run `run`.
fn values(simulation: &Simulation, run: usize, analysis: usize, signal: &str) -> Vec<f64> {
    simulation.runs[run].datasets[analysis]
        .signal(signal)
        .unwrap_or_else(|| panic!("no signal {signal}"))
        .values
        .clone()
}

/// Runs the netlist's only analysis, a `.tran`, and gives its results and the rules
/// that fired, with their times.
fn transient(netlist: &str) -> (Dataset, Vec<Event>) {
    let mut simulation = run(netlist);
    let dataset = simulation.runs.remove(0).datasets.remove(0);
    let events = dataset.events.clone();
    (dataset, events)
}

/// The times at which the rule `name` fired, after time 0 (the operating point).
fn times(events: &[Event], name: &str) -> Vec<f64> {
    events
        .iter()
        .filter(|e| e.what == name && e.time > 0.0)
        .map(|e| e.time)
        .collect()
}

fn relative(value: f64, expected: f64) -> f64 {
    (value - expected).abs() / expected.abs()
}

#[test]
fn ntc_follows_the_b_parameter_equation() {
    let temperatures = [-40.0, 0.0, 25.0, 60.0, 100.0, 150.0];
    let list: Vec<String> = temperatures.iter().map(f64::to_string).collect();
    let simulation = run(&format!(
        "ntc divider
V1 in 0 5
R1 in out 10k
X1 out 0 ntc temp={{t}}
.param t=25
.step param t list {}
.op
",
        list.join(" ")
    ));
    for (k, t) in temperatures.into_iter().enumerate() {
        let r = 10e3 * (3950.0 * (1.0 / (t + 273.15) - 1.0 / 298.15)).exp();
        let expected = 5.0 * r / (10e3 + r);
        let v = values(&simulation, k, 0, "V(out)")[0];
        assert!(
            relative(v, expected) < 1e-9,
            "{t} degC: {v}, expected {expected}"
        );
    }
    // Outside the range the file gives.
    let error = parse("t\nV1 in 0 5\nR1 in out 10k\nX1 out 0 ntc temp=200\n.op\n")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("line 4: the parameter `temp` of `ntc` must be at most 150, got 200"),
        "{error}"
    );
}

#[test]
fn potentiometer_wiper_is_at_position_times_the_voltage() {
    let positions = [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0];
    let list: Vec<String> = positions.iter().map(f64::to_string).collect();
    let simulation = run(&format!(
        "potentiometer
V1 a 0 1
X1 a w 0 potentiometer r=10k position={{p}}
.param p=0.5
.step param p list {}
.op
",
        list.join(" ")
    ));
    for (k, p) in positions.into_iter().enumerate() {
        let v = values(&simulation, k, 0, "V(w)")[0];
        // At the ends, each half keeps rmin = 1 mΩ of the 10 kΩ track.
        let tolerance = if p == 0.0 || p == 1.0 { 1.1e-7 } else { 1e-9 };
        assert!((v - p).abs() < tolerance, "position {p}: {v}");
    }
}

/// An astable 555: Ra from the supply to DISCHARGE, Rb from DISCHARGE to the capacitor,
/// THRESHOLD and TRIGGER on the capacitor.
const ASTABLE: &str = "555 astable
V1 vcc 0 5
Ra vcc dis 20k
Rb dis c 10k
C1 c 0 10n
X1 0 c out vcc ctrl c dis vcc timer555
RL out 0 10k
.ic V(c)=0
.tran 1u 2m
";

/// The time the capacitor of an astable 555 on 5 V takes to discharge from 2/3 to 1/3 of
/// the supply: through Rb + Ra‖rdis (rdis = 10 Ω, the discharge switch) towards the
/// voltage Ra and rdis divide the supply to.
fn astable_low(ra: f64, rb: f64, c: f64) -> f64 {
    let rdis = 10.0;
    let (rth, vth) = (ra * rdis / (ra + rdis), 5.0 * rdis / (ra + rdis));
    (rb + rth) * c * ((10.0 / 3.0 - vth) / (5.0 / 3.0 - vth)).ln()
}

/// The times an astable's output rose (after its first fall, as a start from power-on
/// adds one in its first step) and fell, after its first fall: each high time
/// `falls[k] - rises[k - 1]`, each low time `rises[k - 1] - falls[k - 1]`.
fn astable_edges(events: &[Event]) -> (Vec<f64>, Vec<f64>) {
    let falls = times(events, "X1:threshold");
    let first = *falls
        .first()
        .unwrap_or_else(|| panic!("no fall: {events:?}"));
    let rises = times(events, "X1:trigger")
        .into_iter()
        .filter(|&t| t > first)
        .collect();
    (rises, falls)
}

/// Checks an astable 555 (Ra = 20k, Rb = 10k, C = 10n on 5 V, from C at 0 V) against the
/// datasheet's period.
fn check_astable(dataset: &Dataset, events: &[Event]) {
    let (ra, rb, c) = (20e3, 10e3, 10e-9);
    let (rises, falls) = astable_edges(events);
    assert!(rises.len() >= 6 && falls.len() >= 6, "{events:?}");
    // From 0 V, the first charge to 2/3 of the supply takes ln(3)·(Ra+Rb)·C; from
    // then on the capacitor swings between 1/3 and 2/3.
    let first = falls[0];
    assert!(relative(first, 3f64.ln() * (ra + rb) * c) < 5e-3, "{first}");
    // The datasheet's formulas, which take the discharge switch as ideal.
    let high = 2f64.ln() * (ra + rb) * c;
    let low = 2f64.ln() * rb * c;
    let low_exact = astable_low(ra, rb, c);
    // The output falls at each threshold event and rises at the trigger event after it.
    for k in 1..falls.len().min(rises.len()) {
        let t_low = rises[k - 1] - falls[k - 1];
        let t_high = falls[k] - rises[k - 1];
        assert!(
            relative(t_high, high) < 5e-3,
            "high {t_high}, expected {high}"
        );
        assert!(relative(t_low, low) < 5e-3, "low {t_low}, expected {low}");
        // Charging has no such correction; discharging, the one above.
        assert!(
            relative(t_high, high) < 1e-4,
            "high {t_high}, exactly {high}"
        );
        assert!(
            relative(t_low, low_exact) < 1e-4,
            "low {t_low}, exactly {low_exact}"
        );
    }
    // The output swings to the rails through 10 Ω into the 10 kΩ load.
    let out = dataset.signal("V(out)").unwrap();
    let peak = out.values.iter().copied().fold(f64::MIN, f64::max);
    assert!((peak - 5.0 * 10e3 / (10e3 + 10.0)).abs() < 1e-9, "{peak}");
}

#[test]
fn timer555_astable_keeps_the_datasheet_period() {
    let (dataset, events) = transient(ASTABLE);
    check_astable(&dataset, &events);
}

/// An astable has no operating point: with no `.ic`, its transient starts from
/// power-on, the capacitor at 0 V as `.ic V(c)=0` would have it, and says so.
#[test]
fn timer555_astable_runs_from_power_on() {
    let netlist = ASTABLE.replace(".ic V(c)=0\n", "");
    assert_ne!(netlist, ASTABLE);
    let mut simulation = run(&netlist);
    assert_eq!(simulation.warnings.len(), 1, "{:?}", simulation.warnings);
    assert!(
        simulation.warnings[0].starts_with("the circuit has no operating point (the rules `X1:")
            && simulation.warnings[0].contains("starts from power-on"),
        "{}",
        simulation.warnings[0]
    );
    let dataset = simulation.runs.remove(0).datasets.remove(0);
    let events = dataset.events.clone();
    check_astable(&dataset, &events);
}

/// A capacitor's `ic=` applies to a start from power-on as to one with `uic`, and the
/// warning about `ic=` without `uic` says so.
#[test]
fn an_ic_on_the_astable_s_capacitor_applies_from_power_on() {
    let netlist = ASTABLE
        .replace(".ic V(c)=0\n", "")
        .replace("C1 c 0 10n", "C1 c 0 10n ic=1");
    let fallen = run(&netlist);
    let asked = run(&netlist.replace(".tran 1u 2m", ".tran 1u 2m uic"));
    assert_eq!(fallen.runs[0].datasets[0], asked.runs[0].datasets[0]);
    let warning = fallen
        .warnings
        .iter()
        .find(|w| w.starts_with("`C1`"))
        .unwrap_or_else(|| panic!("{:?}", fallen.warnings));
    assert!(
        warning
            .contains("ic= only applies to a `.tran` with `uic` or one that starts from power-on"),
        "{warning}"
    );
}

/// The astable of the user's report, as the window's Play runs it (`.tran 0 1`, no
/// `.ic`): a 1 µF capacitor on 1k and 220k, 10 nF on CONTROL, an LED on the output.
#[test]
fn the_users_astable_runs_with_play_s_default() {
    let (ra, rb, c) = (1e3, 220e3, 1e-6);
    let (_, events) = transient(
        "555 astable with an LED
V1 vcc 0 5
R1 vcc dis 1k
R2 dis c 220k
C1 c 0 1u
C2 ctrl 0 10n
X1 0 c out vcc ctrl c dis vcc timer555
R3 out a 330
X2 a 0 led
.tran 0 1
",
    );
    let (rises, falls) = astable_edges(&events);
    assert!(falls.len() >= 3, "{events:?}");
    let period = 2f64.ln() * (ra + rb) * c + astable_low(ra, rb, c);
    for k in 1..falls.len() {
        let measured = falls[k] - falls[k - 1];
        assert!(
            relative(measured, period) < 1e-3,
            "period {measured}, expected {period}"
        );
        assert!(rises[k - 1] > falls[k - 1] && rises[k - 1] < falls[k]);
    }
}

/// Each run of a `.step` falls back on its own; the warning is given once.
#[test]
fn the_astable_steps_and_warns_once() {
    let netlist = ASTABLE
        .replace(
            ".ic V(c)=0\n",
            ".param rb=10k\n.step param rb list 10k 20k\n",
        )
        .replace("Rb dis c 10k", "Rb dis c {rb}");
    let simulation = run(&netlist);
    assert_eq!(simulation.runs.len(), 2);
    for run in &simulation.runs {
        let falls = times(&run.datasets[0].events, "X1:threshold");
        assert!(falls.len() >= 4, "{:?}", run.datasets[0].events);
    }
    let power_on: Vec<_> = simulation
        .warnings
        .iter()
        .filter(|w| w.contains("starts from power-on"))
        .collect();
    assert_eq!(power_on.len(), 1, "{:?}", simulation.warnings);
}

#[test]
fn timer555_monostable_pulse_lasts_ln3_rc() {
    let (r, c) = (10e3, 10e-9);
    let (dataset, events) = transient(
        "555 monostable
V1 vcc 0 5
R1 vcc c 10k
C1 c 0 10n
Vt trig 0 PULSE(5 0 20u 1n 1n 5u)
X1 0 trig out vcc ctrl c c vcc timer555
RL out 0 10k
.tran 1u 300u
",
    );
    let set = times(&events, "X1:trigger");
    let reset = times(&events, "X1:threshold");
    assert_eq!((set.len(), reset.len()), (1, 1), "{events:?}");
    let width = reset[0] - set[0];
    let expected = 3f64.ln() * r * c;
    assert!(
        relative(width, expected) < 5e-3,
        "{width}, expected {expected}"
    );
    // Exactly: the capacitor starts at the voltage the discharge switch holds it to.
    let v0 = 5.0 * 10.0 / (r + 10.0);
    let exact = r * c * ((5.0 - v0) / (5.0 / 3.0)).ln();
    assert!(relative(width, exact) < 1e-4, "{width}, exactly {exact}");
    // High during the pulse, low before and after it.
    let time = &dataset.axis.as_ref().unwrap().values;
    let out = &dataset.signal("V(out)").unwrap().values;
    let at = |t: f64| out[time.iter().position(|&x| x >= t).unwrap()];
    assert!(at(10e-6) < 1e-3 && at(60e-6) > 4.9 && at(200e-6) < 1e-3);
}

#[test]
fn relay_pulls_in_and_drops_out_when_its_current_crosses_the_thresholds() {
    let (rcoil, lcoil, ipull, idrop): (f64, f64, f64, f64) = (400.0, 0.5, 22.5e-3, 3e-3);
    let tau = lcoil / rcoil;
    let (start, width, v): (f64, f64, f64) = (100e-6, 10e-3, 12.0);
    let (dataset, events) = transient(
        "relay
V1 coil 0 PULSE(0 12 100u 1n 1n 10m)
X1 coil 0 com no nc relay
V2 com 0 5
Rno no 0 1k
Rnc nc 0 1k
.tran 10u 20m
",
    );
    let pull = times(&events, "X1:pull_in");
    let drop = times(&events, "X1:drop_out");
    assert_eq!((pull.len(), drop.len()), (1, 1), "{events:?}");
    // The coil current rises as (V/R)·(1 − exp(−t/τ)).
    let expected = start - tau * (1.0 - ipull * rcoil / v).ln();
    assert!(
        relative(pull[0] - start, expected - start) < 1e-4,
        "pull-in at {}, expected {expected}",
        pull[0]
    );
    // When the drive goes to 0 V, it falls from where it got to as exp(−t/τ).
    let release = start + 1e-9 + width;
    let reached = v / rcoil * (1.0 - (-(width) / tau).exp());
    let expected = release + tau * (reached / idrop).ln();
    assert!(
        relative(drop[0] - release, expected - release) < 1e-4,
        "drop-out at {}, expected {expected}",
        drop[0]
    );
    // The contacts follow: `no` to `com` while pulled in, `nc` otherwise.
    let time = &dataset.axis.as_ref().unwrap().values;
    let no = &dataset.signal("V(no)").unwrap().values;
    let nc = &dataset.signal("V(nc)").unwrap().values;
    let at = |values: &[f64], t: f64| values[time.iter().position(|&x| x >= t).unwrap()];
    assert!(at(no, 1e-3) < 1e-6 && at(nc, 1e-3) > 4.99);
    assert!(at(no, 5e-3) > 4.99 && at(nc, 5e-3) < 1e-6);
    assert!(at(no, 19e-3) < 1e-6 && at(nc, 19e-3) > 4.99);
}

#[test]
fn relay_coil_voltage_sweep_shows_hysteresis() {
    let simulation = run("relay hysteresis
V1 coil 0 0
X1 coil 0 com no nc relay
V2 com 0 5
Rno no 0 1k
Rnc nc 0 1k
.dc V1 0 12 0.5
.dc V1 12 0 -0.5
");
    let closed = |v: f64| v > 2.5;
    // Up: it pulls in above 9 V (22.5 mA in 400 Ω). Down: it holds until below 1.2 V.
    let up: Vec<bool> = values(&simulation, 0, 0, "V(no)")
        .into_iter()
        .map(closed)
        .collect();
    let down: Vec<bool> = values(&simulation, 0, 1, "V(no)")
        .into_iter()
        .map(closed)
        .collect();
    let expected_up: Vec<bool> = (0..=24).map(|k| f64::from(k) * 0.5 > 9.0).collect();
    let expected_down: Vec<bool> = (0..=24).map(|k| 12.0 - f64::from(k) * 0.5 >= 1.2).collect();
    assert_eq!(up, expected_up);
    assert_eq!(down, expected_down);
}
