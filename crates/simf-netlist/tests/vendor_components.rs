//! Component files that are a vendor's subcircuit (`[subcircuit]`), read from the vendor's
//! file. The files here are SimF's own, written like a vendor's. The independent reference is
//! the same circuit written by hand with `.include` and an `X` line of the subcircuit.

use std::path::{Path, PathBuf};

use simf_netlist::{Netlist, ParseOptions, Simulation, parse_with, simulate};

fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-vendor-parts-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}

fn read(dir: &Path, text: &str, libraries: &[PathBuf]) -> Result<Netlist, String> {
    let options = ParseOptions {
        libraries: libraries.to_vec(),
        ..ParseOptions::default()
    };
    parse_with(text, dir, &options).map_err(|e| e.to_string())
}

fn run(netlist: &Netlist) -> Simulation {
    simulate(netlist).unwrap_or_else(|e| panic!("{e}"))
}

/// An amplifier in a vendor's style: a transistor pair, a model of the file and one of the
/// subcircuit of the same name, a parameter of the file, a formula, a nested subcircuit, and
/// names (`n1`, `R1`, `QX`, `gain`) that the circuits below use too.
const AMP: &str = "* AMP: an original test model
.param gain=200
.model QX NPN(BF=150 CJE=2p TF=0.3n)
.model DX D(IS=1e-14 RS=5)
.subckt FOLLOW a b com
E1 b com VALUE={V(a,com)*gain/200}
.ends FOLLOW
* in+ in- vcc vee out
.subckt AMP 1 2 3 4 5
.model DX D(IS=2e-15 N=1.2)
Q1 c1 1 e QX
Q2 n1 2 e QX
R1 3 c1 5k
R2 3 n1 5k
R3 e 4 10k
C1 c1 n1 3p
D1 n1 3 DX
D2 4 5 DX
G1 0 o c1 n1 {gain/1e4}
R4 o 0 {gain*50}
X1 o 5 0 FOLLOW
.ends AMP
";

const AMP_TOML: &str = r#"format = 1
[component]
name = "amp"
pins = ["out", "inp", "inn", "vcc", "vee"]
[subcircuit]
file = "AMP.LIB"
name = "amp"
pins = ["inp", "inn", "vcc", "vee", "out"]
"#;

/// The circuit round the amplifier, whose line is `x`; it has a node, a resistor, a model and
/// a parameter of the names the model's file uses.
fn circuit(include: &str, x: &str) -> String {
    format!(
        "t
{include}
.param gain=3
.model QX NPN(BF=20)
VCC vcc 0 10
VEE vee 0 -10
VIN in 0 DC 0 AC 1 SIN(0 1m 100k)
R1 in n1 {{gain*100}}
RF out inn 9k
RG inn 0 1k
Q9 vcc n1 q9 QX
R9 q9 vee 10k
{x}
RL out 0 2k
.op
.ac dec 5 1k 100Meg
.tran 0.1u 20u
"
    )
}

/// The circuit by hand: the model's file with its global names changed, since `.include` puts
/// them beside the circuit's.
fn by_hand(dir: &Path) -> Simulation {
    write(
        dir,
        "AMP_ALONE.LIB",
        &AMP.replace("gain", "again").replace("QX", "QY"),
    );
    run(&read(
        dir,
        &circuit(".include AMP_ALONE.LIB", "X1 n1 inn vcc vee out AMP"),
        &[],
    )
    .unwrap())
}

#[test]
fn it_gives_the_results_of_the_same_subcircuit_bit_for_bit() {
    let dir = folder("same");
    write(&dir, "AMP.LIB", AMP);
    write(&dir, "amp.toml", AMP_TOML);
    let with = run(&read(&dir, &circuit("", "X1 out n1 inn vcc vee amp"), &[]).unwrap());
    let hand = by_hand(&dir);
    let (with, hand) = (&with.runs[0].datasets, &hand.runs[0].datasets);
    assert_eq!(with.len(), 3);
    for (a, b) in with.iter().zip(hand) {
        assert_eq!(a.signals.len(), b.signals.len());
        for (a, b) in a.signals.iter().zip(&b.signals) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.values, b.values, "{}", a.name);
        }
    }
    // And the amplifier amplifies: the feedback sets a gain near 10.
    let gain = with[1].signal("V(out)").unwrap().values[0];
    assert!((8.0..10.0).contains(&gain), "{gain}");
}

