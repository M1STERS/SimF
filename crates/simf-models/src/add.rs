//! Putting a checked model in the models folder, and the component file that places it.

use std::fmt;
use std::path::{Path, PathBuf};

use simf_components::{ComponentDef, Library};
use simf_netlist::check_model_component;

use crate::file::is_device;
use crate::{KnownModel, ModelFile, Subcircuit};

/// The category of the parts list for components that [`add`] writes.
const CATEGORY: &str = "Added models";

/// What was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// The component to place.
    pub component: String,
    /// The files written: none if they were all there already.
    pub written: Vec<PathBuf>,
}

/// Why a model was not added. Nothing was written, except for [`Problem::Write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// SimF cannot use it: why.
    Unusable(String),
    /// The component's name cannot be used: why.
    Name(String),
    /// These files are there already, with other contents: replace them only if the user says
    /// so.
    Exists(Vec<PathBuf>),
    /// The system does not let it be written: why.
    Write(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unusable(why) | Self::Name(why) | Self::Write(why) => f.write_str(why),
            Self::Exists(paths) => {
                let paths: Vec<String> =
                    paths.iter().map(|p| format!("`{}`", p.display())).collect();
                write!(f, "{} is there with other contents", paths.join(" and "))
            }
        }
    }
}

impl std::error::Error for Problem {}

/// Puts `model` in `folder` for SimF's own component that needs it. A file there with other
/// contents is replaced only if `replace`.
pub fn add_known(
    model: &ModelFile,
    known: &KnownModel,
    folder: &Path,
    replace: bool,
) -> Result<Added, Problem> {
    model.subcircuits.clone().map_err(Problem::Unusable)?;
    let def = match Library::new(Vec::new()).load(known.component) {
        Some(Ok(def)) => def,
        Some(Err(e)) => return Err(Problem::Unusable(e.to_string())),
        None => {
            return Err(Problem::Unusable(format!(
                "SimF has no component `{}`",
                known.component
            )));
        }
    };
    let path = folder.join(known.file);
    check_model_component(&def, &model.bytes, &path)
        .map_err(|e| Problem::Unusable(e.to_string()))?;
    let written = write(folder, &[(path, &model.bytes)], replace)?;
    Ok(Added {
        component: known.component.to_string(),
        written,
    })
}

/// Puts `model` in `folder` with a component file that makes its `subcircuit` the component
/// `name`, drawn as a box. Files there with other contents are replaced only if `replace`.
pub fn add(
    model: &ModelFile,
    subcircuit: &str,
    name: &str,
    folder: &Path,
    replace: bool,
) -> Result<Added, Problem> {
    let subcircuits = model.subcircuits.as_ref();
    let subcircuits = subcircuits.map_err(|e| Problem::Unusable(e.clone()))?;
    let Some(subcircuit) = subcircuits
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(subcircuit))
    else {
        return Err(Problem::Unusable(format!(
            "`{}` has no `.subckt {subcircuit}`",
            model.name
        )));
    };
    if name.is_empty()
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || is_device(name)
    {
        return Err(Problem::Name(format!(
            "`{name}` cannot be the name of a component: use letters, digits and `_`"
        )));
    }
    if is_shipped(name) {
        return Err(Problem::Name(format!(
            "SimF has a component `{name}` of its own: choose another name"
        )));
    }
    let text = component_text(&model.name, subcircuit, name);
    let file = folder.join(format!("{name}.toml"));
    let def = ComponentDef::parse(&text, &file.display().to_string())
        .map_err(|e| Problem::Unusable(e.to_string()))?;
    let path = folder.join(&model.name);
    check_model_component(&def, &model.bytes, &path)
        .map_err(|e| Problem::Unusable(e.to_string()))?;
    let written = write(
        folder,
        &[(path, &model.bytes), (file, text.as_bytes())],
        replace,
    )?;
    Ok(Added {
        component: name.to_string(),
        written,
    })
}

