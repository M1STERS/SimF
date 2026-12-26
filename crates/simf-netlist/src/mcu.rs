//! Microcontrollers in netlists: the models a component file's `[[mcu]]` may name, what
//! each needs (its pins and its parameters), the element an instance becomes, and how
//! it is built into the circuit, as an `McuSystem` with its pins' drivers.
//!
//! The model is checked when the netlist is read, with errors at the lines of the files
//! that give each value: the component file for its pins and parameters, the `X` line
//! (or the default) for a text such as the firmware's name, and the instance for its
//! fuses as a whole.
//!
//! A firmware given as source code is compiled then, with arduino-cli
//! ([`simf_mcu::arduino`]), once for every run of a `.step` ([`Firmwares`]); an
//! ESP32-C3's given as a Cargo project is built with cargo ([`simf_mcu::cargo`]), once
//! too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use simf_avr::{
    Atmega328p, Atmega2560, Config, ConfigError, Fuses, Package, PackageNodes, Program,
};
use simf_components::{ComponentDef, ParameterKind, Part, Text};
use simf_core::{Circuit, SimError};
use simf_esp32::{Esp32, electrical as esp32_electrical};
use simf_esp32c3::electrical as c3_electrical;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::arduino::{self, Build, CompileError, Compiler};
use simf_mcu::{Mcu, McuSystem, Speculation, Wiring, cargo};

use crate::ast::{
    AvrPart, ElementKind, Esp32Firmware, Esp32c3Firmware, Firmware, McuSpec, Netlist,
};
use crate::build::BuildError;
use crate::elaborate::{TextValue, decode};
use crate::parser::ParseError;

/// The microcontroller models SimF has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Model {
    Avr(AvrPart),
    Esp32,
    Esp32c3,
}

const MODELS: [(&str, Model); 5] = [
    ("atmega328p", Model::Avr(AvrPart::Atmega328p)),
    ("atmega328p_tqfp", Model::Avr(AvrPart::Atmega328pTqfp)),
    ("atmega2560", Model::Avr(AvrPart::Atmega2560)),
    ("esp32", Model::Esp32),
    ("esp32c3", Model::Esp32c3),
];

impl AvrPart {
    fn package(self) -> &'static Package {
        match self {
            AvrPart::Atmega328p => &simf_avr::PDIP28,
            AvrPart::Atmega328pTqfp => &simf_avr::TQFP32,
            AvrPart::Atmega2560 => &simf_avr::TQFP100,
        }
    }

    /// The chip's name, as its datasheet writes it.
    fn chip(self) -> &'static str {
        match self {
            AvrPart::Atmega328p | AvrPart::Atmega328pTqfp => "ATmega328P",
            AvrPart::Atmega2560 => "ATmega2560",
        }
    }

    /// Its flash and its EEPROM, in bytes.
    fn memories(self) -> (usize, usize) {
        match self {
            AvrPart::Atmega328p | AvrPart::Atmega328pTqfp => {
                (simf_avr::FLASH_BYTES, simf_avr::EEPROM_BYTES)
            }
            AvrPart::Atmega2560 => (simf_avr::FLASH_BYTES_2560, simf_avr::EEPROM_BYTES_2560),
        }
    }

    /// Its clock and fuses where none is given: those of its Arduino board.
    fn config(self) -> Config {
        match self {
            AvrPart::Atmega328p | AvrPart::Atmega328pTqfp => Config::uno(),
            AvrPart::Atmega2560 => Config::mega(),
        }
    }

    /// The board its source firmware is compiled for where none is given.
    fn board(self) -> &'static str {
        match self {
            AvrPart::Atmega328p => DEFAULT_BOARD,
            AvrPart::Atmega328pTqfp => "arduino:avr:nano",
            AvrPart::Atmega2560 => "arduino:avr:mega",
        }
    }

    /// Whether `program` can run with `config`.
    fn check(self, program: &Program, config: Config) -> Result<(), ConfigError> {
        match self {
            AvrPart::Atmega328p | AvrPart::Atmega328pTqfp => {
                Atmega328p::new(program, config).map(drop)
            }
            AvrPart::Atmega2560 => Atmega2560::new(program, config).map(drop),
        }
    }
}

impl Model {
    fn find(name: &str) -> Option<Self> {
        MODELS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|&(_, m)| m)
    }

    fn name(self) -> &'static str {
        match self {
            Model::Avr(AvrPart::Atmega328p) => "atmega328p",
            Model::Avr(AvrPart::Atmega328pTqfp) => "atmega328p_tqfp",
            Model::Avr(AvrPart::Atmega2560) => "atmega2560",
            Model::Esp32 => "esp32",
            Model::Esp32c3 => "esp32c3",
        }
    }

    /// Its pins, lowercased: an AVR's I/O pins by port name, in its package's order, RESET
    /// when it is a pin of its own, the inputs that are only the ADC's, then
    /// its supplies; an Espressif chip's GPIOs, then EN, VDD and GND.
    fn pins(self) -> Vec<String> {
        match self {
            Model::Esp32 => simf_esp32::PADS
                .iter()
                .map(|k| format!("gpio{k}"))
                .chain(["en", "vdd", "gnd"].map(String::from))
                .collect(),
            Model::Esp32c3 => (0..simf_esp32c3::GPIOS)
                .map(|k| format!("gpio{k}"))
                .chain(["en", "vdd", "gnd"].map(String::from))
                .collect(),
            Model::Avr(part) => avr_pins(part.package())
                .chain(avr_analog(part.package()))
                .chain(["vcc", "avcc", "gnd", "aref"].map(String::from))
                .collect(),
        }
    }

    /// Its parameters and what each holds. Only `firmware` has no default.
    fn parameters(self) -> &'static [(&'static str, ParameterKind)] {
        match self {
            Model::Avr(_) => &[
                ("firmware", ParameterKind::Text),
                ("board", ParameterKind::Text),
                ("clock", ParameterKind::Number),
                ("tosc", ParameterKind::Number),
                ("lfuse", ParameterKind::Text),
                ("hfuse", ParameterKind::Text),
                ("efuse", ParameterKind::Text),
                ("eeprom", ParameterKind::Text),
            ],
            Model::Esp32 => &[
                ("firmware", ParameterKind::Text),
                ("board", ParameterKind::Text),
            ],
            Model::Esp32c3 => &[
                ("firmware", ParameterKind::Text),
                ("bin", ParameterKind::Text),
                ("usb", ParameterKind::Number),
                ("mac", ParameterKind::Text),
            ],
        }
    }
}