#[test]
fn two_instances_and_a_component_round_one_work() {
    let dir = folder("two");
    write(&dir, "AMP.LIB", AMP);
    write(&dir, "amp.toml", AMP_TOML);
    write(
        &dir,
        "buffer.toml",
        r#"format = 1
[component]
name = "buffer"
pins = ["a", "y", "p", "m"]
[[subcomponent]]
name = "u"
component = "amp"
connect = { out = "y", inp = "a", inn = "y", vcc = "p", vee = "m" }
"#,
    );
    let netlist = read(
        &dir,
        "t
VCC vcc 0 10
VEE vee 0 -10
V1 a 0 0.5
V2 b 0 -0.25
X1 a ya vcc vee buffer
X2 yb b yb vcc vee amp
.step param unused list 1 2
.op
",
        &[],
    )
    .unwrap();
    let results = run(&netlist);
    assert_eq!(results.runs.len(), 2);
    for one in &results.runs {
        let at = |s: &str| one.datasets[0].signal(s).unwrap().values[0];
        assert!((at("V(ya)") - 0.5).abs() < 0.02, "{}", at("V(ya)"));
        assert!((at("V(yb)") + 0.25).abs() < 0.02, "{}", at("V(yb)"));
        // The model's own nodes, under the instance's path.
        at("V(x1:u:n1)");
        at("V(x2:n1)");
    }
}

#[test]
fn the_current_into_a_pin_is_measured() {
    let dir = folder("pin");
    write(
        &dir,
        "r.lib",
        ".subckt HALF a b\nR1 a m 1k\nR2 m b 1k\n.ends\n",
    );
    write(
        &dir,
        "half.toml",
        "format = 1\n[component]\nname = \"half\"\npins = [\"p\", \"n\", \"nc\"]\n[subcircuit]\nfile = \"r.lib\"\nname = \"HALF\"\npins = [\"p\", \"n\"]\n",
    );
    let options = ParseOptions {
        pin_currents: vec!["x1.p".into()],
        ..ParseOptions::default()
    };
    // `nc`, a pin the vendor's circuit does not use, may be left on a node of its own.
    let text = "t\nV1 a 0 10\nX1 a 0 free half\n.op\n";
    let results = run(&parse_with(text, &dir, &options).unwrap());
    let i = results.runs[0].datasets[0]
        .signal("I(X1:p)")
        .unwrap()
        .values[0];
    assert!((i - 5e-3).abs() < 1e-12, "{i}");
}

#[test]
fn the_file_is_looked_for_beside_the_component_then_the_circuit_then_the_libraries() {
    let (near, main, first, last) = (
        folder("near"),
        folder("main"),
        folder("first"),
        folder("last"),
    );
    let half = |ohms: &str| format!(".subckt HALF a b\nR1 a b {ohms}\n.ends\n");
    let toml = "format = 1\n[component]\nname = \"half\"\npins = [\"a\", \"b\"]\n[subcircuit]\nfile = \"r.lib\"\nname = \"HALF\"\npins = [\"a\", \"b\"]\n";
    write(&near, "half.toml", toml);
    let libraries = [first.clone(), near.clone(), last.clone()];
    let current = || {
        let netlist = read(&main, "t\nV1 a 0 1\nX1 a 0 half\n.op\n", &libraries)?;
        Ok::<f64, String>(
            run(&netlist).runs[0].datasets[0]
                .signal("I(X1:R1)")
                .unwrap()
                .values[0],
        )
    };
    let missing = current().unwrap_err();
    // At the part that needs it, not in its component file.
    assert!(
        missing.starts_with("line 3: cannot find the model file `r.lib` (looked for "),
        "{missing}"
    );
    for place in [&near, &main, &first, &last] {
        assert!(
            missing.contains(&place.join("r.lib").display().to_string()),
            "{missing}"
        );
    }
    assert!(
        missing.contains("SimF does not ship the models of component vendors"),
        "{missing}"
    );
    // Each folder added wins over those added before it.
    for (dir, ohms, amperes) in [
        (&last, "8", 0.125),
        (&first, "4", 0.25),
        (&main, "2", 0.5),
        (&near, "1", 1.0),
    ] {
        write(dir, "r.lib", &half(ohms));
        assert_eq!(current(), Ok(amperes));
    }
}

