//! Reading one component file: what it gives, and what every check reports.

use simf_components::{ComponentDef, PartKind, Polarity};

const DEMO: &str = r#"format = 1

[component]
name = "demo"
description = "Every kind of part"
pins = ["a", "b", "c"]
nodes = ["m", "k"]

[parameters]
r = { default = "10k", unit = "ohm", min = 0, description = "The resistance" }
gain = 2
c0 = { default = 1e-9, unit = "F", min = 1e-12, max = 1 }

[state]
on = false
level = 0.5

[[resistor]]
name = "r1"
between = ["a", "m"]
value = "r"

[[capacitor]]
name = "c1"
between = ["m", "0"]
value = "c0"
ic = 1

[[resistor]]
name = "r2"
between = ["m", "b"]
value = "r * (1 + on)"

[[inductor]]
name = "l1"
between = ["b", "k"]
value = "1m"

[[voltage_source]]
name = "vs"
between = ["k", "0"]
value = "gain * V(a, m) + level"

[[current_source]]
name = "is"
between = ["c", "0"]
value = "1m * I(vs) + I(l1)"

[[switch]]
name = "s1"
between = ["c", "m"]
closed = "on"
ron = 0.1

[[diode]]
name = "d1"
anode = "a"
cathode = "c"
model = { is = 1e-14, n = "gain / 2" }

[[npn]]
name = "q1"
collector = "c"
base = "b"
emitter = "0"
model = { bf = 100 }

[[pmos]]
name = "m1"
drain = "c"
gate = "b"
source = "a"
w = "10u"

[[subcomponent]]
name = "x1"
component = "other"
connect = { p = "a", n = "0" }
parameters = { value = "2 * r" }

[[when]]
name = "rise"
if = "V(a) > 2.5"
while = ["V(b) < 1", "level >= 0"]
set = { on = true, level = "V(a) / 2" }

[[when]]
if = "V(a) < 1"
set = { on = 0 }
"#;

fn demo() -> ComponentDef {
    ComponentDef::parse(DEMO, "demo.toml").unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_header_gives_the_name_pins_and_nodes() {
    let def = demo();
    assert_eq!(def.name, "demo");
    assert_eq!(def.description, "Every kind of part");
    assert_eq!(def.pins, ["a", "b", "c"]);
    assert_eq!(def.nodes, ["m", "k"]);
    assert_eq!(def.file, "demo.toml");
}

#[test]
fn parameters_keep_their_file_order_and_their_text() {
    let def = demo();
    let names: Vec<_> = def.parameters.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["r", "gain", "c0"]);
    let r = &def.parameters[0];
    let default = |k: usize| def.parameters[k].default.clone().unwrap();
    assert_eq!(default(0).text, "10k");
    assert_eq!(default(0).line, 10);
    assert_eq!(r.unit.as_deref(), Some("ohm"));
    assert_eq!((r.min, r.max), (Some(0.0), None));
    assert_eq!(r.description.as_deref(), Some("The resistance"));
    // A number is kept as written.
    assert_eq!(default(1).text, "2");
    assert_eq!(default(2).text, "1e-9");
    assert_eq!(
        (def.parameters[2].min, def.parameters[2].max),
        (Some(1e-12), Some(1.0))
    );
}

