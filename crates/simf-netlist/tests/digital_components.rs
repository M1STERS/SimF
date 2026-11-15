//! Digital parts of component files, in netlists: they follow the supply that their
//! `[logic]` table names, switch their outputs between its pins, and take their delays
//! and output resistances from its voltage.

use std::path::PathBuf;

use simf_core::Dataset;
use simf_netlist::{Netlist, Simulation, parse_file, simulate};

const NS: f64 = 1e-9;

/// A fresh folder for a test's files.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "simf-netlist-digital-components-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the component files `files` and the netlist `main.cir` in a fresh folder, and
/// parses the netlist.
fn netlist(test: &str, files: &[(&str, &str)], main: &str) -> Netlist {
    let dir = folder(test);
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    std::fs::write(dir.join("main.cir"), main).unwrap();
    parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{e}"))
}

fn run(netlist: &Netlist) -> Simulation {
    simulate(netlist).unwrap_or_else(|e| panic!("{e}"))
}

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| {
            let names: Vec<_> = ds.signals.iter().map(|s| s.name.as_str()).collect();
            panic!("no {name} in {names:?}")
        })
        .values
}

/// The value of `name` at `time`, interpolated linearly.
fn at(ds: &Dataset, name: &str, time: f64) -> f64 {
    let (t, v) = (&ds.axis.as_ref().unwrap().values, signal(ds, name));
    let k = t.partition_point(|&x| x < time).clamp(1, t.len() - 1);
    v[k - 1] + (v[k] - v[k - 1]) * (time - t[k - 1]) / (t[k] - t[k - 1])
}

/// When `name` first crosses `level` after `from`, interpolated linearly.
fn crossing(ds: &Dataset, name: &str, level: f64, from: f64) -> f64 {
    let (t, v) = (&ds.axis.as_ref().unwrap().values, signal(ds, name));
    (1..t.len())
        .filter(|&k| t[k] > from)
        .find_map(|k| {
            let (a, b) = (v[k - 1] - level, v[k] - level);
            (a * b <= 0.0 && a != b).then(|| t[k - 1] + (t[k] - t[k - 1]) * a / (a - b))
        })
        .unwrap_or_else(|| panic!("{name} never crosses {level} after {from}"))
}

/// A NAND gate whose delay is 40 ns at 2 V and 10 ns at 6 V, with its threshold and
/// hysteresis as parameters.
const NAND2: &str = r#"format = 1
[component]
name = "nand2"
description = "A NAND gate"
pins = ["a", "b", "y", "gnd", "vcc"]
[parameters]
th = 0.5
hy = 0
[logic]
supply = "vcc"
ground = "gnd"
threshold = "th"
hysteresis = "hy"
tpd = "table(V(vcc, gnd), 2, 40n, 6, 10n)"
tt = "8n"
rhigh = 100
rlow = 50
[[nand]]
name = "g1"
inputs = ["a", "b"]
output = "y"
"#;

#[test]
fn a_gate_switches_its_output_between_its_supply_pins() {
    // High: the load is fed from VCC through `rhigh`. Low: it is pulled down through
    // `rlow` into GND, which is at 1 V here.
    let main = "nand levels
VCC vcc 0 6
VG gnd 0 1
VA a 0 {va}
VB b 0 6
RL y 0 1k
X1 a b y gnd vcc nand2
.param va=0
.step param va list 1 6
.op
";
    let simulation = run(&netlist("levels", &[("nand2.toml", NAND2)], main));
    let op = |run: usize, name: &str| signal(&simulation.runs[run].datasets[0], name)[0];
    // The supply is V(vcc, gnd) = 5 V: the input at 1 V reads low and at 6 V high. The
    // load goes to node 0, and the source that feeds it supplies its current (negative).
    let high = 6.0 * 1e3 / 1.1e3;
    assert!((op(0, "V(y)") - high).abs() < 1e-9, "{}", op(0, "V(y)"));
    assert!((op(0, "I(VCC)") + high / 1e3).abs() < 1e-12);
    let low = 1.0 * 1e3 / 1.05e3;
    assert!((op(1, "V(y)") - low).abs() < 1e-9, "{}", op(1, "V(y)"));
    assert!((op(1, "I(VG)") + low / 1e3).abs() < 1e-12);
    // A component's digital parts report no pin currents: its supply pins carry them.
    let names: Vec<_> = simulation.runs[0].datasets[0]
        .signals
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert!(
        !names
            .iter()
            .any(|n| n.starts_with("I7(") || n.starts_with("I8(")),
        "{names:?}"
    );
}