/// The names of a package's I/O pins, and of its RESET pin when it is apart.
fn avr_pins(package: &'static Package) -> impl Iterator<Item = String> {
    let io = package.pins.iter();
    io.map(|(_, pin)| pin.to_string().to_ascii_lowercase())
        .chain(package.reset.map(|_| "reset".to_string()))
}

/// The names of a package's pins that are only inputs of the ADC.
fn avr_analog(package: &'static Package) -> impl Iterator<Item = String> {
    package
        .analog
        .iter()
        .map(|(_, channel)| format!("adc{channel}"))
}

/// The board an ATmega328P's source firmware is compiled for when none is given: an
/// Arduino Uno.
pub const DEFAULT_BOARD: &str = "arduino:avr:uno";

/// The board an ESP32's sketch is compiled for when none is given: a DOIT ESP32 DEVKIT V1.
pub const DEFAULT_ESP32_BOARD: &str = "esp32:esp32:esp32doit-devkit-v1";

/// A program compiled from source code: how, and the flash image.
#[derive(Debug, Clone)]
struct Compiled {
    build: Arc<Build>,
    program: Arc<Program>,
}

/// Why a `.hex` could not be read.
#[derive(Debug, Clone)]
enum HexFailure {
    Read(String),
    Hex { line: usize, reason: String },
}

type Cell<T> = Arc<OnceLock<T>>;

/// The programs compiled, by absolute source and board.
type Compiles = Mutex<HashMap<(PathBuf, String), Cell<Result<Compiled, String>>>>;

/// The `.hex` files read, by absolute path and the bytes of the flash.
type Hexes = Mutex<HashMap<(PathBuf, usize), Cell<Result<Arc<Program>, HexFailure>>>>;

/// The EEPROM images read, by absolute path and the bytes of the EEPROM.
type Eeproms = Mutex<HashMap<(PathBuf, usize), Cell<Result<Arc<[u8]>, HexFailure>>>>;

/// The Cargo projects built, by absolute folder: their programs, or why not.
type Projects = Mutex<HashMap<PathBuf, Cell<Result<Vec<cargo::Program>, String>>>>;

/// The ESP32-C3 ELF files read, by absolute path.
type Elves = Mutex<HashMap<PathBuf, Cell<Result<Arc<simf_esp32c3::Firmware>, String>>>>;

/// The sketches compiled for an ESP32, by absolute source and board.
type Sketches = Mutex<HashMap<(PathBuf, String), Cell<Result<Arc<Build>, String>>>>;

/// The ESP32 flash images read, by absolute path.
type Flashes = Mutex<HashMap<PathBuf, Cell<Result<Arc<simf_esp32::Firmware>, String>>>>;

/// The microcontrollers' programs (and EEPROM images) of a netlist as read, shared by
/// every evaluation of it (each run of a `.step`): each `.hex`, ELF or EEPROM file is
/// read once, each source compiled once per board, each Cargo project built once, and
/// arduino-cli and cargo are looked for once, when a firmware first needs them.
#[derive(Debug)]
pub(crate) struct Firmwares {
    settings: arduino::Settings,
    compiler: OnceLock<Result<Arc<Compiler>, CompileError>>,
    compiled: Compiles,
    hexes: Hexes,
    eeproms: Eeproms,
    cargo: cargo::Settings,
    builder: OnceLock<Result<cargo::Builder, String>>,
    projects: Projects,
    elves: Elves,
    sketches: Sketches,
    flashes: Flashes,
}

impl PartialEq for Firmwares {
    /// Always: what has been read or compiled does not change what the netlist says.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Firmwares {
    pub(crate) fn new(settings: arduino::Settings, cargo: cargo::Settings) -> Self {
        Self {
            settings,
            compiler: OnceLock::new(),
            compiled: Mutex::new(HashMap::new()),
            hexes: Mutex::new(HashMap::new()),
            eeproms: Mutex::new(HashMap::new()),
            cargo,
            builder: OnceLock::new(),
            projects: Mutex::new(HashMap::new()),
            elves: Mutex::new(HashMap::new()),
            sketches: Mutex::new(HashMap::new()),
            flashes: Mutex::new(HashMap::new()),
        }
    }

    /// The Cargo project in `folder` built: its programs, and whether this call built it.
    fn project(&self, folder: &Path) -> (Result<Vec<cargo::Program>, String>, bool) {
        let key = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
        let mut fresh = false;
        let result = Self::cell(&self.projects, key)
            .get_or_init(|| {
                fresh = true;
                let builder = self
                    .builder
                    .get_or_init(|| self.cargo.builder().map_err(|e| e.to_string()))
                    .clone()?;
                builder.build(folder).map_err(|e| e.to_string())
            })
            .clone();
        (result, fresh)
    }

