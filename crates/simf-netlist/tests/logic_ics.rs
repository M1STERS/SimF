//! The 74HC logic ICs shipped with SimF, checked against the typical values (25 °C) of
//! their datasheets (listed with their revisions in `library/components/datasheets.md`):
//! TI's SN74HC and CD74HC datasheets, and Nexperia's for the 74HC4002, 74HC4075, 74HC73,
//! 74HC107 and 74HC4511.
//!
//! A part built from typical values reproduces them: delays within 1 % at 2, 4.5 and
//! 6 V, and output levels within 0.1 % at the currents the datasheet gives them for (a
//! file's output resistance comes from them; the 74HC4511's VOH is a minimum, as no
//! datasheet gives a typical one). The datasheet's delays are measured into its test load
//! (50 pF, and 1 kΩ for a tri-state's enable and disable times), which the timing already
//! includes: the outputs here drive nothing else, or 1 MΩ where a floating output must
//! show. The sequential parts are driven by timing diagrams and checked, slot by slot,
//! against a model of their function tables.

use std::collections::HashMap;

use simf_core::Dataset;
use simf_netlist::{Simulation, parse, simulate};

const NS: f64 = 1e-9;

/// How close an output level must be to the datasheet's, relatively.
const LEVEL_TOLERANCE: f64 = 1e-3;

fn run(netlist: &str) -> Simulation {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    simulate(&netlist).unwrap_or_else(|e| panic!("{e}"))
}

/// The only dataset of a netlist with one analysis and no `.step`.
fn dataset(netlist: &str) -> Dataset {
    run(netlist).runs.remove(0).datasets.remove(0)
}

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"))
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

fn within(value: f64, expected: f64, tolerance: f64) -> bool {
    (value - expected).abs() <= tolerance * expected.abs()
}

/// From `name` crossing 10 % of `vs` to it crossing 90 %, or the other way, after
/// `from`: the datasheet's transition time.
fn transition(ds: &Dataset, name: &str, vs: f64, from: f64) -> f64 {
    let (low, high) = (
        crossing(ds, name, 0.1 * vs, from),
        crossing(ds, name, 0.9 * vs, from),
    );
    (high - low).abs()
}

// ---------------------------------------------------------------------------------
// 74HC00: quadruple 2-input NAND gates
// ---------------------------------------------------------------------------------

/// The 74HC00 with its pins in IC order: 1A 1B 1Y 2A 2B 2Y GND 3Y 3A 3B 4Y 4A 4B VCC.
/// The other tests tie the inputs they do not use to ground or VCC.
const HC00: &str = "X1 a1 b1 y1 a2 b2 y2 0 y3 a3 b3 y4 a4 b4 vcc 74hc00";

#[test]
fn hc00_is_four_nand_gates_in_ic_order() {
    let ds = dataset(&format!(
        "74hc00 function table
VCC vcc 0 5
VA1 a1 0 0
VB1 b1 0 0
VA2 a2 0 0
VB2 b2 0 5
VA3 a3 0 5
VB3 b3 0 0
VA4 a4 0 5
VB4 b4 0 5
{HC00}
.op
"
    ));
    let v = |name: &str| signal(&ds, name)[0];
    assert_eq!(
        [v("V(y1)"), v("V(y2)"), v("V(y3)"), v("V(y4)")],
        [5.0, 5.0, 5.0, 0.0]
    );
}

#[test]
fn hc00_delays_and_transition_times_match_the_datasheet() {
    // tpd: 45, 9 and 8 ns; tt: 38, 8 and 6 ns. 1A rises at 100 ns and falls at 400 ns,
    // with 1B high: 1Y falls, then rises.
    for (vs, tpd, tt) in [(2.0, 45.0, 38.0), (4.5, 9.0, 8.0), (6.0, 8.0, 6.0)] {
        let ds = dataset(&format!(
            "74hc00 delays
VCC vcc 0 {vs}
VA1 a1 0 PWL(0 0 100n 0 101n {vs} 400n {vs} 401n 0)
X1 a1 vcc y1 0 0 y2 0 y3 0 0 y4 0 0 vcc 74hc00
.tran 0 600n
"
        ));
        for input in [100.5 * NS, 400.5 * NS] {
            let delay = crossing(&ds, "V(y1)", vs / 2.0, input) - input;
            assert!(
                within(delay, tpd * NS, 0.01),
                "{vs} V: tpd {} ns",
                delay / NS
            );
            let edge = transition(&ds, "V(y1)", vs, input);
            assert!(within(edge, tt * NS, 0.01), "{vs} V: tt {} ns", edge / NS);
        }
    }
}

/// Output levels: VOH and VOL at the currents of the datasheet's table, typical values.
const LEVELS: [(f64, f64, f64, f64); 3] = [
    // (VCC, |IO|, VOH, VOL)
    (2.0, 20e-6, 1.998, 0.002),
    (4.5, 4e-3, 4.3, 0.17),
    (6.0, 5.2e-3, 5.8, 0.15),
];

#[test]
fn hc00_output_levels_under_load_match_the_datasheet() {
    // Gate 1 is high (its inputs low) and sources the current; gate 4 is low (its inputs
    // high) and sinks it.
    for (vs, current, voh, vol) in LEVELS {
        let ds = dataset(&format!(
            "74hc00 levels
VCC vcc 0 {vs}
IOH y1 0 {current}
IOL 0 y4 {current}
X1 0 0 y1 0 0 y2 0 y3 0 0 y4 vcc vcc vcc 74hc00
.op
"
        ));
        let (high, low) = (signal(&ds, "V(y1)")[0], signal(&ds, "V(y4)")[0]);
        assert!(within(high, voh, LEVEL_TOLERANCE), "{vs} V: VOH {high}");
        assert!(within(low, vol, LEVEL_TOLERANCE), "{vs} V: VOL {low}");
    }
}

#[test]
fn hc00_inputs_switch_between_vil_and_vih() {
    // An input reads low up to VIL (at most 0.5, 1.35 and 1.8 V) and high from VIH (at
    // least 1.5, 3.15 and 4.2 V): the gate switches at half the supply, between them.
    for (vs, vil, vih) in [(2.0, 0.5, 1.5), (4.5, 1.35, 3.15), (6.0, 1.8, 4.2)] {
        let ds = dataset(&format!(
            "74hc00 input
VCC vcc 0 {vs}
VA1 a1 0 0
X1 a1 vcc y1 0 0 y2 0 y3 0 0 y4 0 0 vcc 74hc00
.dc VA1 0 6 0.01
"
        ));
        let sweep = &ds.axis.as_ref().unwrap().values;
        let y = signal(&ds, "V(y1)");
        let first_low = sweep[y.iter().position(|&v| v == 0.0).unwrap()];
        assert!(first_low > vil && first_low < vih, "{vs} V: {first_low}");
        assert!((first_low - vs / 2.0).abs() < 0.0101, "{vs} V: {first_low}");
    }
}

#[test]
fn hc00_levels_follow_a_supply_that_steps() {
    // The supply steps from 4.5 V to 6 V at 500 ns: a high output follows it at once,
    // and a low one stays at ground. Gate 1's inputs are low, gate 4's high.
    let ds = dataset(
        "74hc00 supply step
VCC vcc 0 PWL(0 4.5 500n 4.5 501n 6)
X1 0 0 y1 0 0 y2 0 y3 0 0 y4 vcc vcc vcc 74hc00
.tran 0 1u
",
    );
    assert_eq!(at(&ds, "V(y1)", 400.0 * NS), 4.5);
    assert_eq!(at(&ds, "V(y1)", 800.0 * NS), 6.0);
    assert_eq!(at(&ds, "V(y4)", 800.0 * NS), 0.0);
}

// ---------------------------------------------------------------------------------
// 74HC74: dual D flip-flops with preset and clear
// ---------------------------------------------------------------------------------

#[test]
fn hc74_follows_its_function_table() {
    // Both flip-flops on the same inputs, at 5 V: one row of the function table every
    // 100 ns, read 90 ns after it starts. PRE̅ and CLR̅ are both low twice: once with Q
    // high before, once with Q low.
    let ds = dataset(
        "74hc74 function table
VCC vcc 0 5
VD d 0 PWL(0 5 200n 5 201n 0)
VCLK clk 0 PWL(0 0 100n 0 101n 5 250n 5 251n 0 300n 0 301n 5)
VPRE pre 0 PWL(0 5 400n 5 401n 0 600n 0 601n 5 700n 5 701n 0 900n 0 901n 5)
VCLR clr 0 PWL(0 5 500n 5 501n 0 800n 0 801n 5)
X1 clr d clk pre q1 nq1 0 nq2 q2 pre clk d clr vcc 74hc74
.tran 0 1u
",
    );
    let high = |name: &str, time: f64| at(&ds, name, time * NS) > 2.5;
    // (time, Q, Q̅)
    for (time, expected) in [
        (90.0, (false, true)),  // power-up: Q low
        (190.0, (true, false)), // CLK ↑ with D high
        (290.0, (true, false)), // CLK ↓, D low: no change
        (390.0, (false, true)), // CLK ↑ with D low
        (490.0, (true, false)), // PRE̅ low
        (590.0, (true, true)),  // PRE̅ and CLR̅ low: both outputs high
        (690.0, (false, true)), // PRE̅ released while CLR̅ is low: CLR̅ acts
        (790.0, (true, true)),  // PRE̅ low again: both low, from Q low
        (890.0, (true, false)), // CLR̅ released while PRE̅ is low: PRE̅ acts
        (990.0, (true, false)), // PRE̅ released: Q holds
    ] {
        for (q, q_bar) in [("V(q1)", "V(nq1)"), ("V(q2)", "V(nq2)")] {
            assert_eq!(
                (high(q, time), high(q_bar, time)),
                expected,
                "{q} at {time} ns"
            );
        }
    }
}

