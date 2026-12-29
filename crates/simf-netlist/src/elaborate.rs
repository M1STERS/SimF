//! From netlist text to a flat list of elements: `.include`/`.lib`, `.param` and
//! `{expressions}`, and `.subckt` definitions with their `X` instances.
//!
//! The steps are:
//! 1. Read the logical lines (joined `+` continuations), splicing in included files.
//! 2. Group them into scopes: the top level, and the body of every `.subckt`
//!    (definitions can be nested).
//! 3. Walk the top level. Every `{expression}` is replaced by its value, and each line
//!    then goes to the ordinary element and command parsers. An `X` instance walks the
//!    subcircuit's body the same way, with its own parameters, and renames what it
//!    produces: internal nodes and devices get the instance path as a prefix
//!    (`X1:node`, `X1:R1`), ports become the caller's nodes, and `.model`s defined in
//!    the body are local to the instance.
//!
//! An `X` line that names no `.subckt` in scope names a component file (see
//! `simf_components`): its parts become elements, named and renamed the same way. A
//! component that is a vendor's subcircuit (`[subcircuit]`) walks that subcircuit's body,
//! with the vendor's file as its outermost scope in place of the netlist.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ast::{
    DigitalModel, DigitalParams, DigitalSpec, DigitalSupply, Element, ElementKind, LiveParameter,
    McuSpec, ModelDef, Netlist, PolyControls, PolyOutput, RuleDef, SourceSpec, StateDef,
    SwitchControl, WaveformSpec,
};
use crate::behavioral::{self, is_behavioral};
use crate::mcu::Firmwares;
use crate::outputs::{self, SaveEntry};
use crate::parser::{
    Line, ParseError, ParseOptions, parse_command, parse_element, parse_model, tokenize,
};
use crate::step::{MAX_STEPS, Step, StepTarget, parse_step};
use simf_components::{
    ComponentDef, ComponentError, DigitalKind, Library, Origin, Parameter, ParameterKind, PartKind,
    Polarity, Text, check_generator_value,
};
use simf_core::waveform::{FunctionSettings, Shape};
use simf_expr::parse_value;
use simf_expr::{BinaryOp, DEFAULT_SEED, Draws, Expr, Function, Input, Names};

/// How deep subcircuit instances and included files may nest. Deeper than this is
/// almost certainly a definition that instantiates itself.
const MAX_DEPTH: usize = 50;

/// How many bytes a downloaded file may include in all, a file as often as it is included.
const MAX_INCLUDED: usize = 10 << 20;

/// How much of a run's work ([`Draws::spend`]) a line takes each time it is expanded, besides
/// one for each of its bytes: half a million lines or so.
const LINE_WORK: u64 = 50;

/// One logical line with where it came from.
#[derive(Debug, Clone, PartialEq)]
struct SourceLine {
    /// Line number in its own file.
    number: usize,
    /// The included file it comes from; `None` for the main netlist.
    file: Option<Arc<str>>,
    /// The folder of its file, where a file it names is looked for (as `.include`
    /// does).
    dir: Arc<Path>,
    /// The line of the main netlist it belongs to: its own, or the `.include` that
    /// brought its file in.
    anchor: usize,
    /// The text, with continuation lines joined and comments removed.
    text: String,
    tokens: Vec<String>,
}

impl SourceLine {
    fn command(&self) -> String {
        self.tokens[0].to_ascii_lowercase()
    }

    /// A parse error at this line.
    fn error(&self, message: impl Into<String>) -> ParseError {
        ParseError {
            line: self.number,
            file: self.file.as_deref().map(str::to_string),
            message: message.into(),
        }
    }

    /// The text after the first word.
    fn arguments(&self) -> &str {
        let trimmed = self.text.trim_start();
        trimmed
            .find(char::is_whitespace)
            .map_or("", |end| trimmed[end..].trim())
    }
}

/// A netlist as read: its lines, with the included files spliced in and grouped into
/// scopes, before any parameter is evaluated. The steps of a stepped parameter
/// evaluate it again, once per run.
#[derive(Debug, PartialEq)]
pub(crate) struct Source {
    title: String,
    top: Scope,
    /// The seed of the random numbers (`.options seed=N`). It is read with the lines,
    /// because random functions are evaluated before the `.options` lines are parsed.
    seed: u64,
    /// The component files the `X` lines may use, read once for every run.
    components: Components,
    /// The microcontrollers' programs, read or compiled once for every run.
    firmwares: Firmwares,
    /// The parameters the caller made live for the run ([`ParseOptions::live`]).
    live: Vec<LiveRequest>,
    /// The pins whose currents the caller asked for ([`ParseOptions::pin_currents`]), then
    /// those of the `.save` lines.
    pins: Vec<PinRequest>,
}

/// The component files a netlist's `X` lines may use. They are looked for when the
/// netlist is read: each `X` line's subcircuit name that has a file is read then, even
/// if a `.subckt` of that name wins where the line is.
#[derive(Debug, PartialEq)]
struct Components {
    library: Library,
    /// By lowercased name.
    found: HashMap<String, Result<Arc<ComponentDef>, ComponentError>>,
    /// The vendors' model files that those components, or components they use, name in
    /// `[subcircuit]`, by the component's file. One that cannot be read is an error only of
    /// a circuit that uses it (at line 0 if there is no such file).
    models: HashMap<String, Result<ModelFile, ParseError>>,
    /// The vendor's file whose lines these are the components of: it uses none, only its own
    /// subcircuits.
    vendor: Option<String>,
}

/// A vendor's model file, as a component's `[subcircuit]` reads it: a scope of its own.
/// Nothing in it sees the netlist, nor the netlist it, so their names cannot clash.
#[derive(Debug, PartialEq)]
struct ModelFile {
    /// Its name, as the component gives it.
    name: String,
    /// What its global models' names start with in the flat circuit: its path.
    prefix: String,
    top: Scope,
    components: Components,
}

impl ModelFile {
    /// Reads the file that the `[subcircuit]` of `def` names, if it has one: from the
    /// component file's folder, then the netlist's (`dir`), then the `libraries`.
    fn read(
        def: &ComponentDef,
        dir: &Path,
        libraries: &[PathBuf],
    ) -> Option<Result<Self, ParseError>> {
        let subcircuit = def.subcircuit.as_ref()?;
        let name = &subcircuit.file;
        let mut folders = Vec::new();
        if let Origin::File(path) = &def.origin {
            folders.extend(path.parent().map(Path::to_path_buf));
        }
        folders.push(dir.to_path_buf());
        folders.extend(libraries.iter().cloned());
        let reader = Reader {
            libraries: &folders[1..],
            open: Vec::new(),
            files: Vec::new(),
            lines: Vec::new(),
            downloaded: false,
            included: 0,
        };
        let error = |message: String| ParseError {
            line: subcircuit.file_line,
            file: Some(def.file.clone()),
            message,
        };
        let Some(path) = reader.find(name, &folders[0]) else {
            let mut places: Vec<String> = Vec::new();
            for folder in &folders {
                let place = format!("`{}`", folder.join(name).display());
                if !places.contains(&place) {
                    places.push(place);
                }
            }
            // Of the part that uses it, whose line is not known here.
            return Some(Err(ParseError::new(
                0,
                format!(
                    "cannot find the model file `{name}` (looked for {}). SimF does not ship the models of component vendors: download it from its vendor (`simf models` says where to get those of SimF's own components) and add it with `simf models add`, or put it in one of those folders",
                    places.join(", ")
                ),
            )));
        };
        Some(
            std::fs::read(&path)
                .map_err(|e| error(format!("cannot read `{}`: {e}", path.display())))
                .and_then(|bytes| Self::parse(name, &bytes, &path, reader.libraries, false)),
        )
    }

    /// Reads the model file `name`, whose contents are `bytes` and which is (or will be) at
    /// `path`: the files it includes are looked for beside it, then in the `libraries`; by
    /// their names alone if it was `downloaded`.
    fn parse(
        name: &str,
        bytes: &[u8],
        path: &Path,
        libraries: &[PathBuf],
        downloaded: bool,
    ) -> Result<Self, ParseError> {
        let identity = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut reader = Reader {
            libraries,
            open: vec![(identity, None)],
            files: Vec::new(),
            lines: Vec::new(),
            downloaded,
            included: 0,
        };
        let label = Arc::from(name);
        let folder = path.parent().unwrap_or(Path::new("."));
        reader.load(&decode(bytes), folder, Some(&label), None, Some(0))?;
        let top = group(reader.lines)?;
        // It would change what the subcircuits mean.
        if let Some(line) = top.lines.iter().find(|l| l.command() == ".global") {
            return Err(line.error("`.global` is not supported yet"));
        }
        Ok(Self {
            name: name.to_string(),
            prefix: format!("{}:", path.display()),
            top,
            components: Components {
                library: Library::with_shipped(Vec::new(), &[]),
                found: HashMap::new(),
                models: HashMap::new(),
                vendor: Some(name.to_string()),
            },
        })
    }
}

/// A `.subckt` of a vendor's model file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSubcircuit {
    pub name: String,
    /// Its nodes, in the order an `X` line gives them.
    pub nodes: Vec<String>,
}

/// The subcircuits that a circuit can use of the model file whose contents are `bytes`, in
/// the file's order, or the first line of it that SimF cannot read. `path` is where the file
/// is or will be: errors have its name, and files it includes are looked for beside it, by
/// their names alone, since the file may have been downloaded.
pub fn model_subcircuits(bytes: &[u8], path: &Path) -> Result<Vec<ModelSubcircuit>, ParseError> {
    let file = ModelFile::parse(&file_name(path), bytes, path, &[], true)?;
    let mut found: Vec<&Subcircuit> = file.top.subcircuits.values().collect();
    found.sort_by_key(|s| s.line);
    Ok(found
        .into_iter()
        .map(|s| ModelSubcircuit {
            name: s.name.clone(),
            nodes: s.ports.clone(),
        })
        .collect())
}

/// Builds a circuit of the component `def` alone, whose `[subcircuit]` is of the model file
/// at `path` with the contents `bytes`, written or not: what a circuit that uses it would be
/// refused for is told now, at the line of the vendor's file where it is known. It is not
/// simulated.
pub fn check_model_component(
    def: &ComponentDef,
    bytes: &[u8],
    path: &Path,
) -> Result<(), ParseError> {
    on_large_stack(|| check_model_here(def, bytes, path))
}

fn check_model_here(def: &ComponentDef, bytes: &[u8], path: &Path) -> Result<(), ParseError> {
    let pins: Vec<String> = (1..=def.pins.len()).map(|k| format!("n{k}")).collect();
    let line = format!("a component\nX1 {} {}\n", pins.join(" "), def.name);
    let mut source = read(&line, Path::new("."), &ParseOptions::default())?;
    let file = ModelFile::parse(&file_name(path), bytes, path, &[], true);
    source.components = Components {
        library: Library::with_shipped(Vec::new(), &[]),
        found: HashMap::from([(def.name.to_ascii_lowercase(), Ok(Arc::new(def.clone())))]),
        models: HashMap::from([(def.file.clone(), file)]),
        vendor: None,
    };
    let netlist = evaluate_here(&source, &[], 0)?;
    netlist.build().map_err(|e| ParseError {
        line: 0,
        file: None,
        message: format!("`{}`: {}", file_name(path), e.error),
    })?;
    Ok(())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

impl Components {
    /// The components the `X` lines of `top` and of its subcircuits name, looked for
    /// next to the netlist (`dir`), then in the `libraries` folders, then among those
    /// shipped with SimF.
    fn find(top: &Scope, dir: &Path, libraries: &[PathBuf]) -> Self {
        let folders = std::iter::once(dir.to_path_buf())
            .chain(libraries.iter().cloned())
            .collect();
        let library = Library::new(folders);
        let mut names = BTreeSet::new();
        instance_targets(top, &mut names);
        let found: HashMap<_, _> = names
            .into_iter()
            .filter_map(|name| library.load(&name).map(|result| (name, result)))
            .collect();
        let mut models = HashMap::new();
        for def in found.values().flatten() {
            Self::find_models(def, dir, libraries, &mut models);
        }
        Self {
            library,
            found,
            models,
            vendor: None,
        }
    }

    /// Reads the model files of `def` and of the components it uses into `models`.
    fn find_models(
        def: &ComponentDef,
        dir: &Path,
        libraries: &[PathBuf],
        models: &mut HashMap<String, Result<ModelFile, ParseError>>,
    ) {
        if !models.contains_key(&def.file)
            && let Some(file) = ModelFile::read(def, dir, libraries)
        {
            models.insert(def.file.clone(), file);
        }
        for part in &def.parts {
            if let PartKind::Subcomponent {
                definition: Some(inner),
                ..
            } = &part.kind
            {
                Self::find_models(inner, dir, libraries, models);
            }
        }
    }
}

/// The lowercased names that the `X` lines of `scope` and of its subcircuits use.
fn instance_targets(scope: &Scope, names: &mut BTreeSet<String>) {
    for line in scope.lines.iter().filter(|l| l.command().starts_with('x')) {
        if let Some(target) = instance_target(&line.text) {
            names.insert(target.to_ascii_lowercase());
        }
    }
    for subcircuit in scope.subcircuits.values() {
        instance_targets(&subcircuit.body, names);
    }
}

/// The subcircuit or component an `X` line names: its last field before the
/// parameters.
fn instance_target(text: &str) -> Option<String> {
    let (head, _) = split_assignments(text).ok()?;
    let mut fields = tokenize(head);
    if fields
        .last()
        .is_some_and(|last| last.eq_ignore_ascii_case("params:"))
    {
        fields.pop();
    }
    if fields.len() < 2 {
        return None;
    }
    fields.pop()
}

/// A parameter the caller asked to make live: `instance.parameter`, such as
/// `x1.position` or `x1:x2.position` inside a subcircuit.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LiveRequest {
    /// As the caller wrote it.
    given: String,
    /// The instance path, lowercased, without its trailing `:`.
    instance: String,
    /// The parameter, lowercased.
    parameter: String,
}

/// Reads the caller's `instance.parameter` names.
fn live_requests(names: &[String]) -> Result<Vec<LiveRequest>, ParseError> {
    names
        .iter()
        .map(|given| {
            let lower = given.trim().to_ascii_lowercase();
            match lower.rsplit_once('.') {
                Some((instance, parameter)) if !instance.is_empty() && !parameter.is_empty() => {
                    Ok(LiveRequest {
                        given: given.clone(),
                        instance: instance.to_string(),
                        parameter: parameter.to_string(),
                    })
                }
                _ => Err(ParseError {
                    line: 0,
                    file: None,
                    message: format!(
                        "`{given}`: a live parameter is written instance.parameter, such as x1.position"
                    ),
                }),
            }
        })
        .collect()
}

/// A pin whose current is wanted: the caller asked for `instance.pin`, such as `x1.a`,
/// or a `.save` line for `Ix(instance:pin)`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PinRequest {
    /// As the caller or the netlist wrote it.
    given: String,
    /// The instance path, lowercased, such as `x1` or `x1:x2`.
    instance: String,
    /// The pin, lowercased. In a `.save` line, `*` and `?` stand for any characters.
    pin: String,
    /// The `.save` line it comes from: the line of the main netlist, the line in its
    /// file, and the file.
    saved: Option<(usize, usize, Option<String>)>,
}

impl PinRequest {
    /// An error about the request, at its line if it has one.
    fn error(&self, message: String) -> ParseError {
        let (line, file) = match &self.saved {
            Some((_, line, file)) => (*line, file.clone()),
            None => (0, None),
        };
        ParseError {
            line,
            file,
            message,
        }
    }
}

/// The pins that the `Ix(...)` of the top level's `.save` lines name.
fn saved_pin_requests(top: &Scope) -> Result<Vec<PinRequest>, ParseError> {
    let mut requests = Vec::new();
    for line in top.lines.iter().filter(|l| l.command() == ".save") {
        for (instance, pin) in outputs::saved_pins(&line.tokens).map_err(|e| line.error(e))? {
            requests.push(PinRequest {
                given: format!("Ix({instance}:{pin})"),
                instance: instance.to_ascii_lowercase(),
                pin: pin.to_ascii_lowercase(),
                saved: Some((
                    line.anchor,
                    line.number,
                    line.file.as_deref().map(str::to_string),
                )),
            });
        }
    }
    Ok(requests)
}

/// Reads the caller's `instance.pin` names; a pin named twice counts once.
fn pin_requests(names: &[String]) -> Result<Vec<PinRequest>, ParseError> {
    let mut requests: Vec<PinRequest> = Vec::new();
    for given in names {
        let lower = given.trim().to_ascii_lowercase();
        let Some((instance, pin)) = lower
            .rsplit_once('.')
            .filter(|(i, p)| !i.is_empty() && !p.is_empty())
        else {
            return Err(ParseError {
                line: 0,
                file: None,
                message: format!(
                    "`{given}`: a pin whose current is wanted is written instance.pin, such as x1.a"
                ),
            });
        };
        if !requests
            .iter()
            .any(|r| r.instance == instance && r.pin == pin)
        {
            requests.push(PinRequest {
                given: given.clone(),
                instance: instance.to_string(),
                pin: pin.to_string(),
                saved: None,
            });
        }
    }
    Ok(requests)
}