    /// The ESP32-C3 program of the ELF file `path`.
    fn elf(&self, path: &Path) -> Result<Arc<simf_esp32c3::Firmware>, String> {
        let key = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        Self::cell(&self.elves, key)
            .get_or_init(|| {
                simf_esp32c3::Firmware::read(path)
                    .map(Arc::new)
                    .map_err(|e| e.reason)
            })
            .clone()
    }

    /// The cell of `key` in `map`, made if it is not there.
    fn cell<K: std::hash::Hash + Eq, T>(map: &Mutex<HashMap<K, Cell<T>>>, key: K) -> Cell<T> {
        Arc::clone(map.lock().unwrap().entry(key).or_default())
    }

    /// The program of the `.hex` file `path`, in a flash of `flash` bytes.
    fn hex(&self, path: &Path, flash: usize) -> Result<Arc<Program>, HexFailure> {
        let key = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        Self::cell(&self.hexes, (key, flash))
            .get_or_init(|| {
                let bytes = std::fs::read(path).map_err(|e| HexFailure::Read(e.to_string()))?;
                Program::from_hex_in(&decode(&bytes), flash)
                    .map(Arc::new)
                    .map_err(|e| HexFailure::Hex {
                        line: e.line,
                        reason: e.reason,
                    })
            })
            .clone()
    }

    /// The EEPROM image of the Intel HEX file `path`, of `size` bytes.
    fn eeprom(&self, path: &Path, size: usize) -> Result<Arc<[u8]>, HexFailure> {
        let key = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        Self::cell(&self.eeproms, (key, size))
            .get_or_init(|| {
                let bytes = std::fs::read(path).map_err(|e| HexFailure::Read(e.to_string()))?;
                simf_avr::eeprom_from_hex_in(&decode(&bytes), size)
                    .map(Arc::from)
                    .map_err(|e| HexFailure::Hex {
                        line: e.line,
                        reason: e.reason,
                    })
            })
            .clone()
    }

    /// Compiles `source` for `board` with arduino-cli.
    fn arduino(&self, source: &Path, board: &str) -> Result<Build, String> {
        let compiler = self
            .compiler
            .get_or_init(|| Compiler::new(&self.settings).map(Arc::new))
            .clone()
            .map_err(|e| e.to_string())?;
        compiler.compile(source, board).map_err(|e| e.to_string())
    }

    /// The ESP32 sketch `source` compiled for `board`, and whether this call compiled it.
    fn sketch(&self, source: &Path, board: &str) -> (Result<Arc<Build>, String>, bool) {
        let key = std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf());
        let mut fresh = false;
        let result = Self::cell(&self.sketches, (key, board.to_string()))
            .get_or_init(|| {
                fresh = true;
                self.arduino(source, board).map(Arc::new)
            })
            .clone();
        (result, fresh)
    }

    /// The ESP32 program of the flash image `path`, with the names of `elf`.
    fn flash(&self, path: &Path, elf: &Path) -> Result<Arc<simf_esp32::Firmware>, String> {
        let key = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        Self::cell(&self.flashes, key)
            .get_or_init(|| {
                simf_esp32::Firmware::read(path, elf.is_file().then_some(elf))
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            })
            .clone()
    }

    /// `source` compiled for `board`, and whether this call compiled it (rather than
    /// finding it compiled).
    fn compile(&self, source: &Path, board: &str) -> (Result<Compiled, String>, bool) {
        let key = std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf());
        let mut fresh = false;
        let result = Self::cell(&self.compiled, (key, board.to_string()))
            .get_or_init(|| {
                fresh = true;
                let build = self.arduino(source, board)?;
                if let Some(mcu) = build.mcu.as_deref().filter(|m| m.starts_with("esp")) {
                    return Err(format!(
                        "the board {board} has the {mcu}, but this chip is an AVR"
                    ));
                }
                let hex = &build.hex;
                let bytes = std::fs::read(hex).map_err(|e| {
                    format!(
                        "cannot read the `.hex` that arduino-cli wrote (`{}`): {e}",
                        hex.display()
                    )
                })?;
                // The flash of the board's chip: whether it is this chip is checked later.
                let part = match build.mcu.as_deref() {
                    Some(mcu) if mcu.eq_ignore_ascii_case("atmega2560") => AvrPart::Atmega2560,
                    _ => AvrPart::Atmega328p,
                };
                let (flash, _) = part.memories();
                let program = Program::from_hex_in(&decode(&bytes), flash).map_err(|e| {
                    format!(
                        "the `.hex` that arduino-cli wrote (`{}`), line {}: {}",
                        hex.display(),
                        e.line,
                        e.reason
                    )
                })?;
                Ok(Compiled {
                    build: Arc::new(build),
                    program: Arc::new(program),
                })
            })
            .clone();
        (result, fresh)
    }
}

use arduino::frequency as hertz;

/// A value of a model's parameter.
enum Value {
    Number(f64),
    Text(TextValue),
}

/// An `[[mcu]]` part of an instance being expanded.
pub(crate) struct McuPart<'a> {
    /// The component file's definition, and the part in it.
    pub(crate) def: &'a ComponentDef,
    pub(crate) part: &'a Part,
    /// What the part gives.
    pub(crate) model: &'a str,
    pub(crate) connect: &'a [(String, String)],
    pub(crate) parameters: &'a [(String, Text)],
    /// The instance's text parameters.
    pub(crate) texts: &'a HashMap<String, TextValue>,
    /// Where the instance is: the file (`None` for the netlist) and the line of its `X`
    /// line or `[[subcomponent]]`.
    pub(crate) used_at: (Option<String>, usize),
    /// The instance's name, such as `X1`, for notes.
    pub(crate) instance: &'a str,
    /// The netlist's programs.
    pub(crate) firmwares: &'a Firmwares,
}

