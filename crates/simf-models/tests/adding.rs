//! Adding a downloaded model: the files written, and a circuit that uses them.

use std::path::{Path, PathBuf};

use simf_components::Library;
use simf_models::{
    KNOWN, ModelFile, Problem, add, add_known, delete, deletion, installed, known_component, open,
    open_bytes, pin_names, suggest_name,
};
use simf_netlist::{ParseOptions, parse_with, simulate};

/// An empty folder for a test, not made yet.
fn folder(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn model(name: &str, text: &str, folder: &Path) -> ModelFile {
    open_bytes(name, text.into(), folder).unwrap().remove(0)
}

const AMP: &str = "* ten times
.subckt AMP-10 IN+ IN- 3
E1 3 0 IN+ IN- {gain}
R1 IN+ IN- 1meg
.param gain=10
.ends
";

#[test]
fn an_added_model_is_a_component_that_runs() {
    let dir = folder("runs");
    let amp = model("amp.lib", AMP, &dir);
    let subcircuit = &amp.subcircuits.as_ref().unwrap()[0];
    let name = suggest_name(&amp.name, subcircuit, &dir);
    assert_eq!(name, "amp_10");
    let added = add(&amp, "amp-10", &name, &dir, false).unwrap();
    assert_eq!(added.component, "amp_10");
    assert_eq!(
        added.written,
        [dir.join("amp.lib"), dir.join("amp_10.toml")]
    );
    assert_eq!(std::fs::read(dir.join("amp.lib")).unwrap(), AMP.as_bytes());

    let (components, errors) = Library::with_shipped(vec![dir.clone()], &[]).list();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(components[0].title, "AMP-10");
    assert_eq!(components[0].pins, ["INp", "INn", "p3"]);

    let options = ParseOptions {
        libraries: vec![dir.clone()],
        ..ParseOptions::default()
    };
    let netlist = parse_with(
        "t\nV1 a 0 0.25\nX1 a 0 out amp_10\nRL out 0 1k\n.op\n",
        Path::new("."),
        &options,
    )
    .unwrap();
    let run = simulate(&netlist).unwrap();
    let out = run.runs[0].datasets[0].signal("V(out)").unwrap().values[0];
    assert!((out - 2.5).abs() < 1e-9, "{out}");

    // Again: nothing to write, and the same name.
    assert_eq!(suggest_name(&amp.name, subcircuit, &dir), "amp_10");
    assert!(
        add(&amp, "AMP-10", &name, &dir, false)
            .unwrap()
            .written
            .is_empty()
    );
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(left.len(), 2, "{left:?}");
}

#[test]
fn a_file_with_other_contents_is_replaced_only_when_told() {
    let dir = folder("replace");
    add(&model("amp.lib", AMP, &dir), "AMP-10", "amp", &dir, false).unwrap();
    let newer = AMP.replace("gain=10", "gain=20");
    let newer = model("amp.lib", &newer, &dir);
    // Under another name, too: the first component would get the other model.
    for name in ["amp", "amp20"] {
        assert_eq!(
            add(&newer, "AMP-10", name, &dir, false),
            Err(Problem::Exists(vec![dir.join("amp.lib")]))
        );
    }
    assert_eq!(std::fs::read(dir.join("amp.lib")).unwrap(), AMP.as_bytes());
    assert!(!dir.join("amp20.toml").exists());
    let added = add(&newer, "AMP-10", "amp", &dir, true).unwrap();
    assert_eq!(added.written, [dir.join("amp.lib")]);
    assert_eq!(std::fs::read(dir.join("amp.lib")).unwrap(), newer.bytes);

    // A component file the user edited is not lost either.
    std::fs::write(dir.join("amp.toml"), "# mine").unwrap();
    assert_eq!(
        add(&newer, "AMP-10", "amp", &dir, false),
        Err(Problem::Exists(vec![dir.join("amp.toml")]))
    );
    let subcircuit = &newer.subcircuits.as_ref().unwrap()[0];
    std::fs::write(dir.join("amp_10.toml"), "# mine too").unwrap();
    assert_eq!(suggest_name("amp.lib", subcircuit, &dir), "amp_10_2");
}

/// What SimF would refuse in a circuit is refused before anything is written.
#[test]
fn a_model_that_would_not_run_is_not_added() {
    let dir = folder("refused");
    let refusal = |text: &str, name: &str| {
        let m = model("m.lib", text, &dir);
        let e = add(&m, "A", name, &dir, false).unwrap_err();
        assert!(!dir.exists(), "{e}");
        e
    };
    let laplace = ".subckt A 1 2\nE1 2 0 LAPLACE {V(1)} = {1/(1+s)}\nR1 1 0 1\n.ends\n";
    match refusal(laplace, "a") {
        Problem::Unusable(e) => assert!(e.starts_with("m.lib line 2: "), "{e}"),
        other => panic!("{other:?}"),
    }
    match refusal(".subckt A 1 2\nD1 1 2 DX\n.ends\n", "a") {
        Problem::Unusable(e) => assert!(e.contains("dx"), "{e}"),
        other => panic!("{other:?}"),
    }
    // A model of the wrong kind, which only building the circuit tells.
    match refusal(
        ".subckt A 1 2\nQ1 1 2 0 DX\n.model DX D(IS=1f)\n.ends\n",
        "a",
    ) {
        Problem::Unusable(e) => assert!(e.starts_with("`m.lib`: "), "{e}"),
        other => panic!("{other:?}"),
    }
    let good = ".subckt A 1 2\nR1 1 2 1k\n.ends\n";
    for name in ["", "a b", "../a", "a.b", "nul", "UA741", "led"] {
        match refusal(good, name) {
            Problem::Name(_) => {}
            other => panic!("{name}: {other:?}"),
        }
    }
    match add(&model("m.lib", good, &dir), "B", "b", &dir, false) {
        Err(Problem::Unusable(e)) => assert_eq!(e, "`m.lib` has no `.subckt B`"),
        other => panic!("{other:?}"),
    }
}

/// Pins that are only numbers get the names of the drawing above them, in the component too:
/// the output is where the drawing says.
#[test]
fn numbers_get_the_names_of_the_drawing() {
    let dir = folder("drawing");
    let text = "* connections: non-inverting input
*              | inverting input
*              | | output
*              | | |
.subckt AMP    1 2 28
E1 28 0 1 2 10
R1 1 2 1meg
.ends
";
    let amp = model("amp.lib", text, &dir);
    add(&amp, "AMP", "amp", &dir, false).unwrap();
    let (components, errors) = Library::with_shipped(vec![dir.clone()], &[]).list();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(components[0].pins, ["inp", "inn", "out"]);
    let file = std::fs::read_to_string(dir.join("amp.toml")).unwrap();
    assert!(
        file.contains("# In the model, inp is 1, inn is 2, out is 28."),
        "{file}"
    );
}

#[test]
fn what_is_deleted_leaves_what_others_use() {
    let dir = folder("deleted");
    assert_eq!(installed(&dir), []);
    let two = "* two.lib\n.subckt A 1 2\nR1 1 2 1\n.ends\n.subckt B 1 2\nR1 1 2 1\n.ends\n";
    let two = model("Two.lib", two, &dir);
    add(&two, "A", "a", &dir, false).unwrap();
    add(&two, "B", "b", &dir, false).unwrap();
    // One that includes the first (Linux tells capitals apart in the names of files), and files
    // that are not a model's.
    let two = if cfg!(target_os = "linux") {
        "Two.lib"
    } else {
        "two.lib"
    };
    let third = format!(".include {two}\n.subckt C 1 2\nX1 1 2 A\n.ends\n");
    add(&model("third.lib", &third, &dir), "C", "c", &dir, false).unwrap();
    std::fs::write(dir.join("notes.txt"), "mine").unwrap();
    std::fs::write(
        dir.join("mine.toml"),
        "format = 1\n[component]\nname = \"mine\"\npins = [\"a\", \"b\"]\n[subcircuit]\nfile = \"../two.lib\"\nname = \"A\"\npins = [\"a\", \"b\"]\n",
    )
    .unwrap();
    // A component made with the part `B`.
    std::fs::write(
        dir.join("made.toml"),
        "format = 1\n[component]\nname = \"made\"\npins = [\"a\", \"b\"]\n[[subcomponent]]\nname = \"x\"\ncomponent = \"B\"\nconnect = { p1 = \"a\", p2 = \"b\" }\n",
    )
    .unwrap();
    let all = installed(&dir);
    let names: Vec<&str> = all.iter().map(|i| i.component.as_str()).collect();
    assert_eq!(names, ["a", "b", "c"], "not one of a file elsewhere");
    assert_eq!(deletion(&all[1], &dir).made_with, ["made"]);
    assert!(deletion(&all[0], &dir).made_with.is_empty());
    std::fs::remove_file(dir.join("made.toml")).unwrap();

    let a = deletion(&all[0], &dir);
    assert_eq!(a.files, [dir.join("a.toml")]);
    assert_eq!(a.users, ["b", "mine", "third.lib"]);
    let c = deletion(&all[2], &dir);
    assert_eq!(c.files, [dir.join("c.toml"), dir.join("third.lib")]);
    assert!(c.users.is_empty());
    delete(&c.files).unwrap();
    std::fs::remove_file(dir.join("mine.toml")).unwrap();
    delete(&deletion(&all[1], &dir).files).unwrap();
    assert!(dir.join("Two.lib").is_file());
    delete(&deletion(&all[0], &dir).files).unwrap();
    // Again: it is gone already.
    delete(&a.files).unwrap();
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["notes.txt"]);
}