/// The error of a circuit using the component `part` over the vendor's file `lib`.
fn error(test: &str, lib: &str, name: &str, pins: &str) -> String {
    let dir = folder(test);
    write(&dir, "v.lib", lib);
    write(
        &dir,
        "part.toml",
        &format!(
            "format = 1\n[component]\nname = \"part\"\npins = [\"a\", \"b\"]\n[subcircuit]\nfile = \"v.lib\"\nname = \"{name}\"\npins = [{pins}]\n"
        ),
    );
    let message = read(&dir, "t\nV1 a 0 1\nX1 a 0 part\n.op\n", &[]).unwrap_err();
    message.replace(
        &format!("{}{}", dir.display(), std::path::MAIN_SEPARATOR),
        "",
    )
}

const BOTH: &str = r#""a", "b""#;

#[test]
fn mistakes_name_the_file_and_the_line() {
    let two = ".subckt ONE a b\nR1 a b 1\n.ends\n.subckt TWO a b c\nR1 a b 1\n.ends\n";
    assert_eq!(
        error("no-name", two, "THREE", BOTH),
        "part.toml line 7: `v.lib` has no `.subckt THREE`; it has ONE, TWO"
    );
    assert_eq!(
        error("no-subckt", ".model D D\n", "THREE", BOTH),
        "part.toml line 7: `v.lib` has no `.subckt THREE`; it has none"
    );
    assert_eq!(
        error("count", two, "TWO", BOTH),
        "part.toml line 8: `.subckt TWO` has 3 nodes (a b c) but `pins` names 2"
    );
    let one = ".subckt ONE a\nR1 a 0 1\n.ends\n";
    assert_eq!(
        error("count-less", one, "ONE", BOTH),
        "part.toml line 8: `.subckt ONE` has 1 nodes (a) but `pins` names 2"
    );
    // A mistake in the vendor's file is reported there.
    assert_eq!(
        error(
            "inside",
            ".subckt ONE a b\nR1 a b 1\nR2 a b\n.ends\n",
            "ONE",
            BOTH
        ),
        "v.lib line 3: too few fields; expected `Rname n+ n- value`"
    );
    assert_eq!(
        error("unclosed", ".subckt ONE a b\nR1 a b 1\n", "ONE", BOTH),
        "v.lib line 1: `.subckt ONE` has no `.ends`"
    );
    assert_eq!(
        error(
            "bad-model",
            ".model QX NPN(BF=0)\n.subckt ONE a b\nQ1 a a b QX\n.ends\n",
            "ONE",
            BOTH
        ),
        "v.lib line 1: the model `QX`: BF must be positive, got 0"
    );
    assert_eq!(
        error(
            "global",
            ".global vdd\n.subckt ONE a b\nR1 a b 1\n.ends\n",
            "ONE",
            BOTH
        ),
        "v.lib line 1: `.global` is not supported yet"
    );
    // The vendor's file uses its own subcircuits only, never a component of the same name.
    assert_eq!(
        error("own", ".subckt ONE a b\nX1 a b part\n.ends\n", "ONE", BOTH),
        "v.lib line 2: there is no `.subckt part` in `v.lib`"
    );
}