/// The element that `mcu` becomes, and a note if its firmware was compiled now. `node`
/// gives a node of the component in the flat circuit; `number` evaluates a formula of
/// the instance's parameters.
pub(crate) fn expand(
    mcu: &McuPart<'_>,
    node: impl Fn(&str) -> String,
    number: impl Fn(&Text) -> Result<f64, ParseError>,
) -> Result<(ElementKind, Option<String>), ParseError> {
    let def = mcu.def;
    let label = format!("[[mcu]] `{}`", mcu.part.name);
    let in_file = |line: usize, message: String| ParseError {
        line,
        file: Some(def.file.clone()),
        message,
    };
    let Some(model) = Model::find(mcu.model) else {
        let known: Vec<&str> = MODELS.iter().map(|(n, _)| *n).collect();
        return Err(in_file(
            mcu.part.line,
            format!(
                "{label}: there is no microcontroller model `{}`; SimF has {}",
                mcu.model,
                known.join(", ")
            ),
        ));
    };
    let name = model.name();
    let pins = model.pins();

    // Each pin of the model: the node `connect` gives it, or the component's of its name.
    let mut nodes: HashMap<String, String> = HashMap::new();
    for (pin, n) in mcu.connect {
        let pin = pin.to_ascii_lowercase();
        if !pins.contains(&pin) {
            return Err(in_file(
                mcu.part.line,
                format!(
                    "the `connect` of {label}: the model {name} has no pin `{pin}`; its pins are {}",
                    pins.join(", ")
                ),
            ));
        }
        nodes.insert(pin, node(n));
    }
    for pin in &pins {
        if nodes.contains_key(pin) {
            continue;
        }
        if pin == "aref" && def.node(pin).is_none() {
            // Optional (a component from before the ADC was modeled may not have it):
            // AREF is then the chip's ground, which reads 0 V.
            let ground = nodes["gnd"].clone();
            nodes.insert(pin.clone(), ground);
            continue;
        }
        if def.node(pin).is_none() {
            return Err(in_file(
                mcu.part.line,
                format!(
                    "{label}: the pin `{pin}` of the model {name} is not connected: name it in `connect`, or give the component a pin or node `{pin}`"
                ),
            ));
        }
        nodes.insert(pin.clone(), node(pin));
    }

    // Each parameter: a number from a formula, or a text passed on by naming a text
    // parameter of the component.
    let known = model.parameters();
    let mut values: HashMap<&'static str, Value> = HashMap::new();
    for (parameter, text) in mcu.parameters {
        let Some(&(key, kind)) = known
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(parameter))
        else {
            let names: Vec<&str> = known.iter().map(|(k, _)| *k).collect();
            return Err(in_file(
                text.line,
                format!(
                    "{label}: the model {name} has no parameter `{parameter}`; its parameters are {}",
                    names.join(", ")
                ),
            ));
        };
        let passed = def.text_parameter(&text.text);
        let value = match (kind, passed) {
            (ParameterKind::Text, Some(p)) => {
                let Some(value) = mcu.texts.get(&p.name.to_ascii_lowercase()) else {
                    return Err(in_file(
                        text.line,
                        format!("{label}: the text parameter `{}` has no value", p.name),
                    ));
                };
                Value::Text(value.clone())
            }
            (ParameterKind::Text, None) => {
                return Err(in_file(
                    text.line,
                    format!(
                        "the parameter `{key}` of {label} is text: give it the name of a text parameter of `{}`",
                        def.name
                    ),
                ));
            }
            (ParameterKind::Number, Some(p)) => {
                return Err(in_file(
                    text.line,
                    format!(
                        "the parameter `{key}` of {label} is a number, but `{}` is a text parameter",
                        p.name
                    ),
                ));
            }
            (ParameterKind::Number, None) => Value::Number(number(text)?),
        };
        values.insert(key, value);
    }
    if !values.contains_key("firmware") {
        return Err(in_file(
            mcu.part.line,
            format!(
                "{label}: give the model's parameter `firmware` in `parameters`; it has no default"
            ),
        ));
    }
    match model {
        Model::Avr(part) => avr(part, mcu, &nodes, &values),
        Model::Esp32 => esp32(mcu, &nodes, &values),
        Model::Esp32c3 => esp32c3(mcu, &nodes, &values),
    }
}

/// An ESP32: its program and its nodes.
fn esp32(
    mcu: &McuPart<'_>,
    nodes: &HashMap<String, String>,
    values: &HashMap<&'static str, Value>,
) -> Result<(ElementKind, Option<String>), ParseError> {
    let Some(Value::Text(firmware)) = values.get("firmware") else {
        unreachable!("`expand` requires the firmware, as a text");
    };
    let board = match values.get("board") {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    };
    let (firmware, note) = load_esp32(firmware, board, mcu)?;
    let node = |pin: &str| nodes[pin].clone();
    let kind = ElementKind::Mcu(Box::new(McuSpec::Esp32 {
        firmware,
        gpio: simf_esp32::PADS
            .iter()
            .map(|k| node(&format!("gpio{k}")))
            .collect(),
        en: node("en"),
        vdd: node("vdd"),
        ground: node("gnd"),
    }));
    Ok((kind, note))
}

