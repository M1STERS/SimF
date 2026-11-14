//! The components shipped with SimF: every file of `library/components` is built into
//! the program, and loads.

use std::path::{Path, PathBuf};

use simf_components::{Library, Origin, SHIPPED};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/components")
}

#[test]
fn every_file_of_the_library_folder_is_built_in() {
    let mut files: Vec<String> = std::fs::read_dir(folder())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".toml"))
        .collect();
    files.sort();
    let mut shipped: Vec<&str> = SHIPPED.iter().map(|s| s.file).collect();
    shipped.sort_unstable();
    assert_eq!(
        shipped, files,
        "list every file of library/components in SHIPPED"
    );
    for file in SHIPPED {
        let text = std::fs::read_to_string(folder().join(file.file)).unwrap();
        assert_eq!(file.text, text, "{} is built in as it is", file.file);
    }
}

#[test]
fn every_shipped_component_loads_and_describes_itself() {
    let (components, errors) = Library::new(Vec::new()).list();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(components.len(), SHIPPED.len());
    for component in &components {
        assert_eq!(component.origin, Origin::Shipped);
        assert!(!component.description.is_empty(), "{}", component.name);
        for parameter in &component.parameters {
            assert!(
                parameter.description.is_some(),
                "{}: `{}` has no description",
                component.name,
                parameter.name
            );
        }
    }
}
