//! What newer vendor models use besides behavioral sources: PSpice's `VSWITCH` and
//! `ISWITCH` switch models, and resistor models (`RES`).

use simf_netlist::{parse, simulate};

fn op(netlist: &str, signal: &str) -> f64 {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    let results = simulate(&parsed).unwrap_or_else(|e| panic!("{e}"));
    results.runs[0].datasets[0]
        .signal(signal)
        .unwrap_or_else(|| panic!("no {signal}"))
        .values[0]
}

fn close(got: f64, expected: f64, what: &str) {
    assert!(
        (got - expected).abs() <= 1e-12 * expected.abs(),
        "{what} = {got}, expected {expected}"
    );
}

/// The conductance of PSpice's switch at `c`, between `off` (0) and `on` (1).
fn pspice(ron: f64, roff: f64, on: f64, off: f64, c: f64) -> f64 {
    let f = (c - 0.5 * (on + off)) / (on - off);
    let f = f.clamp(-0.5, 0.5);
    let lm = 0.5 * (ron * roff).ln();
    let lr = (ron / roff).ln();
    (-(lm + lr * (1.5 * f - 2.0 * f.powi(3)))).exp()
}

#[test]
fn a_vswitch_moves_smoothly_between_ron_and_roff() {
    let netlist = "vswitch
.model SWM VSWITCH(RON=10 ROFF=1e6 VON=1 VOFF=0)
VC1 c1 0 0.25
VA1 a1 0 1
S1 a1 0 c1 0 SWM
VC2 c2 0 0.9
VA2 a2 0 1
S2 a2 0 c2 0 SWM
VC3 c3 0 2
VA3 a3 0 1
S3 a3 0 c3 0 SWM
.op
.end
";
    for (k, c) in [(1, 0.25), (2, 0.9), (3, 2.0)] {
        let expected = pspice(10.0, 1e6, 1.0, 0.0, c);
        close(
            op(netlist, &format!("I(S{k})")),
            expected,
            &format!("I(S{k})"),
        );
    }
}

#[test]
fn an_iswitch_is_controlled_by_a_current() {
    // 0.5 mA through Vs: halfway between IOFF and ION.
    let netlist = "iswitch
.model ISW ISWITCH(RON=10 ROFF=1e6 ION=1m IOFF=0)
I1 0 x 0.5m
Vs x 0 0
VA a 0 1
W1 a 0 Vs ISW
.op
.end
";
    close(op(netlist, "I(W1)"), 1.0 / (10.0f64 * 1e6).sqrt(), "I(W1)");
}

#[test]
fn a_switch_controlled_by_its_own_voltage_converges() {
    // As in TI's LM358B output stage: a switch from the output to a rail, controlled by
    // the voltage across itself, in series with a load.
    let netlist = "self-controlled
.model SW5 VSWITCH(RON=50 ROFF=1T VON=500M VOFF=450M)
V1 vcc 0 1
R1 vcc out 1k
S1 out 0 out 0 SW5
.op
.end
";
    let v = op(netlist, "V(out)");
    let g = pspice(50.0, 1e12, 0.5, 0.45, v);
    // Kirchhoff at `out`: what comes through R1 goes through the switch.
    let residual = (1.0 - v) / 1e3 - g * v;
    assert!(residual.abs() < 1e-12, "V(out) = {v}, residual {residual}");
}

#[test]
fn resistor_models_scale_the_value() {
    // At SimF's 27 °C.
    for (model, ohms) in [
        ("R=2 TC1=0.01", 2e3),
        ("T_ABS=-273.15", 1e3),
        ("TC1=0.01 T_ABS=127", 2e3),
        ("TC1=0.01 TC2=1e-4 T_ABS=127", 1e3 * (1.0 + 1.0 + 1.0)),
        ("TCE=1 T_ABS=127", 1e3 * 1.01f64.powi(100)),
        ("TC1=0.01 T_REL_GLOBAL=10", 1.1e3),
        ("TC1=0.01 T_MEASURED=37", 0.9e3),
    ] {
        let netlist = format!("res\n.model RM RES({model})\nV1 a 0 1\nR1 a 0 RM 1k\n.op\n.end\n");
        close(op(&netlist, "I(R1)"), 1.0 / ohms, model);
    }
}

#[test]
fn resistor_models_inside_a_subcircuit_are_its_own() {
    let netlist = "scoped
.subckt half a b
.model RQ RES(R=0.5)
R1 a b RQ 2k
.ends
.model RQ RES(R=3)
V1 in 0 1
X1 in 0 half
R2 in 0 RQ 1k
.op
.end
";
    close(op(netlist, "I(X1:R1)"), 1e-3, "I(X1:R1)");
    close(op(netlist, "I(R2)"), 1.0 / 3e3, "I(R2)");
}

#[test]
fn vendor_model_errors() {
    for (lines, needle) in [
        (
            ".model RM RES(FOO=1)\nR1 a 0 RM 1k",
            "`FOO` is not a resistor model parameter",
        ),
        (
            ".model RM RES(T_REL_LOCAL=5)\nR1 a 0 RM 1k",
            "`T_REL_LOCAL`",
        ),
        (".model RM RES(R=-1)\nR1 a 0 RM 1k", "positive"),
        ("R1 a 0 NOPE 1k", "no RES `.model NOPE`"),
        (
            ".model SWM VSWITCH(VON=1 VOFF=1)\nV1 c 0 1\nS1 a 0 c 0 SWM",
            "must differ",
        ),
        (
            ".model SWM VSWITCH(VT=1)\nV1 c 0 1\nS1 a 0 c 0 SWM",
            "not a VSWITCH parameter",
        ),
        (
            ".model SWM VSWITCH()\nV1 c 0 1\nS1 a 0 c 0 SWM on",
            "no initial state",
        ),
        (".model SWM VSWITCH()\nVs c 0 0\nW1 a 0 Vs SWM", "ISWITCH"),
    ] {
        let netlist = format!("t\nR9 a 0 1k\n{lines}\n.op\n.end\n");
        let error = match parse(&netlist) {
            Err(e) => e.to_string(),
            Ok(parsed) => simulate(&parsed).unwrap_err().to_string(),
        };
        assert!(
            error.contains(needle),
            "{lines}: `{error}` should say `{needle}`"
        );
    }
}
