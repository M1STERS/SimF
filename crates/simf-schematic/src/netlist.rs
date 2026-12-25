//! A schematic as netlist text, which `simf_netlist` reads as it reads any netlist: the
//! GUI and the CLI build circuits the same way.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use simf_components::ParameterKind;
use simf_netlist::ParseOptions;

use crate::connect::{Connectivity, Problem, connect};
use crate::document::{ItemId, PartKind, Schematic};
use crate::symbol::{Catalog, SymbolPin};

/// What a line of the generated netlist comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineSource {
    /// The title line.
    Title,
    /// A comment SimF writes.
    Comment,
    /// A part's line.
    Part(ItemId),
    /// The directive of that index.
    Directive(usize),
    /// The simulation command.
    Command,
    /// `.end`.
    End,
}

/// A schematic's netlist.
#[derive(Debug, Clone)]
pub struct Generated {
    /// The netlist text.
    pub text: String,
    /// Where each line comes from: `lines[0]` is line 1.
    pub lines: Vec<LineSource>,
    /// Things that may be mistakes (unconnected pins, loose wire ends).
    pub warnings: Vec<Problem>,
    /// The nets.
    pub connectivity: Connectivity,
}

impl Generated {
    /// Where line `line` (1-based) comes from.
    pub fn source(&self, line: usize) -> Option<LineSource> {
        line.checked_sub(1).and_then(|i| self.lines.get(i)).copied()
    }

    /// The netlist without its analysis line, its title (a file name before the first
    /// save) and SimF's comments: the circuit, whatever analysis runs it. Two
    /// schematics whose circuit texts are equal have the same parts, values and nets,
    /// with the same names. (The files they read, an `.include`d model, a component
    /// file, a firmware, may still have changed on disk.)
    pub fn circuit_text(&self) -> String {
        self.text
            .lines()
            .enumerate()
            .filter(|&(i, _)| {
                !matches!(
                    self.lines.get(i),
                    Some(LineSource::Command | LineSource::Title | LineSource::Comment)
                )
            })
            .map(|(_, line)| format!("{line}\n"))
            .collect()
    }
}

/// Whether `name` can be a part's name: letters, digits and `_`, starting with a letter.
fn valid_part_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn invalid_name_message(name: &str) -> String {
    format!("part `{name}`: a name is letters, digits and _, starting with a letter")
}

/// The message for two parts, `first` then `second`, whose netlist names are both
/// `netlist`.
fn same_netlist_name_message(first: &str, second: &str, netlist: &str) -> String {
    format!("parts `{first}` and `{second}` would both be `{netlist}` in the netlist: rename one")
}

fn same_name_message(name: &str, first: &str) -> String {
    format!(
        "two parts are named `{name}`{}: names differ in more than case",
        if first == name {
            String::new()
        } else {
            format!(" and `{first}`")
        }
    )
}

/// Why the part `id` of `schematic` cannot be named `name`, with the message the
/// netlist would give, if it cannot: a name is letters, digits and `_`, starting with a
/// letter; no other part has it in any case, nor the same
/// [netlist name](crate::Part::netlist_name) (`R1` and `XR1` for two components).
pub fn name_problem(schematic: &Schematic, id: ItemId, name: &str) -> Option<String> {
    let part = schematic.part(id)?;
    if !valid_part_name(name) {
        return Some(invalid_name_message(name));
    }
    let mut renamed = part.clone();
    renamed.name = name.to_string();
    let netlist = renamed.netlist_name();
    // As the netlist says it: about the later of the two, naming the first.
    let index = schematic.parts.iter().position(|p| p.id == id)?;
    let others = || {
        schematic
            .parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.id != id)
    };
    if let Some((other_index, other)) = others().find(|(_, p)| p.name.eq_ignore_ascii_case(name)) {
        return Some(if other_index < index {
            same_name_message(name, &other.name)
        } else {
            same_name_message(&other.name, name)
        });
    }
    let (other_index, other) =
        others().find(|(_, p)| p.netlist_name().eq_ignore_ascii_case(&netlist))?;
    Some(if other_index < index {
        same_netlist_name_message(&other.name, name, &other.netlist_name())
    } else {
        same_netlist_name_message(name, &other.name, &netlist)
    })
}