#[test]
fn the_delay_follows_the_supply_voltage() {
    // tpd: from the input crossing half the supply to the output crossing half of it,
    // interpolated between 2 V and 6 V. The output has no load, as in a datasheet's
    // test circuit (whose 50 pF the timing already includes).
    let main = "nand delay
VCC vcc 0 {vs}
VA a 0 PWL(0 0 100n 0 101n {vs})
VB b 0 {vs}
X1 a b y 0 vcc nand2
.param vs=2
.step param vs list 2 4 6
.tran 0 200n
";
    let simulation = run(&netlist("delay", &[("nand2.toml", NAND2)], main));
    for (run, (vs, tpd)) in [(2.0, 40.0), (4.0, 25.0), (6.0, 10.0)]
        .into_iter()
        .enumerate()
    {
        let ds = &simulation.runs[run].datasets[0];
        let input = 100.5 * NS;
        let output = crossing(ds, "V(y)", vs / 2.0, input);
        assert!(
            ((output - input) - tpd * NS).abs() < 1e-3 * tpd * NS,
            "at {vs} V: {} ns",
            (output - input) / NS
        );
        // The transition time is 8 ns from 10 % to 90 %: a ramp of 10 ns.
        let fall = crossing(ds, "V(y)", 0.1 * vs, input) - crossing(ds, "V(y)", 0.9 * vs, input);
        assert!(
            (fall - 8.0 * NS).abs() < 1e-3 * 8.0 * NS,
            "{} ns",
            fall / NS
        );
    }
}

#[test]
fn thresholds_are_fractions_of_the_supply() {
    // A NAND with one input high is an inverter. Its input reads high from 0.625 of the
    // 4 V supply up (2.5 V) and low from 0.375 down (1.5 V); the sweep goes up to 4 V
    // and back down.
    let main = "nand hysteresis
VCC vcc 0 4
VS s 0 0
B1 a 0 V=4 - abs(V(s) - 4)
VB b 0 4
X1 a b y 0 vcc nand2 th=0.5 hy=0.25
.dc VS 0 8 0.1
";
    let simulation = run(&netlist("thresholds", &[("nand2.toml", NAND2)], main));
    let ds = &simulation.runs[0].datasets[0];
    let sweep = &ds.axis.as_ref().unwrap().values;
    let y = signal(ds, "V(y)");
    let at = |s: f64| y[sweep.iter().position(|&x| (x - s).abs() < 1e-9).unwrap()];
    // Up: a = s.
    assert_eq!((at(2.4), at(2.6)), (4.0, 0.0));
    // Down: a = 8 - s.
    assert_eq!((at(6.4), at(6.6)), (0.0, 4.0));
}

/// A buffer whose trip points follow its supply as a 74HC14's do: 0.6 and 0.3 of it at
/// 2 V, 0.55 and 0.35 at 6 V (a threshold of 0.45, and a hysteresis from 0.3 to 0.2).
const SCHMITT: &str = r#"format = 1
[component]
name = "schmitt1"
description = "A Schmitt-trigger buffer"
pins = ["a", "y", "gnd", "vcc"]
[logic]
supply = "vcc"
ground = "gnd"
threshold = 0.45
hysteresis = "table(V(vcc, gnd), 2, 0.3, 6, 0.2)"
[[buf]]
name = "g"
input = "a"
output = "y"
"#;