/// The ESP32 program that `value` names, next to the file that names it: a `.bin` with the
/// whole flash (the ELF beside it gives messages its functions' names), or an Arduino
/// sketch, compiled for `board`. The note says what compiled it, the first time.
fn load_esp32(
    value: &TextValue,
    board: Option<&TextValue>,
    mcu: &McuPart<'_>,
) -> Result<(Esp32Firmware, Option<String>), ParseError> {
    let name = value.text.trim();
    if name.is_empty() {
        return Err(value.error(
            "the firmware's name is empty: give its Arduino sketch (its folder, or a `.ino`, `.cpp` or `.c`), or its `.merged.bin`",
        ));
    }
    let path = beside(value, name);
    if !path.exists() {
        return Err(value.error(format!(
            "cannot find the firmware `{name}` (`{}`)",
            path.display()
        )));
    }
    let read = |flash: &Path, elf: &Path| {
        mcu.firmwares
            .flash(flash, elf)
            .map_err(|e| value.error(format!("the firmware `{name}`: {e}")))
    };
    let is_bin = |e: &std::ffi::OsStr| e.eq_ignore_ascii_case("bin");
    if path.is_file() && path.extension().is_some_and(is_bin) {
        // `knob.ino.merged.bin` has its `knob.ino.elf`.
        let mut elf = path.with_extension("");
        if elf.extension().is_some_and(|e| e == "merged") {
            elf.set_extension("");
        }
        elf.as_mut_os_string().push(".elf");
        return Ok((
            Esp32Firmware::new(path.clone(), read(&path, &elf)?, None),
            None,
        ));
    }
    if !arduino::is_source(&path) {
        return Err(value.error(format!(
            "the firmware `{name}` must be an Arduino sketch (its folder, or a `.ino`, `.cpp` or `.c`) or a file with the whole flash (`.merged.bin`)"
        )));
    }
    if path.is_dir() {
        arduino::check_folder(&path)
            .map_err(|e| value.error(format!("the firmware `{name}`: {e}")))?;
    }
    let board_name = board.map_or(DEFAULT_ESP32_BOARD, |b| b.text.trim());
    if let Some(board) = board.filter(|_| board_name.is_empty()) {
        return Err(board.error(format!(
            "the board is empty: give its FQBN, such as {DEFAULT_ESP32_BOARD}"
        )));
    }
    let (build, fresh) = mcu.firmwares.sketch(&path, board_name);
    let build = build.map_err(|e| value.error(format!("the firmware `{name}`: {e}")))?;
    if let Some(chip) = build.mcu.as_deref().filter(|m| *m != "esp32") {
        let message = format!(
            "the board {board_name} has the {chip}, but this chip is an ESP32: give `board` an \
             ESP32 board, such as {DEFAULT_ESP32_BOARD}"
        );
        return Err(board.map_or_else(
            || value.error(message.clone()),
            |b| b.error(message.clone()),
        ));
    }
    let program = read(&build.flash_image(), &build.elf())?;
    let note = fresh.then(|| {
        format!(
            "{}: compiled `{}` {}",
            mcu.instance,
            path.display(),
            build.summary()
        )
    });
    Ok((Esp32Firmware::new(path, program, Some(build)), note))
}

/// An ESP32-C3: its program, whether a USB host is connected (yes where not given), its
/// MAC address (simf_esp32c3's default where not given), and its nodes.
fn esp32c3(
    mcu: &McuPart<'_>,
    nodes: &HashMap<String, String>,
    values: &HashMap<&'static str, Value>,
) -> Result<(ElementKind, Option<String>), ParseError> {
    let (file, line) = mcu.used_at.clone();
    let at_instance = |message: String| ParseError {
        line,
        file: file.clone(),
        message,
    };
    let text = |name: &str| match values.get(name) {
        Some(Value::Text(text)) if !text.text.trim().is_empty() => Some(text),
        _ => None,
    };
    let mut options = simf_esp32c3::Options::default();
    if let Some(Value::Number(usb)) = values.get("usb") {
        options.usb = match *usb {
            1.0 => true,
            0.0 => false,
            v => {
                return Err(at_instance(format!(
                    "`usb` is 1 (a USB host connected to the USB-Serial-JTAG, as a DevKit \
                     plugged into a PC) or 0 (none), not {v}"
                )));
            }
        };
    }
    if let Some(mac) = text("mac") {
        options.mac = mac_address(mac)?;
    }
    let Some(Value::Text(firmware)) = values.get("firmware") else {
        unreachable!("`expand` requires the firmware, as a text");
    };
    let (firmware, note) = load_c3(firmware, text("bin"), mcu)?;
    let node = |pin: &str| nodes[pin].clone();
    let kind = ElementKind::Mcu(Box::new(McuSpec::Esp32c3 {
        firmware,
        options,
        gpio: (0..simf_esp32c3::GPIOS)
            .map(|k| node(&format!("gpio{k}")))
            .collect(),
        en: node("en"),
        vdd: node("vdd"),
        ground: node("gnd"),
    }));
    Ok((kind, note))
}

/// A MAC address written as six bytes in hexadecimal, `02:00:00:00:00:01` (or with `-`).
fn mac_address(value: &TextValue) -> Result<[u8; 6], ParseError> {
    let text = value.text.trim();
    let bytes: Vec<Option<u8>> = text
        .split([':', '-'])
        .map(|b| {
            (b.len() == 2)
                .then(|| u8::from_str_radix(b, 16).ok())
                .flatten()
        })
        .collect();
    match bytes.iter().copied().collect::<Option<Vec<u8>>>() {
        Some(b) if b.len() == 6 => Ok([b[0], b[1], b[2], b[3], b[4], b[5]]),
        _ => Err(value.error(format!(
            "`mac={text}`: a MAC address is six bytes in hexadecimal, as 02:00:00:00:00:01"
        ))),
    }
}

