//! Reading one component file: what it gives, and what every check reports.

use simf_components::{ComponentDef, Generator, PartKind, Polarity};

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
    assert_eq!(def.title, "", "no title in the file");
    assert_eq!(def.category, "", "no category in the file");
    assert_eq!(def.file, "demo.toml");
}

#[test]
fn a_title_and_a_category_are_read_trimmed() {
    let text = DEMO.replacen(
        "pins = [",
        "title = \" Demo part \"\ncategory = \" Basic \"\npins = [",
        1,
    );
    let def = ComponentDef::parse(&text, "demo.toml").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(def.title, "Demo part");
    assert_eq!(def.category, "Basic");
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

#[test]
fn a_when_is_read_on_any_analog_part_and_a_subcomponent() {
    let body = "[[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"b\"]\nvalue = \"r\"\nwhen = \"r > 0\"\n\
                [[capacitor]]\nname = \"c1\"\nbetween = [\"a\", \"0\"]\nvalue = \"1n\"\nwhen = 1\n\
                [[voltage_source]]\nname = \"v1\"\nbetween = [\"m\", \"b\"]\nvalue = 0\nwhen = false\n\
                [[diode]]\nname = \"d1\"\nanode = \"a\"\ncathode = \"b\"\nwhen = \"limit >= 2 & r < 1meg\"\n\
                [[subcomponent]]\nname = \"x1\"\ncomponent = \"other\"\nwhen = \"limit\"\n\
                [[resistor]]\nname = \"r2\"\nbetween = [\"m\", \"0\"]\nvalue = 1\n";
    let def = ComponentDef::parse(&with_body(body), "demo.toml").unwrap_or_else(|e| panic!("{e}"));
    let whens: Vec<_> = def
        .parts
        .iter()
        .map(|p| p.when.as_ref().map(|w| (w.text.as_str(), w.line)))
        .collect();
    assert_eq!(
        whens,
        [
            Some(("r > 0", 16)),
            Some(("1", 21)),
            Some(("0", 26)),
            Some(("limit >= 2 & r < 1meg", 31)),
            Some(("limit", 35)),
            None,
        ]
    );
    assert_eq!(
        def.parts[0].when.as_ref().unwrap().key,
        "the `when` of [[resistor]] `r1`"
    );
}

#[test]
fn a_when_reads_only_parameters() {
    let resistor = |when: &str| format!("{R}value = 1\nwhen = \"{when}\"\n");
    for (body, line, needle) in [
        (resistor("r >"), 16, "the `when` of [[resistor]] `r1`: "),
        (
            resistor("V(a) > 1"),
            16,
            "`V(a)` is a voltage of the circuit; the `when` of [[resistor]] `r1` can only use parameters",
        ),
        (
            resistor("time > 1"),
            16,
            "`time` is the simulation time; the `when` of [[resistor]] `r1` can only use parameters",
        ),
        (
            resistor("q"),
            16,
            "`q` is a state variable; the `when` of [[resistor]] `r1` can only use parameters",
        ),
        (resistor("rr > 0"), 16, "`rr` is not a parameter of `demo`"),
        (
            format!("{R}value = 1\nwhen = \"\"\n"),
            16,
            "the `when` of [[resistor]] `r1` is empty",
        ),
        (
            "[[voltage_source]]\nname = \"v1\"\nbetween = [\"a\", \"b\"]\nvalue = 0\nwhen = \"r > 0\"\n\
             [[resistor]]\nname = \"r2\"\nbetween = [\"a\", \"b\"]\nvalue = \"I(v1)\"\n"
                .into(),
            20,
            "`I(v1)`: `v1` has a `when`, so it is not always built; nothing may read its current",
        ),
        (
            "[[and]]\nname = \"g1\"\ninputs = [\"a\", \"b\"]\noutput = \"m\"\nwhen = 1\n".into(),
            16,
            "unknown key `when`",
        ),
    ] {
        fails(&with_body(&body), line, needle);
    }
}

#[test]
fn a_when_may_not_read_a_live_parameter() {
    let text = "format = 1\n[component]\nname = \"demo\"\npins = [\"a\", \"b\"]\n\
                [parameters]\nk = { default = 1, min = 0, max = 1, live = true }\n\
                [[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"b\"]\nvalue = 1\nwhen = \"k > 0\"\n";
    fails(text, 11, "`k` is live (it can change during a run)");
}

/// An ammeter and its `[instrument]`, from line 20 on (`instrument` replaces it).
fn ammeter(instrument: &str) -> String {
    format!(
        "format = 1\n[component]\nname = \"amps\"\npins = [\"p\", \"n\"]\nnodes = [\"m\"]\n\
         [parameters]\nwindow = {{ default = \"100m\", unit = \"s\", min = 0 }}\nrin = {{ default = 0, min = 0 }}\n\
         [[voltage_source]]\nname = \"sense\"\nbetween = [\"p\", \"m\"]\nvalue = 0\n\
         [[resistor]]\nname = \"r1\"\nbetween = [\"m\", \"n\"]\nvalue = \"rin\"\n\
         [symbol]\npins = [{{ name = \"p\", at = [0, 2] }}, {{ name = \"n\", at = [6, 2] }}]\n\
         lines = [[[0, 0], [6, 0]]]\n\
         {instrument}"
    )
}

const AMMETER: &str = "[instrument]\nkind = \"ammeter\"\nmode = \"dc\"\nsense = \"sense\"\nwindow = \"window\"\ndisplay = [[1, 1], [5, 3]]\n";

#[test]
fn an_instrument_names_its_kind_mode_signal_window_and_display() {
    use simf_components::{Instrument, InstrumentKind, Meter, MeterMode};
    let def = ComponentDef::parse(&ammeter(AMMETER), "amps.toml").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        def.instrument,
        Some(Instrument {
            kind: InstrumentKind::Ammeter {
                sense: "sense".into(),
                meter: Meter {
                    mode: MeterMode::Dc,
                    window: "window".into(),
                },
            },
            display: [[1.0, 1.0], [5.0, 3.0]],
        })
    );
    let voltmeter = ammeter(
        "[instrument]\nkind = \"voltmeter\"\nmode = \"ac\"\nplus = \"P\"\nminus = \"n\"\nwindow = \"window\"\ndisplay = [[1, 1], [5, 3]]\n",
    );
    let def = ComponentDef::parse(&voltmeter, "volts.toml").unwrap_or_else(|e| panic!("{e}"));
    let instrument = def.instrument.unwrap();
    assert_eq!(
        instrument.kind,
        InstrumentKind::Voltmeter {
            plus: "p".into(),
            minus: "n".into(),
            meter: Meter {
                mode: MeterMode::Ac,
                window: "window".into(),
            },
        }
    );
    assert_eq!(instrument.meter().map(|m| m.mode), Some(MeterMode::Ac));
    // None without the table.
    let def = ComponentDef::parse(&ammeter(""), "amps.toml").unwrap();
    assert_eq!(def.instrument, None);
}