#[test]
fn thresholds_may_follow_the_supply() {
    // VCC steps from 2 V to 6 V at 450 ns; the input rises to the supply and falls back,
    // once at each supply. The output switches with no delay: the input's voltage there
    // is the trip point.
    let main = "schmitt
VCC vcc 0 PWL(0 2 450n 2 451n 6)
VA a 0 PWL(0 0 200n 2 400n 0 500n 0 700n 6 900n 0)
X1 a y 0 vcc schmitt1
.tran 0 1u
";
    let ds = &run(&netlist("schmitt", &[("schmitt1.toml", SCHMITT)], main)).runs[0].datasets[0];
    for (vs, from, trip) in [
        (2.0, 0.0, 1.2),
        (2.0, 200.0, 0.6),
        (6.0, 500.0, 3.3),
        (6.0, 700.0, 2.1),
    ] {
        let time = crossing(ds, "V(y)", vs / 2.0, from * NS);
        let input = at(ds, "V(a)", time);
        assert!((input - trip).abs() < 1e-3, "after {from} ns: {input} V");
    }
}

/// A tri-state buffer that turns on 20 ns after its enable rises and lets go 35 ns after
/// it falls.
const TRISTATE: &str = r#"format = 1
[component]
name = "tri1"
description = "A tri-state buffer"
pins = ["a", "en", "y", "gnd", "vcc"]
[logic]
supply = "vcc"
ground = "gnd"
tpd = "10n"
tt = "8n"
ten = "20n"
tdis = "35n"
[[tristate]]
name = "t"
input = "a"
enable = "en"
output = "y"
"#;

#[test]
fn a_tristate_turns_on_after_ten_and_lets_go_after_tdis() {
    // The data is high. The enable crosses half the supply at 100.5 ns and 300.5 ns. On
    // at 120.5 ns, the output ramps from the middle of its swing, which it crosses then;
    // off at 335.5 ns, a 1 MΩ load pulls it down at once (it has no capacitance).
    let main = "tri-state
VCC vcc 0 5
VA a 0 5
VEN en 0 PWL(0 0 100n 0 101n 5 300n 5 301n 0)
RL y 0 1Meg
X1 a en y 0 vcc tri1
.tran 0 500n
";
    let ds = &run(&netlist("tristate", &[("tri1.toml", TRISTATE)], main)).runs[0].datasets[0];
    let on = crossing(ds, "V(y)", 2.5, 0.0);
    assert!((on - 120.5 * NS).abs() < 0.01 * NS, "{} ns", on / NS);
    let off = crossing(ds, "V(y)", 4.5, 200.0 * NS);
    assert!((off - 335.5 * NS).abs() < 0.01 * NS, "{} ns", off / NS);

    // Without `tdis`, it lets go after `ten`.
    let without = TRISTATE.replace("tdis = \"35n\"\n", "");
    let ds = &run(&netlist("tristate-ten", &[("tri1.toml", &without)], main)).runs[0].datasets[0];
    let off = crossing(ds, "V(y)", 4.5, 200.0 * NS);
    assert!((off - 320.5 * NS).abs() < 0.01 * NS, "{} ns", off / NS);
}

/// Two buffers reading the same pin, with thresholds that are the same at 0 V but not
/// at 6 V: 0.3 and 0.7 of the supply.
const TWO_THRESHOLDS: &str = r#"format = 1
[component]
name = "two1"
description = "Two buffers on one input"
pins = ["a", "y1", "y2", "gnd", "vcc"]
[logic]
supply = "vcc"
ground = "gnd"
[[buf]]
name = "low"
input = "a"
output = "y1"
threshold = "table(V(vcc, gnd), 2, 0.3, 6, 0.3)"
[[buf]]
name = "high"
input = "a"
output = "y2"
threshold = "table(V(vcc, gnd), 2, 0.3, 6, 0.7)"
"#;