#[test]
fn hc74_delays_and_transition_times_match_the_datasheet() {
    // tpd from CLK, PRE̅ or CLR̅ to Q or Q̅: 70, 20 and 15 ns; tt: 28, 8 and 6 ns. CLK
    // rises at 100 ns with D high; CLR̅ falls at 400 ns and is released at 600 ns; PRE̅
    // falls at 700 ns.
    for (vs, tpd, tt) in [(2.0, 70.0, 28.0), (4.5, 20.0, 8.0), (6.0, 15.0, 6.0)] {
        let ds = dataset(&format!(
            "74hc74 delays
VCC vcc 0 {vs}
VD1 d1 0 {vs}
VCLK1 clk1 0 PWL(0 0 100n 0 101n {vs})
VCLR1 clr1 0 PWL(0 {vs} 400n {vs} 401n 0 600n 0 601n {vs})
VPRE1 pre1 0 PWL(0 {vs} 700n {vs} 701n 0)
X1 clr1 d1 clk1 pre1 q1 nq1 0 nq2 q2 vcc 0 0 vcc vcc 74hc74
.tran 0 1u
"
        ));
        for (input, output) in [
            (100.5, "V(q1)"),
            (100.5, "V(nq1)"),
            (400.5, "V(q1)"),
            (400.5, "V(nq1)"),
            (700.5, "V(q1)"),
        ] {
            let input = input * NS;
            let delay = crossing(&ds, output, vs / 2.0, input) - input;
            assert!(
                within(delay, tpd * NS, 0.01),
                "{vs} V, {output} after {} ns: tpd {} ns",
                input / NS,
                delay / NS
            );
            let edge = transition(&ds, output, vs, input);
            assert!(within(edge, tt * NS, 0.01), "{vs} V: tt {} ns", edge / NS);
        }
    }
}

#[test]
fn hc74_output_levels_under_load_match_the_datasheet() {
    // Q starts low and Q̅ high.
    for (vs, current, voh, vol) in LEVELS {
        let ds = dataset(&format!(
            "74hc74 levels
VCC vcc 0 {vs}
IOH nq1 0 {current}
IOL 0 q1 {current}
X1 vcc 0 0 vcc q1 nq1 0 nq2 q2 vcc 0 0 vcc vcc 74hc74
.op
"
        ));
        let (high, low) = (signal(&ds, "V(nq1)")[0], signal(&ds, "V(q1)")[0]);
        assert!(within(high, voh, LEVEL_TOLERANCE), "{vs} V: VOH {high}");
        assert!(within(low, vol, LEVEL_TOLERANCE), "{vs} V: VOL {low}");
    }
}

// ---------------------------------------------------------------------------------
// Gates and tri-state buffers: a table for each IC, checked by the same tests
// ---------------------------------------------------------------------------------

/// The supplies the datasheets give typical values at.
const SUPPLIES: [f64; 3] = [2.0, 4.5, 6.0];

/// Output levels of the bus buffers (74HC125, 126, 244), which TI gives at 6 mA and
/// 7.8 mA: (VCC, |IO|, VOH, VOL).
const BUS_LEVELS: [(f64, f64, f64, f64); 3] = [
    (2.0, 20e-6, 1.998, 0.002),
    (4.5, 6e-3, 4.3, 0.17),
    (6.0, 7.8e-3, 5.8, 0.15),
];

/// Output levels of the parts from Nexperia's datasheets, which round VOH and VOL at 2 V
/// to 2.0 V and 0 V: there, the files keep TI's 1.998 V and 0.002 V.
const NEXPERIA_LEVELS: [(f64, f64, f64, f64); 3] = [
    (2.0, 20e-6, 1.998, 0.002),
    (4.5, 4e-3, 4.32, 0.15),
    (6.0, 5.2e-3, 5.81, 0.16),
];

/// One gate or buffer of an IC: its input pins, in the order its function takes them,
/// and its output pin.
struct Unit {
    inputs: &'static [&'static str],
    output: &'static str,
}

const fn unit(inputs: &'static [&'static str], output: &'static str) -> Unit {
    Unit { inputs, output }
}

/// An IC of gates or tri-state buffers of one kind, with its datasheet's typical values.
struct Ic {
    /// The component.
    name: &'static str,
    /// Its pins in IC order, named as in its file.
    pins: &'static [&'static str],
    units: &'static [Unit],
    /// A unit's output for its inputs: high, low, or floating (`None`).
    function: fn(&[bool]) -> Option<bool>,
    /// tpd and tt (ns) at 2, 4.5 and 6 V.
    tpd: [f64; 3],
    tt: [f64; 3],
    /// (VCC, |IO|, VOH, VOL) at 2, 4.5 and 6 V.
    levels: [(f64, f64, f64, f64); 3],
    /// A Schmitt trigger's VT+ and VT− at 2, 4.5 and 6 V. The other parts' inputs switch
    /// at half the supply.
    trips: Option<[(f64, f64); 3]>,
    /// A tri-state buffer's ten and tdis (ns) at 2, 4.5 and 6 V.
    enable: Option<([f64; 3], [f64; 3])>,
}

fn and(x: &[bool]) -> Option<bool> {
    Some(x.iter().all(|&v| v))
}

fn nand(x: &[bool]) -> Option<bool> {
    and(x).map(|v| !v)
}

fn or(x: &[bool]) -> Option<bool> {
    Some(x.iter().any(|&v| v))
}

fn nor(x: &[bool]) -> Option<bool> {
    or(x).map(|v| !v)
}

fn xor(x: &[bool]) -> Option<bool> {
    Some(x[0] != x[1])
}

fn not(x: &[bool]) -> Option<bool> {
    Some(!x[0])
}

/// A tri-state buffer, inputs A and OE̅: A while OE̅ is low.
fn buffer_oe_low(x: &[bool]) -> Option<bool> {
    (!x[1]).then_some(x[0])
}

/// A tri-state buffer, inputs A and OE: A while OE is high.
fn buffer_oe_high(x: &[bool]) -> Option<bool> {
    x[1].then_some(x[0])
}

/// The pins and units of the quadruple 2-input gates whose outputs come third (00, 08,
/// 32, 86, 132).
const QUAD: &[&str] = &[
    "a1", "b1", "y1", "a2", "b2", "y2", "gnd", "y3", "a3", "b3", "y4", "a4", "b4", "vcc",
];
const QUAD_UNITS: &[Unit] = &[
    unit(&["a1", "b1"], "y1"),
    unit(&["a2", "b2"], "y2"),
    unit(&["a3", "b3"], "y3"),
    unit(&["a4", "b4"], "y4"),
];
/// The hex inverters (04, 14).
const HEX: &[&str] = &[
    "a1", "y1", "a2", "y2", "a3", "y3", "gnd", "y4", "a4", "y5", "a5", "y6", "a6", "vcc",
];
const HEX_UNITS: &[Unit] = &[
    unit(&["a1"], "y1"),
    unit(&["a2"], "y2"),
    unit(&["a3"], "y3"),
    unit(&["a4"], "y4"),
    unit(&["a5"], "y5"),
    unit(&["a6"], "y6"),
];
/// The triple 3-input gates (10, 11, 27).
const TRIPLE: &[&str] = &[
    "a1", "b1", "a2", "b2", "c2", "y2", "gnd", "y3", "a3", "b3", "c3", "y1", "c1", "vcc",
];
const TRIPLE_UNITS: &[Unit] = &[
    unit(&["a1", "b1", "c1"], "y1"),
    unit(&["a2", "b2", "c2"], "y2"),
    unit(&["a3", "b3", "c3"], "y3"),
];
/// The dual 4-input gates (20, 21).
const DUAL: &[&str] = &[
    "a1", "b1", "nc1", "c1", "d1", "y1", "gnd", "y2", "a2", "b2", "nc2", "c2", "d2", "vcc",
];
const DUAL_UNITS: &[Unit] = &[
    unit(&["a1", "b1", "c1", "d1"], "y1"),
    unit(&["a2", "b2", "c2", "d2"], "y2"),
];