#[test]
fn instrument_errors() {
    let with = |key: &str, value: &str| {
        let lines: Vec<String> = AMMETER
            .lines()
            .map(|l| {
                if l.starts_with(&format!("{key} =")) {
                    format!("{key} = {value}")
                } else {
                    l.to_string()
                }
            })
            .collect();
        ammeter(&(lines.join("\n") + "\n"))
    };
    let without = |key: &str| {
        let lines: Vec<&str> = AMMETER
            .lines()
            .filter(|l| !l.starts_with(&format!("{key} =")))
            .collect();
        ammeter(&(lines.join("\n") + "\n"))
    };
    let volts = |rest: &str| {
        ammeter(&format!(
            "[instrument]\nkind = \"voltmeter\"\nmode = \"dc\"\n{rest}window = \"window\"\ndisplay = [[1, 1], [5, 3]]\n"
        ))
    };
    for (text, line, needle) in [
        (
            with("kind", "\"ohmmeter\""),
            21,
            "[instrument]: `kind` is \"voltmeter\", \"ammeter\", \"oscilloscope\" or \"generator\", not \"ohmmeter\"",
        ),
        (
            with("mode", "\"rms\""),
            22,
            "[instrument]: `mode` is \"dc\" or \"ac\", not \"rms\"",
        ),
        (
            with("sense", "\"r1\""),
            23,
            "[instrument]: `sense` must name a [[voltage_source]] of the component, whose current the ammeter reads; `r1` is a resistor",
        ),
        (
            with("sense", "\"nothing\""),
            23,
            "[instrument]: `sense` must name a [[voltage_source]] of the component, whose current the ammeter reads; there is no part `nothing`",
        ),
        (
            without("sense"),
            20,
            "[instrument]: an ammeter needs `sense`, the [[voltage_source]] whose current it reads",
        ),
        (
            ammeter(&AMMETER.replace("sense = \"sense\"\n", "sense = \"sense\"\nplus = \"p\"\n")),
            24,
            "[instrument]: `plus` and `minus` are a voltmeter's; an ammeter reads its `sense`",
        ),
        (
            volts("plus = \"p\"\n"),
            20,
            "[instrument]: a voltmeter needs `plus` and `minus`, the pins it reads between",
        ),
        (
            volts("plus = \"p\"\nminus = \"x\"\n"),
            24,
            "[instrument]: the component has no pin `x`",
        ),
        (
            volts("plus = \"p\"\nminus = \"p\"\n"),
            24,
            "[instrument]: `plus` and `minus` are the same pin",
        ),
        (
            volts("plus = \"p\"\nminus = \"n\"\nsense = \"sense\"\n"),
            25,
            "[instrument]: `sense` is an ammeter's; a voltmeter reads between `plus` and `minus`",
        ),
        (
            with("window", "\"rin\""),
            24,
            "[instrument]: `window` names `rin`, whose default is 0; the window must be above 0",
        ),
        (
            with("window", "\"span\""),
            24,
            "[instrument]: `window` must name a number parameter, the time each reading is taken over; the component has no parameter `span`",
        ),
        (
            with("display", "[[5, 1], [1, 3]]"),
            25,
            "[instrument]: `display` is the box [[left, top], [right, bottom]], with right > left and bottom > top",
        ),
        (
            with("display", "[[1, 1], [5, 1]]"),
            25,
            "with right > left and bottom > top",
        ),
        (with("display", "[[1, 1], [5, 1e9]]"), 25, "out of range"),
        (
            ammeter(&format!("{AMMETER}color = \"cyan\"\n")),
            26,
            "unknown key `color`",
        ),
        (
            without("mode"),
            20,
            "[instrument]: a meter needs `mode`, \"dc\" or \"ac\"",
        ),
        (
            without("window"),
            20,
            "[instrument]: a meter needs `window`, the number parameter that holds the time each reading is taken over",
        ),
        (
            ammeter(&format!("{AMMETER}channels = [\"p\"]\n")),
            26,
            "[instrument]: `channels` are an oscilloscope's; an ammeter reads its `sense`",
        ),
        (
            volts("plus = \"p\"\nminus = \"n\"\nchannels = [\"p\"]\n"),
            25,
            "[instrument]: `channels` are an oscilloscope's; a voltmeter reads between `plus` and `minus`",
        ),
    ] {
        let error = ComponentDef::parse(&text, "demo.toml").unwrap_err();
        let shown = error.to_string();
        assert!(
            shown.contains(needle),
            "`{shown}` should mention `{needle}`\n--- in ---\n{text}"
        );
        assert_eq!(error.line, line, "{shown}\n--- in ---\n{text}");
    }
}