/// Puts an ammeter on each pin of the instance `prefix` (such as `X1:`) whose current
/// is wanted, one however often it is asked for: a 0 V source named `X1:a`, from the caller's node to a new
/// node `X1:a` that the instance's pin `a` connects to instead. Its current, `I(X1:a)`,
/// is the current flowing into the pin. `pins` are the instance's pins as its
/// definition names them; `ports` maps them, lowercased, to the caller's nodes.
fn ammeters(
    prefix: &str,
    pins: &[String],
    ports: &mut HashMap<String, String>,
    requests: &[PinRequest],
    used_at: &SourceLine,
    anchor: usize,
    netlist: &mut Netlist,
) -> Result<(), ParseError> {
    let instance = prefix.trim_end_matches(':').to_ascii_lowercase();
    let mut measured: Vec<&String> = Vec::new();
    for request in requests.iter().filter(|r| r.instance == instance) {
        let mut found = false;
        for pin in pins {
            let wanted = match request.saved {
                Some(_) => outputs::matches(&request.pin, pin),
                None => pin.eq_ignore_ascii_case(&request.pin),
            };
            if !wanted {
                continue;
            }
            found = true;
            let inner = format!("{prefix}{pin}");
            if let Some((line, ..)) = request.saved {
                netlist.saves.push(SaveEntry {
                    line,
                    signal: format!("I({inner})"),
                });
            }
            if measured.contains(&pin) {
                continue;
            }
            measured.push(pin);
            let outer = ports.insert(pin.to_ascii_lowercase(), inner.clone());
            netlist.elements.push(Element {
                line: anchor,
                name: inner.clone(),
                kind: ElementKind::VoltageSource {
                    p: outer.unwrap_or_default(),
                    n: inner,
                    value: SourceSpec::dc(0.0),
                },
            });
        }
        if !found {
            let message = format!(
                "`{}`: `{}` has no pin `{}`; its pins are {}",
                request.given,
                prefix.trim_end_matches(':'),
                request.pin,
                pins.join(", ")
            );
            return Err(match request.saved {
                Some(_) => request.error(message),
                None => used_at.error(message),
            });
        }
    }
    Ok(())
}

/// The names a component instance's formulas see: its parameters, except the live
/// ones, which they read as states.
struct HideLive<'a> {
    env: &'a Env<'a>,
    /// The live parameters, lowercased.
    hidden: &'a [String],
}

impl Names for HideLive<'_> {
    fn parameter(&self, name: &str) -> Result<Option<f64>, String> {
        if self.hidden.iter().any(|h| h.eq_ignore_ascii_case(name)) {
            return Ok(None);
        }
        self.env.parameter(name)
    }

    fn function(&self, name: &str) -> Option<(&Function, &dyn Names)> {
        self.env.function(name)
    }
}

/// The stack that a netlist is worked out on. Formulas, functions and parameters go into one
/// another as deep as [`Draws::descend`] lets them, which takes some 13 MB without
/// optimizations; the caller's own stack may be of 1 MB (the main thread on Windows).
const STACK: usize = 32 << 20;

/// Does `work` on a thread of its own with a stack of [`STACK`].
pub(crate) fn on_large_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("netlist".into())
            .stack_size(STACK)
            .spawn_scoped(scope, work)
            .expect("the system starts a thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Parses the netlist `source`. Files it includes are looked up in `dir`, the folder
/// of the netlist, and then in the `libraries` folders.
///
/// The netlist's elements are those of the first run of its `.step` lines: each
/// stepped parameter has its first value, which also defines a parameter that only a
/// `.step` names, and random functions have the numbers of run 0.
pub(crate) fn elaborate(
    source: &str,
    dir: &Path,
    options: &ParseOptions,
) -> Result<Netlist, ParseError> {
    on_large_stack(|| elaborate_here(source, dir, options))
}

fn elaborate_here(source: &str, dir: &Path, options: &ParseOptions) -> Result<Netlist, ParseError> {
    let source = Arc::new(read(source, dir, options)?);
    let draws = Draws::new(source.seed, 0);
    let steps = steps(&source.top, &Env::new(&draws, None, &source.top)?)?;
    let first: Vec<(String, f64)> = steps
        .iter()
        .filter_map(|step| match &step.target {
            StepTarget::Param(name) => Some((name.clone(), step.values[0])),
            _ => None,
        })
        .collect();
    let mut netlist = evaluate_here(&source, &first, 0)?;
    netlist.steps = steps;
    netlist.source = Some(source);
    Ok(netlist)
}

/// Steps 1 and 2: reads the netlist `source` and the files it includes, and groups the
/// lines into scopes.
fn read(source: &str, dir: &Path, options: &ParseOptions) -> Result<Source, ParseError> {
    let libraries = &options.libraries[..];
    let title = source
        .lines()
        .next()
        .map(|line| line.trim().trim_start_matches('*').trim().to_string())
        .unwrap_or_default();
    let top = group(read_lines(source, dir, libraries)?.0)?;
    let seed = seed(&top)?;
    let components = Components::find(&top, dir, libraries);
    let mut pins = pin_requests(&options.pin_currents)?;
    pins.extend(saved_pin_requests(&top)?);
    Ok(Source {
        title,
        top,
        seed,
        components,
        firmwares: Firmwares::new(options.firmware.clone(), options.cargo.clone()),
        live: live_requests(&options.live)?,
        pins,
    })
}

/// The seed of the random numbers: `.options seed=N` at the top level, or
/// [`DEFAULT_SEED`].
fn seed(top: &Scope) -> Result<u64, ParseError> {
    let mut seed = DEFAULT_SEED;
    let options = top.lines.iter().filter(|l| {
        matches!(
            l.command().as_str(),
            ".options" | ".option" | ".opt" | ".opts"
        )
    });
    for line in options {
        let t = &line.tokens;
        for (k, token) in t.iter().enumerate() {
            if !(token.eq_ignore_ascii_case("seed") && t.get(k + 1).is_some_and(|s| s == "=")) {
                continue;
            }
            let text = t.get(k + 2).map_or("", String::as_str);
            let invalid = || {
                line.error(format!(
                    "`seed` must be a whole number from 0 to 2^53, found `{text}`"
                ))
            };
            let value = parse_value(text).ok_or_else(invalid)?;
            if !(value >= 0.0 && value.fract() == 0.0 && value <= 2f64.powi(53)) {
                return Err(invalid());
            }
            seed = value as u64;
        }
    }
    Ok(seed)
}

/// Step 3: the netlist with every parameter evaluated, and no `.step` lines. `overrides`
/// replace top-level parameters, or define them: they are the values of stepped
/// parameters. A subcircuit's own `.param` of the same name still hides them inside it.
/// Random functions take the numbers of run `run` (counted from 0).
pub(crate) fn evaluate(
    source: &Source,
    overrides: &[(String, f64)],
    run: u64,
) -> Result<Netlist, ParseError> {
    on_large_stack(|| evaluate_here(source, overrides, run))
}

fn evaluate_here(
    source: &Source,
    overrides: &[(String, f64)],
    run: u64,
) -> Result<Netlist, ParseError> {
    let top = &source.top;
    let mut netlist = Netlist {
        title: source.title.clone(),
        elements: Vec::new(),
        analyses: Vec::new(),
        options: Vec::new(),
        initial_conditions: Vec::new(),
        nodesets: Vec::new(),
        models: Vec::new(),
        saves: Vec::new(),
        fourier: Vec::new(),
        steps: Vec::new(),
        states: Vec::new(),
        rules: Vec::new(),
        live: Vec::new(),
        source: None,
        random: false,
        notes: Vec::new(),
    };
    let draws = Draws::new(source.seed, run);
    let env = Env::new(&draws, None, top)?;
    for (name, value) in overrides {
        env.values
            .borrow_mut()
            .insert(name.to_ascii_lowercase(), *value);
    }
    let models = ModelNames {
        prefix: String::new(),
        kinds: local_models(top),
        outer: None,
        used: None,
    };
    let context = Context {
        env: &env,
        levels: vec![Level {
            scope: top,
            env: &env,
            models: &models,
        }],
        prefix: "",
        ports: &HashMap::new(),
        models: &models,
        anchor: None,
        depth: 0,
        components: &source.components,
        firmwares: &source.firmwares,
        live: &source.live,
        pins: &source.pins,
    };
    expand(top, &context, &mut netlist)?;
    // What the last line made may have been too much.
    draws.spend(0).map_err(|message| ParseError {
        line: 0,
        file: None,
        message,
    })?;
    // A live parameter of an instance that exists was checked where it is expanded.
    if let Some(request) = source.live.iter().find(|r| {
        !netlist
            .live
            .iter()
            .any(|p| p.name == format!("{}.{}", r.instance, r.parameter))
    }) {
        return Err(ParseError {
            line: 0,
            file: None,
            message: format!(
                "`{}`: there is no instance `{}` of a component in the netlist",
                request.given, request.instance
            ),
        });
    }
    // A pin of an instance that exists was checked where it is expanded.
    if let Some(request) = source.pins.iter().find(|r| {
        let name = format!("{}:{}", r.instance, r.pin);
        !netlist.elements.iter().any(|e| match r.saved {
            Some(_) => outputs::matches(&name, &e.name),
            None => e.name.eq_ignore_ascii_case(&name),
        })
    }) {
        return Err(request.error(format!(
            "`{}`: there is no instance `{}` of a subcircuit or component in the netlist",
            request.given, request.instance
        )));
    }
    netlist.random = draws.count() > 0;
    Ok(netlist)
}

/// The files the netlist `source` includes, directly or through other included files,
/// in the order they are read.
pub(crate) fn included_files(
    source: &str,
    dir: &Path,
    libraries: &[PathBuf],
) -> Result<Vec<PathBuf>, ParseError> {
    Ok(read_lines(source, dir, libraries)?.1)
}

// ---------------------------------------------------------------------------------
// Step 1: lines and included files
// ---------------------------------------------------------------------------------

/// The logical lines of the netlist with its included files spliced in, and the paths
/// of those files.
fn read_lines(
    source: &str,
    dir: &Path,
    libraries: &[PathBuf],
) -> Result<(Vec<SourceLine>, Vec<PathBuf>), ParseError> {
    let mut reader = Reader {
        libraries,
        open: Vec::new(),
        files: Vec::new(),
        lines: Vec::new(),
        downloaded: false,
        included: 0,
    };
    reader.load(source, dir, None, None, None)?;
    Ok((reader.lines, reader.files))
}

struct Reader<'a> {
    /// Folders searched for included files that are not next to the including file.
    libraries: &'a [PathBuf],
    /// The included files being read, outermost first, each with the section read of it
    /// (lowercased), to detect one including itself.
    open: Vec<(PathBuf, Option<String>)>,
    /// Every included file read so far.
    files: Vec<PathBuf>,
    lines: Vec<SourceLine>,
    /// Whether what is read was downloaded: then a file is included by its name alone, for
    /// one by its path would make SimF look anywhere on the computer or on the network.
    downloaded: bool,
    /// The bytes of the files included so far.
    included: usize,
}

impl Reader<'_> {
    /// Reads the logical lines of `source`. The first line of the main netlist is its
    /// title; an included file (`file` is `Some`) has none. Reading stops at `.end`.
    ///
    /// In a library file, `.lib name` ... `.endl` encloses a section. With `section`, only
    /// the lines of the sections of that name are read; without, such a file is an error.
    fn load(
        &mut self,
        source: &str,
        dir: &Path,
        file: Option<&Arc<str>>,
        section: Option<&str>,
        anchor: Option<usize>,
    ) -> Result<(), ParseError> {
        let mut logical: Vec<(usize, String)> = Vec::new();
        let skip = usize::from(file.is_none());
        for (index, raw) in source.lines().enumerate().skip(skip) {
            let number = index + 1;
            let text = raw.split(';').next().unwrap_or_default().trim();
            if text.is_empty() || text.starts_with('*') {
                continue;
            }
            if let Some(continued) = text.strip_prefix('+') {
                let Some(last) = logical.last_mut() else {
                    return Err(ParseError {
                        line: number,
                        file: file.map(|f| f.to_string()),
                        message: "continuation line `+` has no line to continue".into(),
                    });
                };
                last.1.push(' ');
                last.1.push_str(continued);
            } else {
                logical.push((number, text.to_string()));
            }
        }

        let folder: Arc<Path> = Arc::from(dir);
        let lines: Vec<SourceLine> = logical
            .into_iter()
            .map(|(number, text)| SourceLine {
                number,
                file: file.cloned(),
                dir: Arc::clone(&folder),
                anchor: anchor.unwrap_or(number),
                tokens: tokenize(&text),
                text,
            })
            .filter(|line| !line.tokens.is_empty())
            .take_while(|line| line.command() != ".end")
            .collect();

        // The names of the file's sections, and the one being read.
        let mut names: Vec<String> = Vec::new();
        let mut inside: Option<String> = None;
        let wanted = |name: &str| section.is_some_and(|s| s.eq_ignore_ascii_case(name));
        for (k, line) in lines.iter().enumerate() {
            let command = line.command();
            if inside.is_none()
                && command == ".lib"
                && file.is_some()
                && let Some(name) = self.opened_section(line, &lines[k + 1..], dir)
            {
                if section.is_none() {
                    return Err(line.error(format!(
                        "this file has library sections: name the one to read, as in `.lib {} {name}`",
                        file.map_or("file", |f| f)
                    )));
                }
                if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                    names.push(name.clone());
                }
                inside = Some(name);
                continue;
            }
            if command == ".endl" {
                let Some(name) = inside.take() else {
                    return Err(line.error("`.endl` without a library section (`.lib name`)"));
                };
                if let Some(other) = line.tokens.get(1)
                    && !other.eq_ignore_ascii_case(&name)
                {
                    return Err(line.error(format!("`.endl {other}` closes the section `{name}`")));
                }
                continue;
            }
            // Of a file read for one section, the rest is left out.
            if section.is_some() && !inside.as_deref().is_some_and(wanted) {
                continue;
            }
            match command.as_str() {
                ".include" | ".inc" | ".lib" => self.include(line, dir)?,
                _ => self.lines.push(line.clone()),
            }
        }
        if let Some(section) = section
            && !names.iter().any(|n| wanted(n))
        {
            return Err(ParseError {
                line: 0,
                file: None,
                message: if names.is_empty() {
                    format!(
                        "has no library sections, so no `{section}`; leave the section out to read it whole"
                    )
                } else {
                    format!(
                        "has no library section `{section}`; its sections are {}",
                        names.join(", ")
                    )
                },
            });
        }
        Ok(())
    }

    /// The section that a `.lib` line of a library file in `dir` opens; `None` if the line
    /// names a file to read. Both are written `.lib name`: it is a section when the next
    /// `.endl` of the file, among the lines `after` it, closes it (`.endl name`, or
    /// `.endl` alone). An `.endl` alone may close a later `.lib name` instead: then a line
    /// that names a file there is reads that file.
    fn opened_section(
        &self,
        line: &SourceLine,
        after: &[SourceLine],
        dir: &Path,
    ) -> Option<String> {
        let [_, name] = &line.tokens[..] else {
            return None;
        };
        let end = after.iter().position(|l| l.command() == ".endl")?;
        let opens = match after[end].tokens.get(1) {
            Some(closed) => closed.eq_ignore_ascii_case(name),
            None => {
                let later = after[..end]
                    .iter()
                    .any(|l| l.command() == ".lib" && l.tokens.len() == 2);
                !later || self.find(name, dir).is_none()
            }
        };
        opens.then(|| name.clone())
    }

    /// The file `name`: next to the including file, in `dir`, or in a library folder.
    fn find(&self, name: &str, dir: &Path) -> Option<PathBuf> {
        if self.downloaded && !is_name(name) {
            return None;
        }
        std::iter::once(dir)
            .chain(self.libraries.iter().map(PathBuf::as_path))
            .map(|folder| folder.join(name))
            .find(|path| path.is_file())
    }

    /// Splices in the file named by an `.include` or `.lib` line of a file in `dir`.
    fn include(&mut self, line: &SourceLine, dir: &Path) -> Result<(), ParseError> {
        let command = line.command();
        let arguments = line.arguments();
        // The file name, in quotes if it has spaces, and whatever follows it.
        let quote = arguments.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (name, rest) = if let Some(quote) = quote {
            let quoted = &arguments[1..];
            let end = quoted
                .find(quote)
                .ok_or_else(|| line.error(format!("missing closing quote after `{command}`")))?;
            (&quoted[..end], quoted[end + 1..].trim())
        } else {
            let end = arguments
                .find(char::is_whitespace)
                .unwrap_or(arguments.len());
            (&arguments[..end], arguments[end..].trim())
        };
        if name.is_empty() {
            return Err(line.error(format!("expected `{command} filename`")));
        }
        let section = (command == ".lib" && !rest.is_empty()).then_some(rest);
        if (section.is_none() && !rest.is_empty()) || rest.contains(char::is_whitespace) {
            return Err(line.error(format!("unexpected `{rest}` after `{command} {name}`")));
        }

        if self.downloaded && !is_name(name) {
            return Err(line.error(format!(
                "it includes a file by its path, `{name}`, which SimF does not follow in a downloaded file"
            )));
        }
        let Some(path) = self.find(name, dir) else {
            let mut places = format!("`{}`", dir.join(name).display());
            for library in self.libraries {
                places.push_str(&format!(", `{}`", library.join(name).display()));
            }
            return Err(line.error(format!(
                "cannot find the file `{name}` (looked for {places}). SimF does not ship the models of component vendors or the libraries of other simulators: download the file and put it next to the netlist or in a library folder"
            )));
        };
        let bytes = std::fs::read(&path)
            .map_err(|e| line.error(format!("cannot read `{}`: {e}", path.display())))?;
        // (A file of a few bytes takes work, too.)
        self.included += bytes.len() + 1000;
        if self.downloaded && self.included > MAX_INCLUDED {
            return Err(line.error("it includes too many files, or too large ones"));
        }
        let identity = path.canonicalize().unwrap_or_else(|_| path.clone());
        // A section may read another one of its own file.
        let identity = (identity, section.map(str::to_ascii_lowercase));
        if self.open.contains(&identity) {
            return Err(line.error(match section {
                Some(section) => format!("the section `{section}` of `{name}` includes itself"),
                None => format!("`{name}` includes itself"),
            }));
        }
        if self.open.len() >= MAX_DEPTH {
            return Err(line.error("files are included too deeply"));
        }
        self.open.push(identity);
        if !self.files.contains(&path) {
            self.files.push(path.clone());
        }
        let label: Arc<str> = Arc::from(name);
        let inner_dir = path.parent().unwrap_or(dir).to_path_buf();
        let result = self.load(
            &decode(&bytes),
            &inner_dir,
            Some(&label),
            section,
            Some(line.anchor),
        );
        self.open.pop();
        // A section that is not there is an error of the line that names it.
        result.map_err(|e| match e {
            ParseError {
                line: 0,
                file: None,
                message,
            } => line.error(format!("`{name}` {message}")),
            e => e,
        })
    }
}