#[test]
fn parts_keep_their_file_order_across_kinds() {
    let def = demo();
    let names: Vec<_> = def.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "r1", "c1", "r2", "l1", "vs", "is", "s1", "d1", "q1", "m1", "x1"
        ]
    );
    assert_eq!(def.parts[0].line, 18);
    match &def.parts[1].kind {
        PartKind::Capacitor { between, value, ic } => {
            assert_eq!(between, &["m".to_string(), "0".to_string()]);
            assert_eq!(value.text, "c0");
            assert_eq!(ic.as_ref().map(|t| t.text.as_str()), Some("1"));
        }
        other => panic!("{other:?}"),
    }
    match &def.parts[6].kind {
        PartKind::Switch {
            closed, ron, roff, ..
        } => {
            assert_eq!(closed.text, "on");
            assert_eq!(ron.as_ref().map(|t| t.text.as_str()), Some("0.1"));
            assert!(roff.is_none());
        }
        other => panic!("{other:?}"),
    }
    match &def.parts[7].kind {
        PartKind::Diode {
            anode,
            cathode,
            model,
        } => {
            assert_eq!((anode.as_str(), cathode.as_str()), ("a", "c"));
            let keys: Vec<_> = model
                .iter()
                .map(|(k, v)| (k.as_str(), v.text.as_str()))
                .collect();
            assert_eq!(keys, [("is", "1e-14"), ("n", "gain / 2")]);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        &def.parts[8].kind,
        PartKind::Bjt { polarity: Polarity::N, emitter, .. } if emitter == "0"
    ));
    // Without `bulk`, a MOSFET's bulk is its source.
    match &def.parts[9].kind {
        PartKind::Mosfet {
            polarity,
            source,
            bulk,
            w,
            l,
            ..
        } => {
            assert_eq!(*polarity, Polarity::P);
            assert_eq!((source.as_str(), bulk.as_str()), ("a", "a"));
            assert_eq!(w.as_ref().map(|t| t.text.as_str()), Some("10u"));
            assert!(l.is_none());
        }
        other => panic!("{other:?}"),
    }
    match &def.parts[10].kind {
        PartKind::Subcomponent {
            component,
            connect,
            parameters,
            definition,
        } => {
            assert_eq!(component, "other");
            assert_eq!(
                connect,
                &[("p".to_string(), "a".to_string()), ("n".into(), "0".into())]
            );
            assert_eq!(parameters[0].0, "value");
            assert_eq!(parameters[0].1.text, "2 * r");
            // Reading one file does not look for the components it uses.
            assert!(definition.is_none());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn states_and_rules_keep_their_file_order() {
    let def = demo();
    let states: Vec<_> = def
        .states
        .iter()
        .map(|s| (s.name.as_str(), s.initial.text.as_str()))
        .collect();
    assert_eq!(states, [("on", "0"), ("level", "0.5")]);
    let rise = &def.rules[0];
    assert_eq!(rise.name, "rise");
    assert_eq!(rise.trigger.text, "V(a) > 2.5");
    let guards: Vec<_> = rise.guards.iter().map(|g| g.text.as_str()).collect();
    assert_eq!(guards, ["V(b) < 1", "level >= 0"]);
    // Assignments apply in the order they are written, not alphabetically.
    let set: Vec<_> = rise
        .set
        .iter()
        .map(|(state, value)| (state.as_str(), value.text.as_str()))
        .collect();
    assert_eq!(set, [("on", "1"), ("level", "V(a) / 2")]);
    // A rule without a name is named after its place.
    assert_eq!(def.rules[1].name, "when2");
    assert_eq!(def.rules[1].trigger.line, 88);
}

/// A component with pins `a` and `b`, an internal node `m`, a parameter `r` and a
/// state `q`, followed by `body` from line 12 on.
fn with_body(body: &str) -> String {
    format!(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"b\"]\nnodes = [\"m\"]\n\
         [parameters]\nr = \"1k\"\nlimit = 2\n[state]\nq = false\n\n{body}"
    )
}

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
    assert_eq!(error.line, line);
}

const R: &str = "[[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"b\"]\n";

#[test]
fn a_typo_in_a_key_lists_the_valid_keys() {
    fails(
        &with_body(&format!("{R}vlaue = \"r\"\n")),
        15,
        "unknown key `vlaue` in [[resistor]]; expected one of `name`, `between`, `value`",
    );
    fails(
        &with_body("[[resistr]]\nname = \"r1\"\n"),
        12,
        "unknown key `resistr`; expected one of",
    );
    fails(
        &with_body("[[when]]\nif = \"V(a) > 1\"\nset = { q = 1 }\nwhile_ = []\n"),
        15,
        "unknown key `while_` in [[when]]",
    );
    fails(
        "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\n[parameters]\nr = { default = 1, unti = \"ohm\" }\n",
        6,
        "unknown key `unti` in [parameters]",
    );
}

#[test]
fn structural_errors() {
    for (body, line, needle) in [
        (R.to_string(), 12, "missing key `value` in [[resistor]]"),
        (
            format!("{R}value = \"r\"\n[[capacitor]]\nname = \"R1\"\nbetween = [\"a\", \"b\"]\nvalue = 1\n"),
            17,
            "two parts are named `R1`",
        ),
        (
            "[[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"b\", \"m\"]\nvalue = 1\n".into(),
            14,
            "`between` needs two nodes, got 3",
        ),
        (
            "[[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"x\"]\nvalue = 1\n".into(),
            14,
            "`x` is not a pin (a, b), an internal node (m) or `0`",
        ),
        (
            "[[diode]]\nname = \"d1\"\nanode = \"a\"\ncathode = \"z\"\n".into(),
            15,
            "`z` is not a pin",
        ),
        (
            "[[resistor]]\nname = \"r 1\"\nbetween = [\"a\", \"b\"]\nvalue = 1\n".into(),
            13,
            "`r 1` is not a valid name",
        ),
        (
            format!("{R}value = true\n"),
            15,
            "a number or a formula in quotes",
        ),
        (
            "[[when]]\nif = \"V(a) > 1\"\nset = {}\n".into(),
            14,
            "`set` is empty",
        ),
        (
            "[[when]]\nname = \"w\"\nif = \"V(a) > 1\"\nset = { q = 1 }\n[[when]]\nname = \"W\"\nif = \"V(a) < 1\"\nset = { q = 0 }\n".into(),
            17,
            "two rules are named `W`",
        ),
        (
            format!("{R}value = \"r\"\n[[when]]\nname = \"r1\"\nif = \"V(a) < 1\"\nset = {{ q = 0 }}\n"),
            17,
            "",
        ),
    ] {
        if needle.is_empty() {
            // A rule may have the name of a part: they are different things.
            ComponentDef::parse(&with_body(&body), "demo.toml").unwrap();
            continue;
        }
        fails(&with_body(&body), line, needle);
    }
}

#[test]
fn header_errors() {
    for (text, line, needle) in [
        (
            "[component]\nname = \"demo\"\npins = [\"a\"]\n",
            1,
            "missing key `format`",
        ),
        (
            "format = 2\n[component]\nname = \"demo\"\npins = [\"a\"]\n",
            1,
            "`format = 2` is not one this version of SimF reads; it reads `format = 1`",
        ),
        ("format = 1\n", 1, "missing key `component`"),
        (
            "format = 1\n[component]\nname = \"demo\"\npins = []\n",
            4,
            "a component needs at least one pin",
        ),
        (
            "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"A\"]\n",
            4,
            "the pin `A` appears twice",
        ),
        (
            "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\nnodes = [\"m\", \"a\"]\n",
            5,
            "`a` is already a pin",
        ),
        (
            "format = 1\n[component]\nname = \"demo\"\npins = [\"0\"]\n",
            4,
            "`0` is ground",
        ),
        (
            "format = 1\n[component]\nname = \"de:mo\"\npins = [\"a\"]\n",
            3,
            "`de:mo` is not a valid name",
        ),
        (
            "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\nvalue = 3\n",
            5,
            "unknown key `value` in [component]",
        ),
        ("format = 1\n[component\n", 2, "TOML"),
    ] {
        fails(text, line, needle);
    }
}

#[test]
fn parameter_and_state_errors() {
    let head = "format = 1\n[component]\nname = \"demo\"\npins = [\"a\"]\n";
    for (rest, line, needle) in [
        ("[parameters]\ntime = 1\n", 6, "`time` is a reserved name"),
        ("[parameters]\nPI = 1\n", 6, "`PI` is a reserved name"),
        (
            "[parameters]\nr = { default = 1, min = 2, max = 1 }\n",
            6,
            "`min` (2) is above `max` (1)",
        ),
        (
            "[parameters]\nr = { unit = \"ohm\" }\n",
            6,
            "the parameter `r` needs a `default`",
        ),
        (
            "[parameters]\nr = \"V(a)\"\n",
            6,
            "`V(a)` is a voltage of the circuit; the default of the parameter `r` can only use parameters",
        ),
        (
            "[parameters]\nq = 1\n[state]\nQ = 0\n",
            8,
            "`Q` is already a parameter",
        ),
        (
            "[state]\nq = \"V(a) > 1\"\n",
            6,
            "the initial value of the state `q` can only use parameters",
        ),
        ("[state]\ne = 1\n", 6, "`e` is a reserved name"),
    ] {
        fails(&format!("{head}{rest}"), line, needle);
    }
}

#[test]
fn formula_errors() {
    let resistor = |value: &str| format!("{R}value = \"{value}\"\n");
    for (body, line, needle) in [
        (resistor("r*("), 15, "`value` of [[resistor]] `r1`: "),
        (resistor("rr * 2"), 15, "`rr` is not a parameter or a state of `demo`"),
        (resistor("foo(1)"), 15, "`foo` is not a known function"),
        (resistor("V(x)"), 15, "`x` is not a pin (a, b), an internal node (m) or `0`"),
        (resistor("V(a, zz)"), 15, "`zz` is not a pin"),
        (resistor("I(r1)"), 15, "`I(r1)`: `r1` is a resistor, which has no branch current; only voltage sources and inductors do"),
        (resistor("I(nothing)"), 15, "`I(nothing)`: there is no part `nothing`"),
        (
            "[[capacitor]]\nname = \"c1\"\nbetween = [\"a\", \"b\"]\nvalue = \"1n * q\"\n".into(),
            15,
            "`q` is a state variable; the `value` of [[capacitor]] `c1` can only use parameters",
        ),
        (
            "[[inductor]]\nname = \"l1\"\nbetween = [\"a\", \"b\"]\nvalue = \"1m\"\nic = \"time\"\n".into(),
            16,
            "`time` is the simulation time; the `ic` of [[inductor]] `l1` can only use parameters",
        ),
        (
            "[[switch]]\nname = \"s1\"\nbetween = [\"a\", \"b\"]\nclosed = \"V(a) > 1\"\n".into(),
            15,
            "`V(a)` is a voltage of the circuit; the `closed` of [[switch]] `s1` can only use parameters and states",
        ),
        (
            "[[diode]]\nname = \"d1\"\nanode = \"a\"\ncathode = \"b\"\nmodel = { is = \"q\" }\n".into(),
            16,
            "the `is` of the model of [[diode]] `d1` can only use parameters",
        ),
        (
            "[[when]]\nif = \"V(a) - 1\"\nset = { q = 1 }\n".into(),
            13,
            "the trigger (`if`) of [[when]] `when1` must be a comparison, such as `V(a) > 1`",
        ),
        (
            "[[when]]\nif = \"V(a) == 1\"\nset = { q = 1 }\n".into(),
            13,
            "must be `<`, `<=`, `>` or `>=`",
        ),
        (
            "[[when]]\nif = \"V(a) > 1 & V(b) > 1\"\nset = { q = 1 }\n".into(),
            13,
            "put the other conditions in `while`",
        ),
        (
            "[[when]]\nif = \"V(a) > 1\"\nwhile = [\"q\"]\nset = { q = 1 }\n".into(),
            14,
            "a condition in `while` of [[when]] `when1` must be a comparison",
        ),
        (
            "[[when]]\nif = \"V(a) > 1\"\nset = { qq = 1 }\n".into(),
            14,
            "`set` of [[when]] `when1`: `qq` is not a state variable; the states are q",
        ),
        (
            "[[when]]\nif = \"V(a) > 1\"\nset = { q = \"V(m) + nope\" }\n".into(),
            14,
            "`nope` is not a parameter or a state of `demo`",
        ),
        (
            "[[subcomponent]]\nname = \"x1\"\ncomponent = \"other\"\nconnect = { p = \"zz\" }\n".into(),
            15,
            "`zz` is not a pin",
        ),
        (
            "[[subcomponent]]\nname = \"x1\"\ncomponent = \"other\"\nconnect = { p = \"a\" }\nparameters = { v = \"V(a)\" }\n".into(),
            16,
            "the parameter `v` of [[subcomponent]] `x1` can only use parameters",
        ),
    ] {
        fails(&with_body(&body), line, needle);
    }
}

#[test]
fn formulas_may_read_what_their_key_allows() {
    // Every allowed use at once: parameters, states, time, pi and e, functions, the
    // nodes, ground, and the branch currents of voltage sources and inductors.
    let body = "[[voltage_source]]\nname = \"v1\"\nbetween = [\"a\", \"m\"]\nvalue = \"r * sin(2*pi*time) + q + e\"\n\
                [[inductor]]\nname = \"l1\"\nbetween = [\"m\", \"0\"]\nvalue = \"limit * 1m\"\n\
                [[current_source]]\nname = \"i1\"\nbetween = [\"b\", \"0\"]\nvalue = \"I(v1) + I(L1) + V(a, 0) * limit(V(b), 0, 1)\"\n\
                [[switch]]\nname = \"s1\"\nbetween = [\"a\", \"b\"]\nclosed = \"q > 0.5 & r > 1\"\nroff = \"r * 1e9\"\n\
                [[when]]\nif = \"V(a) > limit\"\nwhile = [\"time > 1m\"]\nset = { q = \"1 - q\" }\n";
    ComponentDef::parse(&with_body(body), "demo.toml").unwrap_or_else(|e| panic!("{e}"));
}