/// An oscilloscope with four pins and no parts; its `[instrument]` from line 8 on.
fn scope(instrument: &str) -> String {
    format!(
        "format = 1\n[component]\nname = \"scope\"\npins = [\"a\", \"b\", \"c\", \"d\"]\n\
         [symbol]\npins = [{{ name = \"a\", at = [0, 1] }}, {{ name = \"b\", at = [0, 2] }}, \
         {{ name = \"c\", at = [0, 3] }}, {{ name = \"d\", at = [0, 4] }}]\n\
         lines = [[[0, 0], [6, 0]]]\n\
         {instrument}"
    )
}

const SCOPE: &str = "[instrument]\nkind = \"oscilloscope\"\nchannels = [\"a\", \"B\", \"c\", \"d\"]\ndisplay = [[1, 1], [5, 4]]\n";

#[test]
fn an_oscilloscope_shows_its_channels() {
    use simf_components::{Instrument, InstrumentKind};
    let def = ComponentDef::parse(&scope(SCOPE), "scope.toml").unwrap_or_else(|e| panic!("{e}"));
    let instrument = def.instrument.unwrap();
    assert_eq!(
        instrument,
        Instrument {
            kind: InstrumentKind::Oscilloscope {
                channels: vec!["a".into(), "b".into(), "c".into(), "d".into()],
            },
            display: [[1.0, 1.0], [5.0, 4.0]],
        }
    );
    assert_eq!(instrument.meter(), None);
    // Two channels, in the order given.
    let two = scope(&SCOPE.replace("[\"a\", \"B\", \"c\", \"d\"]", "[\"c\", \"a\"]"));
    let def = ComponentDef::parse(&two, "scope.toml").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        def.instrument.unwrap().kind,
        InstrumentKind::Oscilloscope {
            channels: vec!["c".into(), "a".into()],
        }
    );
}