/// The ESP32-C3 program that `value` names, next to the file that names it: an ELF file,
/// or a Cargo project's folder, which cargo builds, and its program `bin` (which may be
/// left out when it has one). The note says what built it, the first time.
fn load_c3(
    value: &TextValue,
    bin: Option<&TextValue>,
    mcu: &McuPart<'_>,
) -> Result<(Esp32c3Firmware, Option<String>), ParseError> {
    let name = value.text.trim();
    if name.is_empty() {
        return Err(value.error(
            "the firmware's name is empty: give its ELF file, or its Cargo project's folder",
        ));
    }
    let path = beside(value, name);
    if !path.exists() {
        return Err(value.error(format!(
            "cannot find the firmware `{name}` (`{}`)",
            path.display()
        )));
    }
    let (elf, built, note) = if path.is_dir() {
        if !path.join("Cargo.toml").is_file() {
            return Err(value.error(format!(
                "the firmware `{name}` is a folder but not a Cargo project: it has no Cargo.toml"
            )));
        }
        let (programs, fresh) = mcu.firmwares.project(&path);
        let programs = programs.map_err(|e| value.error(format!("the firmware `{name}`: {e}")))?;
        let names: Vec<&str> = programs.iter().map(|p| p.name.as_str()).collect();
        let program = match bin {
            Some(bin) => {
                let wanted = bin.text.trim();
                programs.iter().find(|p| p.name == wanted).ok_or_else(|| {
                    bin.error(format!(
                        "the project `{name}` has no program `{wanted}`; its programs are {}",
                        names.join(", ")
                    ))
                })?
            }
            None if programs.len() == 1 => &programs[0],
            None => {
                return Err(value.error(format!(
                    "the project `{name}` has the programs {}: choose one with `bin`",
                    names.join(", ")
                )));
            }
        };
        let note = fresh.then(|| {
            format!(
                "{}: built `{}` with cargo, running its program `{}`",
                mcu.instance,
                path.display(),
                program.name
            )
        });
        (program.elf.clone(), Some(program.name.clone()), note)
    } else {
        if let Some(bin) = bin {
            return Err(bin.error(format!(
                "`bin` names a program of a Cargo project; the firmware `{name}` is an ELF file"
            )));
        }
        (path.clone(), None, None)
    };
    let program = mcu
        .firmwares
        .elf(&elf)
        .map_err(|e| value.error(format!("the firmware `{name}` (`{}`): {e}", elf.display())))?;
    if !program.has_app_descriptor() {
        return Err(value.error(format!(
            "the firmware `{name}` has no app descriptor, which the bootloader needs: add \
             `esp_bootloader_esp_idf::esp_app_desc!();` to it"
        )));
    }
    Ok((Esp32c3Firmware::new(path, built, elf, program), note))
}

/// An AVR chip: its program, its clock and fuses (its Arduino board's where none is
/// given), and its nodes.
fn avr(
    part: AvrPart,
    mcu: &McuPart<'_>,
    nodes: &HashMap<String, String>,
    values: &HashMap<&'static str, Value>,
) -> Result<(ElementKind, Option<String>), ParseError> {
    let used_at = &mcu.used_at;
    let Some(Value::Text(firmware)) = values.get("firmware") else {
        unreachable!("`expand` requires the firmware, as a text");
    };
    let board = match values.get("board") {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    };
    let (firmware, note) = load(firmware, board, part, mcu)?;
    let eeprom = match values.get("eeprom") {
        Some(Value::Text(text)) => load_eeprom(text, part, mcu)?,
        _ => None,
    };
    let usual = part.config();
    let clock = match values.get("clock") {
        Some(Value::Number(hz)) => *hz,
        _ => usual.clock,
    };
    let fuse = |name: &str, default: u8| match values.get(name) {
        Some(Value::Text(text)) => fuse_byte(name, text),
        _ => Ok(default),
    };
    let fuses = Fuses {
        low: fuse("lfuse", usual.fuses.low)?,
        high: fuse("hfuse", usual.fuses.high)?,
        extended: fuse("efuse", usual.fuses.extended)?,
    };
    let tosc = match values.get("tosc") {
        Some(Value::Number(hz)) => *hz,
        _ => usual.tosc,
    };
    let config = Config { clock, fuses, tosc };
    // The chip checks its fuses and its clock. An error is reported where the byte it
    // comes from was written: the first that is wrong with the others as usual (and
    // the clock as given). A clock or a timer crystal that is not a frequency, or bytes
    // wrong only together, are the instance's.
    if let Err(e) = part.check(firmware.program(), config) {
        let wrong_alone = |name: &str| {
            let mut alone = usual.fuses;
            match name {
                "lfuse" => alone.low = fuses.low,
                "hfuse" => alone.high = fuses.high,
                _ => alone.extended = fuses.extended,
            }
            part.check(
                firmware.program(),
                Config {
                    clock,
                    fuses: alone,
                    tosc,
                },
            )
            .is_err()
        };
        let culprit = ["lfuse", "hfuse", "efuse"]
            .into_iter()
            .filter(|_| !matches!(e, ConfigError::Frequency(_) | ConfigError::TimerCrystal(_)))
            .filter(|name| wrong_alone(name))
            .find_map(|name| match values.get(name) {
                Some(Value::Text(text)) => Some((text.file.clone(), text.line)),
                _ => None,
            });
        let (file, line) = culprit.unwrap_or_else(|| used_at.clone());
        return Err(ParseError {
            line,
            file,
            message: format!(
                "{e} (lfuse=0x{:02X}, hfuse=0x{:02X}, efuse=0x{:02X}, clock={clock} Hz)",
                fuses.low, fuses.high, fuses.extended
            ),
        });
    }
    if let Some(build) = firmware.build() {
        check_build(build, board, part, &config, used_at)?;
    }
    let node = |pin: &str| nodes[pin].clone();
    let kind = ElementKind::Mcu(Box::new(McuSpec::Avr {
        part,
        firmware,
        config,
        eeprom,
        vcc: node("vcc"),
        avcc: node("avcc"),
        aref: node("aref"),
        ground: node("gnd"),
        pins: avr_pins(part.package()).map(|pin| node(&pin)).collect(),
        analog: avr_analog(part.package()).map(|pin| node(&pin)).collect(),
    }));
    Ok((kind, note))
}