/// The analysis a schematic with none runs: a transient of 1 s. Play runs it in real
/// time, Run for… starts from its length, and `simf run` and Export netlist write it,
/// so the window and the CLI run the same thing.
pub const DEFAULT_TRANSIENT: &str = ".tran 0 1";

/// Whether the netlist line `line` is an analysis (`.op`, `.dc`, `.ac`, `.tran`, `.noise`
/// or `.tf`, in any case).
pub fn is_analysis(line: &str) -> bool {
    let word = line.split_whitespace().next().unwrap_or("");
    [".op", ".dc", ".ac", ".tran", ".noise", ".tf"]
        .iter()
        .any(|a| word.eq_ignore_ascii_case(a))
}

/// How a message names the analysis line `line` it is about: "the analysis `.tran 0
/// 1`". The line is quoted because it may not be the schematic's own command (Play's
/// default, Run for…'s length).
pub fn analysis_named(line: &str) -> String {
    format!("the analysis `{}`", line.trim())
}

/// Whether `schematic` says what to run: a simulation command, or a directive line
/// that is an analysis. Without either, its netlist runs [`DEFAULT_TRANSIENT`].
pub fn has_analysis(schematic: &Schematic) -> bool {
    !schematic.command.trim().is_empty() || schematic.directives.iter().any(|d| is_analysis(d))
}

/// The netlist of `schematic`, its components found by `catalog`. `fallback_title` is
/// the title line when the schematic has none (the file's name). A schematic with no
/// analysis ([`has_analysis`]) gets [`DEFAULT_TRANSIENT`] as its command line. On
/// mistakes, every one found.
pub fn generate(
    schematic: &Schematic,
    catalog: &Catalog,
    fallback_title: &str,
) -> Result<Generated, Vec<Problem>> {
    generate_with_command(schematic, catalog, fallback_title, None)
}