#[test]
fn oscilloscope_errors() {
    let channels = |list: &str| scope(&SCOPE.replace("[\"a\", \"B\", \"c\", \"d\"]", list));
    let with = |extra: &str| scope(&SCOPE.replace("display", &format!("{extra}\ndisplay")));
    let mut cases = vec![
        (
            channels("[]"),
            10,
            "[instrument]: an oscilloscope has 1 to 4 `channels`, not 0".to_string(),
        ),
        (
            channels("[\"a\", \"b\", \"c\", \"d\", \"a\"]"),
            10,
            "[instrument]: an oscilloscope has 1 to 4 `channels`, not 5".into(),
        ),
        (
            channels("[\"a\", \"x\"]"),
            10,
            "[instrument]: the component has no pin `x`".into(),
        ),
        (
            channels("[\"a\", \"b\", \"A\"]"),
            10,
            "[instrument]: `channels` names pin `a` twice".into(),
        ),
        (
            scope(&SCOPE.replace("channels = [\"a\", \"B\", \"c\", \"d\"]\n", "")),
            8,
            "[instrument]: an oscilloscope needs `channels`, the pins it shows (1 to 4)".into(),
        ),
    ];
    for (key, value) in [
        ("mode", "\"dc\""),
        ("window", "\"w\""),
        ("plus", "\"a\""),
        ("minus", "\"b\""),
        ("sense", "\"s\""),
    ] {
        cases.push((
            with(&format!("{key} = {value}")),
            11,
            format!("[instrument]: `{key}` is a meter's; an oscilloscope shows its `channels`"),
        ));
    }
    for (text, line, needle) in cases {
        let error = ComponentDef::parse(&text, "scope.toml").unwrap_err();
        let shown = error.to_string();
        assert!(
            shown.contains(&needle),
            "`{shown}` should mention `{needle}`\n--- in ---\n{text}"
        );
        assert_eq!(error.line, line, "{shown}\n--- in ---\n{text}");
    }
}

#[test]
fn an_instrument_needs_a_symbol_and_an_unconditional_sense() {
    let no_symbol = "format = 1\n[component]\nname = \"amps\"\npins = [\"p\", \"n\"]\n\
                     [parameters]\nwindow = \"100m\"\n\
                     [[voltage_source]]\nname = \"sense\"\nbetween = [\"p\", \"n\"]\nvalue = 0\n";
    fails(
        &format!("{no_symbol}{AMMETER}"),
        11,
        "[instrument]: an instrument needs a [symbol] to draw its display on",
    );
    let text = ammeter(AMMETER).replace(
        "value = 0\n[[resistor]]",
        "value = 0\nwhen = \"rin > 0\"\n[[resistor]]",
    );
    let error = ComponentDef::parse(&text, "amps.toml").unwrap_err();
    assert_eq!(error.line, 24, "{error}");
    assert!(
        error
            .to_string()
            .contains("`sense` names `sense`, which has a `when`; the part an ammeter reads must always be built"),
        "{error}"
    );
}

#[test]
fn an_instrument_s_window_is_a_number_parameter_with_a_plain_default() {
    let window = "window = { default = \"100m\", unit = \"s\", min = 0 }";
    for (replacement, needle) in [
        (
            "window = { type = \"text\", default = \"a.txt\" }",
            "[instrument]: `window` names `window`, a text parameter; it must name a number parameter, the time each reading is taken over",
        ),
        (
            "window = { default = \"2 * 50m\", unit = \"s\", min = 0 }",
            "[instrument]: `window` names `window`, whose default is a formula; it must be a plain value",
        ),
    ] {
        let text = ammeter(AMMETER).replace(window, replacement);
        assert_ne!(text, ammeter(AMMETER));
        let error = ComponentDef::parse(&text, "amps.toml").unwrap_err();
        assert_eq!(error.line, 24, "{error}");
        assert!(error.to_string().contains(needle), "{error}");
    }
}

