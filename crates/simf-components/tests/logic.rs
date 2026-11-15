//! Digital parts in a component file: the `[logic]` table, the digital kinds, logic
//! expressions, and what every check reports.

use simf_components::{BoolExpr, ComponentDef, DigitalKind, PartKind};

const GATES: &str = r#"format = 1

[component]
name = "74demo"
description = "Digital parts of every kind"
pins = ["a", "b", "c", "y", "gnd", "vcc"]
nodes = ["m", "s"]

[parameters]
speed = 1

[logic]
supply = "vcc"
ground = "gnd"
threshold = 0.5
hysteresis = "0.1 * speed"
tpd = "table(V(vcc, gnd), 2, 45n, 6, 8n) * speed"
tt = "8n"
rhigh = 50
rlow = "42.5"

[[nand]]
name = "g1"
inputs = ["a", "b"]
output = "m"

[[inv]]
name = "g2"
input = "m"
output = "y"
tpd = 0
tt = 0

[[dflop]]
name = "ff"
d = "a"
clk = "b"
clr = "c"
q = "s"
qbar = "y"
start_high = true

[[srflop]]
name = "latch"
s = "a"
r = "b"
q = "m"

[[tristate]]
name = "t1"
input = "s"
enable = "c"
output = "y"
ten = "12n"
tdis = "table(V(vcc, gnd), 2, 35n, 6, 15n)"

[[expression]]
name = "e1"
inputs = ["a", "b", "c"]
output = "y"
formula = "!(a & b) | c & !a"
rout = 100
"#;

fn gates() -> ComponentDef {
    ComponentDef::parse(GATES, "74demo.toml").unwrap_or_else(|e| panic!("{e}"))
}

/// The digital part `k` of `def`: its kind, inputs, Q and /Q.
fn digital(
    def: &ComponentDef,
    k: usize,
) -> (&DigitalKind, &[Option<String>], Option<&str>, Option<&str>) {
    match &def.parts[k].kind {
        PartKind::Digital {
            kind,
            inputs,
            q,
            q_bar,
            ..
        } => (kind, inputs, q.as_deref(), q_bar.as_deref()),
        other => panic!("{other:?}"),
    }
}

fn some(names: &[&str]) -> Vec<Option<String>> {
    names.iter().map(|n| Some(n.to_string())).collect()
}

#[test]
fn a_component_name_may_start_with_a_digit() {
    // Part numbers: `74hc00`. Pins, nodes and parts still start with a letter.
    assert_eq!(gates().name, "74demo");
}

#[test]
fn the_logic_table_names_the_supply_and_the_defaults() {
    let def = gates();
    let logic = def.logic.as_ref().unwrap();
    assert_eq!(
        (logic.supply.as_str(), logic.ground.as_str()),
        ("vcc", "gnd")
    );
    assert_eq!(logic.line, 12);
    let text = |t: &Option<simf_components::Text>| t.as_ref().map(|t| t.text.clone());
    assert_eq!(text(&logic.keys.threshold).as_deref(), Some("0.5"));
    assert_eq!(text(&logic.keys.hysteresis).as_deref(), Some("0.1 * speed"));
    assert_eq!(
        text(&logic.keys.tpd).as_deref(),
        Some("table(V(vcc, gnd), 2, 45n, 6, 8n) * speed")
    );
    assert_eq!(text(&logic.keys.tt).as_deref(), Some("8n"));
    assert_eq!(text(&logic.keys.rhigh).as_deref(), Some("50"));
    assert_eq!(text(&logic.keys.rlow).as_deref(), Some("42.5"));
    assert!(logic.keys.rout.is_none() && logic.keys.ten.is_none() && logic.keys.tdis.is_none());
    // A component without digital parts has no `[logic]`.
    let plain = "format = 1\n[component]\nname = \"r\"\npins = [\"a\"]\n";
    assert!(
        ComponentDef::parse(plain, "r.toml")
            .unwrap()
            .logic
            .is_none()
    );
}