/// Whether `name` is a file's name alone, with no folder, drive or stream.
fn is_name(name: &str) -> bool {
    !name.contains(['/', '\\', ':'])
}

/// The text of the model file whose contents are `bytes`, as SimF reads it, whatever its
/// encoding.
pub fn model_text(bytes: &[u8]) -> String {
    decode(bytes)
}

/// The text of a netlist or model file. They are UTF-8 or a legacy 8-bit encoding (read
/// as UTF-8, replacing what is not), or UTF-16 as LTspice sometimes writes them. Files
/// from the DOS era end with a Ctrl-Z character, which ends the text.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let utf16 = |units: &[u8], little: bool| {
        let units: Vec<u16> = units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| {
                if little {
                    u16::from_le_bytes(unit)
                } else {
                    u16::from_be_bytes(unit)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        [_, 0, _, 0, ..] => utf16(bytes, true),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    let text = text.trim_start_matches('\u{feff}');
    let end = text.find('\u{1a}').unwrap_or(text.len());
    text[..end].to_string()
}

// ---------------------------------------------------------------------------------
// Step 2: scopes
// ---------------------------------------------------------------------------------

/// The lines of the top level or of a subcircuit body, and the subcircuits defined
/// there.
#[derive(Debug, Default, PartialEq)]
struct Scope {
    lines: Vec<SourceLine>,
    subcircuits: HashMap<String, Subcircuit>,
}

#[derive(Debug, PartialEq)]
struct Subcircuit {
    name: String,
    /// The line of its `.subckt`.
    line: usize,
    ports: Vec<String>,
    /// Default parameters from the `.subckt` line: name and expression.
    defaults: Vec<(String, String)>,
    /// The work ([`Draws::spend`]) of giving them to an instance.
    defaults_work: u64,
    body: Scope,
}

fn group(lines: Vec<SourceLine>) -> Result<Scope, ParseError> {
    // The scopes being filled: the top level, then each open `.subckt` with its header.
    let mut stack: Vec<(Scope, Option<(SourceLine, Subcircuit)>)> = vec![(Scope::default(), None)];
    for line in lines {
        match line.command().as_str() {
            ".subckt" => {
                let (head, defaults) =
                    split_assignments(line.arguments()).map_err(|e| line.error(e))?;
                let mut names = tokenize(head);
                if names
                    .last()
                    .is_some_and(|last| last.eq_ignore_ascii_case("params:"))
                {
                    names.pop();
                }
                if let Some(keyword) = names.iter().find(|n| n.ends_with(':')) {
                    return Err(
                        line.error(format!("`{keyword}` in `.subckt` is not supported yet"))
                    );
                }
                if names.is_empty() {
                    return Err(line.error(
                        "expected `.subckt name node1 node2 ... [params: name=value ...]`",
                    ));
                }
                let name = names.remove(0);
                let subcircuit = Subcircuit {
                    name,
                    line: line.number,
                    ports: names,
                    defaults_work: defaults
                        .iter()
                        .map(|(name, value)| LINE_WORK + (name.len() + value.len()) as u64)
                        .sum(),
                    defaults,
                    body: Scope::default(),
                };
                if stack.len() > MAX_DEPTH {
                    return Err(line.error("subcircuits are defined inside one another too deeply"));
                }
                stack.push((Scope::default(), Some((line, subcircuit))));
            }
            ".ends" => {
                let Some((body, Some((header, mut subcircuit)))) = stack.pop() else {
                    return Err(line.error("`.ends` without a `.subckt`"));
                };
                if let Some(name) = line.tokens.get(1)
                    && !name.eq_ignore_ascii_case(&subcircuit.name)
                {
                    return Err(line.error(format!(
                        "`.ends {name}` closes `.subckt {}`",
                        subcircuit.name
                    )));
                }
                subcircuit.body = body;
                let parent = &mut stack.last_mut().expect("the top level stays").0;
                let key = subcircuit.name.to_ascii_lowercase();
                if parent.subcircuits.contains_key(&key) {
                    return Err(header.error(format!(
                        "the subcircuit `{}` is defined more than once",
                        subcircuit.name
                    )));
                }
                parent.subcircuits.insert(key, subcircuit);
            }
            // Checked here, so that it is found even in a subcircuit nothing uses.
            ".step" if stack.len() > 1 => {
                return Err(line.error("`.step` is not allowed inside a subcircuit"));
            }
            _ => stack
                .last_mut()
                .expect("the top level stays")
                .0
                .lines
                .push(line),
        }
    }
    let (top, open) = stack.pop().expect("the top level stays");
    match open {
        None => Ok(top),
        Some((header, subcircuit)) => {
            Err(header.error(format!("`.subckt {}` has no `.ends`", subcircuit.name)))
        }
    }
}

/// `name=expression` pairs, as written.
type Assignments = Vec<(String, String)>;

/// Splits `head name1=expr1 name2=expr2 ...` into the head and the assignments. An
/// expression runs to the name of the next assignment, so it may contain spaces; an `=`
/// in double quotes is part of its value (`firmware="a=b.hex"`).
pub(crate) fn split_assignments(text: &str) -> Result<(&str, Assignments), String> {
    let bytes = text.as_bytes();
    // Positions of every `=` outside parentheses, braces and quotes that is an
    // assignment.
    let mut equals = Vec::new();
    let mut depth = 0usize;
    let mut quoted = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 => {
                let before = i.checked_sub(1).map(|k| bytes[k]);
                let after = bytes.get(i + 1).copied();
                let comparison =
                    matches!(before, Some(b'=' | b'<' | b'>' | b'!')) || after == Some(b'=');
                if !comparison {
                    equals.push(i);
                }
            }
            _ => {}
        }
    }
    if quoted {
        return Err(format!("missing closing quote in `{}`", text.trim()));
    }
    // The name before each `=`.
    let mut names = Vec::new();
    for &eq in &equals {
        let end = text[..eq].trim_end().len();
        let start = text[..end]
            .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '$')))
            .map_or(0, |k| {
                k + text[k..].chars().next().map_or(1, char::len_utf8)
            });
        if start == end {
            return Err(format!("expected a name before `=` in `{}`", text.trim()));
        }
        names.push((start, end));
    }
    let head = names.first().map_or(text, |&(start, _)| &text[..start]);
    let mut assignments = Vec::new();
    for (k, (&(start, end), &eq)) in names.iter().zip(&equals).enumerate() {
        let value_end = names.get(k + 1).map_or(text.len(), |next| next.0);
        let value = text[eq + 1..value_end].trim().trim_end_matches(',').trim();
        if value.is_empty() {
            return Err(format!("`{}=` needs a value", &text[start..end]));
        }
        assignments.push((text[start..end].to_string(), value.to_string()));
    }
    Ok((head.trim(), assignments))
}

// ---------------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------------

/// The parameters visible in one scope: its own definitions, evaluated when first used
/// (so their order does not matter), then those of the scope its subcircuit is defined
/// in, out to the global ones.
struct Env<'a> {
    outer: Option<&'a Env<'a>>,
    /// Lowercased name to expression.
    definitions: HashMap<String, String>,
    /// The values evaluated so far. A `.param` is evaluated once per scope, so all its
    /// uses share one value, even one with a random function.
    values: RefCell<HashMap<String, f64>>,
    /// The definitions being evaluated, to detect one that needs itself.
    evaluating: RefCell<Vec<String>>,
    /// The scope's `.func` lines, by lowercased name.
    functions: HashMap<String, Function>,
    /// The random numbers of the run, shared by every scope of it.
    draws: &'a Draws,
}

impl<'a> Env<'a> {
    /// The environment of `scope`, from its `.param` and `.func` lines. Its random
    /// numbers are `draws`, those of the run.
    fn new(
        draws: &'a Draws,
        outer: Option<&'a Env<'a>>,
        scope: &Scope,
    ) -> Result<Self, ParseError> {
        let mut env = Self {
            outer,
            definitions: HashMap::new(),
            values: RefCell::new(HashMap::new()),
            evaluating: RefCell::new(Vec::new()),
            functions: HashMap::new(),
            draws,
        };
        for line in scope.lines.iter().filter(|l| l.command() == ".func") {
            let function = parse_func(line.arguments()).map_err(|e| line.error(e))?;
            let key = function.name().to_ascii_lowercase();
            if env.functions.contains_key(&key) {
                return Err(line.error(format!(
                    "the function `{}` is defined more than once",
                    function.name()
                )));
            }
            env.functions.insert(key, function);
        }
        for line in scope.lines.iter().filter(|l| l.command() == ".param") {
            let (head, assignments) =
                split_assignments(line.arguments()).map_err(|e| line.error(e))?;
            if !head.is_empty() || assignments.is_empty() {
                return Err(line.error("expected `.param name=value [name=value ...]`"));
            }
            for (name, expression) in assignments {
                if env
                    .definitions
                    .insert(name.to_ascii_lowercase(), expression)
                    .is_some()
                {
                    return Err(
                        line.error(format!("the parameter `{name}` is defined more than once"))
                    );
                }
            }
        }
        Ok(env)
    }

    /// The number parameters of an instance of the component `def`: their defaults,
    /// which see only each other. Its text parameters are the instance's
    /// [`TextValue`]s.
    fn component(def: &ComponentDef, draws: &'a Draws) -> Self {
        Self {
            outer: None,
            definitions: def
                .parameters
                .iter()
                .filter(|p| p.kind == ParameterKind::Number)
                .filter_map(|p| {
                    let default = &p.default.as_ref()?.text;
                    // A choice's value is its place in the list.
                    let default = match p.choice(default) {
                        Some(k) => k.to_string(),
                        None => default.clone(),
                    };
                    Some((p.name.to_ascii_lowercase(), default))
                })
                .chain(
                    def.choice_constants()
                        .map(|(name, k)| (name.to_ascii_lowercase(), k.to_string())),
                )
                .collect(),
            values: RefCell::new(HashMap::new()),
            evaluating: RefCell::new(Vec::new()),
            functions: HashMap::new(),
            draws,
        }
    }

    fn get(&self, name: &str) -> Result<Option<f64>, String> {
        let key = name.to_ascii_lowercase();
        if let Some(&value) = self.values.borrow().get(&key) {
            return Ok(Some(value));
        }
        if !self.definitions.contains_key(&key) {
            return self.outer.map_or(Ok(None), |outer| outer.get(name));
        }
        let value = self.define(name).map_err(|e| {
            // (The names of a long chain would hide what is wrong.)
            if e.contains("defined in terms of itself") || e.contains("nested too deeply") {
                e
            } else {
                format!("in the parameter `{name}`: {e}")
            }
        })?;
        Ok(Some(value))
    }

    /// The value of this scope's own parameter `name`, evaluated once.
    fn define(&self, name: &str) -> Result<f64, String> {
        let key = name.to_ascii_lowercase();
        if let Some(&value) = self.values.borrow().get(&key) {
            return Ok(value);
        }
        let Some(expression) = self.definitions.get(&key) else {
            return Err(format!("the parameter `{name}` is not defined"));
        };
        if self.evaluating.borrow().contains(&key) {
            return Err(format!(
                "the parameter `{name}` is defined in terms of itself"
            ));
        }
        self.evaluating.borrow_mut().push(key.clone());
        let result = self.evaluate(expression);
        self.evaluating.borrow_mut().pop();
        let value = result?;
        self.values.borrow_mut().insert(key, value);
        Ok(value)
    }

    fn evaluate(&self, expression: &str) -> Result<f64, String> {
        simf_expr::evaluate(expression, self, self.draws)
    }
}

impl Names for Env<'_> {
    fn parameter(&self, name: &str) -> Result<Option<f64>, String> {
        self.get(name)
    }

    fn function(&self, name: &str) -> Option<(&Function, &dyn Names)> {
        match self.functions.get(name) {
            Some(function) => Some((function, self)),
            None => self.outer.and_then(|outer| outer.function(name)),
        }
    }
}

/// `.func name(arguments) [=] body`; the text after `.func`.
fn parse_func(text: &str) -> Result<Function, String> {
    const FORM: &str = "expected `.func name(arguments) {expression}`";
    let open = text.find('(').ok_or(FORM)?;
    let close = open + text[open..].find(')').ok_or(FORM)?;
    let name = text[..open].trim();
    let arguments: Vec<String> = text[open + 1..close]
        .split(',')
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    let body = text[close + 1..].trim();
    let body = body.strip_prefix('=').unwrap_or(body).trim();
    if name.is_empty() || name.contains(char::is_whitespace) || body.is_empty() {
        return Err(FORM.into());
    }
    Function::new(name, &arguments, body)
}

// ---------------------------------------------------------------------------------
// Step 3: expansion
// ---------------------------------------------------------------------------------

/// The `.model`s a scope sees: its own, then those of the scopes its subcircuit is
/// defined in, out to the global ones. A subcircuit's own models hide the outer ones.
struct ModelNames<'a> {
    prefix: String,
    /// Lowercased name to type (`d`, `npn`...).
    kinds: HashMap<String, String>,
    outer: Option<&'a ModelNames<'a>>,
    /// For the global models of a vendor's file: the lowercased names of those used, since
    /// the rest are left out of the circuit.
    used: Option<&'a RefCell<BTreeSet<String>>>,
}

impl ModelNames<'_> {
    /// The scoped name and the type of the model `name`, if it is defined.
    fn find(&self, name: &str) -> Option<(String, &str)> {
        match self.kinds.get(&name.to_ascii_lowercase()) {
            Some(kind) => Some((format!("{}{name}", self.prefix), kind)),
            None => self.outer.and_then(|outer| outer.find(name)),
        }
    }

    /// The scoped name of the model `name`, which an element uses. One that a vendor's file
    /// does not define is taken as one of its own that is missing, never as the netlist's.
    fn use_model(&self, name: &str) -> String {
        if self.kinds.contains_key(&name.to_ascii_lowercase()) || self.used.is_some() {
            if let Some(used) = self.used {
                used.borrow_mut().insert(name.to_ascii_lowercase());
            }
            return format!("{}{name}", self.prefix);
        }
        self.outer
            .map_or_else(|| name.to_string(), |outer| outer.use_model(name))
    }

    fn is_bjt(&self, name: &str) -> bool {
        self.find(name)
            .is_some_and(|(_, kind)| matches!(kind, "npn" | "pnp"))
    }
}

