//! # simf-bench
//!
//! Circuits of any size for SimF's benchmarks, generated as netlist text. The
//! test circuits are small (about 60 unknowns at most), so they cannot show how
//! the engine scales; these can.
//!
//! Each generator exercises a different part of the engine:
//!
//! | Generator | Analysis | What it stresses |
//! | --- | --- | --- |
//! | [`resistor_grid`] | `.op` | One large, sparse linear solve |
//! | [`rc_ladder`] | `.tran` | Many time steps of a linear circuit |
//! | [`diode_ladder`] | `.dc` | Newton iterations on many junctions |
//! | [`behavioral_chain`] | `.dc` | The same with behavioral sources: formulas and their derivatives |
//! | [`inverter_chain`] | `.tran` | MOSFETs switching one after another |
//! | [`ring_oscillator`] | `.tran` | MOSFETs switching all the time |
//! | [`opamp_chain`] | `.ac` | Subcircuits and `POLY` sources, complex solves |
//! | [`monte_carlo_ac`] | `.ac` | Many runs of a small circuit, 501 frequencies each |
//! | [`digital_chain`] | `.tran` | The digital engine: events, with almost no analog circuit |
//!
//! Every generator is tested at a small size against a property its circuit must have,
//! so a benchmark never times a wrong answer.

use std::fmt::Write;

/// The op-amp macromodel of SimF's test circuits (`tests/models`).
const OPAMP_BOYLE: &str = include_str!("../../../tests/models/opamp_boyle.lib");

/// Level-1 MOSFET models of the `cmos_inverter` test circuit.
const MOS_MODELS: &str = "\
.model PM PMOS(LEVEL=1 VTO=-0.8 KP=50u GAMMA=0.5 PHI=0.7 LAMBDA=0.05 RSH=20 IS=1e-14 JS=0 PB=0.8 CGSO=2e-10 CGDO=2e-10 CGBO=1e-10 CJ=3e-4 MJ=0.5 CJSW=1.5e-9 MJSW=0.33 FC=0.5)
.model NM NMOS(LEVEL=1 VTO=0.7 KP=110u GAMMA=0.4 PHI=0.65 LAMBDA=0.04 RSH=20 IS=1e-14 JS=0 PB=0.8 CGSO=2e-10 CGDO=2e-10 CGBO=1e-10 CJ=2e-4 MJ=0.5 CJSW=1e-9 MJSW=0.33 FC=0.5)
";

/// The supply voltage of the MOSFET circuits.
pub const VDD: f64 = 5.0;

/// An `n`×`n` mesh of 1 kΩ resistors (`.op`): 1 V on one corner, ground on the
/// opposite one. `n²` unknowns, each coupled to its four neighbours.
///
/// The mesh is symmetric under a half turn, which swaps the two corners, so
/// `V(i,j) + V(n-1-i, n-1-j) = 1 V` at every node, and the centre of an odd mesh is at
/// 0.5 V. The node in row `i`, column `j` is `g{i}_{j}`.
pub fn resistor_grid(n: usize) -> String {
    assert!(n >= 2, "a grid needs at least 2x2 nodes");
    let node = |i: usize, j: usize| {
        if i == n - 1 && j == n - 1 {
            "0".to_string()
        } else {
            format!("g{i}_{j}")
        }
    };
    let mut s = format!("* resistor grid {n}x{n}\nV1 g0_0 0 1\n");
    for i in 0..n {
        for j in 0..n {
            if j + 1 < n {
                let _ = writeln!(s, "RH{i}_{j} {} {} 1k", node(i, j), node(i, j + 1));
            }
            if i + 1 < n {
                let _ = writeln!(s, "RV{i}_{j} {} {} 1k", node(i, j), node(i + 1, j));
            }
        }
    }
    s.push_str(".op\n.end\n");
    s
}

/// The end time of [`rc_ladder`]`(n)`: about ten times the slowest time constant of
/// the ladder, `0.4·n²·R·C`.
pub fn rc_ladder_stop(n: usize) -> f64 {
    4.0 * (n * n) as f64 * 100.0 * 1e-9
}

/// A ladder of `n` sections of 100 Ω and 1 nF (`.tran`), driven by a 1 V step: a
/// diffusion line, whose far end `V(r{n})` settles at 1 V by the end time
/// ([`rc_ladder_stop`]). `n + 2` unknowns.
pub fn rc_ladder(n: usize) -> String {
    assert!(n >= 1);
    let mut s = format!("* RC ladder, {n} sections\nV1 r0 0 PULSE(0 1 0 1n 1n 10 20)\n");
    for k in 1..=n {
        let _ = writeln!(s, "R{k} r{} r{k} 100", k - 1);
        let _ = writeln!(s, "C{k} r{k} 0 1n");
    }
    let stop = rc_ladder_stop(n);
    let _ = writeln!(s, ".tran {:e} {stop:e}", stop / 100.0);
    s.push_str(".end\n");
    s
}