#[test]
fn digital_parts_read_their_pins_in_their_slot_order() {
    let def = gates();
    let names: Vec<_> = def.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["g1", "g2", "ff", "latch", "t1", "e1"]);
    assert_eq!(def.parts[0].kind.description(), "a NAND gate");

    let (kind, inputs, q, q_bar) = digital(&def, 0);
    assert_eq!(*kind, DigitalKind::Nand);
    assert_eq!(inputs, some(&["a", "b"]));
    assert_eq!((q, q_bar), (Some("m"), None));

    let (kind, inputs, q, _) = digital(&def, 1);
    assert_eq!(*kind, DigitalKind::Inv);
    assert_eq!(inputs, some(&["m"]));
    assert_eq!(q, Some("y"));

    // D, CLK, PRE, CLR: PRE is not used.
    let (kind, inputs, q, q_bar) = digital(&def, 2);
    assert_eq!(*kind, DigitalKind::DFlop);
    let mut d_clk_clr = some(&["a", "b", "c"]);
    d_clk_clr.insert(2, None);
    assert_eq!(inputs, d_clk_clr);
    assert_eq!((q, q_bar), (Some("s"), Some("y")));

    let (kind, inputs, q, q_bar) = digital(&def, 3);
    assert_eq!(*kind, DigitalKind::SrFlop);
    assert_eq!(inputs, some(&["a", "b"]));
    assert_eq!((q, q_bar), (Some("m"), None));

    // Data, enable.
    let (kind, inputs, q, _) = digital(&def, 4);
    assert_eq!(*kind, DigitalKind::Tristate);
    assert_eq!(inputs, some(&["s", "c"]));
    assert_eq!(q, Some("y"));
}