#[test]
fn only_what_the_subcircuit_uses_must_be_readable() {
    // A vendor's file holds many parts, some with models SimF does not read, and may hold a
    // test circuit: none of it touches a part that does not use it.
    let dir = folder("unused");
    write(
        &dir,
        "v.lib",
        ".model M1 VDMOS(Rg=3)
.subckt OTHER d g s
M1 d g s s M1
.ends
Vtest q 0 5
.tran 1u 1m
.subckt ONE a b
R1 a b 2
.ends
",
    );
    write(
        &dir,
        "part.toml",
        "format = 1\n[component]\nname = \"part\"\npins = [\"a\", \"b\"]\n[subcircuit]\nfile = \"v.lib\"\nname = \"ONE\"\npins = [\"a\", \"b\"]\n",
    );
    let netlist = read(&dir, "t\nV1 a 0 1\nX1 a 0 part\n.op\n", &[]).unwrap();
    let results = run(&netlist);
    assert_eq!(results.runs[0].datasets.len(), 1);
    assert!(results.runs[0].datasets[0].signal("V(q)").is_none());
    // One that uses such a model is refused, naming it.
    let used = error(
        "used",
        ".model M1 VDMOS(Rg=3)\n.subckt ONE a b\nM1 a a b b M1\n.ends\n",
        "ONE",
        BOTH,
    );
    assert_eq!(used, "v.lib line 1: `vdmos` models are not supported yet");
}

#[test]
fn a_model_the_file_lacks_is_never_the_circuits() {
    let dir = folder("lacks");
    write(
        &dir,
        "v.lib",
        ".subckt ONE a b\nD1 a b DX\n.ends\n.subckt DEF a b\nD1 a b D\n.ends\n",
    );
    for (file, name) in [("one.toml", "ONE"), ("def.toml", "DEF")] {
        let own = file.trim_end_matches(".toml");
        write(
            &dir,
            file,
            &format!(
                "format = 1\n[component]\nname = \"{own}\"\npins = [\"a\", \"b\"]\n[subcircuit]\nfile = \"v.lib\"\nname = \"{name}\"\npins = [\"a\", \"b\"]\n"
            ),
        );
    }
    let missing = read(
        &dir,
        "t\n.model DX D(IS=1)\nV1 a 0 0.5\nX1 a 0 one\n.op\n",
        &[],
    )
    .unwrap_err();
    assert!(
        missing.ends_with(
            "one.toml line 7: `.subckt ONE` uses the model `dx`, which `v.lib` does not have"
        ),
        "{missing}"
    );
    // `D` without a `.model` is SPICE's default diode, IS = 1e-14 A, whatever the circuit
    // calls `D`.
    let n = read(
        &dir,
        "t\n.model D D(IS=1)\nV1 a 0 0.5\nX1 a 0 def\n.op\n",
        &[],
    )
    .unwrap();
    let i = run(&n).runs[0].datasets[0]
        .signal("I(X1:D1)")
        .unwrap()
        .values[0];
    let vt = 1.380649e-23 * 300.15 / 1.602176634e-19;
    let expected = 1e-14 * ((0.5f64 / vt).exp() - 1.0);
    assert!((i / expected - 1.0).abs() < 1e-3, "{i} {expected}");
}

#[test]
fn a_component_with_a_missing_model_harms_only_the_circuit_that_uses_it() {
    let dir = folder("missing");
    write(&dir, "amp.toml", AMP_TOML);
    assert!(read(&dir, "t\nV1 a 0 1\nR1 a 0 1\n.op\n", &[]).is_ok());
    assert!(read(&dir, "t\nX1 a a a a 0 amp\n.op\n", &[]).is_err());
}