fn local_models(scope: &Scope) -> HashMap<String, String> {
    scope
        .lines
        .iter()
        .filter(|l| l.command() == ".model")
        .filter_map(|l| {
            let name = l.tokens.get(1)?.to_ascii_lowercase();
            let kind = l.tokens.get(2)?.to_ascii_lowercase();
            Some((name, kind))
        })
        .collect()
}

/// A scope whose subcircuit definitions are visible, with the parameters and models its
/// own lines see.
#[derive(Clone, Copy)]
struct Level<'a> {
    scope: &'a Scope,
    env: &'a Env<'a>,
    models: &'a ModelNames<'a>,
}

/// What an expansion needs to know about where it is.
struct Context<'a> {
    env: &'a Env<'a>,
    /// The scope being expanded, last, after the scopes its definition is written
    /// inside, outermost first. Names are looked up there (lexically), not in the
    /// scopes of the instances that lead here: a subcircuit means the same wherever it
    /// is used.
    levels: Vec<Level<'a>>,
    /// The instance path with a trailing `:`, such as `X1:X2:`; empty at the top level.
    prefix: &'a str,
    /// Lowercased port name to the caller's node.
    ports: &'a HashMap<String, String>,
    models: &'a ModelNames<'a>,
    /// The main-netlist line of the top-level instance being expanded.
    anchor: Option<usize>,
    depth: usize,
    /// The component files `X` lines may use.
    components: &'a Components,
    /// The microcontrollers' programs.
    firmwares: &'a Firmwares,
    /// The parameters the caller made live for the run.
    live: &'a [LiveRequest],
    /// The pins whose currents the caller asked for.
    pins: &'a [PinRequest],
}

impl Context<'_> {
    fn node(&self, name: &str) -> String {
        if self.prefix.is_empty() || name == "0" {
            return name.to_string();
        }
        match self.ports.get(&name.to_ascii_lowercase()) {
            Some(actual) => self.counted(actual.len(), || actual.clone()),
            None => self.device(name),
        }
    }

    fn device(&self, name: &str) -> String {
        self.counted(self.prefix.len() + name.len(), || {
            format!("{}{name}", self.prefix)
        })
    }

    fn model(&self, name: &str) -> String {
        self.counted(self.prefix.len() + name.len(), || {
            self.models.use_model(name)
        })
    }

    /// The name that `make` makes, about `length` long, counted as work: a long name is
    /// copied to all that is inside its instance. It is empty once the netlist takes too much
    /// work, which [`expand`] then says.
    fn counted(&self, length: usize, make: impl FnOnce() -> String) -> String {
        match self.env.draws.spend(length as u64) {
            Ok(()) => make(),
            Err(_) => String::new(),
        }
    }
}

/// Parses the lines of `scope` into `netlist`, expanding its `X` instances.
fn expand(scope: &Scope, ctx: &Context<'_>, netlist: &mut Netlist) -> Result<(), ParseError> {
    let inside = !ctx.prefix.is_empty();
    for source in &scope.lines {
        ctx.env
            .draws
            .spend(LINE_WORK + source.text.len() as u64)
            .map_err(|e| source.error(e))?;
        let command = source.command();
        // `.step` lines are read once, by `steps`.
        if command == ".param" || command == ".step" || command == ".func" {
            continue;
        }
        let anchor = ctx.anchor.unwrap_or(source.anchor);
        // Errors are reported at the line's own place; what it produces is filed under
        // the line of the main netlist it came from.
        let located = |mut e: ParseError| {
            e.line = source.number;
            e.file = source.file.as_deref().map(str::to_string);
            e
        };
        if command.starts_with('x') {
            instance(source, ctx, netlist)?;
            continue;
        }
        // Its formula is folded here, with the scope's parameters, and kept a formula.
        if is_behavioral(&source.tokens) {
            let (name, kind) = behavioral::parse(&source.text, ctx.env, ctx.env.draws)
                .map_err(|e| source.error(e))?;
            let mut element = Element {
                line: anchor,
                name,
                kind,
            };
            if inside {
                element.name = ctx.device(&element.name);
                rename(&mut element.kind, ctx);
            }
            netlist.elements.push(element);
            continue;
        }
        let line = Line {
            number: anchor,
            tokens: substitute(source, ctx.env)?,
        };
        if command == ".model" {
            let mut model = parse_model(&line).map_err(located)?;
            // A mistake in a vendor's file is reported there.
            if ctx.components.vendor.is_some() {
                check_model(&model, source)?;
            }
            model.name = format!("{}{}", ctx.prefix, model.name);
            netlist.models.push(model);
        } else if command.starts_with('.') {
            if inside {
                return Err(source.error(format!(
                    "`{}` is not allowed inside a subcircuit",
                    source.tokens[0]
                )));
            }
            parse_command(&command, &line, netlist).map_err(located)?;
        } else {
            let mut element = parse_element(&line).map_err(located)?;
            if inside {
                element.name = ctx.device(&element.name);
                rename(&mut element.kind, ctx);
            }
            netlist.elements.push(element);
        }
    }
    Ok(())
}

/// Checks the model `model` of the line `source`, so that a mistake is reported at it.
fn check_model(model: &ModelDef, source: &SourceLine) -> Result<(), ParseError> {
    crate::models::check(model)
        .map_err(|(_, reason)| source.error(format!("the model `{}`: {reason}", model.name)))
}

/// The `.step` lines of the top level, with their `{expressions}` evaluated.
fn steps(top: &Scope, env: &Env<'_>) -> Result<Vec<Step>, ParseError> {
    let mut steps: Vec<Step> = Vec::new();
    for source in top.lines.iter().filter(|l| l.command() == ".step") {
        let line = Line {
            number: source.anchor,
            tokens: substitute(source, env)?,
        };
        let step = parse_step(&line).map_err(|mut e| {
            e.line = source.number;
            e.file = source.file.as_deref().map(str::to_string);
            e
        })?;
        if steps.len() == MAX_STEPS {
            return Err(source.error("at most three `.step` lines can be nested"));
        }
        if let Some(other) = steps.iter().find(|s| s.target.same_as(&step.target)) {
            return Err(source.error(format!(
                "`{}` is already stepped on line {}",
                step.target.name(),
                other.line
            )));
        }
        steps.push(step);
    }
    Ok(steps)
}

/// Replaces every `{expression}` token by its value.
fn substitute(source: &SourceLine, env: &Env<'_>) -> Result<Vec<String>, ParseError> {
    source
        .tokens
        .iter()
        .map(|token| {
            if token.starts_with('{') {
                env.evaluate(token)
                    .map(|value| format!("{value:e}"))
                    .map_err(|e| source.error(format!("`{token}`: {e}")))
            } else {
                Ok(token.clone())
            }
        })
        .collect()
}

/// Expands `Xname node1 node2 ... subcircuit [params:] [name=value ...]`.
fn instance(
    source: &SourceLine,
    ctx: &Context<'_>,
    netlist: &mut Netlist,
) -> Result<(), ParseError> {
    const FORM: &str = "Xname node1 node2 ... subcircuit [name=value ...]";
    let (head, overrides) = split_assignments(&source.text).map_err(|e| source.error(e))?;
    let mut fields = tokenize(head);
    if fields
        .last()
        .is_some_and(|last| last.eq_ignore_ascii_case("params:"))
    {
        fields.pop();
    }
    if fields.len() < 2 {
        return Err(source.error(format!("expected `{FORM}`")));
    }
    let name = fields.remove(0);
    let subcircuit_name = fields.pop().unwrap_or_default();
    // The innermost visible definition.
    let Some((level, subcircuit)) = ctx.levels.iter().enumerate().rev().find_map(|(k, level)| {
        level
            .scope
            .subcircuits
            .get(&subcircuit_name.to_ascii_lowercase())
            .map(|s| (k, s))
    }) else {
        if let Some(file) = &ctx.components.vendor {
            return Err(source.error(format!(
                "there is no `.subckt {subcircuit_name}` in `{file}`"
            )));
        }
        return match ctx
            .components
            .found
            .get(&subcircuit_name.to_ascii_lowercase())
        {
            Some(Ok(def)) => component_instance(source, ctx, netlist, &name, &fields, &overrides, def),
            Some(Err(error)) => Err(component_error(source, error)),
            None => Err(source.error(format!(
                "there is no `.subckt {subcircuit_name}` and no component file `{subcircuit_name}.toml` (looked for {}); expected `{FORM}`",
                ctx.components.library.places(&subcircuit_name)
            ))),
        };
    };
    if fields.len() != subcircuit.ports.len() {
        return Err(source.error(format!(
            "`{name}` connects {} nodes but `.subckt {}` has {} ({})",
            fields.len(),
            subcircuit.name,
            subcircuit.ports.len(),
            subcircuit.ports.join(" ")
        )));
    }
    if ctx.depth >= MAX_DEPTH {
        return Err(source.error(format!(
            "subcircuits are nested more than {MAX_DEPTH} deep; does `{}` contain itself?",
            subcircuit.name
        )));
    }

    // Parameters: the body's `.param`s over the defaults of the `.subckt` line, and
    // the values given on the `X` line (evaluated by the caller) over both. Other names
    // are looked up where the subcircuit is defined.
    let home = ctx.levels[level];
    let copied = subcircuit.defaults_work + ctx.prefix.len() as u64 + name.len() as u64;
    home.env.draws.spend(copied).map_err(|e| source.error(e))?;
    let mut env = Env::new(home.env.draws, Some(home.env), &subcircuit.body)?;
    for (parameter, expression) in &subcircuit.defaults {
        env.definitions
            .entry(parameter.to_ascii_lowercase())
            .or_insert_with(|| expression.clone());
    }
    for (parameter, expression) in &overrides {
        let value = ctx
            .env
            .evaluate(expression)
            .map_err(|e| source.error(format!("`{parameter}={expression}`: {e}")))?;
        env.values
            .borrow_mut()
            .insert(parameter.to_ascii_lowercase(), value);
    }

    let mut ports: HashMap<String, String> = subcircuit
        .ports
        .iter()
        .zip(&fields)
        .map(|(formal, actual)| (formal.to_ascii_lowercase(), ctx.node(actual)))
        .collect();
    let prefix = format!("{}{name}:", ctx.prefix);
    let anchor = ctx.anchor.unwrap_or(source.anchor);
    ammeters(
        &prefix,
        &subcircuit.ports,
        &mut ports,
        ctx.pins,
        source,
        anchor,
        netlist,
    )?;
    let models = ModelNames {
        prefix: prefix.clone(),
        kinds: local_models(&subcircuit.body),
        outer: Some(home.models),
        used: None,
    };
    let mut levels = ctx.levels[..=level].to_vec();
    levels.push(Level {
        scope: &subcircuit.body,
        env: &env,
        models: &models,
    });
    let inner = Context {
        env: &env,
        levels,
        prefix: &prefix,
        ports: &ports,
        models: &models,
        anchor: Some(ctx.anchor.unwrap_or(source.anchor)),
        depth: ctx.depth + 1,
        components: ctx.components,
        firmwares: ctx.firmwares,
        live: ctx.live,
        pins: ctx.pins,
    };
    expand(&subcircuit.body, &inner, netlist)
}

// ---------------------------------------------------------------------------------
// Component files
// ---------------------------------------------------------------------------------

/// A component file's error, as a netlist error: in the file and at the line it is in.
fn component_error(source: &SourceLine, error: &ComponentError) -> ParseError {
    match error.line {
        0 => source.error(format!("{}: {}", error.file, error.message)),
        line => ParseError {
            line,
            file: Some(error.file.clone()),
            message: error.message.clone(),
        },
    }
}

/// The value of a text parameter, and where it was written: the folder of that file,
/// where a file it names is looked for, and the place for errors about it.
#[derive(Debug, Clone)]
pub(crate) struct TextValue {
    /// The text, without quotes.
    pub(crate) text: String,
    /// The folder of the file it was written in.
    pub(crate) folder: PathBuf,
    /// That file, as errors name it (`None` for the netlist), and the line.
    pub(crate) file: Option<String>,
    pub(crate) line: usize,
}

impl TextValue {
    /// An error about this value, at the place it was written.
    pub(crate) fn error(&self, message: impl Into<String>) -> ParseError {
        ParseError {
            line: self.line,
            file: self.file.clone(),
            message: message.into(),
        }
    }
}

/// Adds to `texts` the defaults of the text parameters of `def` that it does not give,
/// each written in `def`'s file: a file it names is looked for next to it, or in
/// `folder` for a component that has no folder (one shipped with SimF).
fn text_defaults(def: &ComponentDef, texts: &mut HashMap<String, TextValue>, folder: &Path) {
    let own = match &def.origin {
        Origin::File(path) => path.parent().map(Path::to_path_buf),
        Origin::Shipped | Origin::Text => None,
    }
    .unwrap_or_else(|| folder.to_path_buf());
    for parameter in &def.parameters {
        let key = parameter.name.to_ascii_lowercase();
        if parameter.kind != ParameterKind::Text || texts.contains_key(&key) {
            continue;
        }
        if let Some(default) = &parameter.default {
            texts.insert(
                key,
                TextValue {
                    text: default.text.clone(),
                    folder: own.clone(),
                    file: Some(def.file.clone()),
                    line: default.line,
                },
            );
        }
    }
}

/// An instance of a component being expanded.
struct Instance<'a> {
    def: &'a ComponentDef,
    /// Its number parameters: the values it was given over the component's defaults.
    env: &'a Env<'a>,
    /// Its text parameters, by lowercased name: those it was given, then the defaults.
    texts: HashMap<String, TextValue>,
    /// The folder of the netlist file whose `X` line it comes from.
    folder: PathBuf,
    /// The lowercased names of the parameters it was given values for.
    given: HashSet<String>,
    /// The instance path with a trailing `:`, such as `X1:` or `X1:x2:`.
    prefix: String,
    /// Lowercased pin name to the caller's node.
    ports: HashMap<String, String>,
    /// The main-netlist line of the top-level instance, which its elements are filed
    /// under.
    anchor: usize,
    depth: usize,
    /// Where the values it was given are written, for errors about them: the file
    /// (`None` for the netlist itself) and the line.
    used_at: (Option<String>, usize),
    /// The microcontrollers' programs.
    firmwares: &'a Firmwares,
    /// The parameters the caller made live for the run.
    live: &'a [LiveRequest],
    /// The pins whose currents the caller asked for, for a vendor's inner subcircuits.
    pins: &'a [PinRequest],
    /// The component files, with the vendors' model files.
    components: &'a Components,
}

/// Expands `Xname node1 node2 ... component [name=value ...]`, where `component` is a
/// component file.
fn component_instance(
    source: &SourceLine,
    ctx: &Context<'_>,
    netlist: &mut Netlist,
    name: &str,
    fields: &[String],
    overrides: &Assignments,
    def: &ComponentDef,
) -> Result<(), ParseError> {
    if fields.len() != def.pins.len() {
        return Err(source.error(format!(
            "`{name}` connects {} nodes but the component `{}` has {} pins ({})",
            fields.len(),
            def.name,
            def.pins.len(),
            def.pins.join(" ")
        )));
    }
    if ctx.depth >= MAX_DEPTH {
        return Err(source.error(format!(
            "subcircuits and components are nested more than {MAX_DEPTH} deep"
        )));
    }
    // The values given on the `X` line are evaluated by the caller; a text is taken as
    // written, without its quotes.
    let env = Env::component(def, ctx.env.draws);
    let mut given = HashSet::new();
    let mut texts = HashMap::new();
    for (parameter, expression) in overrides {
        let (key, value) =
            given_value(def, parameter, expression, ctx.env).map_err(|e| source.error(e))?;
        given.insert(key.clone());
        match value {
            Given::Text(text) => {
                texts.insert(
                    key,
                    TextValue {
                        text,
                        folder: source.dir.to_path_buf(),
                        file: source.file.as_deref().map(str::to_string),
                        line: source.number,
                    },
                );
            }
            Given::Number(value) => {
                env.values.borrow_mut().insert(key, value);
            }
        }
    }
    text_defaults(def, &mut texts, &source.dir);
    if let Some(missing) = missing_text(def, |key| texts.contains_key(key)) {
        return Err(source.error(missing_text_message(name, def, missing)));
    }
    let mut ports = def
        .pins
        .iter()
        .zip(fields)
        .map(|(pin, actual)| (pin.to_ascii_lowercase(), ctx.node(actual)))
        .collect();
    let prefix = format!("{}{name}:", ctx.prefix);
    let anchor = ctx.anchor.unwrap_or(source.anchor);
    ammeters(
        &prefix, &def.pins, &mut ports, ctx.pins, source, anchor, netlist,
    )?;
    let instance = Instance {
        def,
        env: &env,
        texts,
        folder: source.dir.to_path_buf(),
        given,
        prefix,
        ports,
        anchor,
        depth: ctx.depth + 1,
        used_at: (source.file.as_deref().map(str::to_string), source.number),
        firmwares: ctx.firmwares,
        live: ctx.live,
        pins: ctx.pins,
        components: ctx.components,
    };
    expand_component(&instance, netlist)
}

