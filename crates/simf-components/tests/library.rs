//! Finding component files: the lookup order, nested components, and listing.

use std::path::{Path, PathBuf};

use simf_components::{ComponentDef, Library, Origin, PartKind, Shipped};

/// A fresh folder for a test's files.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-components-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A component `name` with pins `p` and `n`, a parameter `value`, and `extra` after.
fn component(name: &str, description: &str, extra: &str) -> String {
    format!(
        "format = 1\n[component]\nname = \"{name}\"\ndescription = \"{description}\"\n\
         pins = [\"p\", \"n\"]\n[parameters]\nvalue = 1\n{extra}"
    )
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}

fn load(library: &Library, name: &str) -> std::sync::Arc<ComponentDef> {
    library
        .load(name)
        .unwrap_or_else(|| panic!("no component `{name}`"))
        .unwrap_or_else(|e| panic!("{e}"))
}

static SHIPPED: &[Shipped] = &[Shipped {
    file: "shared.toml",
    text: "format = 1\n[component]\nname = \"shared\"\ndescription = \"shipped\"\npins = [\"p\", \"n\"]\n",
}];

#[test]
fn the_first_folder_with_the_file_wins_then_the_shipped_library() {
    let dir = folder("order");
    let (first, second) = (dir.join("first"), dir.join("second"));
    for d in [&first, &second] {
        std::fs::create_dir_all(d).unwrap();
        let label = d.file_name().unwrap().to_string_lossy().into_owned();
        write(d, "shared.toml", &component("shared", &label, ""));
    }
    let library = Library::with_shipped(vec![first.clone(), second.clone()], SHIPPED);
    let found = load(&library, "shared");
    assert_eq!(found.description, "first");
    assert_eq!(found.origin, Origin::File(first.join("shared.toml")));
    // Names are not case-sensitive, as in netlists.
    assert_eq!(load(&library, "SHARED").description, found.description);

    std::fs::remove_file(first.join("shared.toml")).unwrap();
    assert_eq!(load(&library, "shared").description, "second");
    std::fs::remove_file(second.join("shared.toml")).unwrap();
    let shipped = load(&library, "shared");
    assert_eq!(shipped.description, "shipped");
    assert_eq!(shipped.origin, Origin::Shipped);
    assert_eq!(shipped.file, "shared.toml (shipped with SimF)");

    assert!(library.load("nothing").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_must_define_the_component_it_is_named_after() {
    let dir = folder("misnamed");
    write(&dir, "foo.toml", &component("bar", "", ""));
    let library = Library::with_shipped(vec![dir.clone()], &[]);
    let error = library.load("foo").unwrap().unwrap_err().to_string();
    let expected = format!(
        "{} line 3: the file defines the component `bar`; name the file `bar.toml` or the component `foo`",
        dir.join("foo.toml").display()
    );
    assert_eq!(error, expected);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_components_are_found_next_to_the_file_that_uses_them() {
    let dir = folder("nested");
    let (netlist, parts) = (dir.join("netlist"), dir.join("parts"));
    for d in [&netlist, &parts] {
        std::fs::create_dir_all(d).unwrap();
    }
    let uses_inner = "[[subcomponent]]\nname = \"x1\"\ncomponent = \"inner\"\n\
                      connect = { p = \"p\", n = \"n\" }\nparameters = { value = \"2 * value\" }\n";
    write(&parts, "outer.toml", &component("outer", "", uses_inner));
    write(
        &parts,
        "inner.toml",
        &component("inner", "next to outer", ""),
    );
    write(
        &netlist,
        "inner.toml",
        &component("inner", "first folder", ""),
    );
    let library = Library::with_shipped(vec![netlist.clone(), parts.clone()], &[]);
    let outer = load(&library, "outer");
    let PartKind::Subcomponent { definition, .. } = &outer.parts[0].kind else {
        panic!("{:?}", outer.parts[0]);
    };
    let inner = definition.as_ref().expect("resolved");
    assert_eq!(inner.description, "next to outer");
    // Without a file next to it, the library's folders are searched as usual.
    std::fs::remove_file(parts.join("inner.toml")).unwrap();
    let outer = load(&library, "outer");
    let PartKind::Subcomponent { definition, .. } = &outer.parts[0].kind else {
        panic!();
    };
    assert_eq!(definition.as_ref().unwrap().description, "first folder");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn subcomponents_are_checked_against_their_definition() {
    let dir = folder("subcomponent-errors");
    write(&dir, "inner.toml", &component("inner", "", ""));
    let library = Library::with_shipped(vec![dir.clone()], &[]);
    let file = dir.join("outer.toml");
    let check = |connect: &str, parameters: &str, line: usize, needle: &str| {
        let part = format!(
            "[[subcomponent]]\nname = \"x1\"\ncomponent = \"inner\"\nconnect = {{ {connect} }}\n{parameters}"
        );
        // Lines 1-7 are the header and the parameters; the part starts on line 8.
        write(&dir, "outer.toml", &component("outer", "", &part));
        let error = library.load("outer").unwrap().unwrap_err().to_string();
        let prefix = format!("{} line {line}: ", file.display());
        assert!(error.starts_with(&prefix), "{error}");
        assert!(
            error.contains(needle),
            "`{error}` should mention `{needle}`"
        );
    };
    check(
        "p = \"p\", zz = \"n\"",
        "",
        11,
        "`zz` is not a pin of `inner` (p, n)",
    );
    check(
        "p = \"p\"",
        "",
        11,
        "[[subcomponent]] `x1` leaves the pin `n` of `inner` unconnected",
    );
    check(
        "p = \"p\", n = \"n\"",
        "parameters = { vv = 1 }\n",
        12,
        "`inner` has no parameter `vv`; its parameters are value",
    );
    write(
        &dir,
        "outer.toml",
        &component(
            "outer",
            "",
            "[[subcomponent]]\nname = \"x1\"\ncomponent = \"nothing\"\nconnect = {}\n",
        ),
    );
    let error = library.load("outer").unwrap().unwrap_err().to_string();
    assert!(
        error.contains("line 10: there is no component `nothing`"),
        "{error}"
    );
    assert!(error.contains("nothing.toml"), "{error}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_component_that_contains_itself_is_an_error() {
    let dir = folder("cycle");
    let uses = |other: &str| {
        format!(
            "[[subcomponent]]\nname = \"x1\"\ncomponent = \"{other}\"\nconnect = {{ p = \"p\", n = \"n\" }}\n"
        )
    };
    write(&dir, "a.toml", &component("a", "", &uses("b")));
    write(&dir, "b.toml", &component("b", "", &uses("A")));
    let library = Library::with_shipped(vec![dir.clone()], &[]);
    let error = library.load("a").unwrap().unwrap_err().to_string();
    assert!(error.contains("`A` contains itself (a, b, A)"), "{error}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn listing_gives_each_component_once_by_name() {
    let dir = folder("list");
    let (first, second) = (dir.join("first"), dir.join("second"));
    for d in [&first, &second] {
        std::fs::create_dir_all(d).unwrap();
    }
    write(&first, "shared.toml", &component("shared", "first", ""));
    write(&first, "beta.toml", &component("beta", "", ""));
    write(&second, "shared.toml", &component("shared", "second", ""));
    write(&second, "alpha.toml", &component("alpha", "", ""));
    // A TOML file that is not a component is not listed, and not an error.
    write(&second, "tolerances.toml", "max_error = 1e-3\n");
    write(
        &second,
        "broken.toml",
        "format = 1\n[component]\nname = \"broken\"\n",
    );
    let library = Library::with_shipped(vec![first.clone(), second.clone()], SHIPPED);
    let (components, errors) = library.list();
    let names: Vec<_> = components
        .iter()
        .map(|c| (c.name.as_str(), c.description.as_str()))
        .collect();
    assert_eq!(names, [("alpha", ""), ("beta", ""), ("shared", "first")]);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0]
            .to_string()
            .contains("missing key `pins` in [component]"),
        "{}",
        errors[0]
    );
    std::fs::remove_dir_all(dir).unwrap();
}
