//! The ADC0808 against TI's SNAS535H (revised March 2013): its codes, its 64 clocks and its
//! handshake.

use simf_core::Dataset;
use simf_netlist::{parse, simulate};

/// A clock of 640 kHz, the typical one: its first rising edge is at 1 µs.
const PERIOD: f64 = 1.5625e-6;
const FIRST_CLOCK: f64 = 1e-6;
/// START and ALE are high from 3 to 5 µs.
const START_FALLS: f64 = 5e-6;

/// One conversion of the input `channel`, which has `volts`; the seven others have 5 V when
/// it is low and 0 V when it is high. `more` are other lines.
fn convert(channel: usize, volts: f64, oe: f64, more: &str) -> Dataset {
    let other = if volts < 2.5 { 5.0 } else { 0.0 };
    let mut netlist = String::from("adc\nVCC vcc 0 5\n");
    for k in 0..8 {
        let v = if k == channel { volts } else { other };
        netlist += &format!("VI{k} in{k} 0 {v}\n");
    }
    for (bit, pin) in ["a", "b", "c"].iter().enumerate() {
        netlist += &format!("VA{pin} add_{pin} 0 {}\n", 5 * (channel >> bit & 1));
    }
    netlist += &format!(
        "VCLK clk 0 PULSE(0 5 {} 10n 10n {} {PERIOD})\n\
         VST st 0 PULSE(0 5 3u 10n 10n 2u 1)\nVOE oe 0 {oe}\n\
         X1 in0 in1 in2 in3 in4 in5 in6 in7 add_a add_b add_c st vcc 0 clk st eoc \
         b7 b6 b5 b4 b3 b2 b1 b0 oe vcc 0 adc0808\n{more}\n.tran 0 115u\n",
        FIRST_CLOCK - 5e-9,
        PERIOD / 2.0
    );
    let parsed = parse(&netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let simulation = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulation.runs[0].datasets[0].clone()
}

fn last(data: &Dataset, name: &str) -> f64 {
    *data.signal(name).unwrap().values.last().unwrap()
}

/// The code on the outputs at the end of the run; every bit is at a good level.
fn code(data: &Dataset) -> u32 {
    (0..8).fold(0, |code, bit| {
        let v = last(data, &format!("V(b{bit})"));
        assert!(!(0.5..=4.5).contains(&v), "bit {bit}: {v} V");
        code | u32::from(v > 2.5) << bit
    })
}

/// When `name` crosses 2.5 V, and whether it rises.
fn crossings(data: &Dataset, name: &str) -> Vec<(f64, bool)> {
    let (t, v) = (
        &data.signal("time").unwrap().values,
        data.signal(name).unwrap(),
    );
    let above: Vec<bool> = v.values.iter().map(|v| *v > 2.5).collect();
    (1..t.len())
        .filter(|&k| above[k] != above[k - 1])
        .map(|k| (t[k], above[k]))
        .collect()
}

/// Code k is for inputs within half an LSB (5 V / 256) of k LSB: the transitions are half way
/// between codes (p. 5), and the last one is 1.5 LSB below the reference. Each code is asked
/// of another input, so the address is checked too.
#[test]
fn each_code_starts_half_an_lsb_below_it() {
    let lsb = 5.0 / 256.0;
    let codes = [0_u32, 1, 2, 85, 127, 128, 170, 255];
    for (channel, k) in codes.into_iter().enumerate() {
        let k_volts = f64::from(k) * lsb;
        for offset in [-0.45, 0.45] {
            let volts = k_volts + offset * lsb;
            let volts = volts.clamp(0.0, 5.0);
            let data = convert(channel, volts, 5.0, "");
            assert_eq!(code(&data), k, "{volts} V at in{channel}");
        }
    }
    // Above the reference there is no code left.
    assert_eq!(code(&convert(3, 5.2, 5.0, "")), 255);
}

/// 64 clocks: they are the typical 100 µs at 640 kHz (p. 4). EOC falls within 8 clocks of START's rise (p. 5), and
/// the outputs change one clock before it rises (p. 4, note 1).
#[test]
fn a_conversion_takes_64_clocks() {
    let data = convert(1, 5.0, 5.0, "");
    let eoc = crossings(&data, "V(eoc)");
    assert_eq!(eoc.len(), 2, "{eoc:?}");
    let ((falls, false), (rises, true)) = (eoc[0], eoc[1]) else {
        panic!("{eoc:?}");
    };
    assert!((3e-6..3e-6 + 8.0 * PERIOD).contains(&falls), "{falls}");
    // The first clock edge after START falls, and 63 more.
    let first = FIRST_CLOCK + ((START_FALLS - FIRST_CLOCK) / PERIOD).ceil() * PERIOD;
    assert!((rises - (first + 63.0 * PERIOD)).abs() < 0.3e-6, "{rises}");
    for bit in 0..8 {
        let changes = crossings(&data, &format!("V(b{bit})"));
        assert_eq!(changes.len(), 1, "bit {bit}: {changes:?}");
        let before = rises - changes[0].0;
        assert!((before - PERIOD).abs() < 0.3e-6, "bit {bit}: {before} s");
    }
}

/// A START shorter than a clock period (200 ns, p. 4) starts a conversion too, and EOC falls.
#[test]
fn a_short_start_is_enough() {
    let mut netlist = String::from("adc\nVCC vcc 0 5\nVI in 0 3.3\n");
    netlist += &format!(
        "VCLK clk 0 PULSE(0 5 {FIRST_CLOCK} 10n 10n {} {PERIOD})\n\
         VST st 0 PULSE(0 5 3u 10n 10n 200n 1)\n\
         X1 in 0 0 0 0 0 0 0 0 0 0 st vcc 0 clk st eoc \
         b7 b6 b5 b4 b3 b2 b1 b0 vcc vcc 0 adc0808\n.tran 0 115u\n",
        PERIOD / 2.0
    );
    let simulation = simulate(&parse(&netlist).unwrap()).unwrap();
    let data = &simulation.runs[0].datasets[0];
    // 3.3 V is 168.96 LSB.
    assert_eq!(code(data), 169);
    let eoc = crossings(data, "V(eoc)");
    assert!(matches!(eoc[..], [(_, false), (_, true)]), "{eoc:?}");
}

/// With OE low the outputs let go: a resistor to either side takes them there.
#[test]
fn the_outputs_let_go_without_oe() {
    let data = convert(0, 0.0, 0.0, "R0 b0 vcc 100k\nR1 b1 0 100k");
    assert!(last(&data, "V(b0)") > 4.95 && last(&data, "V(b1)") < 0.05);
}

/// The strengths of p. 3: at least 2.4 V giving 360 µA from 4.75 V is asked; here from 5 V,
/// 0.25 V more. At most 0.45 V taking 1.6 mA.
#[test]
fn an_output_is_as_strong_as_the_sheet_promises() {
    let high = convert(0, 5.0, 5.0, "I1 b0 0 360u");
    let v = last(&high, "V(b0)");
    assert!((2.6..2.7).contains(&v), "{v}");
    let low = convert(0, 0.0, 5.0, "I1 0 b0 1.6m");
    let v = last(&low, "V(b0)");
    assert!((0.43..0.46).contains(&v), "{v}");
}

/// EOC is weaker when low: at most 0.45 V taking 1.2 mA (p. 3). It is low from the first clock
/// after START rises: the source pushes only then, for a moment.
#[test]
fn eoc_is_as_strong_as_the_sheet_promises() {
    let data = convert(0, 0.0, 5.0, "I1 0 eoc PULSE(0 1.2m 20u 10n 10n 10u 1)");
    let time = &data.signal("time").unwrap().values;
    let k = time.iter().position(|t| *t > 25e-6).unwrap();
    let v = data.signal("V(eoc)").unwrap().values[k];
    assert!((0.43..0.46).contains(&v), "{v}");
}

/// The ladder is 2.5 kΩ (typical, p. 3): 2 mA from a reference of 5 V, and 0.3 mA of supply.
#[test]
fn the_reference_and_the_supply_give_their_currents() {
    let data = convert(0, 0.0, 0.0, "");
    let i = last(&data, "I(VCC)");
    assert!((i + 2.3e-3).abs() < 1e-5, "{i}");
}