/// A component with a `[[generator]]` `g1` between `a` and `b`, whose keys `keys` are
/// written from line 15 on. It has a text parameter `wave`, numbers `f` and `vpp`, a
/// live `level` and a state `q`.
fn generator(keys: &str) -> String {
    let head = "format = 1\n[component]\nname = \"gen\"\npins = [\"a\", \"b\"]\n\
                [parameters]\nwave = { type = \"text\", default = \"square\" }\nf = \"1k\"\nvpp = 2\n\
                level = { default = 0, min = 0, max = 1, live = true }\n[state]\nq = false\n\
                [[generator]]\nname = \"g1\"\nbetween = [\"a\", \"b\"]\n";
    format!("{head}{keys}")
}

const GENERATOR_KEYS: &str = "shape = \"wave\"\nfrequency = \"f\"\namplitude = \"vpp\"\n";

#[test]
fn a_generator_gives_its_shape_and_settings() {
    let text = generator(&format!(
        "{GENERATOR_KEYS}offset = \"-vpp / 4\"\nduty = 0.25\nrise = \"10n\"\nwhen = \"f > 0\"\n\
         [[resistor]]\nname = \"r1\"\nbetween = [\"a\", \"0\"]\nvalue = 1\n\
         [[voltage_source]]\nname = \"sense\"\nbetween = [\"b\", \"0\"]\nvalue = 0\n"
    ));
    let def = ComponentDef::parse(&text, "gen.toml").unwrap_or_else(|e| panic!("{e}"));
    let part = &def.parts[0];
    assert_eq!((part.name.as_str(), part.line), ("g1", 12));
    assert_eq!(part.kind.description(), "a function generator");
    assert!(part.kind.has_branch_current());
    assert_eq!(part.when.as_ref().unwrap().text, "f > 0");
    let PartKind::Generator(g) = &part.kind else {
        panic!("{:?}", part.kind);
    };
    let Generator {
        between,
        shape,
        frequency,
        amplitude,
        offset,
        duty,
        symmetry,
        rise,
    } = g.as_ref();
    assert_eq!(between, &["a".to_string(), "b".to_string()]);
    assert_eq!((shape.text.as_str(), shape.line), ("wave", 15));
    assert_eq!(shape.key, "the `shape` of [[generator]] `g1`");
    assert_eq!((frequency.text.as_str(), frequency.line), ("f", 16));
    assert_eq!(amplitude.text, "vpp");
    assert_eq!(offset.as_ref().unwrap().text, "-vpp / 4");
    assert_eq!(duty.as_ref().unwrap().text, "0.25");
    assert!(symmetry.is_none());
    assert_eq!(
        rise.as_ref().map(|t| (t.text.as_str(), t.line)),
        Some(("10n", 20))
    );
    // A shape may be written plainly, in any case.
    let plain = generator("shape = \"Sine\"\nfrequency = 50\namplitude = 1\n");
    let def = ComponentDef::parse(&plain, "gen.toml").unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(&def.parts[0].kind, PartKind::Generator(g) if g.shape.text == "Sine"));
}