const HC02: Ic = Ic {
    name: "74hc02",
    pins: &[
        "y1", "a1", "b1", "y2", "a2", "b2", "gnd", "a3", "b3", "y3", "a4", "b4", "y4", "vcc",
    ],
    units: QUAD_UNITS,
    function: nor,
    tpd: [45.0, 9.0, 8.0],
    tt: [38.0, 8.0, 6.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC04: Ic = Ic {
    name: "74hc04",
    pins: HEX,
    units: HEX_UNITS,
    function: not,
    tpd: [45.0, 9.0, 8.0],
    tt: [38.0, 8.0, 6.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC08: Ic = Ic {
    name: "74hc08",
    pins: QUAD,
    units: QUAD_UNITS,
    function: and,
    tpd: [50.0, 10.0, 8.0],
    tt: [38.0, 8.0, 6.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC10: Ic = Ic {
    name: "74hc10",
    pins: TRIPLE,
    units: TRIPLE_UNITS,
    function: nand,
    tpd: [35.0, 10.0, 9.0],
    tt: [23.0, 6.0, 5.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC11: Ic = Ic {
    name: "74hc11",
    pins: TRIPLE,
    units: TRIPLE_UNITS,
    function: and,
    tpd: [35.0, 10.0, 8.0],
    tt: [25.0, 7.0, 5.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

/// The Schmitt triggers' trip points (74HC14, 74HC132): (VT+, VT−) at 2, 4.5 and 6 V.
const SCHMITT_TRIPS: [(f64, f64); 3] = [(1.2, 0.6), (2.5, 1.6), (3.3, 2.0)];

const HC14: Ic = Ic {
    name: "74hc14",
    pins: HEX,
    units: HEX_UNITS,
    function: not,
    tpd: [55.0, 12.0, 11.0],
    tt: [38.0, 8.0, 6.0],
    levels: LEVELS,
    trips: Some(SCHMITT_TRIPS),
    enable: None,
};

const HC20: Ic = Ic {
    name: "74hc20",
    pins: DUAL,
    units: DUAL_UNITS,
    function: nand,
    tpd: [45.0, 14.0, 11.0],
    tt: [27.0, 9.0, 7.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC21: Ic = Ic {
    name: "74hc21",
    pins: DUAL,
    units: DUAL_UNITS,
    function: and,
    tpd: [44.0, 14.0, 11.0],
    tt: [29.0, 10.0, 8.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC27: Ic = Ic {
    name: "74hc27",
    pins: TRIPLE,
    units: TRIPLE_UNITS,
    function: nor,
    tpd: [35.0, 10.0, 9.0],
    tt: [27.0, 7.0, 6.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC30: Ic = Ic {
    name: "74hc30",
    pins: &[
        "a", "b", "c", "d", "e", "f", "gnd", "y", "nc1", "nc2", "g", "h", "nc3", "vcc",
    ],
    units: &[unit(&["a", "b", "c", "d", "e", "f", "g", "h"], "y")],
    function: nand,
    tpd: [45.0, 9.0, 8.0],
    tt: [38.0, 8.0, 6.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC32: Ic = Ic {
    name: "74hc32",
    pins: QUAD,
    units: QUAD_UNITS,
    function: or,
    tpd: [50.0, 10.0, 8.0],
    tt: [38.0, 8.0, 6.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC86: Ic = Ic {
    name: "74hc86",
    pins: QUAD,
    units: QUAD_UNITS,
    function: xor,
    tpd: [40.0, 12.0, 10.0],
    tt: [28.0, 8.0, 6.0],
    levels: LEVELS,
    trips: None,
    enable: None,
};

const HC132: Ic = Ic {
    name: "74hc132",
    pins: QUAD,
    units: QUAD_UNITS,
    function: nand,
    tpd: [60.0, 18.0, 14.0],
    tt: [28.0, 8.0, 6.0],
    levels: LEVELS,
    trips: Some(SCHMITT_TRIPS),
    enable: None,
};

const HC4002: Ic = Ic {
    name: "74hc4002",
    pins: &[
        "y1", "a1", "b1", "c1", "d1", "nc1", "gnd", "nc2", "a2", "b2", "c2", "d2", "y2", "vcc",
    ],
    units: DUAL_UNITS,
    function: nor,
    tpd: [30.0, 11.0, 9.0],
    tt: [19.0, 7.0, 6.0],
    levels: NEXPERIA_LEVELS,
    trips: None,
    enable: None,
};

const HC4075: Ic = Ic {
    name: "74hc4075",
    pins: &[
        "a2", "b2", "a1", "b1", "c1", "y1", "gnd", "c2", "y2", "y3", "a3", "b3", "c3", "vcc",
    ],
    units: TRIPLE_UNITS,
    function: or,
    tpd: [28.0, 10.0, 8.0],
    tt: [19.0, 7.0, 6.0],
    levels: NEXPERIA_LEVELS,
    trips: None,
    enable: None,
};

const HC125: Ic = Ic {
    name: "74hc125",
    pins: &[
        "oe1_n", "a1", "y1", "oe2_n", "a2", "y2", "gnd", "y3", "a3", "oe3_n", "y4", "a4", "oe4_n",
        "vcc",
    ],
    units: &[
        unit(&["a1", "oe1_n"], "y1"),
        unit(&["a2", "oe2_n"], "y2"),
        unit(&["a3", "oe3_n"], "y3"),
        unit(&["a4", "oe4_n"], "y4"),
    ],
    function: buffer_oe_low,
    tpd: [47.0, 14.0, 11.0],
    tt: [28.0, 8.0, 6.0],
    levels: BUS_LEVELS,
    trips: None,
    enable: Some(([57.0, 16.0, 12.0], [35.0, 17.0, 15.0])),
};

const HC126: Ic = Ic {
    name: "74hc126",
    pins: &[
        "oe1", "a1", "y1", "oe2", "a2", "y2", "gnd", "y3", "a3", "oe3", "y4", "a4", "oe4", "vcc",
    ],
    units: &[
        unit(&["a1", "oe1"], "y1"),
        unit(&["a2", "oe2"], "y2"),
        unit(&["a3", "oe3"], "y3"),
        unit(&["a4", "oe4"], "y4"),
    ],
    function: buffer_oe_high,
    tpd: [47.0, 14.0, 11.0],
    tt: [28.0, 8.0, 6.0],
    levels: BUS_LEVELS,
    trips: None,
    enable: Some(([57.0, 16.0, 12.0], [35.0, 17.0, 15.0])),
};

const HC244: Ic = Ic {
    name: "74hc244",
    pins: &[
        "oe1_n", "a1_1", "y2_4", "a1_2", "y2_3", "a1_3", "y2_2", "a1_4", "y2_1", "gnd", "a2_1",
        "y1_4", "a2_2", "y1_3", "a2_3", "y1_2", "a2_4", "y1_1", "oe2_n", "vcc",
    ],
    units: &[
        unit(&["a1_1", "oe1_n"], "y1_1"),
        unit(&["a1_2", "oe1_n"], "y1_2"),
        unit(&["a1_3", "oe1_n"], "y1_3"),
        unit(&["a1_4", "oe1_n"], "y1_4"),
        unit(&["a2_1", "oe2_n"], "y2_1"),
        unit(&["a2_2", "oe2_n"], "y2_2"),
        unit(&["a2_3", "oe2_n"], "y2_3"),
        unit(&["a2_4", "oe2_n"], "y2_4"),
    ],
    function: buffer_oe_low,
    tpd: [40.0, 13.0, 11.0],
    tt: [28.0, 8.0, 6.0],
    levels: BUS_LEVELS,
    trips: None,
    enable: Some(([75.0, 15.0, 13.0], [75.0, 15.0, 13.0])),
};

/// The X line of `ic`: each pin on the node `nodes` gives it, `gnd` on 0, `vcc` on
/// `vcc`, and any other pin (an output, or one not connected) on a node of its name.
fn x_line(name: &str, pins: &[&str], nodes: &HashMap<&str, String>) -> String {
    let mut line = String::from("X1");
    for &pin in pins {
        let node = match pin {
            "gnd" => "0",
            "vcc" => "vcc",
            _ => nodes.get(pin).map_or(pin, String::as_str),
        };
        line.push(' ');
        line.push_str(node);
    }
    format!("{line} {name}")
}

/// Every input pin of `ic` tied to ground, for a test to change some.
fn tied(ic: &Ic) -> HashMap<&'static str, String> {
    ic.units
        .iter()
        .flat_map(|u| u.inputs)
        .map(|&pin| (pin, "0".to_string()))
        .collect()
}

/// The node a pin is tied to for a logic value.
fn rail(high: bool) -> String {
    if high { "vcc" } else { "0" }.to_string()
}

/// The values of `n` inputs in row `row`: input k is bit k.
fn row_values(row: usize, n: usize) -> Vec<bool> {
    (0..n).map(|k| row >> k & 1 == 1).collect()
}

/// Inputs of a unit of `ic` that make its output `wanted`.
fn inputs_for(ic: &Ic, n: usize, wanted: Option<bool>) -> Vec<bool> {
    (0..1usize << n)
        .map(|row| row_values(row, n))
        .find(|x| (ic.function)(x) == wanted)
        .unwrap_or_else(|| panic!("{}: no inputs give {wanted:?}", ic.name))
}

/// Values of inputs 1 to n-1 of a unit of `ic` with which input 0 alone sets its
/// output, one level when low and the other when high.
fn sensitizing(ic: &Ic, n: usize) -> Vec<bool> {
    (0..1usize << (n - 1))
        .map(|row| row_values(row, n - 1))
        .find(|rest| {
            let output = |first: bool| {
                let mut x = vec![first];
                x.extend(rest);
                (ic.function)(&x)
            };
            matches!((output(false), output(true)), (Some(a), Some(b)) if a != b)
        })
        .unwrap_or_else(|| panic!("{}: input 0 never sets the output", ic.name))
}

/// Every row of each unit's function table, at 5 V. A counter drives the inputs, a row
/// every 50 ns, read 45 ns into it. When the units share no pins, input k of unit g is
/// bit g + k: each unit sees every combination, and no two units read the same bits.
/// Otherwise each input pin has a bit of its own. A 1 MΩ pull to 2 V shows a floating
/// output.
fn function_table(ic: &Ic) {
    const VS: f64 = 5.0;
    const ROW: f64 = 50.0;
    let pins: Vec<&str> = ic.units.iter().flat_map(|u| u.inputs).copied().collect();
    let shared = pins.iter().enumerate().any(|(k, p)| pins[..k].contains(p));
    let mut bits: HashMap<&str, usize> = HashMap::new();
    for (g, u) in ic.units.iter().enumerate() {
        for (k, &pin) in u.inputs.iter().enumerate() {
            let next = if shared { bits.len() } else { g + k };
            bits.entry(pin).or_insert(next);
        }
    }
    let width = bits.values().max().unwrap() + 1;
    let rows = 1usize << width;
    let mut text = format!("{} function table\nVCC vcc 0 {VS}\nVP pull 0 2\n", ic.name);
    for b in 0..width {
        let half = ROW * (1u64 << b) as f64;
        text += &format!(
            "VB{b} bit{b} 0 PULSE(0 {VS} {half}n 1n 1n {}n {}n)\n",
            half - 1.0,
            2.0 * half
        );
    }
    for u in ic.units {
        text += &format!("RP{0} {0} pull 1Meg\n", u.output);
    }
    let nodes = bits
        .iter()
        .map(|(&pin, b)| (pin, format!("bit{b}")))
        .collect();
    text += &x_line(ic.name, ic.pins, &nodes);
    text += &format!("\n.tran 0 {}n\n", rows as f64 * ROW);
    let ds = dataset(&text);
    for row in 0..rows {
        let time = (row as f64 * ROW + 45.0) * NS;
        for u in ic.units {
            let inputs: Vec<bool> = u.inputs.iter().map(|p| row >> bits[p] & 1 == 1).collect();
            let v = at(&ds, &format!("V({})", u.output), time);
            let right = match (ic.function)(&inputs) {
                Some(true) => v > 0.9 * VS,
                Some(false) => v < 0.1 * VS,
                None => (v - 2.0).abs() < 1e-3,
            };
            assert!(
                right,
                "{}: {} is {v} V with inputs {inputs:?} (row {row})",
                ic.name, u.output
            );
        }
    }
}

/// tpd and tt of the first unit at 2, 4.5 and 6 V: its input 0 rises at 100 ns and falls
/// at 400 ns, its other inputs holding the output to it. The delay counts from the input
/// crossing its trip point.
fn delays(ic: &Ic) {
    let u = &ic.units[0];
    let rest = sensitizing(ic, u.inputs.len());
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        let mut nodes = tied(ic);
        nodes.insert(u.inputs[0], "inp".to_string());
        for (&pin, &high) in u.inputs[1..].iter().zip(&rest) {
            nodes.insert(pin, rail(high));
        }
        let ds = dataset(&format!(
            "{} delays\nVCC vcc 0 {vs}\nVIN inp 0 PWL(0 0 100n 0 101n {vs} 400n {vs} 401n 0)\n{}\n.tran 0 600n\n",
            ic.name,
            x_line(ic.name, ic.pins, &nodes)
        ));
        let (rising, falling) = ic.trips.map_or((vs / 2.0, vs / 2.0), |t| t[s]);
        let output = format!("V({})", u.output);
        for (from, trip) in [(50.0 * NS, rising), (300.0 * NS, falling)] {
            let input = crossing(&ds, "V(inp)", trip, from);
            let delay = crossing(&ds, &output, vs / 2.0, input) - input;
            assert!(
                within(delay, ic.tpd[s] * NS, 0.01),
                "{} at {vs} V: tpd {} ns",
                ic.name,
                delay / NS
            );
            let edge = transition(&ds, &output, vs, input);
            assert!(
                within(edge, ic.tt[s] * NS, 0.01),
                "{} at {vs} V: tt {} ns",
                ic.name,
                edge / NS
            );
        }
    }
}

/// VOH and VOL of the first unit at the currents of the datasheet's table.
fn levels(ic: &Ic) {
    let u = &ic.units[0];
    for (vs, current, voh, vol) in ic.levels {
        for (high, expected) in [(true, voh), (false, vol)] {
            let mut nodes = tied(ic);
            let inputs = inputs_for(ic, u.inputs.len(), Some(high));
            for (&pin, &value) in u.inputs.iter().zip(&inputs) {
                nodes.insert(pin, rail(value));
            }
            let load = if high {
                format!("IO {} 0 {current}", u.output)
            } else {
                format!("IO 0 {} {current}", u.output)
            };
            let ds = dataset(&format!(
                "{} levels\nVCC vcc 0 {vs}\n{load}\n{}\n.op\n",
                ic.name,
                x_line(ic.name, ic.pins, &nodes)
            ));
            let v = signal(&ds, &format!("V({})", u.output))[0];
            assert!(
                within(v, expected, LEVEL_TOLERANCE),
                "{} at {vs} V: {} V, expected {expected}",
                ic.name,
                v
            );
        }
    }
}

/// A Schmitt trigger's VT+ and VT− at 2, 4.5 and 6 V: a DC sweep takes the first unit's
/// input 0 up to the supply and back down in 1 mV steps.
fn trip_points(ic: &Ic) {
    let Some(trips) = ic.trips else {
        return;
    };
    let u = &ic.units[0];
    let rest = sensitizing(ic, u.inputs.len());
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        let mut nodes = tied(ic);
        nodes.insert(u.inputs[0], "inp".to_string());
        for (&pin, &high) in u.inputs[1..].iter().zip(&rest) {
            nodes.insert(pin, rail(high));
        }
        let ds = dataset(&format!(
            "{} trip points\nVCC vcc 0 {vs}\nVS s 0 0\nBIN inp 0 V={vs} - abs(V(s) - {vs})\n{}\n.dc VS 0 {} 1m\n",
            ic.name,
            x_line(ic.name, ic.pins, &nodes),
            2.0 * vs
        ));
        let (input, output) = (
            signal(&ds, "V(inp)"),
            signal(&ds, &format!("V({})", u.output)),
        );
        let flips: Vec<f64> = (1..output.len())
            .filter(|&k| (output[k] > vs / 2.0) != (output[k - 1] > vs / 2.0))
            .map(|k| input[k])
            .collect();
        let (up, down) = trips[s];
        assert!(
            flips.len() == 2 && within(flips[0], up, 0.005) && within(flips[1], down, 0.005),
            "{} at {vs} V: switches at {flips:?} V, expected {up} V up and {down} V down",
            ic.name
        );
    }
}

/// A tri-state buffer's enable and disable times at 2, 4.5 and 6 V, measured as the
/// datasheet does: the first buffer is enabled at 100 ns and disabled at 400 ns, with its
/// input high and 1 MΩ to ground (tPZH, tPHZ), then low and 1 MΩ to VCC (tPZL, tPLZ).
/// Enabled, the output crosses the middle of its swing; disabled, the load takes it 10 %
/// of the way to its rail at once.
fn enable_times(ic: &Ic) {
    let Some((ten, tdis)) = ic.enable else {
        return;
    };
    let u = &ic.units[0];
    let active = (ic.function)(&[true, true]).is_some();
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        for high in [true, false] {
            let (off, on) = if active { (0.0, vs) } else { (vs, 0.0) };
            let mut nodes = tied(ic);
            nodes.insert(u.inputs[0], rail(high));
            nodes.insert(u.inputs[1], "oe".to_string());
            let ds = dataset(&format!(
                "{} enable\nVCC vcc 0 {vs}\nVOE oe 0 PWL(0 {off} 100n {off} 101n {on} 400n {on} 401n {off})\nRL {} {} 1Meg\n{}\n.tran 0 600n\n",
                ic.name,
                u.output,
                rail(!high),
                x_line(ic.name, ic.pins, &nodes)
            ));
            let output = format!("V({})", u.output);
            let enabled = crossing(&ds, "V(oe)", vs / 2.0, 50.0 * NS);
            let on_time = crossing(&ds, &output, vs / 2.0, enabled) - enabled;
            assert!(
                within(on_time, ten[s] * NS, 0.01),
                "{} at {vs} V: ten {} ns",
                ic.name,
                on_time / NS
            );
            let disabled = crossing(&ds, "V(oe)", vs / 2.0, 300.0 * NS);
            let level = if high { 0.9 * vs } else { 0.1 * vs };
            let off_time = crossing(&ds, &output, level, disabled) - disabled;
            assert!(
                within(off_time, tdis[s] * NS, 0.01),
                "{} at {vs} V: tdis {} ns",
                ic.name,
                off_time / NS
            );
        }
    }
}

/// Everything the tests above check.
fn matches_its_datasheet(ic: &Ic) {
    function_table(ic);
    delays(ic);
    levels(ic);
    trip_points(ic);
    enable_times(ic);
}

#[test]
fn hc02_matches_its_datasheet() {
    matches_its_datasheet(&HC02);
}

#[test]
fn hc04_matches_its_datasheet() {
    matches_its_datasheet(&HC04);
}

#[test]
fn hc08_matches_its_datasheet() {
    matches_its_datasheet(&HC08);
}

#[test]
fn hc10_matches_its_datasheet() {
    matches_its_datasheet(&HC10);
}

#[test]
fn hc11_matches_its_datasheet() {
    matches_its_datasheet(&HC11);
}

#[test]
fn hc14_matches_its_datasheet() {
    matches_its_datasheet(&HC14);
}

#[test]
fn hc20_matches_its_datasheet() {
    matches_its_datasheet(&HC20);
}

#[test]
fn hc21_matches_its_datasheet() {
    matches_its_datasheet(&HC21);
}

#[test]
fn hc27_matches_its_datasheet() {
    matches_its_datasheet(&HC27);
}

#[test]
fn hc30_matches_its_datasheet() {
    matches_its_datasheet(&HC30);
}

#[test]
fn hc32_matches_its_datasheet() {
    matches_its_datasheet(&HC32);
}

#[test]
fn hc86_matches_its_datasheet() {
    matches_its_datasheet(&HC86);
}

#[test]
fn hc132_matches_its_datasheet() {
    matches_its_datasheet(&HC132);
}

#[test]
fn hc4002_matches_its_datasheet() {
    matches_its_datasheet(&HC4002);
}

#[test]
fn hc4075_matches_its_datasheet() {
    matches_its_datasheet(&HC4075);
}

#[test]
fn hc125_matches_its_datasheet() {
    matches_its_datasheet(&HC125);
}

#[test]
fn hc126_matches_its_datasheet() {
    matches_its_datasheet(&HC126);
}

#[test]
fn hc244_matches_its_datasheet() {
    matches_its_datasheet(&HC244);
}

// ---------------------------------------------------------------------------------
// JK flip-flops
// ---------------------------------------------------------------------------------

/// The pins of one JK flip-flop of an IC.
struct Jk {
    j: &'static str,
    k: &'static str,
    /// The clock: a flip-flop changes on its falling edge.
    clock: &'static str,
    clear: &'static str,
    preset: Option<&'static str>,
    q: &'static str,
    q_n: &'static str,
}

/// A dual JK flip-flop IC, with its datasheet's typical values.
struct JkIc {
    name: &'static str,
    pins: &'static [&'static str],
    flops: [Jk; 2],
    /// tpd from the clock, and from the asynchronous inputs (ns), at 2, 4.5 and 6 V.
    tpd_clock: [f64; 3],
    tpd_async: [f64; 3],
    tt: [f64; 3],
    levels: [(f64, f64, f64, f64); 3],
}

const HC73: JkIc = JkIc {
    name: "74hc73",
    pins: &[
        "cp1_n", "r1_n", "k1", "vcc", "cp2_n", "r2_n", "j2", "q2_n", "q2", "k2", "gnd", "q1",
        "q1_n", "j1",
    ],
    flops: [
        Jk {
            j: "j1",
            k: "k1",
            clock: "cp1_n",
            clear: "r1_n",
            preset: None,
            q: "q1",
            q_n: "q1_n",
        },
        Jk {
            j: "j2",
            k: "k2",
            clock: "cp2_n",
            clear: "r2_n",
            preset: None,
            q: "q2",
            q_n: "q2_n",
        },
    ],
    tpd_clock: [52.0, 19.0, 15.0],
    tpd_async: [50.0, 18.0, 14.0],
    tt: [19.0, 7.0, 6.0],
    levels: NEXPERIA_LEVELS,
};

const HC107: JkIc = JkIc {
    name: "74hc107",
    pins: &[
        "j1", "q1_n", "q1", "k1", "q2", "q2_n", "gnd", "j2", "cp2_n", "r2_n", "k2", "cp1_n",
        "r1_n", "vcc",
    ],
    flops: [
        Jk {
            j: "j1",
            k: "k1",
            clock: "cp1_n",
            clear: "r1_n",
            preset: None,
            q: "q1",
            q_n: "q1_n",
        },
        Jk {
            j: "j2",
            k: "k2",
            clock: "cp2_n",
            clear: "r2_n",
            preset: None,
            q: "q2",
            q_n: "q2_n",
        },
    ],
    tpd_clock: [52.0, 19.0, 15.0],
    tpd_async: [52.0, 19.0, 15.0],
    tt: [19.0, 7.0, 6.0],
    levels: NEXPERIA_LEVELS,
};

const HC112: JkIc = JkIc {
    name: "74hc112",
    pins: &[
        "clk1", "k1", "j1", "pre1_n", "q1", "q1_n", "q2_n", "gnd", "q2", "pre2_n", "j2", "k2",
        "clk2", "clr2_n", "clr1_n", "vcc",
    ],
    flops: [
        Jk {
            j: "j1",
            k: "k1",
            clock: "clk1",
            clear: "clr1_n",
            preset: Some("pre1_n"),
            q: "q1",
            q_n: "q1_n",
        },
        Jk {
            j: "j2",
            k: "k2",
            clock: "clk2",
            clear: "clr2_n",
            preset: Some("pre2_n"),
            q: "q2",
            q_n: "q2_n",
        },
    ],
    tpd_clock: [56.0, 16.0, 13.0],
    tpd_async: [54.0, 16.0, 13.0],
    tt: [29.0, 9.0, 8.0],
    levels: LEVELS,
};

/// Both flip-flops on the same inputs at 5 V: one row of the function table every 100 ns,
/// read 90 ns after it starts. The clock falls at 150 ns and every 100 ns after.
fn jk_function_table(ic: &JkIc) {
    let mut nodes: HashMap<&str, String> = HashMap::new();
    for f in &ic.flops {
        for (pin, node) in [(f.j, "j"), (f.k, "k"), (f.clock, "clk"), (f.clear, "clr")] {
            nodes.insert(pin, node.to_string());
        }
        if let Some(pin) = f.preset {
            nodes.insert(pin, "pre".to_string());
        }
    }
    let preset = ic.flops[0].preset.is_some();
    let ds = dataset(&format!(
        "{} function table
VCC vcc 0 5
VJ j 0 PWL(0 0 100n 0 101n 5 200n 5 201n 0 400n 0 401n 5 900n 5 901n 0)
VK k 0 PWL(0 0 300n 0 301n 5 600n 5 601n 0 900n 0 901n 5)
VCLK clk 0 PULSE(5 0 150n 1n 1n 49n 100n)
VCLR clr 0 PWL(0 5 700n 5 701n 0 800n 0 801n 5 1100n 5 1101n 0 1300n 0 1301n 5)
VPRE pre 0 PWL(0 5 1000n 5 1001n 0 1200n 0 1201n 5)
{}
.tran 0 {}n
",
        ic.name,
        x_line(ic.name, ic.pins, &nodes),
        if preset { 1400 } else { 1000 }
    ));
    let high = |name: &str, time: f64| at(&ds, &format!("V({name})"), time * NS) > 2.5;
    // (time, Q, Q̅)
    let mut rows = vec![
        (90.0, (false, true)),  // power-up: Q low
        (190.0, (true, false)), // J high, K low: set
        (290.0, (true, false)), // J and K low: hold
        (390.0, (false, true)), // J low, K high: reset
        (490.0, (true, false)), // J and K high: toggle
        (590.0, (false, true)), // and again
        (640.0, (false, true)), // the clock rises with J high, K low: no change
        (690.0, (true, false)), // it falls: set
        (790.0, (false, true)), // clear low: Q low, whatever the clock
        (890.0, (true, false)), // clear released: the clock sets it again
        (990.0, (false, true)), // and resets it
    ];
    if preset {
        rows.extend([
            (1090.0, (true, false)), // preset low: Q high, whatever the clock
            (1190.0, (true, true)),  // preset and clear low: both outputs high
            (1290.0, (false, true)), // preset released while clear is low: clear acts
            (1390.0, (false, true)), // clear released; the clock resets it
        ]);
    }
    for f in &ic.flops {
        for &(time, expected) in &rows {
            assert_eq!(
                (high(f.q, time), high(f.q_n, time)),
                expected,
                "{}: {} at {time} ns",
                ic.name,
                f.q
            );
        }
    }
}

/// tpd and tt of the first flip-flop at 2, 4.5 and 6 V: with J high and K low, the clock
/// falls at 100 ns; clear falls at 400 ns and is released at 600 ns; preset falls at
/// 700 ns.
fn jk_delays(ic: &JkIc) {
    let f = &ic.flops[0];
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        let mut nodes: HashMap<&str, String> = HashMap::new();
        for other in &ic.flops[1..] {
            for pin in [other.clock, other.clear].into_iter().chain(other.preset) {
                nodes.insert(pin, "vcc".to_string());
            }
            nodes.insert(other.j, "0".to_string());
            nodes.insert(other.k, "0".to_string());
        }
        nodes.insert(f.j, "vcc".to_string());
        nodes.insert(f.k, "0".to_string());
        nodes.insert(f.clock, "clk".to_string());
        nodes.insert(f.clear, "clr".to_string());
        if let Some(pin) = f.preset {
            nodes.insert(pin, "pre".to_string());
        }
        let ds = dataset(&format!(
            "{} delays
VCC vcc 0 {vs}
VCLK clk 0 PWL(0 {vs} 100n {vs} 101n 0)
VCLR clr 0 PWL(0 {vs} 400n {vs} 401n 0 600n 0 601n {vs})
VPRE pre 0 PWL(0 {vs} 700n {vs} 701n 0)
{}
.tran 0 1u
",
            ic.name,
            x_line(ic.name, ic.pins, &nodes)
        ));
        let mut edges = vec![
            (100.5, f.q, ic.tpd_clock[s]),
            (100.5, f.q_n, ic.tpd_clock[s]),
            (400.5, f.q, ic.tpd_async[s]),
            (400.5, f.q_n, ic.tpd_async[s]),
        ];
        if f.preset.is_some() {
            edges.push((700.5, f.q, ic.tpd_async[s]));
        }
        for (input, output, tpd) in edges {
            let input = input * NS;
            let output = format!("V({output})");
            let delay = crossing(&ds, &output, vs / 2.0, input) - input;
            assert!(
                within(delay, tpd * NS, 0.01),
                "{} at {vs} V, {output} after {} ns: tpd {} ns",
                ic.name,
                input / NS,
                delay / NS
            );
            let edge = transition(&ds, &output, vs, input);
            assert!(
                within(edge, ic.tt[s] * NS, 0.01),
                "{} at {vs} V: tt {} ns",
                ic.name,
                edge / NS
            );
        }
    }
}

/// VOH and VOL at the currents of the datasheet's table: Q starts low and Q̅ high.
fn jk_levels(ic: &JkIc) {
    let f = &ic.flops[0];
    for (vs, current, voh, vol) in ic.levels {
        let mut nodes: HashMap<&str, String> = HashMap::new();
        for flop in &ic.flops {
            for pin in [flop.clock, flop.clear].into_iter().chain(flop.preset) {
                nodes.insert(pin, "vcc".to_string());
            }
            nodes.insert(flop.j, "0".to_string());
            nodes.insert(flop.k, "0".to_string());
        }
        let ds = dataset(&format!(
            "{} levels\nVCC vcc 0 {vs}\nIOH {} 0 {current}\nIOL 0 {} {current}\n{}\n.op\n",
            ic.name,
            f.q_n,
            f.q,
            x_line(ic.name, ic.pins, &nodes)
        ));
        let high = signal(&ds, &format!("V({})", f.q_n))[0];
        let low = signal(&ds, &format!("V({})", f.q))[0];
        assert!(
            within(high, voh, LEVEL_TOLERANCE),
            "{} at {vs} V: VOH {high}",
            ic.name
        );
        assert!(
            within(low, vol, LEVEL_TOLERANCE),
            "{} at {vs} V: VOL {low}",
            ic.name
        );
    }
}

#[test]
fn hc73_matches_its_datasheet() {
    jk_function_table(&HC73);
    jk_delays(&HC73);
    jk_levels(&HC73);
}

#[test]
fn hc107_matches_its_datasheet() {
    jk_function_table(&HC107);
    jk_delays(&HC107);
    jk_levels(&HC107);
}

#[test]
fn hc112_matches_its_datasheet() {
    jk_function_table(&HC112);
    jk_delays(&HC112);
    jk_levels(&HC112);
}

// ---------------------------------------------------------------------------------
// Shift registers: timing diagrams, against a model of each function table
// ---------------------------------------------------------------------------------

/// A timing diagram: each row is an input pin and its value in each slot, `0` or `1`
/// (spaces only group the slots). A row shorter than the others keeps its last value.
type Diagram = [(&'static str, &'static str)];

/// A row's values, slot by slot.
fn row_slots(row: &str) -> Vec<bool> {
    row.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '0' => false,
            '1' => true,
            _ => panic!("a timing diagram has only 0, 1 and spaces: {row}"),
        })
        .collect()
}

/// The number of slots of `diagram`: its longest row.
fn slot_count(diagram: &Diagram) -> usize {
    diagram
        .iter()
        .map(|(_, row)| row_slots(row).len())
        .max()
        .unwrap()
}

/// Every input of `diagram` in slot `k`, with each pin of `tied` taking the value of
/// the pin it is tied to.
fn inputs_in(
    diagram: &Diagram,
    tied: &[(&'static str, &'static str)],
    k: usize,
) -> HashMap<&'static str, bool> {
    let mut values: HashMap<&str, bool> = diagram
        .iter()
        .map(|&(pin, row)| {
            let slots = row_slots(row);
            (pin, slots[k.min(slots.len() - 1)])
        })
        .collect();
    for &(pin, to) in tied {
        values.insert(pin, values[to]);
    }
    values
}

/// Runs `name`, with its pins in IC order, at supply `vs`: each input of `diagram`
/// changes over 1 ns at the start of a slot, a slot every `width` ns, and each pin of
/// `tied` is on the node of the pin it is tied to. `extra` adds lines, such as loads.
/// The run lasts the diagram.
fn drive(
    name: &str,
    pins: &[&str],
    vs: f64,
    width: f64,
    diagram: &Diagram,
    tied: &[(&'static str, &'static str)],
    extra: &str,
) -> Dataset {
    let level = |high: bool| if high { vs } else { 0.0 };
    let mut text = format!("{name} timing diagram\nVCC vcc 0 {vs}\n{extra}\n");
    let mut nodes: HashMap<&str, String> = HashMap::new();
    for &(pin, row) in diagram {
        let slots = row_slots(row);
        let mut pwl = format!("0 {}", level(slots[0]));
        for k in 1..slots.len() {
            if slots[k] != slots[k - 1] {
                let t = k as f64 * width;
                pwl += &format!(
                    " {t}n {} {}n {}",
                    level(slots[k - 1]),
                    t + 1.0,
                    level(slots[k])
                );
            }
        }
        text += &format!("V_{pin} {pin} 0 PWL({pwl})\n");
        nodes.insert(pin, pin.to_string());
    }
    for &(pin, to) in tied {
        nodes.insert(pin, to.to_string());
    }
    text += &x_line(name, pins, &nodes);
    text += &format!("\n.tran 0 {}n\n", slot_count(diagram) as f64 * width);
    dataset(&text)
}

/// Checks `name` against `model` at 5 V, slot by slot: the outputs are read 45 ns into
/// each 50 ns slot of `diagram`. The model takes the inputs in the slot before and in
/// this one, and gives each of `outputs`: high, low, or floating (`None`, which 1 MΩ to
/// 2 V shows). In a slot where an input of `clocks` rises, no other input may change:
/// the datasheet's setup and hold times are not modeled.
fn follows(
    name: &str,
    pins: &[&str],
    outputs: &[&str],
    clocks: &[&str],
    diagram: &Diagram,
    tied: &[(&'static str, &'static str)],
    mut model: impl FnMut(&HashMap<&str, bool>, &HashMap<&str, bool>) -> Vec<Option<bool>>,
) {
    const VS: f64 = 5.0;
    const SLOT: f64 = 50.0;
    let mut extra = String::from("VP pull 0 2\n");
    for out in outputs {
        extra += &format!("RP_{out} {out} pull 1Meg\n");
    }
    let ds = drive(name, pins, VS, SLOT, diagram, tied, &extra);
    for k in 0..slot_count(diagram) {
        let before = inputs_in(diagram, tied, k.saturating_sub(1));
        let now = inputs_in(diagram, tied, k);
        let edge = clocks.iter().any(|&c| !before[c] && now[c]);
        let mut changed: Vec<&str> = now
            .keys()
            .copied()
            .filter(|p| !clocks.contains(p) && before[p] != now[p])
            .collect();
        changed.sort_unstable();
        assert!(
            !edge || changed.is_empty(),
            "{name}: {changed:?} change in slot {k}, as a clock rises"
        );
        for (out, wanted) in outputs.iter().zip(model(&before, &now)) {
            let v = at(&ds, &format!("V({out})"), (k as f64 * SLOT + 45.0) * NS);
            let right = match wanted {
                Some(true) => v > 0.9 * VS,
                Some(false) => v < 0.1 * VS,
                None => (v - 2.0).abs() < 1e-3,
            };
            assert!(
                right,
                "{name}: {out} is {v} V in slot {k}, expected {wanted:?}"
            );
        }
    }
}

/// Checks the delays of `ds`, a run of a diagram at supply `vs` (the `s`-th of
/// SUPPLIES) with a slot every `width` ns. Each of `paths` is (slot, output, tpd at 2,
/// 4.5 and 6 V): an input changes at the start of that slot, crossing half the supply
/// 0.5 ns into it, and the output must cross half the supply tpd later, taking `tt` from
/// 10 % to 90 % of the supply.
fn path_delays(
    name: &str,
    ds: &Dataset,
    (s, vs): (usize, f64),
    width: f64,
    paths: &[(usize, &str, [f64; 3])],
    tt: [f64; 3],
) {
    for &(slot, output, tpd) in paths {
        let input = (slot as f64 * width + 0.5) * NS;
        let signal = format!("V({output})");
        let delay = crossing(ds, &signal, vs / 2.0, input) - input;
        assert!(
            within(delay, tpd[s] * NS, 0.01),
            "{name} at {vs} V, {output} in slot {slot}: tpd {} ns",
            delay / NS
        );
        let edge = transition(ds, &signal, vs, input);
        assert!(
            within(edge, tt[s] * NS, 0.01),
            "{name} at {vs} V, {output} in slot {slot}: tt {} ns",
            edge / NS
        );
    }
}

/// The level of `pin` at the end of `diagram` (a slot every 200 ns) at each supply of
/// `levels`: high, with the datasheet's current out of it, or low, with it going in.
fn level_at_end(
    name: &str,
    pins: &[&str],
    diagram: &Diagram,
    pin: &str,
    high: bool,
    levels: [(f64, f64, f64, f64); 3],
) {
    for (vs, current, voh, vol) in levels {
        let load = if high {
            format!("IO {pin} 0 {current}")
        } else {
            format!("IO 0 {pin} {current}")
        };
        let ds = drive(name, pins, vs, 200.0, diagram, &[], &load);
        let v = *signal(&ds, &format!("V({pin})")).last().unwrap();
        let expected = if high { voh } else { vol };
        assert!(
            within(v, expected, LEVEL_TOLERANCE),
            "{name} at {vs} V: {pin} is {v} V, expected {expected}"
        );
    }
}

/// Whether `pin` rose from the slot before to this one.
fn rose(before: &HashMap<&str, bool>, now: &HashMap<&str, bool>, pin: &str) -> bool {
    !before[pin] && now[pin]
}

/// The 74HC164 with its pins in IC order.
const HC164: &[&str] = &[
    "a", "b", "qa", "qb", "qc", "qd", "gnd", "clk", "clr_n", "qe", "qf", "qg", "qh", "vcc",
];

#[test]
fn hc164_matches_its_datasheet() {
    // Its function table at 5 V. Each group of two slots is a clock period: the clock
    // rises in the middle, and the other inputs change at the start. The first 1 entered
    // reaches QH; B low, then both low, enter 0s; the clear acts between two edges and
    // holds over two more.
    let diagram: &Diagram = &[
        (
            "clk",
            "01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01",
        ),
        (
            "a",
            "11 00 11 11 11 11 00 11 00 11 11 11 11 11 00 11 11 00 11 00 00 11 11 11",
        ),
        (
            "b",
            "11 11 11 11 00 11 00 11 11 11 11 11 11 11 11 11 11 00 11 11 11 11 11 11",
        ),
        (
            "clr_n",
            "11 11 11 11 11 11 11 11 11 11 11 00 00 11 11 11 11 11 11 11 11 11 11 11",
        ),
    ];
    let outputs = ["qa", "qb", "qc", "qd", "qe", "qf", "qg", "qh"];
    let mut state = [false; 8];
    follows(
        "74hc164",
        HC164,
        &outputs,
        &["clk"],
        diagram,
        &[],
        |before, now| {
            if !now["clr_n"] {
                state = [false; 8];
            } else if rose(before, now, "clk") {
                state.rotate_right(1);
                state[0] = now["a"] && now["b"];
            }
            state.iter().map(|&q| Some(q)).collect()
        },
    );

    // Delays: QA is clocked high in slot 1, low in slot 3 and high in slot 5, and
    // cleared in slot 6.
    let diagram: &Diagram = &[
        ("clk", "0101010"),
        ("a", "1100111"),
        ("b", "1"),
        ("clr_n", "1111110"),
    ];
    let clock = [115.0, 23.0, 20.0];
    let clear = [140.0, 28.0, 24.0];
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        let ds = drive("74hc164", HC164, vs, 200.0, diagram, &[], "");
        path_delays(
            "74hc164",
            &ds,
            (s, vs),
            200.0,
            &[
                (1, "qa", clock),
                (3, "qa", clock),
                (5, "qa", clock),
                (6, "qa", clear),
            ],
            [38.0, 8.0, 6.0],
        );
    }

    // Levels: one clock with A and B high takes QA high; QB stays low.
    let diagram: &Diagram = &[("clk", "011"), ("a", "1"), ("b", "1"), ("clr_n", "1")];
    level_at_end("74hc164", HC164, diagram, "qa", true, LEVELS);
    level_at_end("74hc164", HC164, diagram, "qb", false, LEVELS);
}

/// The 74HC165 with its pins in IC order.
const HC165: &[&str] = &[
    "sh_ld_n", "clk", "e", "f", "g", "h", "qh_n", "gnd", "qh", "ser", "a", "b", "c", "d",
    "clk_inh", "vcc",
];

#[test]
fn hc165_matches_its_datasheet() {
    // Its function table at 5 V. Each group of two slots is a clock period, the clock
    // rising in its middle while it runs. SH/LD̅ low loads A to H (10110010) whatever the
    // clock, H changing while it does; then SER shifts in behind them as QH gives G to
    // A; the parallel inputs change, unread. CLK INH rises while CLK is high, and no edge
    // gets through until it falls; then CLK INH clocks it while CLK is low, as the two
    // are interchangeable.
    let diagram: &Diagram = &[
        (
            "clk",
            "01 01 01 01 01 01 01 01 01 01 01 01 10 10 10 00 00 01 01",
        ),
        (
            "clk_inh",
            "00 00 00 00 00 00 00 00 00 00 00 00 11 11 11 01 01 00 00",
        ),
        (
            "sh_ld_n",
            "11 00 00 11 11 11 11 11 11 11 11 11 11 11 11 11 11 11 11",
        ),
        (
            "ser",
            "00 00 00 11 00 11 11 00 00 11 00 11 11 11 11 00 11 11 00",
        ),
        ("a", "11 11 11 11 11 11 11 00"),
        ("b", "00 00 00 00 00 00 00 11"),
        ("c", "11 11 11 11 11 11 11 00"),
        ("d", "11 11 11 11 11 11 11 00"),
        ("e", "00 00 00 00 00 00 00 11"),
        ("f", "00 00 00 00 00 00 00 11"),
        ("g", "11 11 11 11 11 11 11 00"),
        ("h", "00 00 11 11 11 11 11 00"),
    ];
    let mut state = [false; 8]; // stages A to H
    follows(
        "74hc165",
        HC165,
        &["qh", "qh_n"],
        &["clk", "clk_inh"],
        diagram,
        &[],
        |before, now| {
            let clock = |x: &HashMap<&str, bool>| x["clk"] || x["clk_inh"];
            if !now["sh_ld_n"] {
                for (q, pin) in state
                    .iter_mut()
                    .zip(["a", "b", "c", "d", "e", "f", "g", "h"])
                {
                    *q = now[pin];
                }
            } else if !clock(before) && clock(now) {
                state.rotate_right(1);
                state[0] = now["ser"];
            }
            vec![Some(state[7]), Some(!state[7])]
        },
    );

    // Delays: SH/LD̅ falls in slot 1, loading H high; H falls in slot 2; SH/LD̅ rises in
    // slot 3, and the clock in slot 4 shifts G (high) to QH.
    let diagram: &Diagram = &[
        ("sh_ld_n", "10011"),
        ("h", "110"),
        ("g", "1"),
        ("clk", "00001"),
        ("clk_inh", "0"),
        ("ser", "0"),
        ("a", "0"),
        ("b", "0"),
        ("c", "0"),
        ("d", "0"),
        ("e", "0"),
        ("f", "0"),
    ];
    let load = [80.0, 20.0, 16.0];
    let data = [75.0, 15.0, 13.0];
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        let ds = drive("74hc165", HC165, vs, 200.0, diagram, &[], "");
        path_delays(
            "74hc165",
            &ds,
            (s, vs),
            200.0,
            &[
                (1, "qh", load),
                (1, "qh_n", load),
                (2, "qh", data),
                (4, "qh", data),
                (4, "qh_n", data),
            ],
            [38.0, 8.0, 6.0],
        );
    }

    // Levels: everything low, QH is low and Q̅H high.
    let diagram: &Diagram = &[
        ("sh_ld_n", "1"),
        ("clk", "0"),
        ("clk_inh", "0"),
        ("ser", "0"),
        ("a", "0"),
        ("b", "0"),
        ("c", "0"),
        ("d", "0"),
        ("e", "0"),
        ("f", "0"),
        ("g", "0"),
        ("h", "0"),
    ];
    level_at_end("74hc165", HC165, diagram, "qh_n", true, LEVELS);
    level_at_end("74hc165", HC165, diagram, "qh", false, LEVELS);
}

/// The 74HC595 with its pins in IC order.
const HC595: &[&str] = &[
    "qb", "qc", "qd", "qe", "qf", "qg", "qh", "gnd", "qh_prime", "srclr_n", "srclk", "rclk",
    "oe_n", "ser", "qa", "vcc",
];

const HC595_OUTPUTS: [&str; 9] = ["qa", "qb", "qc", "qd", "qe", "qf", "qg", "qh", "qh_prime"];

/// A model of the 74HC595's function table: a shift register and a storage register
/// that takes the shift register's value from before an edge of RCLK.
fn hc595_model() -> impl FnMut(&HashMap<&str, bool>, &HashMap<&str, bool>) -> Vec<Option<bool>> {
    let (mut shift, mut storage) = ([false; 8], [false; 8]);
    move |before: &HashMap<&str, bool>, now: &HashMap<&str, bool>| {
        let old = shift;
        if !now["srclr_n"] {
            shift = [false; 8];
        } else if rose(before, now, "srclk") {
            shift.rotate_right(1);
            shift[0] = now["ser"];
        }
        if rose(before, now, "rclk") {
            storage = old;
        }
        let mut outputs: Vec<Option<bool>> = storage
            .iter()
            .map(|&q| (!now["oe_n"]).then_some(q))
            .collect();
        outputs.push(Some(shift[7]));
        outputs
    }
}

#[test]
fn hc595_matches_its_datasheet() {
    // Its function table at 5 V. Eight clocks of SRCLK fill the shift register, which
    // QH′ shows and the outputs do not, until RCLK stores it. OE̅ high floats the
    // outputs. SRCLR̅ clears the shift register at once, and the storage register only at
    // the next RCLK. More data, stored on later edges of RCLK.
    let diagram: &Diagram = &[
        (
            "srclk",
            "01 01 01 01 01 01 01 01 00 00 00 00 00 01 01 01 00 01 00",
        ),
        (
            "ser",
            "11 00 11 11 00 00 11 00 00 00 00 00 00 11 11 00 00 11 11",
        ),
        (
            "rclk",
            "00 00 00 00 00 00 00 00 01 00 00 00 01 00 00 00 01 00 01",
        ),
        (
            "oe_n",
            "00 00 00 00 00 00 00 00 00 11 00 00 00 00 00 00 00 00 00",
        ),
        (
            "srclr_n",
            "11 11 11 11 11 11 11 11 11 11 11 00 11 11 11 11 11 11 11",
        ),
    ];
    follows(
        "74hc595",
        HC595,
        &HC595_OUTPUTS,
        &["srclk", "rclk"],
        diagram,
        &[],
        hc595_model(),
    );

    // Delays, a slot every 100 ns: eight clocks of SRCLK take QH′ high in slot 15; RCLK
    // stores the 1s in slot 17; OE̅ is high in slots 19 and 20; SRCLR̅ clears QH′ in slot
    // 23; RCLK stores the 0s in slot 25; OE̅ is high in slots 27 and 28. QA has 1 MΩ to
    // ground and QB 1 MΩ to VCC, the datasheet's loads for tPZH and tPHZ, and for tPZL
    // and tPLZ.
    let diagram: &Diagram = &[
        ("srclk", "0101010101010101"),
        ("ser", "1"),
        ("rclk", "00000000000000000100000001"),
        ("oe_n", "0000000000000000000110000001100"),
        ("srclr_n", "11111111111111111111111000"),
    ];
    let clock = [50.0, 17.0, 14.0];
    let (ten, tdis) = ([40.0, 15.0, 13.0], [42.0, 23.0, 20.0]);
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        let ds = drive(
            "74hc595",
            HC595,
            vs,
            100.0,
            diagram,
            &[],
            "RLA qa 0 1Meg\nRLB qb vcc 1Meg\n",
        );
        path_delays(
            "74hc595",
            &ds,
            (s, vs),
            100.0,
            &[
                (15, "qh_prime", clock),
                (17, "qa", clock),
                (23, "qh_prime", [51.0, 18.0, 15.0]),
                (25, "qb", clock),
            ],
            [28.0, 8.0, 6.0],
        );
        // (slot, output, level it crosses, time)
        for (slot, output, level, time) in [
            (19, "qa", 0.9 * vs, tdis[s]),
            (21, "qa", 0.5 * vs, ten[s]),
            (27, "qb", 0.1 * vs, tdis[s]),
            (29, "qb", 0.5 * vs, ten[s]),
        ] {
            let input = (slot as f64 * 100.0 + 0.5) * NS;
            let delay = crossing(&ds, &format!("V({output})"), level, input) - input;
            assert!(
                within(delay, time * NS, 0.01),
                "74hc595 at {vs} V, {output} in slot {slot}: {} ns",
                delay / NS
            );
        }
    }

    // Levels: QA to QH at the bus buffers' currents, and QH′ at 4 mA and 5.2 mA. One
    // clock of SRCLK and one of RCLK take QA high, QB staying low; eight of SRCLK take
    // QH′ high.
    let one: &Diagram = &[
        ("srclk", "01"),
        ("ser", "1"),
        ("rclk", "001"),
        ("oe_n", "0"),
        ("srclr_n", "1"),
    ];
    level_at_end("74hc595", HC595, one, "qa", true, BUS_LEVELS);
    level_at_end("74hc595", HC595, one, "qb", false, BUS_LEVELS);
    level_at_end("74hc595", HC595, one, "qh_prime", false, LEVELS);
    let eight: &Diagram = &[
        ("srclk", "01010101010101010"),
        ("ser", "1"),
        ("rclk", "0"),
        ("oe_n", "0"),
        ("srclr_n", "1"),
    ];
    level_at_end("74hc595", HC595, eight, "qh_prime", true, LEVELS);
}

// ---------------------------------------------------------------------------------
// 74HC4511: BCD to 7-segment latch, decoder and driver
// ---------------------------------------------------------------------------------

/// The 74HC4511 with its pins in IC order. Nexperia's A to D are TI's D0 to D3.
const HC4511: &[&str] = &[
    "d1", "d2", "lt_n", "bi_n", "le_n", "d3", "d0", "gnd", "e", "d", "c", "b", "a", "g", "f", "vcc",
];

/// Segments a to g of each code, from the datasheet's function table: 0 to 9, then 10 to
/// 15 blank.
const DIGITS: [&str; 16] = [
    "1111110", "0110000", "1101101", "1111001", "0110011", "1011011", "0011111", "1110000",
    "1111111", "1110011", "0000000", "0000000", "0000000", "0000000", "0000000", "0000000",
];

/// The 74HC4511's VOH, which Nexperia gives only as a minimum: at -7.5 mA at 4.5 V and
/// 6 V, and at 2 V TI's 1.998 V at -20 µA, as for the other Nexperia parts. (VCC, |IO|,
/// VOH, and a VOL not used.)
const HC4511_HIGH: [(f64, f64, f64, f64); 3] = [
    (2.0, 20e-6, 1.998, 0.0),
    (4.5, 7.5e-3, 3.98, 0.0),
    (6.0, 7.5e-3, 5.6, 0.0),
];

#[test]
fn hc4511_matches_its_datasheet() {
    // Its function table at 5 V, a slot every 50 ns (spaces group 4 slots). Slots 0 to
    // 15 count through the 16 codes. Then, on code 5: LT̅ low lights every segment, even
    // with BI̅ low; BI̅ low blanks them. LE̅ rises in slot 20, holding 5 while the code
    // changes to 2 and 9, LT̅ and BI̅ still acting; LE̅ low shows 9, then 3; LE̅ holds 3
    // while the code changes to 12; LE̅ low blanks 12; then 0.
    let diagram: &Diagram = &[
        ("d0", "0101 0101 0101 0101 1111 1011 1111 1000"),
        ("d1", "0011 0011 0011 0011 0000 0100 0001 1000"),
        ("d2", "0000 1111 0000 1111 1111 1000 0000 0110"),
        ("d3", "0000 0000 1111 1111 0000 0011 1110 0110"),
        ("lt_n", "1111 1111 1111 1111 0011 1110 1111 1111"),
        ("bi_n", "1111 1111 1111 1111 1001 1111 0111 1111"),
        ("le_n", "0000 0000 0000 0000 0000 1111 1100 1100"),
    ];
    let segments = ["a", "b", "c", "d", "e", "f", "g"];
    let mut latched = 0;
    follows(
        "74hc4511",
        HC4511,
        &segments,
        &["le_n"],
        diagram,
        &[],
        |_, now| {
            if !now["le_n"] {
                latched = ["d0", "d1", "d2", "d3"]
                    .iter()
                    .enumerate()
                    .map(|(k, pin)| usize::from(now[pin]) << k)
                    .sum();
            }
            row_slots(DIGITS[latched])
                .into_iter()
                .map(|lit| Some(!now["lt_n"] || now["bi_n"] && lit))
                .collect()
        },
    );

    // Delays, a slot every 200 ns. On segment a: the code goes from 0 to 1 (a goes off)
    // and back; LE̅ holds 0 from slot 3 while the code goes to 1, and shows it in slot 5;
    // LT̅ is low in slot 6; the code goes back to 0 in slot 8; BI̅ is low in slot 9. Then
    // from each other data input: the code goes to 2 (c goes off) and back, to 4 (a goes
    // off), and to 8 (g lights) and back.
    let diagram: &Diagram = &[
        ("d0", "010011110000"),
        ("d1", "00000000000100000"),
        ("d2", "00000000000001000"),
        ("d3", "00000000000000010"),
        ("le_n", "000110000000"),
        ("lt_n", "111111011111"),
        ("bi_n", "111111111011"),
    ];
    let data = [77.0, 28.0, 22.0];
    let latch = [74.0, 27.0, 22.0];
    let blank = [61.0, 22.0, 18.0];
    let lamp = [41.0, 15.0, 12.0];
    for (s, vs) in SUPPLIES.into_iter().enumerate() {
        let ds = drive("74hc4511", HC4511, vs, 200.0, diagram, &[], "");
        path_delays(
            "74hc4511",
            &ds,
            (s, vs),
            200.0,
            &[
                (1, "a", data),
                (2, "a", data),
                (5, "a", latch),
                (6, "a", lamp),
                (7, "a", lamp),
                (9, "a", blank),
                (10, "a", blank),
                (11, "c", data),
                (12, "c", data),
                (13, "a", data),
                (15, "g", data),
                (16, "g", data),
            ],
            [19.0, 7.0, 6.0],
        );
    }

    // Levels: code 0 lights a, and leaves g off.
    let diagram: &Diagram = &[
        ("d0", "0"),
        ("d1", "0"),
        ("d2", "0"),
        ("d3", "0"),
        ("le_n", "0"),
        ("lt_n", "1"),
        ("bi_n", "1"),
    ];
    level_at_end("74hc4511", HC4511, diagram, "a", true, HC4511_HIGH);
    level_at_end("74hc4511", HC4511, diagram, "g", false, NEXPERIA_LEVELS);
}

#[test]
fn hc595_s_storage_is_a_clock_behind_with_the_clocks_tied() {
    // RCLK on SRCLK's node: on each edge, the storage register takes what the shift
    // register held before it, as the datasheet's note says.
    let diagram: &Diagram = &[
        ("srclk", "01 01 01 01 01 01 01 01 01 01"),
        ("ser", "11 11 00 11 00 00 11 11 00 11"),
        ("oe_n", "0"),
        ("srclr_n", "1"),
    ];
    follows(
        "74hc595",
        HC595,
        &HC595_OUTPUTS,
        &["srclk", "rclk"],
        diagram,
        &[("rclk", "srclk")],
        hc595_model(),
    );
}

// ---------------------------------------------------------------------------------
// Oscillators: circuits with no operating point start from power-on
// ---------------------------------------------------------------------------------

/// The times `name` rises through `level`, interpolated linearly.
fn rising_edges(ds: &Dataset, name: &str, level: f64) -> Vec<f64> {
    let (t, v) = (&ds.axis.as_ref().unwrap().values, signal(ds, name));
    (1..t.len())
        .filter(|&k| v[k - 1] < level && v[k] >= level)
        .map(|k| t[k - 1] + (t[k] - t[k - 1]) * (level - v[k - 1]) / (v[k] - v[k - 1]))
        .collect()
}

/// Runs `netlist`, which has no operating point: its transient starts from power-on and
/// says so, once.
fn from_power_on(netlist: &str) -> Dataset {
    let mut simulation = run(netlist);
    assert_eq!(simulation.warnings.len(), 1, "{:?}", simulation.warnings);
    assert!(
        simulation.warnings[0].starts_with("the circuit has no operating point (")
            && simulation.warnings[0].contains("starts from power-on"),
        "{}",
        simulation.warnings[0]
    );
    simulation.runs.remove(0).datasets.remove(0)
}

/// The Schmitt-trigger RC oscillator: one gate of a 74HC14, 10k from its output back to
/// its input, 100 nF from its input to ground. At DC the input follows the output, so
/// there is no operating point; from power-on it oscillates with a steady period.
#[test]
fn a_74hc14_rc_oscillator_runs_from_power_on() {
    let ds = from_power_on(
        "74hc14 rc oscillator
V1 vcc 0 5
X1 in out 0 y2 0 y3 0 y4 0 y5 0 y6 0 vcc 74hc14
R1 out in 10k
C1 in 0 100n
.tran 0 10m
",
    );
    let edges = rising_edges(&ds, "V(out)", 2.5);
    assert!(edges.len() >= 4, "{edges:?}");
    let periods: Vec<f64> = edges.windows(2).map(|w| w[1] - w[0]).collect();
    // The first period starts from C at 0 V; the next ones swing between the trip points.
    for pair in periods[1..].windows(2) {
        assert!(within(pair[1], pair[0], 1e-3), "{periods:?}");
    }
}

/// Three gates of one 74HC04 in a ring: no consistent state, so no operating point;
/// from power-on it runs.
#[test]
fn a_ring_of_three_74hc04_gates_runs_from_power_on() {
    let ds = from_power_on(
        "74hc04 ring
V1 vcc 0 5
X1 n1 n2 n2 n3 n3 n1 0 y4 0 y5 0 y6 0 vcc 74hc04
.tran 0 1u
",
    );
    let edges = rising_edges(&ds, "V(n1)", 2.5);
    assert!(edges.len() >= 3, "{edges:?}");
}