/// A ladder of `n` sections, each a 1 kΩ resistor into a diode to ground (`.dc`), with
/// the input swept from 0 to 5 V in 101 points. `2n + 2` unknowns (each diode has an
/// internal node for its series resistance), `n` junctions.
///
/// At 5 V the first diode conducts about 4.3 mA; each later node is lower than the
/// one before.
pub fn diode_ladder(n: usize) -> String {
    assert!(n >= 1);
    let mut s = format!("* diode ladder, {n} sections\nV1 d0 0 0\n");
    for k in 1..=n {
        let _ = writeln!(s, "R{k} d{} d{k} 1k", k - 1);
        let _ = writeln!(s, "D{k} d{k} 0 DMOD");
    }
    s.push_str(".model DMOD D(IS=1e-14 N=1 RS=1 CJO=1p VJ=0.75 M=0.5 TT=1n)\n");
    s.push_str(".dc V1 0 5 0.05\n.end\n");
    s
}

/// The [`diode_ladder`] with behavioral current sources in place of the diodes
/// (`.dc`): each section is a 1 kΩ resistor into `B I=1m*tanh(v/0.5) + 0.2m*v**3` to
/// ground, and the input is swept from 0 to 5 V in 101 points. `n + 2` unknowns; every
/// iteration evaluates `n` formulas and their derivatives.
///
/// The current into each node equals the current out of it; each node is lower than
/// the one before.
pub fn behavioral_chain(n: usize) -> String {
    assert!(n >= 1);
    let mut s = format!(
        "* behavioral chain, {n} sections
V1 b0 0 0
"
    );
    for k in 1..=n {
        let _ = writeln!(s, "R{k} b{} b{k} 1k", k - 1);
        let _ = writeln!(s, "B{k} b{k} 0 I=1m*tanh(V(b{k})/0.5) + 0.2m*V(b{k})**3");
    }
    s.push_str(
        ".dc V1 0 5 0.05
.end
",
    );
    s
}

/// One CMOS inverter: PMOS and NMOS with the geometry of the `cmos_inverter` case.
fn inverter(s: &mut String, name: usize, input: &str, output: &str) {
    let _ = writeln!(
        s,
        "MP{name} {output} {input} dd dd PM L=1u W=20u AD=40p AS=40p PD=24u PS=24u"
    );
    let _ = writeln!(
        s,
        "MN{name} {output} {input} 0 0 NM L=1u W=8u AD=16p AS=16p PD=12u PS=12u"
    );
    let _ = writeln!(s, "C{name} {output} 0 10f");
}

/// The end time of [`inverter_chain`]`(n)`.
pub fn inverter_chain_stop(n: usize) -> f64 {
    (5.0 + 0.5 * n as f64) * 1e-9
}

/// `n` CMOS inverters in a row (`.tran`), each loaded with 10 fF, and one 0 to 5 V
/// step at the input at 1 ns. `5n + 4` unknowns (each MOSFET has internal drain and
/// source nodes), `2n` MOSFETs.
///
/// By the end time ([`inverter_chain_stop`]) the last output `V(c{n})` has settled:
/// at 5 V after an even number of inverters, at 0 V after an odd one.
pub fn inverter_chain(n: usize) -> String {
    assert!(n >= 1);
    let mut s = format!(
        "* CMOS inverter chain, {n} stages\nVDD dd 0 {VDD}\nVIN c0 0 PULSE(0 {VDD} 1n 0.2n 0.2n 1 2)\n"
    );
    for k in 1..=n {
        inverter(&mut s, k, &format!("c{}", k - 1), &format!("c{k}"));
    }
    s.push_str(MOS_MODELS);
    let _ = writeln!(s, ".tran 0 {:e}", inverter_chain_stop(n));
    s.push_str(".end\n");
    s
}

/// A ring of `n` CMOS inverters (`.tran`, `n` odd), started from rest with `V(o1)`
/// at 5 V and every other node at 0 V (`uic`), so it oscillates from the start. It
/// runs for `periods` times `n`·0.3 ns, a rough guess at its period. `5n + 2`
/// unknowns, `2n` MOSFETs.
pub fn ring_oscillator(n: usize, periods: usize) -> String {
    assert!(
        n >= 3 && n % 2 == 1,
        "a ring oscillator needs an odd number of stages"
    );
    let mut s = format!("* CMOS ring oscillator, {n} stages\nVDD dd 0 {VDD}\n");
    for k in 1..=n {
        let input = if k == 1 { n } else { k - 1 };
        inverter(&mut s, k, &format!("o{input}"), &format!("o{k}"));
    }
    s.push_str(MOS_MODELS);
    let stop = periods as f64 * n as f64 * 0.3e-9;
    let _ = writeln!(s, ".ic V(o1)={VDD}\n.tran 0 {stop:e} uic");
    s.push_str(".end\n");
    s
}