/// Checks that `build` runs on this chip as compiled: for `part`, at the clock
/// it has after a reset (`config`'s, divided by 8 with CKDIV8), which the program's
/// delays assume. An error is at the `board` if it was given and names another MCU,
/// and at the instance otherwise.
fn check_build(
    build: &Build,
    board: Option<&TextValue>,
    part: AvrPart,
    config: &Config,
    used_at: &(Option<String>, usize),
) -> Result<(), ParseError> {
    let at_instance = |message: String| ParseError {
        line: used_at.1,
        file: used_at.0.clone(),
        message,
    };
    if let Some(mcu) = &build.mcu
        && !mcu.eq_ignore_ascii_case(part.chip())
    {
        let message = format!(
            "the board {} has the {mcu}, but this chip is an {chip}: give `board` an {chip} \
             board, such as {}",
            build.board,
            part.board(),
            chip = part.chip()
        );
        return Err(match board {
            Some(text) => text.error(message),
            None => at_instance(message),
        });
    }
    let cpu = config.cpu_clock();
    if let Some(f_cpu) = build.f_cpu
        && (f_cpu - cpu).abs() > 1e-9 * cpu
    {
        let runs = if cpu == config.clock {
            format!("clock={}", hertz(config.clock))
        } else {
            format!(
                "clock={} divided by 8, as CKDIV8 is programmed in lfuse",
                hertz(config.clock)
            )
        };
        return Err(at_instance(format!(
            "`{}` is compiled for F_CPU = {} (the board {}), but the chip runs at {} ({runs}): \
             the program's delays would be wrong. Give the chip the board's clock, or give \
             `board` a board compiled for {}",
            build.source.display(),
            hertz(f_cpu),
            build.board,
            hertz(cpu),
            hertz(cpu)
        )));
    }
    Ok(())
}

/// A fuse byte written in hexadecimal (`0xFF`) or decimal (`255`).
fn fuse_byte(name: &str, value: &TextValue) -> Result<u8, ParseError> {
    let text = value.text.trim();
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    let (digits, radix) = match hex {
        Some(digits) => (digits, 16),
        None => (text, 10),
    };
    let valid = !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
    if !valid {
        return Err(value.error(format!(
            "`{name}={text}`: a fuse byte is written in hexadecimal (0xFF) or decimal (255)"
        )));
    }
    match u64::from_str_radix(digits, radix) {
        Ok(byte) if byte <= 0xff => Ok(byte as u8),
        _ => Err(value.error(format!("`{name}={text}`: a fuse byte is at most 0xFF"))),
    }
}

/// The file `name`, as `value` gives it: relative to the folder of the file that names it.
fn beside(value: &TextValue, name: &str) -> PathBuf {
    // A netlist in the working folder names its files as they are written.
    if value.folder == Path::new(".") || value.folder.as_os_str().is_empty() {
        PathBuf::from(name)
    } else {
        value.folder.join(name)
    }
}

/// The EEPROM's contents from the Intel HEX file that `value` names, next to the file
/// that names it, or `None` (erased) for an empty name.
fn load_eeprom(
    value: &TextValue,
    part: AvrPart,
    mcu: &McuPart<'_>,
) -> Result<Option<Arc<[u8]>>, ParseError> {
    let name = value.text.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let path = beside(value, name);
    let bytes =
        mcu.firmwares
            .eeprom(&path, part.memories().1)
            .map_err(|failure| match failure {
                HexFailure::Read(e) => value.error(format!(
                    "cannot read the EEPROM's file `{name}` (`{}`): {e}",
                    path.display()
                )),
                HexFailure::Hex { line, reason } => ParseError {
                    line,
                    file: Some(path.display().to_string()),
                    message: format!("the EEPROM: {reason}"),
                },
            })?;
    Ok(Some(bytes))
}

/// The program that `value` names, next to the file that names it: an Intel HEX file,
/// or source code, compiled for `board` (its own Arduino board if none is given). The note says what
/// compiled it, the first time.
fn load(
    value: &TextValue,
    board: Option<&TextValue>,
    part: AvrPart,
    mcu: &McuPart<'_>,
) -> Result<(Firmware, Option<String>), ParseError> {
    let name = value.text.trim();
    if name.is_empty() {
        return Err(value.error(
            "the firmware's name is empty: give its source code (a sketch folder, a `.ino`, `.cpp` or `.c`) or its `.hex` file",
        ));
    }
    let path = beside(value, name);
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if extension.as_deref() == Some("hex") {
        let program =
            mcu.firmwares
                .hex(&path, part.memories().0)
                .map_err(|failure| match failure {
                    HexFailure::Read(e) => value.error(format!(
                        "cannot read the firmware `{name}` (`{}`): {e}",
                        path.display()
                    )),
                    HexFailure::Hex { line, reason } => ParseError {
                        line,
                        file: Some(path.display().to_string()),
                        message: format!("the firmware: {reason}"),
                    },
                })?;
        return Ok((Firmware::shared(path, program, None), None));
    }
    // Missing first: a sketch folder's name mistyped is not "some other file".
    if !path.exists() {
        return Err(value.error(format!(
            "cannot find the firmware `{name}` (`{}`)",
            path.display()
        )));
    }
    if !arduino::is_source(&path) {
        return Err(value.error(format!(
            "the firmware `{name}` must be source code (a sketch folder, a `.ino`, `.cpp` or `.c`) or an Intel HEX file (`.hex`)"
        )));
    }
    if path.is_dir() {
        arduino::check_folder(&path)
            .map_err(|e| value.error(format!("the firmware `{name}`: {e}")))?;
    }
    let board_name = board.map_or(part.board(), |b| b.text.trim());
    if board_name.is_empty() {
        let board = board.expect("an empty board was given");
        return Err(board.error(format!(
            "the board is empty: give its FQBN, such as {}",
            part.board()
        )));
    }
    let (compiled, fresh) = mcu.firmwares.compile(&path, board_name);
    let compiled = compiled.map_err(|e| value.error(format!("the firmware `{name}`: {e}")))?;
    let note = fresh.then(|| {
        format!(
            "{}: compiled `{}` {}",
            mcu.instance,
            path.display(),
            compiled.build.summary()
        )
    });
    Ok((
        Firmware::shared(path, compiled.program.clone(), Some(compiled.build.clone())),
        note,
    ))
}