#[test]
fn generator_errors() {
    let keys = |shape: &str, rest: &str| generator(&format!("shape = \"{shape}\"\n{rest}"));
    let fine = "frequency = \"f\"\namplitude = \"vpp\"\n";
    let fails_in = |text: String, line: usize, needle: &str| {
        let error = ComponentDef::parse(&text, "gen.toml").unwrap_err();
        let shown = error.to_string();
        assert!(
            shown.starts_with(&format!("gen.toml line {line}: ")) && shown.contains(needle),
            "expected line {line} and `{needle}`: {shown}\n--- in ---\n{text}"
        );
    };
    fails_in(
        keys("sawtooth", fine),
        15,
        "the `shape` of [[generator]] `g1` must be `sine`, `square` or `triangle`, or the name of a text parameter, not `sawtooth`",
    );
    fails_in(
        keys("f", fine),
        15,
        "the `shape` of [[generator]] `g1` names `f`, a number parameter",
    );
    fails_in(keys("sine", "amplitude = 1\n"), 12, "frequency");
    fails_in(
        keys("sine", "frequency = \"q\"\namplitude = 1\n"),
        16,
        "`q` is a state variable; the `frequency` of [[generator]] `g1` can only use parameters",
    );
    fails_in(
        keys("sine", "frequency = \"V(a)\"\namplitude = 1\n"),
        16,
        "`V(a)` is a voltage of the circuit",
    );
    fails_in(
        keys("sine", "frequency = 1\namplitude = \"level\"\n"),
        17,
        "`level` is live (it can change during a run)",
    );
    for (rest, line, needle) in [
        (
            "frequency = 0\namplitude = 1\n",
            16,
            "the `frequency` of [[generator]] `g1` must be above 0 (hertz), not 0",
        ),
        (
            "frequency = 1\namplitude = \"-1\"\n",
            17,
            "the `amplitude` of [[generator]] `g1` must not be below 0 (volts peak to peak), not -1",
        ),
        (
            "frequency = 1\namplitude = 1\nduty = 1\n",
            18,
            "the `duty` of [[generator]] `g1` must be above 0 and below 1 (a fraction of the period), not 1",
        ),
        (
            "frequency = 1\namplitude = 1\nsymmetry = \"3 / 2\"\n",
            18,
            "the `symmetry` of [[generator]] `g1` must be from 0 to 1 (a fraction of the period), not 1.5",
        ),
        (
            "frequency = 1\namplitude = 1\nrise = -1e-9\n",
            18,
            "the `rise` of [[generator]] `g1` must not be below 0 (seconds), not -0.000000001",
        ),
        (
            "frequency = 1\namplitude = 1\nphase = 90\n",
            18,
            "unknown key `phase`",
        ),
    ] {
        fails_in(keys("sine", rest), line, needle);
    }
}

/// A signal generator: a [[generator]] `out` behind a switch that its live `output`
/// closes, and a spare generator with a `when`; its `[instrument]` from line 30 on.
fn bench_generator(instrument: &str) -> String {
    format!(
        "format = 1\n[component]\nname = \"siggen\"\npins = [\"p\", \"n\"]\nnodes = [\"s\"]\n\
         [parameters]\noutput = {{ default = 1, min = 0, max = 1, live = true, control = \"toggle\" }}\n\
         level = {{ default = 1, min = 0, max = 2, live = true }}\nf = \"1k\"\n\
         [[generator]]\nname = \"out\"\nbetween = [\"s\", \"n\"]\nshape = \"sine\"\nfrequency = \"f\"\namplitude = 1\n\
         [[switch]]\nname = \"relay\"\nbetween = [\"s\", \"p\"]\nclosed = \"output\"\n\
         [[generator]]\nname = \"spare\"\nbetween = [\"s\", \"n\"]\nshape = \"square\"\nfrequency = 1\namplitude = 1\nwhen = \"f > 0\"\n\
         [symbol]\npins = [{{ name = \"p\", at = [6, 1] }}, {{ name = \"n\", at = [6, 3] }}]\n\
         lines = [[[0, 0], [6, 0]]]\n\
         {instrument}"
    )
}

const GENERATOR_INSTRUMENT: &str = "[instrument]\nkind = \"generator\"\nsource = \"OUT\"\noutput = \"Output\"\ndisplay = [[1, 1], [5, 3]]\n";

#[test]
fn a_generator_instrument_drives_its_source_and_flips_its_output() {
    use simf_components::{Instrument, InstrumentKind};
    let text = bench_generator(GENERATOR_INSTRUMENT);
    let def = ComponentDef::parse(&text, "siggen.toml").unwrap_or_else(|e| panic!("{e}"));
    let instrument = def.instrument.unwrap();
    assert_eq!(
        instrument,
        Instrument {
            kind: InstrumentKind::Generator {
                source: "out".into(),
                output: "output".into(),
            },
            display: [[1.0, 1.0], [5.0, 3.0]],
        }
    );
    assert_eq!(instrument.meter(), None);
}