/// `n` op-amp buffers in a row (`.ac`, 1 Hz to 10 MHz), with SimF's Boyle-type op-amp
/// macromodel on a single 5 V supply. `24n + 4` unknowns, almost all inside the
/// subcircuits.
///
/// Each buffer has a gain of 1 at low frequency, so `V(b{n})` is 1 V at 1 Hz, to the
/// op-amps' loop gain.
pub fn opamp_chain(n: usize) -> String {
    assert!(n >= 1);
    let mut s = format!("* op-amp buffer chain, {n} stages\nVCC vcc 0 5\nVIN b0 0 DC 2.5 AC 1\n");
    for k in 1..=n {
        let _ = writeln!(s, "X{k} b{} b{k} vcc 0 b{k} OPAMP_BOYLE", k - 1);
    }
    let _ = writeln!(s, "RL b{n} 0 10k");
    s.push_str(OPAMP_BOYLE);
    s.push_str("\n.ac dec 10 1 10Meg\n.end\n");
    s
}

/// `runs` runs of a 4th-order low-pass filter whose parts have a tolerance of 5 %
/// (`.ac`, 10 Hz to 1 MHz, 501 frequencies): two unity-gain Sallen-Key stages with
/// SimF's Boyle-type op-amp on ±5 V, designed as a Butterworth filter of 1 kHz. 58
/// unknowns.
///
/// Stage `k` has `R{k}1` from its input to `a{k}`, `R{k}2` on to `p{k}`, `C{k}1` from
/// `a{k}` to its output `o{k}`, and `C{k}2` from `p{k}` to ground. With an ideal op-amp
/// its gain is `1 / (1 + s·C2·(R1 + R2) + s²·R1·R2·C1·C2)`.
pub fn monte_carlo_ac(runs: usize) -> String {
    assert!(runs >= 1);
    let mut s = String::from(
        "* Monte Carlo of a 4th-order Sallen-Key low-pass filter\nVCC vcc 0 5\nVEE vee 0 -5\nVIN o0 0 DC 0 AC 1\n",
    );
    // C = 1/(2π·1 kHz·10 kΩ); C1 = 2Q·C and C2 = C/2Q, with Q = 0.5412 and 1.3066.
    for (k, c1, c2) in [(1, "17.227n", "14.704n"), (2, "41.588n", "6.0906n")] {
        let _ = writeln!(s, "R{k}1 o{} a{k} {{mc(10k,0.05)}}", k - 1);
        let _ = writeln!(s, "R{k}2 a{k} p{k} {{mc(10k,0.05)}}");
        let _ = writeln!(s, "C{k}1 a{k} o{k} {{mc({c1},0.05)}}");
        let _ = writeln!(s, "C{k}2 p{k} 0 {{mc({c2},0.05)}}");
        let _ = writeln!(s, "X{k} p{k} o{k} vcc vee o{k} OPAMP_BOYLE");
    }
    s.push_str(OPAMP_BOYLE);
    let _ = writeln!(s, "\n.step param run 1 {runs} 1\n.ac dec 100 10 1Meg");
    s.push_str(".end\n");
    s
}

/// The end time of [`digital_chain`]`(n, periods)`.
pub fn digital_chain_stop(n: usize, periods: usize) -> f64 {
    (5.0 + 20.0 * periods as f64 + n as f64) * 1e-9
}

/// A clock through `n` digital inverters in a row (`.tran`): LTspice `A` devices with
/// Td = 1 ns, so every net after the clock is digital, with no unknown in the circuit's
/// equations, and only the clock's node is analog. It runs for `periods` periods of
/// the 50 MHz clock, plus the chain's delay, so about `2·n·periods` changes go through
/// the digital engine. 2 unknowns.
///
/// The clock is high from 5.05 ns to 15.05 ns of every 20 ns. The last net `V(d{n})`
/// repeats it `n` ns later, inverted when `n` is odd.
pub fn digital_chain(n: usize, periods: usize) -> String {
    assert!(n >= 1);
    let mut s = format!(
        "* digital inverter chain, {n} stages\nVCLK d0 0 PULSE(0 5 5n 0.1n 0.1n 9.9n 20n)\n"
    );
    for k in 1..=n {
        let _ = writeln!(s, "A{k} d{} 0 0 0 0 d{k} 0 0 BUF Vhigh=5 Td=1n", k - 1);
    }
    let _ = writeln!(s, ".tran 0 {:e}", digital_chain_stop(n, periods));
    s.push_str(".end\n");
    s
}

/// `netlist` run `runs` times, with `.step param run 1 runs 1`: the same circuit in
/// every run, so every run is the same work. It measures how the runs of a `.step`
/// share the cores.
pub fn stepped(netlist: &str, runs: usize) -> String {
    let body = netlist.strip_suffix(".end\n").unwrap_or(netlist);
    format!("{body}.step param run 1 {runs} 1\n.end\n")
}