/// A part made of a known model's file leaves the file to SimF's own part.
#[test]
fn a_known_model_is_deleted_as_such() {
    let dir = folder("known-deleted");
    let text = ".subckt UA741 1 2 3 4 5\nE1 5 0 1 2 1e5\nR1 1 2 1meg\nR3 3 4 1meg\n.ends\n";
    let stand_in = model("UA741.301", text, &dir);
    add(&stand_in, "UA741", "mine", &dir, false).unwrap();
    let all = installed(&dir);
    assert_eq!(all.len(), 2);
    assert_eq!(
        (all[0].component.as_str(), &all[0].component_file),
        ("ua741", &None)
    );
    let part = deletion(&all[1], &dir);
    assert_eq!(part.files, [dir.join("mine.toml")]);
    assert_eq!(part.users, ["ua741"]);
    let known = deletion(&all[0], &dir);
    assert_eq!(known.files, [dir.join("UA741.301")]);
    assert_eq!(known.users, ["mine"]);
}

#[test]
fn pins_get_names_a_component_can_have() {
    let names = |nodes: &[&str]| {
        let nodes: Vec<String> = nodes.iter().map(ToString::to_string).collect();
        pin_names(&nodes)
    };
    assert_eq!(names(&["IN+", "in-", "VCC"]), ["INp", "inn", "VCC"]);
    assert_eq!(names(&["1", "2", "p1"]), ["p1", "p2", "p1_2"]);
    assert_eq!(names(&["a.b", "A_B", "+", "é"]), ["a_b", "A_B_2", "p", "_"]);
}