#[test]
fn a_part_overrides_the_keys_of_the_logic_table() {
    let def = gates();
    let keys = |k: usize| match &def.parts[k].kind {
        PartKind::Digital { keys, .. } => keys.clone(),
        other => panic!("{other:?}"),
    };
    let text = |t: Option<simf_components::Text>| t.map(|t| t.text);
    assert_eq!(text(keys(1).tpd).as_deref(), Some("0"));
    assert_eq!(text(keys(1).tt).as_deref(), Some("0"));
    assert!(keys(0).tpd.is_none());
    assert_eq!(text(keys(4).ten).as_deref(), Some("12n"));
    assert_eq!(
        text(keys(4).tdis).as_deref(),
        Some("table(V(vcc, gnd), 2, 35n, 6, 15n)")
    );
    assert_eq!(text(keys(5).rout).as_deref(), Some("100"));
    match &def.parts[2].kind {
        PartKind::Digital { start_high, .. } => {
            assert_eq!(start_high.as_ref().map(|t| t.text.as_str()), Some("1"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_expression_is_a_boolean_formula_of_its_inputs() {
    let def = gates();
    let (kind, inputs, q, _) = digital(&def, 5);
    assert_eq!(inputs, some(&["a", "b", "c"]));
    assert_eq!(q, Some("y"));
    let DigitalKind::Expression(expr) = kind else {
        panic!("{kind:?}");
    };
    // Input k is bit k of the row: a = 1, b = 2, c = 4. `!` binds tightest, then `&`,
    // then `|`.
    for row in 0..8 {
        let (a, b, c) = (row & 1 == 1, row & 2 == 2, row & 4 == 4);
        assert_eq!(expr.value(row), !(a && b) || (c && !a), "row {row}");
    }
    assert!(!BoolExpr::Not(Box::new(BoolExpr::Input(1))).value(0b10));
}

#[test]
fn expressions_accept_parentheses_constants_and_any_case() {
    let body = |formula: &str| {
        format!(
            "{HEAD}[[expression]]\nname = \"e\"\ninputs = [\"a\", \"B\"]\noutput = \"y\"\nformula = \"{formula}\"\n"
        )
    };
    for (formula, table) in [
        ("A & b", [false, false, false, true]),
        ("(a | b) & !(a & b)", [false, true, true, false]),
        ("!!a", [false, true, false, true]),
        ("1", [true; 4]),
        ("0 | b", [false, false, true, true]),
    ] {
        let def = ComponentDef::parse(&body(formula), "demo.toml")
            .unwrap_or_else(|e| panic!("{formula}: {e}"));
        let (DigitalKind::Expression(expr), ..) = digital(&def, 0) else {
            panic!("{formula}");
        };
        let got: Vec<bool> = (0..4).map(|row| expr.value(row)).collect();
        assert_eq!(got, table, "{formula}");
    }
}

/// A component with pins `a`, `b`, `y`, `gnd`, `vcc`, an internal node `m`, a parameter
/// `k`, a state `q` and a `[logic]` table on lines 10 to 12; what follows starts on line
/// 13.
const HEAD: &str = "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"b\", \"y\", \"gnd\", \"vcc\"]\nnodes = [\"m\"]\n[parameters]\nk = 1\n[state]\nq = false\n[logic]\nsupply = \"vcc\"\nground = \"gnd\"\n";

/// Checks that reading `text` fails at `line` with a message containing `needle`.
fn fails(text: &str, line: usize, needle: &str) {
    let error = ComponentDef::parse(text, "demo.toml").unwrap_err();
    let shown = error.to_string();
    assert!(
        shown.starts_with(&format!("demo.toml line {line}: ")),
        "expected line {line}: {shown}\n--- in ---\n{text}"
    );
    assert!(
        shown.contains(needle),
        "`{shown}` should mention `{needle}`\n--- in ---\n{text}"
    );
}

const NAND: &str = "[[nand]]\nname = \"g1\"\ninputs = [\"a\", \"b\"]\noutput = \"y\"\n";

#[test]
fn the_logic_table_is_checked() {
    let without = HEAD.replace("[logic]\nsupply = \"vcc\"\nground = \"gnd\"\n", "");
    fails(
        &format!("{without}{NAND}"),
        10,
        "[[nand]] `g1`: digital parts follow a supply; name it and their ground in a [logic] table",
    );
    fails(
        HEAD,
        10,
        "[logic] is for digital parts, and the component has none",
    );
    for (logic, line, needle) in [
        (
            "supply = \"vdd\"\nground = \"gnd\"\n",
            11,
            "the `supply` of [logic]: `vdd` is not a pin",
        ),
        (
            "supply = \"vcc\"\nground = \"x\"\n",
            12,
            "the `ground` of [logic]: `x` is not a pin",
        ),
        (
            "supply = \"vcc\"\nground = \"VCC\"\n",
            12,
            "the supply and the ground of [logic] are the same node",
        ),
        ("supply = \"vcc\"\n", 10, "missing key `ground` in [logic]"),
        (
            "supply = \"vcc\"\nground = \"gnd\"\ntd = 1\n",
            13,
            "unknown key `td` in [logic]",
        ),
    ] {
        let text = HEAD.replace("supply = \"vcc\"\nground = \"gnd\"\n", logic);
        fails(&format!("{text}{NAND}"), line, needle);
    }
}

#[test]
fn digital_parts_are_checked() {
    let gate = |table: &str, rest: &str| format!("{HEAD}[[{table}]]\nname = \"g1\"\n{rest}");
    for (body, line, needle) in [
        (
            gate("nand", "input = \"a\"\noutput = \"y\"\n"),
            15,
            "unknown key `input` in [[nand]]",
        ),
        (
            gate("inv", "inputs = [\"a\"]\noutput = \"y\"\n"),
            15,
            "unknown key `inputs` in [[inv]]",
        ),
        (
            gate("and", "inputs = []\noutput = \"y\"\n"),
            15,
            "[[and]] `g1` needs 1 to 8 inputs, got 0",
        ),
        (
            gate(
                "or",
                "inputs = [\"a\", \"a\", \"a\", \"a\", \"a\", \"a\", \"a\", \"a\", \"a\"]\noutput = \"y\"\n",
            ),
            15,
            "[[or]] `g1` needs 1 to 8 inputs, got 9",
        ),
        (
            gate("xor", "inputs = [\"a\", \"b\", \"m\"]\noutput = \"y\"\n"),
            15,
            "[[xor]] `g1` takes 2 inputs: with more, simulators differ on what it means (odd parity, or exactly one); write an [[expression]]",
        ),
        (
            gate("nand", "inputs = [\"a\", \"zz\"]\noutput = \"y\"\n"),
            15,
            "the `inputs` of [[nand]] `g1`: `zz` is not a pin",
        ),
        (
            gate("nand", "inputs = [\"a\", \"b\"]\noutput = \"zz\"\n"),
            16,
            "the `output` of [[nand]] `g1`: `zz` is not a pin",
        ),
        (
            gate("dflop", "d = \"a\"\nclk = \"b\"\n"),
            13,
            "[[dflop]] `g1` has no output: give `q`, `qbar` or both",
        ),
        (
            gate("srflop", "s = \"a\"\nq = \"y\"\n"),
            13,
            "missing key `r` in [[srflop]]",
        ),
        (
            gate("nand", "inputs = [\"a\", \"b\"]\noutput = \"y\"\nten = 1\n"),
            17,
            "unknown key `ten` in [[nand]]",
        ),
        (
            gate(
                "nand",
                "inputs = [\"a\", \"b\"]\noutput = \"y\"\ntdis = 1\n",
            ),
            17,
            "unknown key `tdis` in [[nand]]",
        ),
        (
            gate(
                "nand",
                "inputs = [\"a\", \"b\"]\noutput = \"y\"\ntpd = \"V(a)\"\n",
            ),
            17,
            "`V(a)` is a voltage of the circuit; the `tpd` of [[nand]] `g1` can only use parameters and `V(vcc, gnd)`",
        ),
        (
            gate(
                "nand",
                "inputs = [\"a\", \"b\"]\noutput = \"y\"\nrout = \"V(gnd, vcc)\"\n",
            ),
            17,
            "can only use parameters and `V(vcc, gnd)`",
        ),
        (
            gate(
                "nand",
                "inputs = [\"a\", \"b\"]\noutput = \"y\"\ntt = \"q\"\n",
            ),
            17,
            "`q` is a state variable; the `tt` of [[nand]] `g1` can only use parameters and `V(vcc, gnd)`",
        ),
        (
            gate(
                "nand",
                "inputs = [\"a\", \"b\"]\noutput = \"y\"\nthreshold = \"V(a) / 2\"\n",
            ),
            17,
            "`V(a)` is a voltage of the circuit; the `threshold` of [[nand]] `g1` can only use parameters and `V(vcc, gnd)`",
        ),
        (
            gate(
                "nand",
                "inputs = [\"a\", \"b\"]\noutput = \"y\"\nhysteresis = \"q\"\n",
            ),
            17,
            "`q` is a state variable; the `hysteresis` of [[nand]] `g1` can only use parameters and `V(vcc, gnd)`",
        ),
        (
            gate(
                "dflop",
                "d = \"a\"\nclk = \"b\"\nq = \"y\"\nstart_high = \"V(a) > 1\"\n",
            ),
            18,
            "the `start_high` of [[dflop]] `g1` can only use parameters",
        ),
        (
            format!("{HEAD}{NAND}[[inv]]\nname = \"G1\"\ninput = \"a\"\noutput = \"m\"\n"),
            18,
            "two parts are named `G1`",
        ),
    ] {
        fails(&body, line, needle);
    }
}

#[test]
fn thresholds_and_the_disable_time_may_follow_the_supply() {
    // A Schmitt trigger's trip points are not fixed fractions of the supply.
    let text = HEAD.replace(
        "ground = \"gnd\"\n",
        "ground = \"gnd\"\nthreshold = \"table(V(vcc, gnd), 2, 0.45, 6, 0.44)\"\nhysteresis = \"table(V(vcc, gnd), 2, 0.3, 6, 0.22)\"\ntdis = \"20n\"\n",
    );
    let def = ComponentDef::parse(&format!("{text}{NAND}"), "demo.toml")
        .unwrap_or_else(|e| panic!("{e}"));
    let keys = &def.logic.as_ref().unwrap().keys;
    let text = |t: &Option<simf_components::Text>| t.as_ref().map(|t| t.text.clone());
    assert_eq!(
        text(&keys.threshold).as_deref(),
        Some("table(V(vcc, gnd), 2, 0.45, 6, 0.44)")
    );
    assert_eq!(
        text(&keys.hysteresis).as_deref(),
        Some("table(V(vcc, gnd), 2, 0.3, 6, 0.22)")
    );
    assert_eq!(text(&keys.tdis).as_deref(), Some("20n"));
}

#[test]
fn the_logic_table_s_timing_reads_the_supply_too() {
    let text = HEAD.replace("ground = \"gnd\"\n", "ground = \"gnd\"\ntpd = \"V(vcc)\"\n");
    fails(
        &format!("{text}{NAND}"),
        13,
        "`V(vcc)` is a voltage of the circuit; the `tpd` of [logic] can only use parameters and `V(vcc, gnd)`",
    );
}

#[test]
fn expressions_are_checked() {
    let expression = |inputs: &str, formula: &str| {
        format!(
            "{HEAD}[[expression]]\nname = \"e1\"\ninputs = {inputs}\noutput = \"y\"\nformula = \"{formula}\"\n"
        )
    };
    for (body, line, needle) in [
        (
            expression("[\"a\", \"b\"]", "a & m"),
            17,
            "the `formula` of [[expression]] `e1`: `m` is not one of its inputs (a, b)",
        ),
        (
            expression("[\"a\", \"b\"]", "a & (b"),
            17,
            "the `formula` of [[expression]] `e1`: expected `)`",
        ),
        (
            expression("[\"a\", \"b\"]", "a b"),
            17,
            "the `formula` of [[expression]] `e1`: unexpected `b`",
        ),
        (
            expression("[\"a\", \"b\"]", "a + b"),
            17,
            "the `formula` of [[expression]] `e1`: `+` is not part of a logic formula, which uses `&`, `|`, `!`, parentheses, 0 and 1",
        ),
        (
            expression("[\"a\", \"b\"]", "a &"),
            17,
            "the `formula` of [[expression]] `e1`: expected an input, `!` or `(` at the end",
        ),
        (
            expression("[\"a\", \"A\"]", "a"),
            15,
            "the input `A` of [[expression]] `e1` appears twice",
        ),
        (
            expression("[]", "1"),
            15,
            "[[expression]] `e1` needs 1 to 8 inputs, got 0",
        ),
    ] {
        fails(&body, line, needle);
    }
}