/// Adds the netlist's microcontrollers to `circuit`: each an `McuSystem` with the
/// drivers of its pins. They run ahead of the solver, or in step with it if `lockstep`.
///
/// It comes before the digital parts are built, so that a net an MCU's pin shares with
/// one of them is an analog node, which the digital engine bridges.
pub(crate) fn build(
    netlist: &Netlist,
    circuit: &mut Circuit,
    lockstep: bool,
) -> Result<(), BuildError> {
    for element in &netlist.elements {
        let ElementKind::Mcu(spec) = &element.kind else {
            continue;
        };
        let failed = |error: SimError| BuildError {
            line: element.line,
            error,
        };
        let invalid = |reason: String| {
            failed(SimError::InvalidParameter {
                device: element.name.clone(),
                reason,
            })
        };
        match &**spec {
            McuSpec::Avr {
                part,
                firmware,
                config,
                eeprom,
                vcc,
                avcc,
                aref,
                ground,
                pins,
                analog,
            } => {
                let pins = pins.iter().map(|pin| circuit.node(pin)).collect();
                let analog = analog.iter().map(|pin| circuit.node(pin)).collect();
                let nodes = PackageNodes {
                    vcc: circuit.node(vcc),
                    avcc: circuit.node(avcc),
                    aref: circuit.node(aref),
                    ground: circuit.node(ground),
                    pins,
                    analog,
                };
                let program = firmware.program();
                let name = &element.name;
                let wrong = |e: ConfigError| invalid(e.to_string());
                match part {
                    AvrPart::Atmega328p | AvrPart::Atmega328pTqfp => {
                        let mut chip = match part {
                            AvrPart::Atmega328p => Atmega328p::new(program, *config),
                            _ => Atmega328p::tqfp(program, *config),
                        }
                        .map_err(wrong)?;
                        if let Some(bytes) = eeprom {
                            chip.load_eeprom(bytes);
                        }
                        let wiring = chip.wiring_at(name, &nodes);
                        add(circuit, chip, wiring, lockstep).map_err(failed)?;
                    }
                    AvrPart::Atmega2560 => {
                        let mut chip = Atmega2560::new(program, *config).map_err(wrong)?;
                        if let Some(bytes) = eeprom {
                            chip.load_eeprom(bytes);
                        }
                        let wiring = chip.wiring_at(name, &nodes);
                        add(circuit, chip, wiring, lockstep).map_err(failed)?;
                    }
                }
            }
            McuSpec::Esp32 {
                firmware,
                gpio,
                en,
                vdd,
                ground,
            } => {
                let chip = Esp32::new(firmware.program()).map_err(|e| invalid(e.to_string()))?;
                let mut io = [simf_core::NodeId::GROUND; simf_esp32::PADS.len()];
                for (slot, pin) in io.iter_mut().zip(gpio) {
                    *slot = circuit.node(pin);
                }
                let nodes = esp32_electrical::Nodes {
                    gpio: io,
                    en: circuit.node(en),
                    vdd: circuit.node(vdd),
                    ground: circuit.node(ground),
                };
                let wiring = esp32_electrical::wiring(&element.name, &nodes);
                add(circuit, chip, wiring, lockstep).map_err(failed)?;
            }
            McuSpec::Esp32c3 {
                firmware,
                options,
                gpio,
                en,
                vdd,
                ground,
            } => {
                let mut chip =
                    Esp32c3::with_options(firmware.program(), Boot::Bootloader, *options)
                        .map_err(|e| invalid(e.to_string()))?;
                chip.sample_from_circuit();
                let mut io = [simf_core::NodeId::GROUND; simf_esp32c3::GPIOS];
                for (slot, pin) in io.iter_mut().zip(gpio) {
                    *slot = circuit.node(pin);
                }
                let nodes = c3_electrical::Nodes {
                    gpio: io,
                    en: circuit.node(en),
                    vdd: circuit.node(vdd),
                    ground: circuit.node(ground),
                };
                let wiring = c3_electrical::wiring(&element.name, &nodes);
                add(circuit, chip, wiring, lockstep).map_err(failed)?;
            }
        }
    }
    Ok(())
}

/// Adds `chip`, wired as `wiring` says, to `circuit`: an `McuSystem` with its pins'
/// drivers and leaks, in step with the solver if `lockstep`.
fn add<M>(circuit: &mut Circuit, chip: M, wiring: Wiring, lockstep: bool) -> Result<(), SimError>
where
    M: Mcu + Clone + Send + 'static,
{
    let mut system = McuSystem::new(chip, wiring)?;
    if lockstep {
        system = system.with_speculation(Speculation::Off);
    }
    for device in system.devices()? {
        circuit.add_device(device)?;
    }
    for leak in system.leaks()? {
        circuit.add_device(leak)?;
    }
    circuit.add_subsystem(Box::new(system));
    Ok(())
}