/// Every known model is of a component SimF has, which names the same file.
#[test]
fn the_known_models_are_the_shipped_components() {
    let (components, _) = Library::new(Vec::new()).list();
    let mut needed: Vec<(&str, &str)> = components
        .iter()
        .filter_map(|c| Some((c.name.as_str(), c.subcircuit.as_ref()?.file.as_str())))
        .collect();
    needed.sort_unstable();
    let known: Vec<(&str, &str)> = KNOWN.iter().map(|k| (k.component, k.file)).collect();
    assert_eq!(known, needed);
    for k in KNOWN {
        assert!(k.link.starts_with("https://"), "{}", k.part);
        assert_eq!(k.sha256.len(), 64);
    }
}

/// A file that has a known model's name must also have its subcircuit.
#[test]
fn a_known_model_must_be_what_its_component_needs() {
    let dir = folder("known");
    let known = known_component("UA741").unwrap();
    let wrong = model("ua741.301", AMP, &dir);
    match add_known(&wrong, known, &dir, false) {
        Err(Problem::Unusable(e)) => assert!(e.contains("no `.subckt UA741`"), "{e}"),
        other => panic!("{other:?}"),
    }
    assert!(!dir.exists());
    let stand_in =
        "* ours\n.subckt UA741 1 2 3 4 5\nE1 5 0 1 2 1e5\nR1 1 2 1meg\nR3 3 4 1meg\n.ends\n";
    let stand_in = model("ua741.301", stand_in, &dir);
    let added = add_known(&stand_in, known, &dir, false).unwrap();
    assert_eq!(added.written, [dir.join("UA741.301")]);
}

/// With the files in `library/third-party`, which the user downloaded: they are the versions
/// SimF was tested with, and are added byte for byte.
#[test]
fn the_vendors_files_are_the_versions_tested() {
    let third_party = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/third-party");
    for known in KNOWN {
        let path = third_party.join(known.file);
        if !path.is_file() {
            eprintln!("skipped: {} is not in library/third-party", known.file);
            continue;
        }
        let dir = folder(known.component);
        let model = open(&path, &dir).unwrap().remove(0);
        assert!(model.is_tested(), "{}", known.file);
        if known.component == "ua741" {
            // As SimF's own part names them, from its datasheet.
            let pins = &model.subcircuits.as_ref().unwrap()[0].pins;
            assert_eq!(pins, &["inp", "inn", "vcc", "vee", "out"]);
        }
        add_known(&model, known, &dir, false).unwrap();
        assert_eq!(
            std::fs::read(dir.join(known.file)).unwrap(),
            std::fs::read(&path).unwrap()
        );
    }
}
