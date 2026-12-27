//! What is in the models folder, and deleting it.

use std::path::{Path, PathBuf};

use simf_components::{ComponentDef, PartKind};
use simf_netlist::model_text;

use crate::file::{MAX_FILE, known_file};
use crate::{KNOWN, KnownModel};

/// A model in the models folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// The component that uses it.
    pub component: String,
    /// What the parts list calls it.
    pub title: String,
    /// Its component file; none for the model of one of SimF's own components.
    pub component_file: Option<PathBuf>,
    /// The model file. It may be missing.
    pub model: PathBuf,
}

/// What deleting an [`Installed`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deletion {
    /// The files to delete.
    pub files: Vec<PathBuf>,
    /// What else in the folder uses its model file. A part's model file is not among `files`
    /// then; the model of one of SimF's own components is, and these will lack it.
    pub users: Vec<String>,
    /// The components of the folder made with the part, which will not work without it.
    pub made_with: Vec<String>,
}

/// The models in `folder`: SimF's own components' that are there, then the parts made of any
/// other, by name.
pub fn installed(folder: &Path) -> Vec<Installed> {
    let known = KNOWN.iter().filter_map(|k: &KnownModel| {
        let model = folder.join(k.file);
        model.is_file().then(|| Installed {
            component: k.component.into(),
            title: format!("{} model", k.part),
            component_file: None,
            model,
        })
    });
    let mut parts: Vec<Installed> = files(folder)
        .into_iter()
        .filter(|p| is_component(p))
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            let def = ComponentDef::parse(&text, &path.display().to_string()).ok()?;
            let model = def.subcircuit?.file;
            // One the user wrote may name a file elsewhere, which is not the folder's.
            if model.contains(['/', '\\', ':']) || model == ".." {
                return None;
            }
            Some(Installed {
                title: if def.title.is_empty() {
                    def.name.clone()
                } else {
                    def.title
                },
                component: def.name,
                component_file: Some(path),
                model: folder.join(model),
            })
        })
        .collect();
    parts.sort_by_key(|p| p.component.to_ascii_lowercase());
    known.chain(parts).collect()
}

/// What deleting `what` from `folder` would do. A model file that something else may use
/// stays.
pub fn deletion(what: &Installed, folder: &Path) -> Deletion {
    let name = what.model.file_name().unwrap_or_default().to_string_lossy();
    let mut users = Vec::new();
    let mut made_with = Vec::new();
    for path in files(folder) {
        let same = |other: &Path| {
            let lower = |p: &Path| p.to_string_lossy().to_lowercase();
            lower(other) == lower(&path)
        };
        if same(&what.model) || what.component_file.as_deref().is_some_and(same) {
            continue;
        }
        if what.component_file.is_some()
            && is_component(&path)
            && let Some(name) = component_made_with(&path, &what.component)
        {
            made_with.push(name);
        }
        if mentions(&path, &name.to_lowercase()) {
            let own = if is_component(&path) {
                path.file_stem()
            } else {
                path.file_name()
            };
            users.push(own.unwrap_or_default().to_string_lossy().into_owned());
        }
    }
    let mut files = Vec::new();
    if let Some(part) = &what.component_file {
        files.push(part.clone());
        users.extend(known_file(&name).map(|k| k.component.to_string()));
    }
    if (what.component_file.is_none() || users.is_empty()) && what.model.is_file() {
        files.push(what.model.clone());
    }
    Deletion {
        files,
        users,
        made_with,
    }
}

/// The name of the component in the file `path`, if `part` is a subcomponent of it.
fn component_made_with(path: &Path, part: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let def = ComponentDef::parse(&text, &path.display().to_string()).ok()?;
    def.parts
        .iter()
        .any(|p| {
            matches!(&p.kind, PartKind::Subcomponent { component, .. }
                if component.eq_ignore_ascii_case(part))
        })
        .then_some(def.name)
}

/// Deletes `files`. One that is not there any more is no error.
pub fn delete(files: &[PathBuf]) -> Result<(), String> {
    for path in files {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("cannot delete `{}`: {e}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether the file `path` names the file `name` (lowercased) outside a SPICE comment, or
/// cannot be read to know.
fn mentions(path: &Path, name: &str) -> bool {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_FILE) {
        return false;
    }
    std::fs::read(path).map_or(true, |bytes| {
        model_text(&bytes)
            .lines()
            .any(|l| !l.trim_start().starts_with('*') && l.to_lowercase().contains(name))
    })
}

fn is_component(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
}

/// The files of `folder`, by name.
fn files(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten();
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files
}