/// Writes the `files` that `folder` does not have yet, all or, if one would replace another
/// without `replace`, none. Gives those written.
fn write(
    folder: &Path,
    files: &[(PathBuf, &[u8])],
    replace: bool,
) -> Result<Vec<PathBuf>, Problem> {
    let cannot = |path: &Path, e: std::io::Error| {
        Problem::Write(format!("cannot write `{}`: {e}", path.display()))
    };
    let mut needed = Vec::new();
    let mut others = Vec::new();
    for (path, contents) in files {
        match std::fs::read(path) {
            Ok(there) if there == *contents => {}
            Ok(_) => {
                others.push(path.clone());
                needed.push((path, contents));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => needed.push((path, contents)),
            Err(e) => return Err(cannot(path, e)),
        }
    }
    if !others.is_empty() && !replace {
        return Err(Problem::Exists(others));
    }
    std::fs::create_dir_all(folder).map_err(|e| cannot(folder, e))?;
    let mut written = Vec::new();
    for (path, contents) in needed {
        // Whole or not at all, should the computer stop halfway.
        let mut part = path.clone().into_os_string();
        part.push(".part");
        std::fs::write(&part, contents)
            .and_then(|()| std::fs::rename(&part, path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                cannot(path, e)
            })?;
        written.push(path.clone());
    }
    Ok(written)
}

fn is_shipped(name: &str) -> bool {
    Library::new(Vec::new()).load(name).is_some()
}

/// A name for the component made of `subcircuit` of the model file `model`: the
/// subcircuit's, in lower case, with a number if SimF or `folder` has another of that name.
pub fn suggest_name(model: &str, subcircuit: &Subcircuit, folder: &Path) -> String {
    let mut base: String = subcircuit
        .name
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
            _ => '_',
        })
        .collect();
    if is_device(&base) {
        base.push_str("_model");
    }
    std::iter::once(base.clone())
        .chain((2..).map(|k| format!("{base}_{k}")))
        .find(|name| {
            !is_shipped(name)
                && match std::fs::read(folder.join(format!("{name}.toml"))) {
                    // The same one, added before.
                    Ok(there) => there == component_text(model, subcircuit, name).as_bytes(),
                    Err(_) => true,
                }
        })
        .expect("a number is free")
}

/// Names for the pins of a component, from the nodes of a `.subckt`: `IN+` is `INp` and `IN-`
/// is `INn`, the node `1` is `p1`.
pub fn pin_names(nodes: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for node in nodes {
        let mut name: String = node
            .chars()
            .map(|c| match c {
                c if c.is_ascii_alphanumeric() => c,
                '+' => 'p',
                '-' => 'n',
                _ => '_',
            })
            .collect();
        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            name.insert(0, 'p');
        }
        let taken = |n: &str| names.iter().any(|o| o.eq_ignore_ascii_case(n));
        let free = std::iter::once(name.clone())
            .chain((2..).map(|k| format!("{name}_{k}")))
            .find(|n| !taken(n))
            .expect("a number is free");
        names.push(free);
    }
    names
}

/// The component file that makes `subcircuit` of the model file `model` the component
/// `name`.
pub fn component_text(model: &str, subcircuit: &Subcircuit, name: &str) -> String {
    let quoted = |text: &str| toml::Value::String(text.to_string()).to_string();
    let pins = &subcircuit.pins;
    let list = pins
        .iter()
        .map(|p| quoted(p))
        .collect::<Vec<_>>()
        .join(", ");
    let mut text = format!(
        "# Written by SimF for a model you added. You can edit it: `title` is what the parts list
# shows, and a `[symbol]` table draws it as you like (docs: Components).

format = 1

[component]
name = {}
description = {}
title = {}
category = {}
prefix = \"U\"
pins = [{list}]

",
        quoted(name),
        quoted(&format!("{} of {model}", subcircuit.name)),
        quoted(&subcircuit.name),
        quoted(CATEGORY),
    );
    let renamed: Vec<String> = pins
        .iter()
        .zip(&subcircuit.nodes)
        .filter(|(pin, node)| pin != node)
        .map(|(pin, node)| format!("{pin} is {node}"))
        .collect();
    if !renamed.is_empty() {
        text.push_str(&format!("# In the model, {}.\n", renamed.join(", ")));
    }
    text.push_str(&format!(
        "[subcircuit]\nfile = {}\nname = {}\npins = [{list}]\n",
        quoted(model),
        quoted(&subcircuit.name)
    ));
    text
}