/// The netlist of `schematic` as [`generate`] writes it, with `command` (when given) in
/// place of its command line, for one run: the schematic keeps its own. The line is
/// still [`LineSource::Command`], so errors on it point at the analysis.
pub fn generate_with_command(
    schematic: &Schematic,
    catalog: &Catalog,
    fallback_title: &str,
    command: Option<&str>,
) -> Result<Generated, Vec<Problem>> {
    let command = match command {
        Some(given) => given,
        None if has_analysis(schematic) => schematic.command.as_str(),
        None => DEFAULT_TRANSIENT,
    };
    let mut errors = Vec::new();

    // Names.
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut netlist_names: HashMap<String, (&str, String)> = HashMap::new();
    for part in &schematic.parts {
        if !valid_part_name(&part.name) {
            errors.push(Problem::at(part.id, invalid_name_message(&part.name)));
            continue;
        }
        if let Some(first) = seen.insert(part.name.to_ascii_lowercase(), &part.name) {
            errors.push(Problem::at(part.id, same_name_message(&part.name, first)));
            continue;
        }
        let netlist = part.netlist_name();
        match netlist_names.get(&netlist.to_ascii_lowercase()) {
            Some((first, first_netlist)) => errors.push(Problem::at(
                part.id,
                same_netlist_name_message(first, &part.name, first_netlist),
            )),
            None => {
                netlist_names.insert(netlist.to_ascii_lowercase(), (&part.name, netlist));
            }
        }
    }

    // Pins.
    let mut pins: Vec<(ItemId, Vec<SymbolPin>)> = Vec::new();
    for part in &schematic.parts {
        match catalog.pins(part) {
            Ok(p) => pins.push((part.id, p)),
            Err(e) => errors.push(Problem::at(part.id, format!("part `{}`: {e}", part.name))),
        }
    }
    let connection = connect(schematic, &pins);
    errors.extend(connection.errors);

    // One line each.
    let one_line = |text: &str| !text.contains(['\n', '\r']);
    if !one_line(&schematic.title) {
        errors.push(Problem {
            item: None,
            message: "the title is one line".into(),
        });
    }
    if !one_line(command) {
        errors.push(Problem {
            item: None,
            message: "the simulation command is one line".into(),
        });
    }
    if command.trim_start().starts_with('+') {
        errors.push(Problem {
            item: None,
            message:
                "the simulation command starts with +, which would continue the line before it"
                    .into(),
        });
    }
    for (i, d) in schematic.directives.iter().enumerate() {
        if d.trim_start().starts_with('+') {
            errors.push(Problem {
                item: None,
                message: format!(
                    "directive {} starts with +, which would continue the line before it: write the whole line",
                    i + 1
                ),
            });
        }
        if !one_line(d) {
            errors.push(Problem {
                item: None,
                message: format!(
                    "directive {} is more than one line: give each its own",
                    i + 1
                ),
            });
        }
    }

    let mut text = String::new();
    let mut lines = Vec::new();
    let mut push = |line: &str, source: LineSource, text: &mut String| {
        text.push_str(line);
        text.push('\n');
        lines.push(source);
    };
    let title = if schematic.title.is_empty() {
        fallback_title
    } else {
        &schematic.title
    };
    push(title, LineSource::Title, &mut text);
    push(
        "* Written by SimF from a schematic: change the schematic, not this file.",
        LineSource::Comment,
        &mut text,
    );
    let connectivity = &connection.connectivity;
    for part in &schematic.parts {
        // A part whose pins are unknown has an error already: its line is not written.
        let Some((id, part_pins)) = pins.iter().find(|(id, _)| *id == part.id) else {
            continue;
        };
        let mut line = part.netlist_name();
        for k in 0..part_pins.len() {
            let net = connectivity
                .pin_net((*id, k))
                .expect("every pin is on a net");
            line.push(' ');
            line.push_str(&net.name);
        }
        match &part.kind {
            PartKind::Element(_) => {
                if !one_line(&part.value) {
                    errors.push(Problem::at(
                        part.id,
                        format!("part `{}`: its value is one line", part.name),
                    ));
                }
                if !part.value.trim().is_empty() {
                    line.push(' ');
                    line.push_str(part.value.trim());
                }
            }
            PartKind::Component(name) => {
                line.push(' ');
                line.push_str(name);
                let def = catalog.component(name).ok();
                for (key, value) in &part.parameters {
                    let is_text = def
                        .as_ref()
                        .and_then(|d| d.parameter(key))
                        .is_some_and(|p| p.kind == ParameterKind::Text);
                    if !one_line(value) || (is_text && value.contains('"')) {
                        errors.push(Problem::at(
                            part.id,
                            format!(
                                "part `{}`: parameter `{key}` is one line{}",
                                part.name,
                                if is_text { " without \"" } else { "" }
                            ),
                        ));
                    }
                    if is_text {
                        line.push_str(&format!(" {key}=\"{value}\""));
                    } else {
                        line.push_str(&format!(" {key}={}", value.trim()));
                    }
                }
            }
        }
        push(&line, LineSource::Part(part.id), &mut text);
    }
    for (i, d) in schematic.directives.iter().enumerate() {
        push(d, LineSource::Directive(i), &mut text);
    }
    if !command.trim().is_empty() {
        push(command.trim(), LineSource::Command, &mut text);
    }
    push(".end", LineSource::End, &mut text);

    if errors.is_empty() {
        Ok(Generated {
            text,
            lines,
            warnings: connection.warnings,
            connectivity: connection.connectivity,
        })
    } else {
        Err(errors)
    }
}

/// The relative paths the schematic's netlist names, which mean something only from
/// the schematic's folder `dir`: text parameters of components that name a file or
/// folder there (`firmware="blink.ino"`), and the files of `.include` and `.lib`
/// directives. A netlist written to another folder would not find them.
pub fn relative_paths(schematic: &Schematic, catalog: &Catalog, dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        for (key, value) in &part.parameters {
            let is_text = def
                .parameter(key)
                .is_some_and(|p| p.kind == ParameterKind::Text);
            let path = Path::new(value);
            if is_text && !value.is_empty() && path.is_relative() && dir.join(path).exists() {
                found.push(value.clone());
            }
        }
    }
    for directive in &schematic.directives {
        let mut words = directive.split_whitespace();
        let command = words.next().unwrap_or("").to_ascii_lowercase();
        if matches!(command.as_str(), ".include" | ".inc" | ".lib")
            && let Some(file) = words.next()
        {
            let file = file.trim_matches('"');
            if Path::new(file).is_relative() {
                found.push(file.to_string());
            }
        }
    }
    found
}