#[test]
fn inputs_on_one_node_keep_their_own_thresholds() {
    // The input rises from 0 to 6 V in 100 ns: it crosses 1.8 V at 30 ns and 4.2 V at
    // 70 ns.
    let main = "two thresholds
VCC vcc 0 6
VA a 0 PWL(0 0 100n 6)
X1 a y1 y2 0 vcc two1
.tran 0 200n
";
    let ds = &run(&netlist("two", &[("two1.toml", TWO_THRESHOLDS)], main)).runs[0].datasets[0];
    let y1 = crossing(ds, "V(y1)", 3.0, 0.0);
    assert!((y1 - 30.0 * NS).abs() < 0.01 * NS, "{} ns", y1 / NS);
    let y2 = crossing(ds, "V(y2)", 3.0, 0.0);
    assert!((y2 - 70.0 * NS).abs() < 0.01 * NS, "{} ns", y2 / NS);
}

/// A buffer whose output is its input, with no delay.
const BUF: &str = r#"format = 1
[component]
name = "buf1"
description = "A buffer"
pins = ["a", "y", "gnd", "vcc"]
[logic]
supply = "vcc"
ground = "gnd"
[[buf]]
name = "g"
input = "a"
output = "y"
"#;

#[test]
fn a_net_between_parts_on_one_supply_is_digital() {
    let main = |second_supply: &str| {
        format!(
            "two buffers
VCC vcc 0 5
VCC2 vcc2 0 5
VA a 0 PWL(0 0 10n 5)
X1 a mid 0 vcc buf1
X2 mid y 0 {second_supply} buf1
.tran 0 20n
"
        )
    };
    // On one supply, `mid` connects only digital pins: it has no unknown in the circuit,
    // and is reported from the engine, as a fraction of the supply.
    let shared = netlist("one-supply", &[("buf1.toml", BUF)], &main("vcc"));
    let circuit = shared.build().unwrap_or_else(|e| panic!("{e}"));
    assert!(circuit.find_node("mid").is_none());
    let ds = &run(&shared).runs[0].datasets[0];
    assert_eq!(*signal(ds, "V(mid)").last().unwrap(), 5.0);
    // On two supplies, it is an analog node with a driver and a watch.
    let separate = netlist("two-supplies", &[("buf1.toml", BUF)], &main("vcc2"));
    let circuit = separate.build().unwrap_or_else(|e| panic!("{e}"));
    assert!(circuit.find_node("mid").is_some());
    let ds = &run(&separate).runs[0].datasets[0];
    assert!((signal(ds, "V(y)").last().unwrap() - 5.0).abs() < 1e-6);
}

/// The other kinds: a majority of three as an expression, a D flip-flop clocked on it,
/// and a tri-state buffer of the flip-flop's output.
const LOGIC3: &str = r#"format = 1
[component]
name = "logic3"
description = "An expression, a flip-flop and a tri-state buffer"
pins = ["a", "b", "c", "clk", "en", "x", "q", "t", "gnd", "vcc"]
[logic]
supply = "vcc"
ground = "gnd"
[[expression]]
name = "majority"
inputs = ["a", "b", "c"]
output = "x"
formula = "a & b | a & c | b & c"
[[dflop]]
name = "ff"
d = "x"
clk = "clk"
q = "q"
[[tristate]]
name = "tb"
input = "q"
enable = "en"
output = "t"
"#;

#[test]
fn an_expression_is_its_truth_table() {
    let main = "majority
VCC vcc 0 5
VA a 0 {a}
VB b 0 {b}
VC c 0 {c}
X1 a b c 0 0 x q t 0 vcc logic3
.param a=0 b=0 c=0
.step param a list 0 5
.step param b list 0 5
.step param c list 0 5
.op
";
    let simulation = run(&netlist("majority", &[("logic3.toml", LOGIC3)], main));
    assert_eq!(simulation.runs.len(), 8);
    for run in &simulation.runs {
        let high = run.step.iter().filter(|(_, v)| *v > 0.0).count();
        let x = signal(&run.datasets[0], "V(x)")[0];
        assert_eq!(x, if high >= 2 { 5.0 } else { 0.0 }, "{}", run.label());
    }
}