/// "its parameters are a, b", or "it has no parameters".
fn parameter_list(def: &ComponentDef) -> String {
    if def.parameters.is_empty() {
        return "it has no parameters".into();
    }
    let names: Vec<&str> = def.parameters.iter().map(|p| p.name.as_str()).collect();
    format!("its parameters are {}", names.join(", "))
}

/// A value given to a component's parameter.
enum Given {
    /// A text parameter's text, without its quotes.
    Text(String),
    /// A number parameter's value.
    Number(f64),
}

/// The value `expression` that an instance gives the parameter `parameter` of `def`,
/// with the parameter's lowercased name: a text is taken as written, without its
/// quotes; a number is evaluated in `caller`, the scope of the instance's line.
fn given_value(
    def: &ComponentDef,
    parameter: &str,
    expression: &str,
    caller: &Env<'_>,
) -> Result<(String, Given), String> {
    let Some(declared) = def.parameter(parameter) else {
        return Err(format!(
            "the component `{}` has no parameter `{parameter}`; {}",
            def.name,
            parameter_list(def)
        ));
    };
    let key = parameter.to_ascii_lowercase();
    if declared.kind == ParameterKind::Text {
        let text = expression
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .unwrap_or(expression);
        return Ok((key, Given::Text(text.to_string())));
    }
    if !declared.choices.is_empty() {
        let name = expression
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .unwrap_or(expression);
        if let Some(k) = declared.choice(name) {
            return Ok((key, Given::Number(k as f64)));
        }
        let wrong = not_a_choice(def, declared, name);
        // Not one of the names: its place in the list, as a formula.
        let value = caller.evaluate(expression).map_err(|e| {
            let word = name.chars().all(|c| c.is_alphanumeric() || c == '_');
            // (Of a word the list says enough.)
            if word {
                wrong.clone()
            } else {
                format!("{wrong}: {e}")
            }
        })?;
        // A stepped value may be a rounding away from a whole one.
        let place = value.round();
        let near = (value - place).abs() < 1e-9;
        return if near && out_of_range(def, declared, place).is_none() {
            Ok((key, Given::Number(place)))
        } else {
            Err(wrong)
        };
    }
    if expression.starts_with('"') {
        return Err(format!(
            "`{parameter}` is a number: write it without quotes"
        ));
    }
    let value = caller
        .evaluate(expression)
        .map_err(|e| format!("`{parameter}={expression}`: {e}"))?;
    Ok((key, Given::Number(value)))
}

/// The first text parameter of `def` without a default that `has` (given its
/// lowercased name) says the instance does not give.
fn missing_text(def: &ComponentDef, has: impl Fn(&str) -> bool) -> Option<&Parameter> {
    def.parameters.iter().find(|p| {
        p.kind == ParameterKind::Text && p.default.is_none() && !has(&p.name.to_ascii_lowercase())
    })
}

/// What the instance `name` of `def` is told when it does not give `missing`.
fn missing_text_message(name: &str, def: &ComponentDef, missing: &Parameter) -> String {
    format!(
        "`{name}` needs `{}=`: the component `{}` has no default for it",
        missing.name, def.name
    )
}

/// What an instance that gives the parameter `parameter` of `def` the value `given`, which
/// is not one of its choices, is told.
fn not_a_choice(def: &ComponentDef, parameter: &Parameter, given: &str) -> String {
    format!(
        "the parameter `{}` of `{}` must be one of {}, not `{given}`",
        parameter.name,
        def.name,
        parameter.choices.join(", ")
    )
}

/// Why `value` does not fit the range of the parameter `parameter` of `def`, if it does
/// not.
fn out_of_range(def: &ComponentDef, parameter: &Parameter, value: f64) -> Option<String> {
    if !parameter.choices.is_empty() {
        let whole = value >= 0.0 && value.fract() == 0.0;
        return (!whole || value >= parameter.choices.len() as f64)
            .then(|| not_a_choice(def, parameter, &value.to_string()));
    }
    if let Some(wanted) = parameter.control.and_then(|c| c.problem(value)) {
        return Some(format!(
            "the parameter `{}` of `{}` must be {wanted}, got {value}",
            parameter.name, def.name
        ));
    }
    let bound = match (parameter.min, parameter.max) {
        (Some(min), _) if value < min => format!("at least {min}"),
        (_, Some(max)) if value > max => format!("at most {max}"),
        _ => return None,
    };
    Some(format!(
        "the parameter `{}` of `{}` must be {bound}, got {value}",
        parameter.name, def.name
    ))
}

/// A mistake in the values an instance gives a component's parameters, found by
/// [`check_parameters`].
#[derive(Debug, Clone, PartialEq)]
pub struct ParameterProblem {
    /// The parameter it is about, as the component file names it; `None` when it is
    /// about the instance as a whole (a `.param` line of `directives` that cannot be
    /// read, a parameter the component does not have).
    pub parameter: Option<String>,
    /// What is wrong: the message parsing the netlist would give, without its line.
    pub message: String,
}

/// Checks the values that the instance `instance` of the component `def` gives its
/// parameters (`given`: name and value, as an `X` line writes them), as parsing a
/// netlist does, with the same messages: unknown parameters, quoted numbers, formulas
/// that cannot be evaluated, a missing text, and each number within its range (also
/// those the instance leaves at their default). `directives` are the netlist's other
/// lines, read as the first run of the netlist sees them: its top-level `.param`,
/// `.func` and `.step` lines and `.options seed=`, also from the files its `.include`
/// and `.lib` lines name (looked up in `dir`, then in the `libraries` folders, as
/// [`parse_with`](crate::parse_with) does); `.subckt` bodies keep their parameters to
/// themselves.
///
/// Nothing is built: a firmware named by a text parameter is not read or compiled.
/// Parsing the netlist stops at its first mistake; this goes on, one problem per
/// parameter.
pub fn check_parameters(
    instance: &str,
    def: &ComponentDef,
    given: &[(String, String)],
    directives: &[String],
    dir: &Path,
    libraries: &[PathBuf],
) -> Vec<ParameterProblem> {
    on_large_stack(|| check_parameters_here(instance, def, given, directives, dir, libraries))
}

fn check_parameters_here(
    instance: &str,
    def: &ComponentDef,
    given: &[(String, String)],
    directives: &[String],
    dir: &Path,
    libraries: &[PathBuf],
) -> Vec<ParameterProblem> {
    let whole = |message: String| ParameterProblem {
        parameter: None,
        message,
    };
    let mut text = String::from("check\n");
    for line in directives {
        text.push_str(line);
        text.push('\n');
    }
    let top = match read_lines(&text, dir, libraries).and_then(|(lines, _)| group(lines)) {
        Ok(top) => top,
        Err(e) => return vec![whole(e.message)],
    };
    let seed = match seed(&top) {
        Ok(seed) => seed,
        Err(e) => return vec![whole(e.message)],
    };
    // The first value of each stepped parameter, as the netlist's first run has it, in
    // fresh names: a formula read while finding the steps is evaluated again.
    let first: Vec<(String, f64)> =
        match Env::new(&Draws::new(seed, 0), None, &top).and_then(|env| steps(&top, &env)) {
            Ok(steps) => steps
                .into_iter()
                .filter_map(|step| match step.target {
                    StepTarget::Param(name) => Some((name.to_ascii_lowercase(), step.values[0])),
                    _ => None,
                })
                .collect(),
            Err(e) => return vec![whole(e.message)],
        };
    let draws = Draws::new(seed, 0);
    let caller = match Env::new(&draws, None, &top) {
        Ok(env) => env,
        Err(e) => return vec![whole(e.message)],
    };
    caller.values.borrow_mut().extend(first);

    let mut problems = Vec::new();
    let env = Env::component(def, &draws);
    let mut texts = HashSet::new();
    let mut given_keys = HashSet::new();
    for (parameter, expression) in given {
        match given_value(def, parameter, expression, &caller) {
            Ok((key, Given::Text(_))) => {
                texts.insert(key);
            }
            Ok((key, Given::Number(value))) => {
                env.values.borrow_mut().insert(key.clone(), value);
                given_keys.insert(key);
            }
            Err(message) => problems.push(ParameterProblem {
                parameter: def.parameter(parameter).map(|p| p.name.clone()),
                message,
            }),
        }
    }
    if let Some(missing) = missing_text(def, |key| texts.contains(key)) {
        problems.push(ParameterProblem {
            parameter: Some(missing.name.clone()),
            message: missing_text_message(instance, def, missing),
        });
    }
    for parameter in &def.parameters {
        let Some(default) = parameter
            .default
            .as_ref()
            .filter(|_| parameter.kind == ParameterKind::Number)
        else {
            continue;
        };
        let key = parameter.name.to_ascii_lowercase();
        // A value given that could not be evaluated is reported once, above.
        if problems
            .iter()
            .any(|p| p.parameter.as_deref() == Some(parameter.name.as_str()))
        {
            continue;
        }
        let problem = match env.define(&parameter.name) {
            Err(e) => Some(format!("{}: {e}", default.key)),
            Ok(value) => out_of_range(def, parameter, value).map(|message| {
                if given_keys.contains(&key) {
                    message
                } else {
                    format!("{message} (its default)")
                }
            }),
        };
        if let Some(message) = problem {
            problems.push(ParameterProblem {
                parameter: Some(parameter.name.clone()),
                message,
            });
        }
    }
    problems
}

/// The resistance of a switch when closed and open, if a file does not give them: those
/// of SPICE3's switch.
const SWITCH_RON: f64 = 1.0;
const SWITCH_ROFF: f64 = 1e12;

/// The output resistance of a digital part of a component file, if neither the part
/// nor `[logic]` gives one: that of an `A` device.
const DEFAULT_ROUT: f64 = 1.0;