/// Every kind of model SimF reads can be in a vendor's file, inside a subcircuit or global,
/// and a wrong value in one is told at its line.
#[test]
fn a_vendor_file_may_have_switch_and_resistor_models() {
    let dir = folder("kinds");
    let lib = |ron: &str| {
        format!(
            "* models
.subckt SWITCHES a k
S1 a m c 0 SV
S2 m n c 0 SS
W1 n o VS SC
W2 o p VS SI
R1 p k RM 100
VC c 0 5
RC c s 5
VS s 0 0
.model SV VSWITCH(RON={ron} ROFF=1e9 VON=2 VOFF=1)
.model SC CSW(RON=30 ROFF=1e9 IT=0.5 IH=0)
.ends
.model SS SW(RON=20 ROFF=1e9 VT=2 VH=0)
.model SI ISWITCH(RON=40 ROFF=1e9 ION=0.5 IOFF=0)
.model RM RES(R=2)
"
        )
    };
    write(
        &dir,
        "sw.toml",
        "format = 1
[component]
name = \"sw\"
pins = [\"a\", \"b\"]
[subcircuit]
file = \"sw.lib\"
name = \"SWITCHES\"
pins = [\"a\", \"b\"]
",
    );
    write(&dir, "sw.lib", &lib("10"));
    let circuit = "t\nV1 a 0 3\nX1 a 0 sw\n.op\n";
    let n = read(&dir, circuit, &[]).unwrap();
    // 3 V over 10 + 20 + 30 + 40 ohm of closed switches and twice 100 ohm.
    let i = run(&n).runs[0].datasets[0]
        .signal("I(X1:R1)")
        .unwrap()
        .values[0];
    assert!((i - 0.01).abs() < 1e-9, "{i}");

    write(&dir, "sw.lib", &lib("0"));
    let e = read(&dir, circuit, &[]).unwrap_err();
    assert!(e.starts_with("sw.lib line 11: the model `SV`: "), "{e}");
}

/// The shipped op amps with TI's models, which the user downloads: skipped without them.
fn vendor_folder(file: &str) -> Option<PathBuf> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/third-party");
    if folder.join(file).is_file() {
        return Some(folder);
    }
    eprintln!("skipped: {file} is not in library/third-party");
    None
}

#[test]
fn the_shipped_op_amps_follow_and_amplify() {
    for (part, file, subckt) in [
        ("ua741", "UA741.301", "UA741"),
        ("lm358", "lmx58b_lm2904b.lib", "LMX58B_LM2904B"),
    ] {
        let Some(library) = vendor_folder(file) else {
            continue;
        };
        let dir = folder(part);
        let circuit = |include: &str, name: &str| {
            format!(
                "t
{include}
VCC vcc 0 15
VEE vee 0 -15
V1 a 0 SIN(1 0.5 1k) AC 1
X1 a f vcc vee f {name}
X2 a n vcc vee g {name}
RF g n 9k
RG n 0 1k
.op
.ac dec 5 10 1meg
.tran 1u 1m
"
            )
        };
        let run_it = |include: &str, name: &str| {
            let n = read(
                &dir,
                &circuit(include, name),
                std::slice::from_ref(&library),
            )
            .unwrap();
            run(&n).runs[0].datasets.clone()
        };
        let got = run_it("", part);
        let at = |s: &str| got[0].signal(s).unwrap().values[0];
        // 1 V followed, and 1 + 9k/1k = 10 times it, but for offsets of a few mV.
        assert!((at("V(f)") - 1.0).abs() < 5e-3, "{part}: {}", at("V(f)"));
        assert!((at("V(g)") - 10.0).abs() < 50e-3, "{part}: {}", at("V(g)"));
        let hand = run_it(&format!(".include {file}"), subckt);
        assert_eq!((got.len(), hand.len()), (3, 3), "{part}");
        for (got, hand) in got.iter().zip(&hand) {
            assert_eq!(got.signals.len(), hand.signals.len(), "{part}");
            for (a, b) in got.signals.iter().zip(&hand.signals) {
                assert_eq!((&a.name, &a.values), (&b.name, &b.values), "{part}");
            }
        }
    }
}

#[test]
fn without_the_model_a_shipped_op_amp_says_what_to_do() {
    let e = read(&folder("shipped"), "t\nX1 a a b c d ua741\n.op\n", &[]).unwrap_err();
    assert!(
        e.starts_with("line 2: cannot find the model file `UA741.301`"),
        "{e}"
    );
}