#[test]
fn generator_instrument_errors() {
    let replace = |old: &str, new: &str| bench_generator(&GENERATOR_INSTRUMENT.replace(old, new));
    let with = |extra: &str| replace("display", &format!("{extra}\ndisplay"));
    let mut cases = vec![
        (
            replace("source = \"OUT\"\n", ""),
            30,
            "[instrument]: a generator needs `source`, the [[generator]] its panel drives".to_string(),
        ),
        (
            replace("OUT", "relay"),
            32,
            "[instrument]: `source` must name a [[generator]] of the component; `relay` is a switch".into(),
        ),
        (
            replace("OUT", "nope"),
            32,
            "[instrument]: `source` must name a [[generator]] of the component; there is no part `nope`".into(),
        ),
        (
            replace("OUT", "spare"),
            32,
            "[instrument]: `source` names `spare`, which has a `when`; the part a generator's panel drives must always be built".into(),
        ),
        (
            replace("output = \"Output\"\n", ""),
            30,
            "[instrument]: a generator needs `output`, the live parameter its OUTPUT key turns on and off".into(),
        ),
        (
            replace("Output", "f"),
            33,
            "[instrument]: `output` must name a live parameter from 0 to 1, which OUTPUT flips; `f` is not live".into(),
        ),
        (
            replace("Output", "level"),
            33,
            "[instrument]: `output` must name a live parameter from 0 to 1, which OUTPUT flips; `level` goes from 0 to 2".into(),
        ),
        (
            replace("Output", "nope"),
            33,
            "[instrument]: `output` must name a live parameter from 0 to 1, which OUTPUT flips; there is no parameter `nope`".into(),
        ),
        (
            with("channels = [\"p\"]"),
            34,
            "[instrument]: `channels` are an oscilloscope's; a generator drives its `source`".into(),
        ),
        (
            replace("\"generator\"", "\"function\""),
            31,
            "[instrument]: `kind` is \"voltmeter\", \"ammeter\", \"oscilloscope\" or \"generator\", not \"function\"".into(),
        ),
    ];
    for (key, value) in [
        ("mode", "\"dc\""),
        ("window", "\"w\""),
        ("plus", "\"p\""),
        ("minus", "\"n\""),
        ("sense", "\"s\""),
    ] {
        cases.push((
            with(&format!("{key} = {value}")),
            34,
            format!("[instrument]: `{key}` is a meter's; a generator drives its `source`"),
        ));
    }
    // A generator's keys on the other kinds.
    for (key, value) in [("source", "\"a\""), ("output", "\"a\"")] {
        cases.push((
            scope(&SCOPE.replace("display", &format!("{key} = {value}\ndisplay"))),
            11,
            format!("[instrument]: `{key}` is a generator's; an oscilloscope shows its `channels`"),
        ));
        cases.push((
            ammeter(&AMMETER.replace("display", &format!("{key} = {value}\ndisplay"))),
            25,
            format!("[instrument]: `{key}` is a generator's; an ammeter reads its `sense`"),
        ));
    }
    for (text, line, needle) in cases {
        let error = ComponentDef::parse(&text, "siggen.toml").unwrap_err();
        let shown = error.to_string();
        assert!(
            shown.contains(&needle),
            "`{shown}` should mention `{needle}`\n--- in ---\n{text}"
        );
        assert_eq!(error.line, line, "{shown}\n--- in ---\n{text}");
    }
}

#[test]
fn a_prefix_starts_the_names_of_new_parts() {
    assert_eq!(demo().prefix, "", "no prefix in the file");
    let text = DEMO.replacen("pins = [", "prefix = \" LED \"\npins = [", 1);
    let def = ComponentDef::parse(&text, "demo.toml").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(def.prefix, "LED");
}

#[test]
fn a_prefix_is_a_letter_then_letters_digits_and_underscores_not_ending_in_a_digit() {
    let header = |prefix: &str| {
        format!("format = 1\n[component]\nname = \"demo\"\nprefix = \"{prefix}\"\npins = [\"a\"]\n")
    };
    for good in ["U", "Uno", "VM", "My_part", "Q2x"] {
        let def = ComponentDef::parse(&header(good), "demo.toml").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(def.prefix, good);
    }
    for bad in ["1U", "_U", "my part", "U2", "L-E-D", "Ü"] {
        fails(&header(bad), 4, "is not a valid prefix");
    }
}