/// A schematic read into a netlist.
#[derive(Debug)]
pub struct Parsed {
    /// The netlist, ready to simulate.
    pub netlist: simf_netlist::Netlist,
    /// The text it was read from, with its line map, warnings and nets.
    pub generated: Generated,
}

/// Why a schematic could not be read into a netlist.
#[derive(Debug)]
pub enum SchematicError {
    /// Mistakes in the schematic itself: no netlist was written.
    Schematic(Vec<Problem>),
    /// The netlist was written, and the netlist reader refused it.
    Netlist {
        /// Its error.
        error: simf_netlist::ParseError,
        /// What the line it names comes from (`None` for an included file's line).
        source: Option<LineSource>,
        /// The part's name, when the line is a part's.
        part: Option<String>,
        /// The netlist that was written.
        generated: Box<Generated>,
    },
}

impl SchematicError {
    /// The item the error is about, if one: the part to show.
    pub fn items(&self) -> Vec<ItemId> {
        match self {
            SchematicError::Schematic(problems) => problems.iter().filter_map(|p| p.item).collect(),
            SchematicError::Netlist { source, .. } => match source {
                Some(LineSource::Part(id)) => vec![*id],
                _ => Vec::new(),
            },
        }
    }
}

impl fmt::Display for SchematicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SchematicError::Schematic(problems) => {
                for (i, p) in problems.iter().enumerate() {
                    if i > 0 {
                        f.write_str("\n")?;
                    }
                    f.write_str(&p.message)?;
                }
                Ok(())
            }
            SchematicError::Netlist {
                error,
                source,
                part,
                generated,
            } => {
                if error.file.is_some() {
                    return write!(f, "{error}");
                }
                let message = &error.message;
                match (source, part) {
                    (Some(LineSource::Part(_)), Some(name)) => {
                        write!(f, "part `{name}`: {message}")
                    }
                    (Some(LineSource::Directive(i)), _) => {
                        let line = generated.text.lines().nth(error.line - 1).unwrap_or("");
                        write!(f, "directive {} (`{line}`): {message}", i + 1)
                    }
                    (Some(LineSource::Command), _) => {
                        let line = generated.text.lines().nth(error.line - 1).unwrap_or("");
                        write!(f, "{}: {message}", analysis_named(line))
                    }
                    _ if error.line > 0 => {
                        write!(f, "line {} of the netlist: {message}", error.line)
                    }
                    _ => f.write_str(message),
                }
            }
        }
    }
}

impl std::error::Error for SchematicError {}

/// Reads `schematic` into a netlist, as if its netlist were a file in `dir` (the
/// schematic's folder): components, included files and firmware are found from
/// there, then as `options` say. `catalog` should look where the netlist looks
/// ([`Catalog::for_folder`] with `dir` and `options.libraries`).
pub fn parse(
    schematic: &Schematic,
    catalog: &Catalog,
    dir: &Path,
    fallback_title: &str,
    options: &ParseOptions,
) -> Result<Parsed, SchematicError> {
    let generated =
        generate(schematic, catalog, fallback_title).map_err(SchematicError::Schematic)?;
    match simf_netlist::parse_with(&generated.text, dir, options) {
        Ok(netlist) => Ok(Parsed { netlist, generated }),
        Err(error) => {
            let source = if error.file.is_none() {
                generated.source(error.line)
            } else {
                None
            };
            let part = match source {
                Some(LineSource::Part(id)) => schematic.part(id).map(|p| p.name.clone()),
                _ => None,
            };
            Err(SchematicError::Netlist {
                error,
                source,
                part,
                generated: Box::new(generated),
            })
        }
    }
}