/// Adds the elements, models, states and rules of a component instance to `netlist`.
fn expand_component(inst: &Instance<'_>, netlist: &mut Netlist) -> Result<(), ParseError> {
    let def = inst.def;
    let at = |text: &Text, message: String| ParseError {
        line: text.line,
        file: Some(def.file.clone()),
        message,
    };

    // Every number parameter, in file order, so that an error in a default is reported
    // at its own line; and each within its range.
    for parameter in &def.parameters {
        let Some(default) = parameter
            .default
            .as_ref()
            .filter(|_| parameter.kind == ParameterKind::Number)
        else {
            continue;
        };
        let value = inst
            .env
            .define(&parameter.name)
            .map_err(|e| at(default, format!("{}: {e}", default.key)))?;
        if let Some(message) = out_of_range(def, parameter, value) {
            return Err(
                if inst.given.contains(&parameter.name.to_ascii_lowercase()) {
                    ParseError {
                        line: inst.used_at.1,
                        file: inst.used_at.0.clone(),
                        message,
                    }
                } else {
                    at(default, format!("{message} (its default)"))
                },
            );
        }
    }

    if let Some(subcircuit) = &def.subcircuit {
        return expand_vendor(inst, subcircuit, netlist);
    }

    let node = |name: &str| -> String {
        if name == "0" {
            return name.to_string();
        }
        match inst.ports.get(&name.to_ascii_lowercase()) {
            Some(actual) => actual.clone(),
            None => format!("{}{}", inst.prefix, def.node(name).unwrap_or(name)),
        }
    };
    // The parameters the caller made live for this run: each becomes a state of the
    // instance, starting at the parameter's value, which the parts' formulas read
    // instead of the value (the component file allows only those that may read states
    // to read it).
    let instance = inst.prefix.trim_end_matches(':').to_ascii_lowercase();
    let mut live = Vec::new();
    for request in inst.live.iter().filter(|r| r.instance == instance) {
        let used_at = |message: String| ParseError {
            line: inst.used_at.1,
            file: inst.used_at.0.clone(),
            message,
        };
        let Some(parameter) = def.parameter(&request.parameter) else {
            return Err(used_at(format!(
                "`{}`: the component `{}` has no parameter `{}`; {}",
                request.given,
                def.name,
                request.parameter,
                parameter_list(def)
            )));
        };
        if !parameter.live {
            let names: Vec<&str> = def
                .parameters
                .iter()
                .filter(|p| p.live)
                .map(|p| p.name.as_str())
                .collect();
            let which = if names.is_empty() {
                format!("`{}` has none", def.name)
            } else {
                format!("those of `{}` are {}", def.name, names.join(", "))
            };
            return Err(used_at(format!(
                "`{}`: the parameter `{}` cannot change during a run; only parameters marked `live = true` in the component file can, and {which}",
                request.given, parameter.name
            )));
        }
        let name = parameter.name.to_ascii_lowercase();
        let initial = inst.env.evaluate(&name).map_err(used_at)?;
        netlist.states.push(StateDef {
            line: inst.anchor,
            name: format!("{}{}", inst.prefix, parameter.name),
            initial,
        });
        netlist.live.push(LiveParameter {
            name: format!("{instance}.{name}"),
            state: format!("{instance}:{name}"),
            min: parameter.min,
            max: parameter.max,
            initial,
        });
        live.push(name);
    }
    let names = HideLive {
        env: inst.env,
        hidden: &live,
    };
    let states: Vec<String> = def
        .states
        .iter()
        .map(|s| s.name.to_ascii_lowercase())
        .chain(live.iter().cloned())
        .collect();
    // A formula that may read the circuit, with its names in the flat circuit.
    let formula = |text: &Text| -> Result<Expr, ParseError> {
        let mut expr = simf_expr::formula(&text.text, &names, inst.env.draws, &states)
            .map_err(|e| at(text, format!("{}: {e}", text.key)))?;
        expr.rename_inputs(&mut |input| match input {
            Input::Voltage(n) => *n = node(n),
            Input::Current(device) => *device = format!("{}{device}", inst.prefix),
            Input::State(state) => *state = format!("{}{state}", inst.prefix).to_ascii_lowercase(),
            Input::Time => {}
        });
        Ok(expr)
    };
    let number = |text: &Text| -> Result<f64, ParseError> {
        inst.env
            .evaluate(&text.text)
            .map_err(|e| at(text, format!("{}: {e}", text.key)))
    };
    // An inline model, checked here so that an error points at its key in the file.
    let model = |part: &simf_components::Part,
                 table: &str,
                 kind: &str,
                 parameters: &[(String, Text)]|
     -> Result<ModelDef, ParseError> {
        let model = ModelDef {
            line: inst.anchor,
            name: format!("{}{}", inst.prefix, part.name),
            kind: kind.to_string(),
            parameters: parameters
                .iter()
                .map(|(key, text)| Ok((key.clone(), format!("{:e}", number(text)?))))
                .collect::<Result<_, ParseError>>()?,
        };
        match crate::models::check(&model) {
            Ok(()) => Ok(model),
            Err((Some(k), reason)) => {
                let text = &parameters[k].1;
                Err(at(text, format!("{}: {reason}", text.key)))
            }
            Err((None, reason)) => Err(ParseError {
                line: part.line,
                file: Some(def.file.clone()),
                message: format!("the model of [[{table}]] `{}`: {reason}", part.name),
            }),
        }
    };

    crate::chip::check_shown(def)?;
    for part in &def.parts {
        // A part whose `when` is 0 is not built at all (it reads parameters only).
        if let Some(when) = &part.when
            && number(when)? == 0.0
        {
            continue;
        }
        let name = format!("{}{}", inst.prefix, part.name);
        let kind = match &part.kind {
            PartKind::Resistor {
                between: [a, b],
                value,
            } => {
                let (p, n) = (node(a), node(b));
                match formula(value)? {
                    Expr::Number(resistance) => ElementKind::Resistor {
                        p,
                        n,
                        resistance,
                        model: None,
                    },
                    // A resistance that reads the circuit: a current V/R.
                    resistance => {
                        let voltage =
                            |node: &str| Box::new(Expr::Input(Input::Voltage(node.to_string())));
                        let across = Expr::Binary(BinaryOp::Sub, voltage(&p), voltage(&n));
                        ElementKind::Behavioral {
                            p,
                            n,
                            output: PolyOutput::Current,
                            formula: Expr::Binary(
                                BinaryOp::Div,
                                Box::new(across),
                                Box::new(resistance),
                            ),
                        }
                    }
                }
            }
            PartKind::Capacitor {
                between: [a, b],
                value,
                ic,
            } => ElementKind::Capacitor {
                p: node(a),
                n: node(b),
                capacitance: number(value)?,
                ic: ic.as_ref().map(number).transpose()?,
            },
            PartKind::Inductor {
                between: [a, b],
                value,
                ic,
            } => ElementKind::Inductor {
                p: node(a),
                n: node(b),
                inductance: number(value)?,
                ic: ic.as_ref().map(number).transpose()?,
                rser: None,
            },
            PartKind::VoltageSource {
                between: [a, b],
                value,
            }
            | PartKind::CurrentSource {
                between: [a, b],
                value,
            } => {
                let (p, n) = (node(a), node(b));
                let voltage = matches!(part.kind, PartKind::VoltageSource { .. });
                match formula(value)? {
                    Expr::Number(v) if voltage => ElementKind::VoltageSource {
                        p,
                        n,
                        value: SourceSpec::dc(v),
                    },
                    Expr::Number(i) => ElementKind::CurrentSource {
                        p,
                        n,
                        value: SourceSpec::dc(i),
                    },
                    formula => ElementKind::Behavioral {
                        p,
                        n,
                        output: if voltage {
                            PolyOutput::Voltage
                        } else {
                            PolyOutput::Current
                        },
                        formula,
                    },
                }
            }
            PartKind::Generator(generator) => {
                let [a, b] = &generator.between;
                let shape = &generator.shape;
                // The shape is written plainly, or names a text parameter that holds it;
                // a wrong one is reported where it is written.
                let (written, file, line) = match def
                    .text_parameter(&shape.text)
                    .and_then(|p| inst.texts.get(&p.name.to_ascii_lowercase()))
                {
                    Some(value) => (value.text.clone(), value.file.clone(), value.line),
                    None => (shape.text.clone(), Some(def.file.clone()), shape.line),
                };
                let shape = match written.trim().to_ascii_lowercase().as_str() {
                    "sine" => Shape::Sine,
                    "square" => Shape::Square,
                    "triangle" => Shape::Triangle,
                    _ => {
                        return Err(ParseError {
                            line,
                            file,
                            message: format!(
                                "{}: {} is `{written}`; it must be `sine`, `square` or `triangle`",
                                inst.prefix.trim_end_matches(':'),
                                shape.key
                            ),
                        });
                    }
                };
                let mut settings = FunctionSettings {
                    shape,
                    frequency: 0.0,
                    amplitude: 0.0,
                    offset: 0.0,
                    duty: 0.5,
                    symmetry: 0.5,
                    rise: 0.0,
                };
                for (key, text) in part.kind.generator_values() {
                    let v = number(text)?;
                    check_generator_value(key, v)
                        .map_err(|rule| at(text, format!("{} {rule}, not {v}", text.key)))?;
                    let field = match key {
                        "frequency" => &mut settings.frequency,
                        "amplitude" => &mut settings.amplitude,
                        "offset" => &mut settings.offset,
                        "duty" => &mut settings.duty,
                        "symmetry" => &mut settings.symmetry,
                        _ => &mut settings.rise,
                    };
                    *field = v;
                }
                // DC analyses see the offset; an AC analysis a sine of the amplitude's
                // peak, at phase 0, so a Bode plot reads in real volts.
                ElementKind::VoltageSource {
                    p: node(a),
                    n: node(b),
                    value: SourceSpec {
                        dc: Some(settings.offset),
                        ac: Some((settings.amplitude / 2.0, 0.0)),
                        waveform: Some(WaveformSpec::Function(settings)),
                        uart: None,
                    },
                }
            }
            PartKind::Switch {
                between: [a, b],
                closed,
                ron,
                roff,
            } => ElementKind::StateSwitch {
                p: node(a),
                n: node(b),
                closed: formula(closed)?,
                ron: ron.as_ref().map(number).transpose()?.unwrap_or(SWITCH_RON),
                roff: roff
                    .as_ref()
                    .map(number)
                    .transpose()?
                    .unwrap_or(SWITCH_ROFF),
            },
            PartKind::Diode {
                anode,
                cathode,
                model: parameters,
            } => {
                netlist.models.push(model(part, "diode", "d", parameters)?);
                ElementKind::Diode {
                    p: node(anode),
                    n: node(cathode),
                    model: name.clone(),
                    area: 1.0,
                    off: false,
                }
            }
            PartKind::Bjt {
                polarity,
                collector,
                base,
                emitter,
                model: parameters,
            } => {
                let kind = match polarity {
                    Polarity::N => "npn",
                    Polarity::P => "pnp",
                };
                netlist.models.push(model(part, kind, kind, parameters)?);
                ElementKind::Bjt {
                    fields: vec![node(collector), node(base), node(emitter), name.clone()],
                    area: None,
                    off: false,
                }
            }
            PartKind::Mosfet {
                polarity,
                drain,
                gate,
                source,
                bulk,
                l,
                w,
                model: parameters,
            } => {
                let kind = match polarity {
                    Polarity::N => "nmos",
                    Polarity::P => "pmos",
                };
                netlist.models.push(model(part, kind, kind, parameters)?);
                let mut geometry = Vec::new();
                for (key, text) in [("l", l), ("w", w)] {
                    if let Some(text) = text {
                        geometry.push((key.to_string(), number(text)?));
                    }
                }
                ElementKind::Mosfet {
                    nodes: [node(drain), node(gate), node(source), node(bulk)],
                    model: name.clone(),
                    geometry,
                    off: false,
                }
            }
            PartKind::Subcomponent {
                connect,
                parameters,
                definition,
                ..
            } => {
                let Some(nested) = definition else {
                    return Err(ParseError {
                        line: part.line,
                        file: Some(def.file.clone()),
                        message: format!("[[subcomponent]] `{}` was not found", part.name),
                    });
                };
                if inst.depth >= MAX_DEPTH {
                    return Err(ParseError {
                        line: part.line,
                        file: Some(def.file.clone()),
                        message: format!("components are nested more than {MAX_DEPTH} deep"),
                    });
                }
                // Its parameters are formulas of this component's parameters; a text
                // parameter names one of this component's (as the library checked).
                let env = Env::component(nested, inst.env.draws);
                let mut given = HashSet::new();
                let mut texts = HashMap::new();
                for (parameter, text) in parameters {
                    let key = parameter.to_ascii_lowercase();
                    let is_text = nested
                        .parameter(parameter)
                        .is_some_and(|p| p.kind == ParameterKind::Text);
                    if is_text {
                        let passed = def
                            .text_parameter(&text.text)
                            .and_then(|p| inst.texts.get(&p.name.to_ascii_lowercase()))
                            .ok_or_else(|| {
                                at(text, format!("{}: `{}` has no text", text.key, text.text))
                            })?;
                        texts.insert(key.clone(), passed.clone());
                    } else {
                        env.values.borrow_mut().insert(key.clone(), number(text)?);
                    }
                    given.insert(key);
                }
                text_defaults(nested, &mut texts, &inst.folder);
                let inner = Instance {
                    def: nested,
                    env: &env,
                    texts,
                    folder: inst.folder.clone(),
                    given,
                    prefix: format!("{name}:"),
                    ports: connect
                        .iter()
                        .map(|(pin, n)| (pin.to_ascii_lowercase(), node(n)))
                        .collect(),
                    anchor: inst.anchor,
                    depth: inst.depth + 1,
                    used_at: (Some(def.file.clone()), part.line),
                    firmwares: inst.firmwares,
                    live: inst.live,
                    pins: inst.pins,
                    components: inst.components,
                };
                expand_component(&inner, netlist)?;
                continue;
            }
            PartKind::Mcu {
                model,
                connect,
                parameters,
            } => {
                let mcu = crate::mcu::McuPart {
                    def,
                    part,
                    model,
                    connect,
                    parameters,
                    texts: &inst.texts,
                    used_at: inst.used_at.clone(),
                    instance: inst.prefix.trim_end_matches(':'),
                    firmwares: inst.firmwares,
                };
                let (kind, note) = crate::mcu::expand(&mcu, node, number)?;
                netlist.notes.extend(note);
                kind
            }
            PartKind::Chip {
                model,
                connect,
                parameters,
            } => crate::chip::expand(def, part, (model, connect, parameters), node, number)?,
            PartKind::Digital {
                kind,
                inputs,
                q,
                q_bar,
                start_high,
                keys,
            } => {
                let Some(logic) = &def.logic else {
                    unreachable!("the reader requires [logic] for digital parts");
                };
                let label = format!("[[{}]] `{}`", kind.table(), part.name);
                let in_file = |message: String| ParseError {
                    line: part.line,
                    file: Some(def.file.clone()),
                    message,
                };
                // A key of the part wins over the same key of [logic].
                let shared = &logic.keys;
                fn first<'t>(texts: &[&'t Option<Text>]) -> Option<&'t Text> {
                    texts.iter().find_map(|t| t.as_ref())
                }

                // Formulas of the supply's voltage. An analysis starts from a supply of
                // 0 V, before its first solution: they must be valid there. Each gives its
                // value there too.
                #[derive(Clone, Copy)]
                enum Valid {
                    Finite,
                    NotNegative,
                    Positive,
                }
                let supplied = |texts: &[&Option<Text>],
                                default: f64,
                                valid: Valid|
                 -> Result<(Expr, f64), ParseError> {
                    let Some(text) = first(texts) else {
                        return Ok((Expr::Number(default), default));
                    };
                    let expr = formula(text)?;
                    let v = expr.value(&mut |_| 0.0);
                    let (ok, what) = match valid {
                        Valid::Finite => (v.is_finite(), "finite"),
                        Valid::NotNegative => {
                            (v.is_finite() && v >= 0.0, "finite and not negative")
                        }
                        Valid::Positive => (v.is_finite() && v > 0.0, "finite and positive"),
                    };
                    if !ok {
                        return Err(at(
                            text,
                            format!(
                                "{} must be {what} at a supply of 0 V, where an analysis starts; it is {v}",
                                text.key
                            ),
                        ));
                    }
                    Ok((expr, v))
                };
                let timing = |texts: &[&Option<Text>], default: f64, valid: Valid| {
                    supplied(texts, default, valid).map(|(expr, _)| expr)
                };

                let threshold_texts = [&keys.threshold, &shared.threshold];
                let hysteresis_texts = [&keys.hysteresis, &shared.hysteresis];
                let (threshold, middle) = supplied(&threshold_texts, 0.5, Valid::Finite)?;
                let (hysteresis, width) = supplied(&hysteresis_texts, 0.0, Valid::NotNegative)?;
                let (rising, falling) = (middle + width / 2.0, middle - width / 2.0);
                if !(falling > 0.0 && rising < 1.0) {
                    let message = format!(
                        "the thresholds of {label} are {falling} and {rising} of the supply at 0 V, where an analysis starts; they must be above 0 and below 1",
                    );
                    return Err(match first(&threshold_texts).or(first(&hysteresis_texts)) {
                        Some(text) => at(text, message),
                        None => in_file(message),
                    });
                }

                let tpd = timing(&[&keys.tpd, &shared.tpd], 0.0, Valid::NotNegative)?;
                let ten = match first(&[&keys.ten, &shared.ten]) {
                    Some(_) => timing(&[&keys.ten, &shared.ten], 0.0, Valid::NotNegative)?,
                    None => tpd.clone(),
                };
                let tdis = match first(&[&keys.tdis, &shared.tdis]) {
                    Some(_) => timing(&[&keys.tdis, &shared.tdis], 0.0, Valid::NotNegative)?,
                    None => ten.clone(),
                };
                let supply = DigitalSupply {
                    node: node(&logic.supply),
                    threshold,
                    hysteresis,
                    tt: timing(&[&keys.tt, &shared.tt], 0.0, Valid::NotNegative)?,
                    tpd,
                    ten,
                    tdis,
                    rhigh: timing(
                        &[&keys.rhigh, &keys.rout, &shared.rhigh, &shared.rout],
                        DEFAULT_ROUT,
                        Valid::Positive,
                    )?,
                    rlow: timing(
                        &[&keys.rlow, &keys.rout, &shared.rlow, &shared.rout],
                        DEFAULT_ROUT,
                        Valid::Positive,
                    )?,
                };

                // The inverting gates are the others through /Q, as with `A` devices.
                let (model, inverting) = match kind {
                    DigitalKind::Buf => (DigitalModel::Buf, false),
                    DigitalKind::Inv => (DigitalModel::Buf, true),
                    DigitalKind::And => (DigitalModel::And, false),
                    DigitalKind::Nand => (DigitalModel::And, true),
                    DigitalKind::Or => (DigitalModel::Or, false),
                    DigitalKind::Nor => (DigitalModel::Or, true),
                    DigitalKind::Xor => (DigitalModel::Xor, false),
                    DigitalKind::Xnor => (DigitalModel::Xor, true),
                    DigitalKind::DFlop => (DigitalModel::DFlop, false),
                    DigitalKind::SrFlop => (DigitalModel::SrFlop, false),
                    DigitalKind::Tristate => (DigitalModel::Tristate, false),
                    DigitalKind::Expression(expr) => {
                        let table =
                            simf_digital::TruthTable::new(inputs.len(), |row| expr.value(row))
                                .map_err(|e| in_file(format!("{label}: {e}")))?;
                        (DigitalModel::Table(table), false)
                    }
                };
                let flat = |n: &Option<String>| n.as_deref().map(node);
                let (q, q_bar) = if inverting {
                    (None, flat(q))
                } else {
                    (flat(q), flat(q_bar))
                };
                let start_high = start_high
                    .as_ref()
                    .map(number)
                    .transpose()?
                    .is_some_and(|v| v > 0.5);
                ElementKind::Digital(DigitalSpec {
                    model,
                    inputs: inputs.iter().map(flat).collect(),
                    q,
                    q_bar,
                    com: node(&logic.ground),
                    params: DigitalParams {
                        vlow: 0.0,
                        vhigh: 1.0,
                        start_high,
                        ..DigitalParams::default()
                    },
                    supply: Some(Box::new(supply)),
                })
            }
        };
        netlist.elements.push(Element {
            line: inst.anchor,
            name,
            kind,
        });
    }

    for state in &def.states {
        netlist.states.push(StateDef {
            line: inst.anchor,
            name: format!("{}{}", inst.prefix, state.name),
            initial: number(&state.initial)?,
        });
    }
    for rule in &def.rules {
        let guards = rule.guards.iter().map(formula).collect::<Result<_, _>>()?;
        let set = rule
            .set
            .iter()
            .map(|(state, value)| Ok((format!("{}{state}", inst.prefix), formula(value)?)))
            .collect::<Result<_, ParseError>>()?;
        netlist.rules.push(RuleDef {
            line: inst.anchor,
            name: format!("{}{}", inst.prefix, rule.name),
            trigger: formula(&rule.trigger)?,
            guards,
            set,
        });
    }
    Ok(())
}