#[test]
fn flip_flops_and_tri_states_come_from_files_too() {
    // The flip-flop takes the majority (high) at the clock's edge, at 100 ns; the
    // tri-state buffer floats until 200 ns, and a 1 MΩ pull to 2 V holds its output.
    let main = "flip-flop and tri-state
VCC vcc 0 5
VA a 0 5
VB b 0 5
VC c 0 0
VCLK clk 0 PWL(0 0 100n 0 101n 5)
VEN en 0 PWL(0 0 200n 0 201n 5)
VP pull 0 2
RP t pull 1Meg
X1 a b c clk en x q t 0 vcc logic3
.tran 0 300n
";
    let ds = &run(&netlist("flop", &[("logic3.toml", LOGIC3)], main)).runs[0].datasets[0];
    assert_eq!(at(ds, "V(q)", 99.0 * NS), 0.0);
    assert_eq!(at(ds, "V(q)", 102.0 * NS), 5.0);
    assert!((at(ds, "V(t)", 150.0 * NS) - 2.0).abs() < 1e-5);
    assert!((at(ds, "V(t)", 250.0 * NS) - 5.0).abs() < 1e-5);
}

#[test]
fn timing_is_checked_at_a_supply_of_zero() {
    // An analysis starts from a supply of 0 V, before its first solution: the formulas
    // must give valid values there.
    let bad = NAND2.replace("rlow = 50", "rlow = \"100 / V(vcc, gnd)\"");
    let dir = folder("zero");
    std::fs::write(dir.join("nand2.toml"), bad).unwrap();
    std::fs::write(
        dir.join("main.cir"),
        "t\nVCC vcc 0 5\nX1 vcc vcc y 0 vcc nand2\n.op\n",
    )
    .unwrap();
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert!(
        error.contains("nand2.toml") && error.contains("line 17"),
        "{error}"
    );
    assert!(
        error.contains("the `rlow` of [logic] must be finite and positive at a supply of 0 V, where an analysis starts; it is inf"),
        "{error}"
    );

    let negative = NAND2.replace("tt = \"8n\"", "tt = \"V(vcc, gnd) - 1\"");
    std::fs::write(dir.join("nand2.toml"), negative).unwrap();
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert!(
        error.contains("the `tt` of [logic] must be finite and not negative at a supply of 0 V, where an analysis starts; it is -1"),
        "{error}"
    );

    // Thresholds too.
    let threshold = NAND2.replace("threshold = \"th\"", "threshold = \"th + 1 / V(vcc, gnd)\"");
    std::fs::write(dir.join("nand2.toml"), threshold).unwrap();
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert!(
        error.contains("the `threshold` of [logic] must be finite at a supply of 0 V, where an analysis starts; it is inf"),
        "{error}"
    );
}

#[test]
fn thresholds_must_be_within_the_supply() {
    let dir = folder("thresholds-range");
    std::fs::write(dir.join("nand2.toml"), NAND2).unwrap();
    for (values, needle) in [
        (
            "th=0.75 hy=0.5",
            "the thresholds of [[nand]] `g1` are 0.5 and 1 of the supply at 0 V, where an analysis starts; they must be above 0 and below 1",
        ),
        (
            "hy=-0.1",
            "the `hysteresis` of [logic] must be finite and not negative at a supply of 0 V, where an analysis starts; it is -0.1",
        ),
    ] {
        std::fs::write(
            dir.join("main.cir"),
            format!("t\nVCC vcc 0 5\nX1 vcc vcc y 0 vcc nand2 {values}\n.op\n"),
        )
        .unwrap();
        let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
        assert!(error.contains(needle), "{error}");
    }
}