/// Adds the elements and models of an instance of a component that is a vendor's
/// `subcircuit`, read from the vendor's file. They are named as those of an `X` line of the
/// subcircuit itself: `X1:R1` and `V(x1:node)`.
fn expand_vendor(
    inst: &Instance<'_>,
    subcircuit: &simf_components::Subcircuit,
    netlist: &mut Netlist,
) -> Result<(), ParseError> {
    let error = |line: usize, message: String| ParseError {
        line,
        file: Some(inst.def.file.clone()),
        message,
    };
    let file = match inst.components.models.get(&inst.def.file) {
        Some(Ok(file)) => file,
        // The file is missing: said where the part is.
        Some(Err(e)) if e.line == 0 => {
            let (file, line) = inst.used_at.clone();
            return Err(ParseError {
                line,
                file,
                message: e.message.clone(),
            });
        }
        Some(Err(e)) => return Err(e.clone()),
        None => {
            return Err(error(
                subcircuit.file_line,
                format!("the model file `{}` was not read", subcircuit.file),
            ));
        }
    };
    let Some(body) = file
        .top
        .subcircuits
        .get(&subcircuit.name.to_ascii_lowercase())
    else {
        let mut names: Vec<&str> = file
            .top
            .subcircuits
            .values()
            .map(|s| s.name.as_str())
            .collect();
        names.sort_unstable();
        let has = if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        };
        return Err(error(
            subcircuit.name_line,
            format!(
                "`{}` has no `.subckt {}`; it has {has}",
                file.name, subcircuit.name
            ),
        ));
    };
    if body.ports.len() != subcircuit.pins.len() {
        return Err(error(
            subcircuit.pins_line,
            format!(
                "`.subckt {}` has {} nodes ({}) but `pins` names {}",
                body.name,
                body.ports.len(),
                body.ports.join(" "),
                subcircuit.pins.len()
            ),
        ));
    }
    let ports: HashMap<String, String> = body
        .ports
        .iter()
        .zip(&subcircuit.pins)
        .map(|(port, pin)| {
            let node = match inst.ports.get(&pin.to_ascii_lowercase()) {
                Some(node) => node.clone(),
                None => pin.clone(),
            };
            (port.to_ascii_lowercase(), node)
        })
        .collect();

    // The file is the outermost scope: its own `.param`s, functions and models.
    let used = RefCell::new(BTreeSet::new());
    let outer = Env::new(inst.env.draws, None, &file.top)?;
    let globals = ModelNames {
        prefix: file.prefix.clone(),
        kinds: local_models(&file.top),
        outer: None,
        used: Some(&used),
    };
    let mut env = Env::new(inst.env.draws, Some(&outer), &body.body)?;
    for (parameter, expression) in &body.defaults {
        env.definitions
            .entry(parameter.to_ascii_lowercase())
            .or_insert_with(|| expression.clone());
    }
    let models = ModelNames {
        prefix: inst.prefix.clone(),
        kinds: local_models(&body.body),
        outer: Some(&globals),
        used: None,
    };
    let context = Context {
        env: &env,
        levels: vec![
            Level {
                scope: &file.top,
                env: &outer,
                models: &globals,
            },
            Level {
                scope: &body.body,
                env: &env,
                models: &models,
            },
        ],
        prefix: &inst.prefix,
        ports: &ports,
        models: &models,
        anchor: Some(inst.anchor),
        depth: inst.depth + 1,
        components: &file.components,
        firmwares: inst.firmwares,
        live: inst.live,
        pins: inst.pins,
    };
    expand(&body.body, &context, netlist)?;

    // Of the file's global models, those the subcircuit uses, once however many instances
    // there are: a file of many parts may have others that SimF does not read.
    let mut defined: HashMap<String, Vec<&SourceLine>> = HashMap::new();
    for line in file.top.lines.iter().filter(|l| l.command() == ".model") {
        if let Some(name) = line.tokens.get(1) {
            defined
                .entry(name.to_ascii_lowercase())
                .or_default()
                .push(line);
        }
    }
    let there: HashSet<String> = netlist
        .models
        .iter()
        .map(|m| m.name.to_ascii_lowercase())
        .collect();
    for name in used.take() {
        let scoped = format!("{}{name}", file.prefix);
        if there.contains(&scoped.to_ascii_lowercase()) {
            continue;
        }
        let mut lines = defined.get(&name).into_iter().flatten().copied();
        let mut model = match (lines.next(), lines.next()) {
            (Some(source), None) => {
                let line = Line {
                    number: inst.anchor,
                    tokens: substitute(source, &outer)?,
                };
                let model = parse_model(&line).map_err(|e| source.error(e.message))?;
                check_model(&model, source)?;
                model
            }
            (Some(_), Some(second)) => {
                return Err(second.error(format!("the model `{name}` is defined more than once")));
            }
            // A `D` without a `.model` is SPICE's default diode, as in a netlist.
            (None, _) if name == "d" => ModelDef {
                line: inst.anchor,
                name: name.clone(),
                kind: "d".into(),
                parameters: Vec::new(),
            },
            (None, _) => {
                return Err(error(
                    subcircuit.name_line,
                    format!(
                        "`.subckt {}` uses the model `{name}`, which `{}` does not have",
                        body.name, file.name
                    ),
                ));
            }
        };
        model.name = scoped;
        netlist.models.push(model);
    }
    Ok(())
}

/// Renames the nodes, models and other devices an element of a subcircuit refers to.
fn rename(kind: &mut ElementKind, ctx: &Context<'_>) {
    let node = |name: &mut String| *name = ctx.node(name);
    let device = |name: &mut String| *name = ctx.device(name);
    let model = |name: &mut String| *name = ctx.model(name);
    match kind {
        ElementKind::Resistor { p, n, model: m, .. } => {
            node(p);
            node(n);
            if let Some(m) = m {
                model(m);
            }
        }
        ElementKind::Capacitor { p, n, .. }
        | ElementKind::Inductor { p, n, .. }
        | ElementKind::VoltageSource { p, n, .. }
        | ElementKind::CurrentSource { p, n, .. } => {
            node(p);
            node(n);
        }
        ElementKind::Diode { p, n, model: m, .. } => {
            node(p);
            node(n);
            model(m);
        }
        ElementKind::Bjt { fields, .. } => {
            // As when the circuit is built: the fourth field is the model if it names
            // one, and the substrate node otherwise.
            let substrate = match fields.get(4) {
                _ if ctx.models.is_bjt(&fields[3]) => false,
                Some(fifth) => ctx.models.is_bjt(fifth) || parse_value(fifth).is_none(),
                None => false,
            };
            let nodes = if substrate { 4 } else { 3 };
            for field in &mut fields[..nodes] {
                node(field);
            }
            model(&mut fields[nodes]);
        }
        ElementKind::Mosfet {
            nodes, model: m, ..
        } => {
            nodes.iter_mut().for_each(node);
            model(m);
        }
        ElementKind::Switch {
            p,
            n,
            control,
            model: m,
            ..
        } => {
            node(p);
            node(n);
            match control {
                SwitchControl::Voltage { p, n } => {
                    node(p);
                    node(n);
                }
                SwitchControl::Current(source) => device(source),
            }
            model(m);
        }
        ElementKind::Coupling { inductors, .. } => inductors.iter_mut().for_each(device),
        ElementKind::Vcvs { p, n, cp, cn, .. } | ElementKind::Vccs { p, n, cp, cn, .. } => {
            [p, n, cp, cn].into_iter().for_each(node);
        }
        ElementKind::Cccs { p, n, control, .. } | ElementKind::Ccvs { p, n, control, .. } => {
            node(p);
            node(n);
            device(control);
        }
        ElementKind::Poly { p, n, controls, .. } => {
            node(p);
            node(n);
            match controls {
                PolyControls::Voltages(pairs) => {
                    for (cp, cn) in pairs {
                        node(cp);
                        node(cn);
                    }
                }
                PolyControls::Currents(sources) => sources.iter_mut().for_each(device),
            }
        }
        ElementKind::Behavioral { p, n, formula, .. } => {
            node(p);
            node(n);
            formula.rename_inputs(&mut |input| match input {
                Input::Voltage(name) => node(name),
                Input::Current(name) => device(name),
                Input::Time | Input::State(_) => {}
            });
        }
        // Only component files make these, with their names already in the flat
        // circuit; a formula of states has no nodes or devices to rename.
        ElementKind::StateSwitch { p, n, .. } => {
            node(p);
            node(n);
        }
        ElementKind::Chip(spec) => spec.nodes.iter_mut().for_each(node),
        ElementKind::Mcu(spec) => match &mut **spec {
            McuSpec::Avr {
                vcc,
                avcc,
                aref,
                ground,
                pins,
                analog,
                ..
            } => {
                [vcc, avcc, aref, ground].into_iter().for_each(node);
                pins.iter_mut().chain(analog).for_each(node);
            }
            McuSpec::Esp32c3 {
                gpio,
                en,
                vdd,
                ground,
                ..
            }
            | McuSpec::Esp32 {
                gpio,
                en,
                vdd,
                ground,
                ..
            } => {
                [en, vdd, ground].into_iter().for_each(node);
                gpio.iter_mut().for_each(node);
            }
        },
        ElementKind::Digital(spec) => {
            spec.inputs.iter_mut().flatten().for_each(node);
            spec.q
                .iter_mut()
                .chain(spec.q_bar.iter_mut())
                .for_each(node);
            node(&mut spec.com);
            if let Some(supply) = &mut spec.supply {
                node(&mut supply.node);
                for formula in [
                    &mut supply.threshold,
                    &mut supply.hysteresis,
                    &mut supply.tpd,
                    &mut supply.tt,
                    &mut supply.ten,
                    &mut supply.tdis,
                    &mut supply.rhigh,
                    &mut supply.rlow,
                ] {
                    formula.rename_inputs(&mut |input| {
                        if let Input::Voltage(name) = input {
                            node(name);
                        }
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignments_split_at_the_next_name() {
        let (head, a) = split_assignments("X1 a b sub r = 2 * k c={1u/2} n=3").unwrap();
        assert_eq!(head, "X1 a b sub");
        assert_eq!(
            a,
            vec![
                ("r".to_string(), "2 * k".to_string()),
                ("c".to_string(), "{1u/2}".to_string()),
                ("n".to_string(), "3".to_string())
            ]
        );
        // Comparisons and `=` inside parentheses are not assignments.
        let (_, a) = split_assignments("a = b >= 2 ? 1 : 0 c = if(x == 1, 2, 3)").unwrap();
        assert_eq!(a[0].1, "b >= 2 ? 1 : 0");
        assert_eq!(a[1].1, "if(x == 1, 2, 3)");
        let (head, a) = split_assignments("X1 a b sub").unwrap();
        assert_eq!((head, a.len()), ("X1 a b sub", 0));
        assert!(
            split_assignments("= 3")
                .unwrap_err()
                .contains("name before `=`")
        );
        assert!(
            split_assignments("a = b =")
                .unwrap_err()
                .contains("needs a value")
        );
    }

    use crate::ast::{AnalysisCommand, Element};
    use crate::{parse, parse_file, parse_file_with_libraries, simulate};

    fn find<'a>(netlist: &'a Netlist, name: &str) -> &'a Element {
        netlist
            .elements
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| {
                let names: Vec<_> = netlist.elements.iter().map(|e| &e.name).collect();
                panic!("no element `{name}` in {names:?}")
            })
    }

    fn resistance(netlist: &Netlist, name: &str) -> f64 {
        match &find(netlist, name).kind {
            ElementKind::Resistor { resistance, .. } => *resistance,
            other => panic!("{other:?}"),
        }
    }

    fn nodes(netlist: &Netlist, name: &str) -> (String, String) {
        match &find(netlist, name).kind {
            ElementKind::Resistor { p, n, .. } | ElementKind::Capacitor { p, n, .. } => {
                (p.clone(), n.clone())
            }
            other => panic!("{other:?}"),
        }
    }

    fn op(netlist: &Netlist, signal: &str) -> f64 {
        let results = simulate(netlist).unwrap_or_else(|e| panic!("{e}"));
        results.runs[0].datasets[0]
            .signal(signal)
            .unwrap_or_else(|| panic!("no signal {signal}"))
            .values[0]
    }

    fn message(source: &str) -> String {
        parse(source).unwrap_err().to_string()
    }

    #[test]
    fn parameters_and_expressions_give_values() {
        let n = parse(
            "t
.param tau = r*c
.param r=2k c = {1u/2}
R1 a 0 {r}
C1 a 0 {c} ic={tau*1k}
V1 a 0 {r > 1k ? 5 : 3}
V2 b 0 PULSE({-r/1k} {r/1k} 0 {tau/100} {tau/100} {tau})
.model dm D(Is={1n*2} N=1.5)
.tran {tau/10} {5*tau}
.options reltol={1e-3/10}
",
        )
        .unwrap();
        assert_eq!(resistance(&n, "R1"), 2e3);
        assert_eq!(
            find(&n, "C1").kind,
            ElementKind::Capacitor {
                p: "a".into(),
                n: "0".into(),
                capacitance: 0.5e-6,
                ic: Some(1.0)
            }
        );
        let ElementKind::VoltageSource { value, .. } = &find(&n, "V1").kind else {
            panic!()
        };
        assert_eq!(value.dc, Some(5.0));
        let ElementKind::VoltageSource { value, .. } = &find(&n, "V2").kind else {
            panic!()
        };
        assert_eq!(
            value.waveform,
            Some(crate::WaveformSpec::Pulse(vec![
                -2.0, 2.0, 0.0, 1e-5, 1e-5, 1e-3
            ]))
        );
        let is = &n.models[0].parameters[0];
        assert_eq!((is.0.as_str(), parse_value(&is.1)), ("is", Some(2e-9)));
        let AnalysisCommand::Tran(tran) = &n.analyses[0].command else {
            panic!()
        };
        assert_eq!((tran.tstep, tran.tstop), (1e-4, 5e-3));
        assert_eq!(n.sim_options().unwrap().reltol, 1e-4);
    }

    #[test]
    fn parameter_errors() {
        for (source, needle) in [
            (
                "t\n.param a=b b=a\nR1 x 0 {a}\n",
                "defined in terms of itself",
            ),
            ("t\n.param a=1 a=2\n", "`a` is defined more than once"),
            (
                "t\n.param a=1\n.param A=2\n",
                "`A` is defined more than once",
            ),
            (
                "t\nR1 x 0 {2*nothing}\n",
                "the parameter `nothing` is not defined",
            ),
            (
                "t\n.param a=1/0\nR1 x 0 {a}\n",
                "in the parameter `a`: division by zero",
            ),
            ("t\n.param a\n", "expected `.param name=value"),
            ("t\n.param 5\n", "expected `.param name=value"),
            ("t\nR1 x 0 {2^3}\n", "write `**`"),
            ("t\nR1 x 0 {1k\n", "expected `)`"),
        ] {
            let error = message(source);
            assert!(
                error.contains(needle),
                "{source:?}: `{error}` should mention `{needle}`"
            );
        }
        // A definition that is never used is not evaluated.
        assert!(parse("t\n.param a=1/0\nR1 x 0 1k\n").is_ok());
        // The error is at the line that uses the expression.
        assert_eq!(
            parse("t\n.param a=b b=a\n\nR1 x 0 {a}\n").unwrap_err().line,
            4
        );
    }

    #[test]
    fn instances_are_flattened_with_their_parameters() {
        let n = parse(
            "t
.subckt div in out params: rtop=1k rbot=1k
R1 in out {rtop}
R2 out 0 {rbot}
.ends div
V1 a 0 10
X1 a b div
X2 a c div rbot=3k
Xthree a d DIV params: rtop={2*k} rbot = k
.param k=500
.op
",
        )
        .unwrap();
        let names: Vec<_> = n.elements.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "V1",
                "X1:R1",
                "X1:R2",
                "X2:R1",
                "X2:R2",
                "Xthree:R1",
                "Xthree:R2"
            ]
        );
        assert_eq!(nodes(&n, "X1:R1"), ("a".into(), "b".into()));
        // Ground is global.
        assert_eq!(nodes(&n, "X2:R2"), ("c".into(), "0".into()));
        assert_eq!(resistance(&n, "X2:R1"), 1e3);
        assert_eq!(resistance(&n, "X2:R2"), 3e3);
        assert_eq!(resistance(&n, "Xthree:R1"), 1e3);
        assert_eq!(resistance(&n, "Xthree:R2"), 500.0);
        // What an instance produces is filed under the line of the instance.
        assert_eq!(find(&n, "X2:R2").line, 8);
        assert!((op(&n, "V(b)") - 5.0).abs() < 1e-12);
        assert!((op(&n, "V(c)") - 7.5).abs() < 1e-12);
        assert!((op(&n, "V(d)") - 10.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn nested_subcircuits_and_parameter_scopes() {
        let source = "t
.param gain=2
.subckt outer in out params: r=1k
.param half = r/2
.subckt inner a b
R1 a mid {half}
R2 mid b {half*gain}
.ends
X1 in n1 inner
X2 n1 out inner
.ends
V1 a 0 1
Xa a 0 outer r=4k
Xb a 0 outer
.op
";
        let n = parse(source).unwrap();
        // Internal nodes carry the path of their instance.
        assert_eq!(nodes(&n, "Xa:X1:R1"), ("a".into(), "Xa:X1:mid".into()));
        assert_eq!(nodes(&n, "Xa:X1:R2"), ("Xa:X1:mid".into(), "Xa:n1".into()));
        assert_eq!(nodes(&n, "Xa:X2:R2"), ("Xa:X2:mid".into(), "0".into()));
        // `inner` is defined inside `outer`, so it sees the parameters of the instance
        // of `outer` it belongs to, and the global ones.
        assert_eq!(resistance(&n, "Xa:X1:R1"), 2e3);
        assert_eq!(resistance(&n, "Xa:X1:R2"), 4e3);
        assert_eq!(resistance(&n, "Xb:X2:R1"), 500.0);
        assert!((op(&n, "V(Xa:n1)") - 0.5).abs() < 1e-12);
        assert!((op(&n, "V(xb:x1:MID)") - (1.0 - 1.0 / 6.0)).abs() < 1e-12);
        // A definition inside a subcircuit is not visible outside it.
        let outside = format!("{source}X9 a 0 inner\n");
        assert!(
            parse(&outside)
                .unwrap_err()
                .to_string()
                .contains("line 16: there is no `.subckt inner`")
        );
    }

    #[test]
    fn names_are_looked_up_where_a_subcircuit_is_defined() {
        // `inner` is defined at the top level: it sees the global `p` and `dm`, not
        // those of `outer`, although `outer` is what instantiates it.
        let n = parse(
            "t
.param p=100
.model dm D(Is=1n)
.subckt inner a
R1 a 0 {p}
D1 a 0 dm
.ends
.subckt outer a params: p=1
.model dm D(Is=2n)
X1 a inner
R2 a 0 {p}
D2 a 0 dm
.ends
Xa a outer p=2
",
        )
        .unwrap();
        assert_eq!(resistance(&n, "Xa:X1:R1"), 100.0);
        assert_eq!(resistance(&n, "Xa:R2"), 2.0);
        let model_of = |name: &str| match &find(&n, name).kind {
            ElementKind::Diode { model, .. } => model.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(model_of("Xa:X1:D1"), "dm");
        assert_eq!(model_of("Xa:D2"), "Xa:dm");
        // A parameter of the caller that the subcircuit does not define is not visible.
        let error = message(
            "t\n.subckt inner a\nR1 a 0 {q}\n.ends\n.subckt outer a params: q=1\nX1 a inner\n.ends\nXa a outer\n",
        );
        assert!(
            error.contains("line 3: `{q}`: the parameter `q` is not defined"),
            "{error}"
        );
    }

    #[test]
    fn body_parameters_and_overrides() {
        // The value on the X line wins over the body's `.param` and the default.
        let n = parse(
            "t
.subckt s a params: r=1k
.param r2 = 2*r
.param scale = 1
R1 a 0 {r}
R2 a 0 {r2*scale}
.ends
X1 a s
X2 a s r=5k scale=10
",
        )
        .unwrap();
        assert_eq!(resistance(&n, "X1:R2"), 2e3);
        assert_eq!(resistance(&n, "X2:R1"), 5e3);
        assert_eq!(resistance(&n, "X2:R2"), 100e3);
    }

    #[test]
    fn models_defined_in_a_subcircuit_are_local() {
        let n = parse(
            "t
.model dm D(Is=1n)
.subckt clamp a k
.model dm D(Is={is0})
.param is0=2n
D1 a k DM
.ends
.subckt plain a k
D1 a k dm
.ends
X1 a 0 clamp
X2 a 0 plain is0=7
D0 a 0 dm
",
        )
        .unwrap();
        let model_of = |name: &str| match &find(&n, name).kind {
            ElementKind::Diode { model, .. } => model.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(model_of("X1:D1"), "X1:DM");
        assert_eq!(model_of("X2:D1"), "dm");
        assert_eq!(model_of("D0"), "dm");
        let names: Vec<_> = n.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["dm", "X1:dm"]);
        assert_eq!(parse_value(&n.models[1].parameters[0].1), Some(2e-9));
        // The circuit builds: each diode finds its model.
        n.build().unwrap();
    }

    #[test]
    fn references_to_other_devices_are_renamed() {
        let n = parse(
            "t
.subckt s a b
V1 a x 0
F1 b 0 V1 2
H1 c 0 V1 3
W1 b 0 V1 wm
S1 b 0 x c sm on
L1 x 0 1m
L2 c 0 1m
K1 L1 L2 0.5
F2 b 0 POLY(2) V1 V1 0 1 1
E2 d 0 POLY(2) (a,0) (x,b) 0 1 1
Q1 a b x qm
Q2 a b x sub qm 2
M1 a b x x mm L=1u
.model wm csw(it=1m)
.model sm sw(vt=1)
.model qm npn(bf=100)
.model mm nmos(level=1)
.ends
X1 p q s
",
        )
        .unwrap();
        let kind = |name: &str| &find(&n, name).kind;
        assert!(matches!(kind("X1:F1"), ElementKind::Cccs { control, .. } if control == "X1:V1"));
        assert!(matches!(kind("X1:H1"), ElementKind::Ccvs { control, n, .. }
            if control == "X1:V1" && n == "0"));
        assert!(
            matches!(kind("X1:W1"), ElementKind::Switch { control: SwitchControl::Current(c), model, .. }
            if c == "X1:V1" && model == "X1:wm")
        );
        assert!(
            matches!(kind("X1:S1"), ElementKind::Switch { control: SwitchControl::Voltage { p, n }, model, p: out, .. }
            if p == "X1:x" && n == "X1:c" && model == "X1:sm" && out == "q")
        );
        assert_eq!(
            kind("X1:K1"),
            &ElementKind::Coupling {
                inductors: vec!["X1:L1".into(), "X1:L2".into()],
                k: 0.5
            }
        );
        assert!(
            matches!(kind("X1:F2"), ElementKind::Poly { controls: PolyControls::Currents(c), .. }
            if c == &["X1:V1", "X1:V1"])
        );
        assert!(
            matches!(kind("X1:E2"), ElementKind::Poly { controls: PolyControls::Voltages(v), p, .. }
            if v == &[("p".to_string(), "0".to_string()), ("X1:x".to_string(), "q".to_string())]
                && p == "X1:d")
        );
        assert!(matches!(kind("X1:Q1"), ElementKind::Bjt { fields, .. }
            if fields == &["p", "q", "X1:x", "X1:qm"]));
        assert!(matches!(kind("X1:Q2"), ElementKind::Bjt { fields, .. }
            if fields == &["p", "q", "X1:x", "X1:sub", "X1:qm", "2"]));
        assert!(
            matches!(kind("X1:M1"), ElementKind::Mosfet { nodes, model, .. }
            if nodes == &["p", "q", "X1:x", "X1:x"] && model == "X1:mm")
        );
    }

    #[test]
    fn subcircuit_errors() {
        let sub = ".subckt s a b\nR1 a b 1k\n.ends\n";
        for (source, needle) in [
            (
                format!("t\n{sub}X1 a s\n"),
                "line 5: `X1` connects 1 nodes but `.subckt s` has 2 (a b)",
            ),
            (
                format!("t\n{sub}X1 a b t\n"),
                "line 5: there is no `.subckt t`",
            ),
            (format!("t\n{sub}X1\n"), "line 5: expected `Xname"),
            (format!("t\n{sub}X1 a b s r=\n"), "`r=` needs a value"),
            (
                format!("t\n{sub}X1 a b s r={{nothing}}\n"),
                "`r={nothing}`: the parameter `nothing` is not defined",
            ),
            (
                "t\n.subckt s a b\nX1 a b s\n.ends\nX1 p q s\n".into(),
                "does `s` contain itself?",
            ),
            (
                "t\n.subckt s a b\n.op\n.ends\nX1 p q s\n".into(),
                "line 3: `.op` is not allowed inside a subcircuit",
            ),
            (
                "t\n.subckt s a b\nR1 a b 1k\n".into(),
                "line 2: `.subckt s` has no `.ends`",
            ),
            ("t\n.ends\n".into(), "line 2: `.ends` without a `.subckt`"),
            (
                "t\n.subckt s a b\n.ends t\n".into(),
                "line 3: `.ends t` closes `.subckt s`",
            ),
            (
                format!("t\n{sub}{sub}"),
                "line 5: the subcircuit `s` is defined more than once",
            ),
            (
                "t\n.subckt\n.ends\n".into(),
                "line 2: expected `.subckt name",
            ),
            (
                "t\n.subckt s a b nom: x\n.ends\n".into(),
                "`nom:` in `.subckt` is not supported yet",
            ),
            // An error in the body is reported where it is written.
            (
                "t\n.subckt s a b\nR1 a b\n.ends\n\nX1 p q s\n".into(),
                "line 3: too few fields",
            ),
        ] {
            let error = message(&source);
            assert!(
                error.contains(needle),
                "{source:?}: `{error}` should mention `{needle}`"
            );
        }
        // A subcircuit that is never used is not checked.
        assert!(parse("t\n.subckt s a b\nR1 a b\n.ends\n").is_ok());
    }

    /// A fresh folder for a test's files.
    fn folder(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("simf-netlist-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn included_files_are_spliced_in() {
        let dir = folder("include");
        std::fs::create_dir_all(dir.join("models/deep")).unwrap();
        std::fs::write(
            dir.join("main.cir"),
            "t\nV1 a 0 1\n.include models/parts.lib\n.inc \"my res.inc\"\n.lib LOAD.LIB\nX1 a b half\nXl b load\n.op\n",
        )
        .unwrap();
        // No title line, and its own includes are relative to it.
        std::fs::write(
            dir.join("models/parts.lib"),
            "* parts\n.subckt half in out\nR1 in out {rdef}\nR2 out 0 {rdef}\n.ends\n.include deep/values.inc\n",
        )
        .unwrap();
        std::fs::write(dir.join("models/deep/values.inc"), ".param rdef=1k\n").unwrap();
        // `.end` ends the included file only.
        std::fs::write(dir.join("my res.inc"), "R9 a 0 1k\n.end\nR10 a 0 1k\n").unwrap();
        std::fs::write(dir.join("LOAD.LIB"), ".subckt load a\nR1 a 0 2k\n.ends\n").unwrap();

        let n = parse_file(dir.join("main.cir")).unwrap();
        let names: Vec<_> = n.elements.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["V1", "R9", "X1:R1", "X1:R2", "Xl:R1"]);
        // Elements of an included file are filed under the `.include` line.
        assert_eq!(find(&n, "R9").line, 4);
        assert!((op(&n, "V(b)") - 0.4).abs() < 1e-12);
        assert_eq!(
            crate::included_files(dir.join("main.cir"), &[]).unwrap(),
            [
                dir.join("models/parts.lib"),
                dir.join("models/deep/values.inc"),
                dir.join("my res.inc"),
                dir.join("LOAD.LIB"),
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn included_files_are_found_in_library_folders() {
        let dir = folder("libraries");
        let (first, second) = (dir.join("lib1"), dir.join("lib2"));
        for folder in [&first, &second] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(dir.join("main.cir"), "t\n.lib part.lib\n.lib other.lib\n").unwrap();
        std::fs::write(second.join("part.lib"), "R1 a 0 2k\n").unwrap();
        std::fs::write(first.join("other.lib"), "R2 a 0 1k\n").unwrap();
        std::fs::write(second.join("other.lib"), "R2 a 0 9k\n").unwrap();
        let libraries = [first.clone(), second.clone()];
        let n = parse_file_with_libraries(dir.join("main.cir"), &libraries).unwrap();
        assert_eq!(resistance(&n, "R1"), 2e3);
        // The first library folder that has the file wins...
        assert_eq!(resistance(&n, "R2"), 1e3);
        // ...and a file next to the netlist wins over the libraries.
        std::fs::write(dir.join("other.lib"), "R2 a 0 5k\n").unwrap();
        let n = parse_file_with_libraries(dir.join("main.cir"), &libraries).unwrap();
        assert_eq!(resistance(&n, "R2"), 5e3);

        let error = parse_file(dir.join("main.cir")).unwrap_err();
        assert_eq!(error.line, 2);
        assert!(
            error.message.contains("cannot find the file `part.lib`"),
            "{error}"
        );
        assert!(
            error.message.contains("does not ship the models"),
            "{error}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A library with the corners of a process, as foundries write them: a section reads
    /// another one of its own file, and one of a file next to it.
    #[test]
    fn library_sections() {
        let dir = std::env::temp_dir().join(format!("simf-sections-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(
            dir.join("corners.lib"),
            "* the corners
.param unread=1/0
Rnone a 0 1
.LIB TT
.param r=1k
.lib 'corners.lib' common
.endl tt
.lib ff
.param r=500
.lib corners.lib common
.include \"inner/plain.inc\"
.endl
.lib common
.lib inner/more.lib Loads
.endl common
.end
.lib tt
Rafter a 0 1
.endl
",
        )
        .unwrap();
        std::fs::write(
            dir.join("inner/more.lib"),
            ".lib loads\n.lib plain.inc\nR1 a 0 {r}\n.endl loads\n.lib other\nR9 a 0 1\n.endl\n",
        )
        .unwrap();
        std::fs::write(dir.join("inner/plain.inc"), "R2 a 0 7\n").unwrap();
        let parts = |line: &str| -> Vec<(String, f64)> {
            std::fs::write(dir.join("main.cir"), format!("t\n{line}\n")).unwrap();
            let netlist =
                parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{line}: {e}"));
            netlist
                .elements
                .iter()
                .map(|e| match e.kind {
                    ElementKind::Resistor { resistance, .. } => (e.name.clone(), resistance),
                    _ => panic!("{e:?}"),
                })
                .collect()
        };
        let part = |name: &str, ohms: f64| (name.to_string(), ohms);
        assert_eq!(
            parts(".lib corners.lib tt"),
            [part("R2", 7.0), part("R1", 1e3)]
        );
        assert_eq!(
            parts(".lib \"corners.lib\" FF"),
            [part("R2", 7.0), part("R1", 500.0), part("R2", 7.0)]
        );
        // A plain file read before the first section is not one, though its `.lib` line is
        // written as a section's.
        std::fs::write(
            dir.join("mixed.lib"),
            ".lib inner/plain.inc\n.lib tt\nR3 a 0 3\n.lib inner/plain.inc\n.endl\n.lib ff\nR4 a 0 4\n.endl\n",
        )
        .unwrap();
        assert_eq!(
            parts(".lib mixed.lib tt"),
            [part("R3", 3.0), part("R2", 7.0)]
        );
        assert_eq!(parts(".lib mixed.lib ff"), [part("R4", 4.0)]);
        // Each file once, in the order they are read.
        std::fs::write(dir.join("main.cir"), "t\n.lib corners.lib ff\n").unwrap();
        let files: Vec<_> = crate::included_files(dir.join("main.cir"), &[])
            .unwrap()
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, ["corners.lib", "more.lib", "plain.inc"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn include_errors() {
        let dir = folder("include-errors");
        let check = |main: &str, needle: &str| {
            std::fs::write(dir.join("main.cir"), main).unwrap();
            let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
            assert!(
                error.contains(needle),
                "{main:?}: `{error}` should mention `{needle}`"
            );
        };
        std::fs::write(dir.join("bad.lib"), "* comment\nR1 a 0 1k\nR2 a 0\n").unwrap();
        std::fs::write(dir.join("loop.lib"), ".include loop.lib\n").unwrap();
        std::fs::write(dir.join("sections.lib"), ".lib fast\nR1 a 0 1k\n.endl\n").unwrap();
        std::fs::write(dir.join("open.lib"), ".subckt s a\nR1 a 0 1k\n").unwrap();

        check("t\n\n.include bad.lib\n", "bad.lib line 3: too few fields");
        check(
            "t\n.include loop.lib\n",
            "loop.lib line 1: `loop.lib` includes itself",
        );
        check(
            "t\n.lib sections.lib slow\n",
            "line 2: `sections.lib` has no library section `slow`; its sections are fast",
        );
        check(
            "t\n.lib sections.lib\n",
            "sections.lib line 1: this file has library sections: name the one to read, as in `.lib sections.lib fast`",
        );
        check(
            "t\n.lib bad.lib fast\n",
            "line 2: `bad.lib` has no library sections, so no `fast`",
        );
        check(
            "t\n.lib sections.lib fast slow\n",
            "unexpected `fast slow` after `.lib sections.lib`",
        );
        check(
            "t\n.include open.lib\n",
            "open.lib line 1: `.subckt s` has no `.ends`",
        );
        check("t\n.include\n", "line 2: expected `.include filename`");
        check("t\n.include \"bad.lib\n", "missing closing quote");
        check(
            "t\n.include bad.lib extra\n",
            "unexpected `extra` after `.include bad.lib`",
        );
        check("t\n.endl\n", "line 2: `.endl` without a library section");
        std::fs::write(
            dir.join("itself.lib"),
            ".lib a\n.lib itself.lib b\n.endl a\n.lib b\n.lib itself.lib a\n.endl b\n",
        )
        .unwrap();
        check(
            "t\n.lib itself.lib a\n",
            "itself.lib line 5: the section `a` of `itself.lib` includes itself",
        );
        std::fs::write(dir.join("open.lib"), ".lib a\nR1 a 0 1k\n").unwrap();
        check(
            "t\n.lib open.lib a\n",
            "`open.lib` has no library sections, so no `a`",
        );
        let missing = parse_file(dir.join("nothing.cir")).unwrap_err();
        assert_eq!(missing.line, 0);
        assert!(missing.to_string().starts_with("cannot read "), "{missing}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn utf16_model_files_are_read() {
        let dir = folder("utf16");
        let mut bytes = vec![0xFF, 0xFE];
        for unit in ".param r=3k\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(dir.join("values.lib"), bytes).unwrap();
        std::fs::write(dir.join("main.cir"), "t\n.lib values.lib\nR1 a 0 {r}\n").unwrap();
        let n = parse_file(dir.join("main.cir")).unwrap();
        assert_eq!(resistance(&n, "R1"), 3e3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn encodings_of_model_files() {
        assert_eq!(decode(b"R1 a 0 1k"), "R1 a 0 1k");
        assert_eq!(decode(b"\xEF\xBB\xBFR1"), "R1");
        assert_eq!(decode(&[0xFF, 0xFE, b'R', 0, b'1', 0]), "R1");
        assert_eq!(decode(&[b'R', 0, b'1', 0]), "R1");
        // The end-of-file character of DOS.
        assert_eq!(decode(b".ends\r\n\x1a"), ".ends\r\n");
        assert_eq!(decode(b"R1\x1aleft over"), "R1");
    }
}
