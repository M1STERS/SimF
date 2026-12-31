use std::sync::Arc;

use simf_core::waveform::FunctionSettings;
use simf_core::{DcSweep, FrequencySweep, Noise, TransferFunction, Transient};

use crate::elaborate::Source;
use crate::outputs::{FourierCommand, SaveEntry};
use crate::step::Step;
use crate::uart::Uart;

/// A parsed netlist, before it becomes a [`simf_core::Circuit`].
#[derive(Debug, Clone, PartialEq)]
pub struct Netlist {
    /// The title line (the first line of the file, as in SPICE).
    pub title: String,
    /// Circuit elements in file order.
    pub elements: Vec<Element>,
    /// Analysis commands in file order.
    pub analyses: Vec<Analysis>,
    /// `.options` entries: name (lowercase) and optional value.
    pub options: Vec<OptionEntry>,
    /// `.ic` entries in file order.
    pub initial_conditions: Vec<InitialCondition>,
    /// `.nodeset` entries in file order (node voltages only).
    pub nodesets: Vec<InitialCondition>,
    /// `.model` definitions in file order.
    pub models: Vec<ModelDef>,
    /// The signals of the `.save` lines; none keeps every signal.
    pub saves: Vec<SaveEntry>,
    /// `.four` lines in file order.
    pub fourier: Vec<FourierCommand>,
    /// `.step` lines in file order; the first one changes fastest.
    pub steps: Vec<Step>,
    /// The state variables of the component instances, in file order.
    pub states: Vec<StateDef>,
    /// The rules of the component instances, in file order.
    pub rules: Vec<RuleDef>,
    /// The parameters made live for the run ([`ParseOptions::live`](crate::ParseOptions)),
    /// in the order of the instances. Each is also one of [`Netlist::states`].
    pub live: Vec<LiveParameter>,
    /// The netlist as read, before its parameters were evaluated: a stepped parameter
    /// evaluates them again for each run.
    pub(crate) source: Option<Arc<Source>>,
    /// Whether evaluating the netlist drew random numbers (Monte Carlo functions), so
    /// that every run of a `.step` evaluates it again with the run's own numbers.
    pub(crate) random: bool,
    /// What reading it did that the user should know of (see [`Netlist::notes`]).
    pub(crate) notes: Vec<String>,
}

impl Netlist {
    /// What reading the netlist did that is worth saying, such as each firmware it
    /// compiled from source code, with the versions of what compiled it.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The live parameter `name` (`instance.parameter`, in any case), if it was made
    /// live.
    pub fn live_parameter(&self, name: &str) -> Option<&LiveParameter> {
        self.live
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    /// The serial line of the `uart()` source `source` (named in any case), which
    /// makes the frames of bytes typed into it while a transient runs.
    pub fn uart(&self, source: &str) -> Option<&Uart> {
        self.elements.iter().find_map(|e| match &e.kind {
            ElementKind::VoltageSource { value, .. } | ElementKind::CurrentSource { value, .. }
                if e.name.eq_ignore_ascii_case(source) =>
            {
                value.uart.as_ref()
            }
            _ => None,
        })
    }
}

/// A component parameter made live for a run: marked `live = true` in its component
/// file and named in [`ParseOptions::live`](crate::ParseOptions), it is a state of the
/// circuit that [`LiveParameter::set`] changes while a transient runs in pieces.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveParameter {
    /// `instance.parameter`, lowercased, such as `x1.position`.
    pub name: String,
    /// The state it is, lowercased, such as `x1:position`.
    pub state: String,
    /// The smallest value it may have, from its component file.
    pub min: Option<f64>,
    /// The largest value it may have.
    pub max: Option<f64>,
    /// Its value when the run starts: the instance's, or the default.
    pub initial: f64,
}

impl LiveParameter {
    /// Sets it to `value` at the run's time (see
    /// [`Simulator::set_state`](simf_core::Simulator::set_state)), within its component's
    /// `min` and `max`.
    pub fn set(
        &self,
        simulator: &mut simf_core::Simulator,
        run: &mut simf_core::TransientRun,
        value: f64,
    ) -> Result<(), simf_core::SimError> {
        let fail = |reason: String| simf_core::SimError::LiveInput {
            what: self.name.clone(),
            reason,
        };
        if !value.is_finite() {
            return Err(fail(format!(
                "the value must be a finite number, got {value}"
            )));
        }
        if let Some(min) = self.min
            && value < min
        {
            return Err(fail(format!("it must be at least {min}, got {value}")));
        }
        if let Some(max) = self.max
            && value > max
        {
            return Err(fail(format!("it must be at most {max}, got {value}")));
        }
        simulator.set_state(run, &self.state, value)
    }
}

/// A state variable of a component instance (see `simf_core::events`).
#[derive(Debug, Clone, PartialEq)]
pub struct StateDef {
    /// The line of the instance that has it.
    pub line: usize,
    /// Its name in the flat circuit, such as `X1:q`.
    pub name: String,
    /// Its value when an analysis starts.
    pub initial: f64,
}

/// A rule of a component instance: when `trigger` becomes true while every guard holds,
/// it sets states.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleDef {
    /// The line of the instance that has it.
    pub line: usize,
    /// Its name in the flat circuit, such as `X1:rise`.
    pub name: String,
    /// The trigger, a comparison, folded like a behavioral source's formula.
    pub trigger: simf_expr::Expr,
    /// The comparisons that must hold for it to fire.
    pub guards: Vec<simf_expr::Expr>,
    /// The states it sets (names in the flat circuit) and their new values.
    pub set: Vec<(String, simf_expr::Expr)>,
}

/// A `.model` definition: `.model name type(param=value ...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDef {
    /// Line where it appears.
    pub line: usize,
    /// The model name, as written.
    pub name: String,
    /// The device type, lowercased, such as `d`.
    pub kind: String,
    /// Parameters as written: lowercased name and value text. Values are read when the
    /// model is used, because some (such as `mfg=`) are not numbers.
    pub parameters: Vec<(String, String)>,
}

/// What controls a switch.
#[derive(Debug, Clone, PartialEq)]
pub enum SwitchControl {
    /// `S`: the voltage from `p` to `n`.
    Voltage {
        /// Positive control node.
        p: String,
        /// Negative control node.
        n: String,
    },
    /// `W`: the current through this voltage source.
    Current(String),
}

/// One entry of an `.ic` line.
#[derive(Debug, Clone, PartialEq)]
pub struct InitialCondition {
    /// Line where it appears.
    pub line: usize,
    /// What it sets.
    pub target: InitialTarget,
    /// The value in volts or amperes.
    pub value: f64,
}

/// What an `.ic` entry sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitialTarget {
    /// `V(node)`: a node voltage.
    Voltage(String),
    /// `I(Lname)`: an inductor current.
    Current(String),
}

/// One `.options` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct OptionEntry {
    /// Line where it appears.
    pub line: usize,
    /// Option name, lowercased.
    pub name: String,
    /// The value after `=`, if any.
    pub value: Option<String>,
}

/// A circuit element and the line it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Line number (1-based) of the element in the source.
    pub line: usize,
    /// Instance name, such as `R1`.
    pub name: String,
    /// What the element is and its parameters.
    pub kind: ElementKind,
}

/// The supported elements and their parameters. Node names are kept as written.
#[derive(Debug, Clone, PartialEq)]
pub enum ElementKind {
    /// `Rname p n value`
    Resistor {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// Ohms, before a model scales it.
        resistance: f64,
        /// A `RES` model (`Rname p n model value`), which scales the value.
        model: Option<String>,
    },
    /// `Cname p n value [ic=v]`
    Capacitor {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// Farads.
        capacitance: f64,
        /// Initial voltage (`ic=`), if given.
        ic: Option<f64>,
    },
    /// `Lname p n value [ic=i] [Rser=r]`
    Inductor {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// Henries.
        inductance: f64,
        /// Initial current (`ic=`), if given.
        ic: Option<f64>,
        /// Series resistance (`Rser=`), if given.
        rser: Option<f64>,
    },
    /// `Dname anode cathode model [area] [off]`
    Diode {
        /// Anode.
        p: String,
        /// Cathode.
        n: String,
        /// Name of the `.model`.
        model: String,
        /// Area factor (1 when not given).
        area: f64,
        /// `off`: start the DC solution with the junction at 0 V.
        off: bool,
    },
    /// `Sname p n cp cn model [on|off]` or `Wname p n Vcontrol model [on|off]`
    Switch {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// The control voltage or current.
        control: SwitchControl,
        /// Name of the `.model`.
        model: String,
        /// `on`: a DC solution from scratch starts with the switch on.
        on: bool,
    },
    /// `Qname c b e [s] model [area] [off]`, also with `area=value`.
    Bjt {
        /// The fields before the keywords: the nodes, the model name and maybe the
        /// area. Whether a substrate node is given depends on which field names a
        /// model, so it is decided when the circuit is built.
        fields: Vec<String>,
        /// `area=value`, if given.
        area: Option<f64>,
        /// `off`: start the DC solution with both junctions at 0 V.
        off: bool,
    },
    /// `Mname d g s b model [L=] [W=] [AD=] [AS=] [PD=] [PS=] [NRD=] [NRS=] [off]`
    Mosfet {
        /// Drain, gate, source and bulk.
        nodes: [String; 4],
        /// Name of the `.model`.
        model: String,
        /// The geometry parameters given, lowercased: `l`, `w`, `ad`, `as`, `pd`, `ps`,
        /// `nrd`, `nrs`.
        geometry: Vec<(String, f64)>,
        /// `off`: start the DC solution with all voltages at 0.
        off: bool,
    },
    /// `Kname L1 L2 [L3...] k`
    Coupling {
        /// The coupled inductors.
        inductors: Vec<String>,
        /// Coupling coefficient.
        k: f64,
    },
    /// `Vname p n [[DC] value] [waveform]`
    VoltageSource {
        /// Positive node.
        p: String,
        /// Negative node.
        n: String,
        /// DC value and/or waveform, in volts.
        value: SourceSpec,
    },
    /// `Iname p n [[DC] value] [waveform]`
    CurrentSource {
        /// Node the current leaves.
        p: String,
        /// Node the current enters.
        n: String,
        /// DC value and/or waveform, in amperes.
        value: SourceSpec,
    },
    /// `Ename p n cp cn gain`
    Vcvs {
        /// Positive output node.
        p: String,
        /// Negative output node.
        n: String,
        /// Positive control node.
        cp: String,
        /// Negative control node.
        cn: String,
        /// Voltage gain.
        gain: f64,
    },
    /// `Gname p n cp cn gm`
    Vccs {
        /// Node the output current leaves.
        p: String,
        /// Node the output current enters.
        n: String,
        /// Positive control node.
        cp: String,
        /// Negative control node.
        cn: String,
        /// Transconductance in siemens.
        gm: f64,
    },
    /// `Fname p n Vcontrol gain`
    Cccs {
        /// Node the output current leaves.
        p: String,
        /// Node the output current enters.
        n: String,
        /// Voltage source whose current controls the output.
        control: String,
        /// Current gain.
        gain: f64,
    },
    /// `Hname p n Vcontrol r`
    Ccvs {
        /// Positive output node.
        p: String,
        /// Negative output node.
        n: String,
        /// Voltage source whose current controls the output.
        control: String,
        /// Transresistance in ohms.
        transresistance: f64,
    },
    /// A SPICE2 polynomial source: `Ename p n POLY(n) (c1+,c1-) ... p0 p1 ...` (also
    /// `G`), or `Fname p n POLY(n) V1 ... p0 p1 ...` (also `H`).
    Poly {
        /// Positive output node.
        p: String,
        /// Negative output node.
        n: String,
        /// Whether the polynomial sets the output voltage (`E`, `H`) or current.
        output: PolyOutput,
        /// What the polynomial is a function of.
        controls: PolyControls,
        /// The coefficients, in SPICE2's order.
        coefficients: Vec<f64>,
    },
    /// `Bname n+ n- V=formula` or `I=formula`, and `E`/`G` with `VALUE={formula}` or
    /// `TABLE {formula} = (x1,y1) ...`.
    Behavioral {
        /// Positive output node.
        p: String,
        /// Negative output node.
        n: String,
        /// Whether the formula sets the voltage (`B V=`, `E`) or the current (`B I=`,
        /// `G`).
        output: PolyOutput,
        /// The formula, folded: its parameters are numbers, and the nodes and devices it
        /// reads have their names in the flat circuit.
        formula: simf_expr::Expr,
    },
    /// `Annn n1 ... n8 model [name=value ...]`: one of LTspice's digital parts.
    Digital(DigitalSpec),
    /// A microcontroller of a component file (`[[mcu]]`), with its program.
    Mcu(Box<McuSpec>),
    /// A chip with logic of its own: only component files (`[[chip]]`) make these.
    Chip(Box<ChipSpec>),
    /// A switch of a component, closed while a formula of state variables is true
    /// (above 0.5).
    StateSwitch {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// When it is closed: a formula of state variables (names in the flat circuit).
        closed: simf_expr::Expr,
        /// Ohms when closed.
        ron: f64,
        /// Ohms when open.
        roff: f64,
    },
}

/// An AVR chip in its package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvrPart {
    /// An ATmega328P in the 28-pin PDIP, as on an Arduino Uno.
    Atmega328p,
    /// An ATmega328P in the 32-pin TQFP, with ADC6 and ADC7, as on an Arduino Nano.
    Atmega328pTqfp,
    /// An ATmega2560 in the 100-pin TQFP, as on an Arduino Mega 2560.
    Atmega2560,
}

/// A chip with logic of its own (`simf-parts`), checked when the netlist is read.
#[derive(Debug, Clone, PartialEq)]
pub struct ChipSpec {
    /// Which.
    pub model: ChipModel,
    /// Its nodes, in the order of the model's pins.
    pub nodes: Vec<String>,
}

/// The chips with logic of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipModel {
    /// Eight pins on an I2C bus.
    Pcf8574 {
        /// Its address with A2 to A0 low.
        base: u8,
    },
    /// The controller of a display of characters.
    Hd44780 {
        /// The characters of a row.
        columns: usize,
        /// The rows.
        rows: usize,
    },
    /// The controller of a display of dots, on an I2C bus.
    Ssd1306 {
        /// Its address.
        address: u8,
    },
    /// Lights of any colour, in a chain.
    Ws2812 {
        /// How many.
        count: usize,
    },
    /// Humidity and temperature on one line.
    Dht(simf_parts::DhtKind),
    /// A thermometer on a 1-Wire bus.
    Ds18b20 {
        /// Its serial number, or 0 for one made from its name.
        serial: u64,
    },
    /// A clock.
    Ds1307,
    /// A clock with alarms and a thermometer.
    Ds3231,
    /// Pressure and temperature, and humidity.
    Bosch(simf_parts::BoschKind),
    /// Acceleration and rotation.
    Mpu6050,
    /// A converter for a load cell.
    Hx711 {
        /// Its readings a second.
        rate: u32,
    },
    /// A meter of current and power.
    Ina219 {
        /// Its address.
        address: u8,
    },
    /// A driver of 64 lights.
    Max7219,
    /// A driver of digits of seven segments.
    Tm1637 {
        /// How many digits.
        digits: usize,
    },
    /// An infrared receiver and its remote.
    NecRemote {
        /// The address that the remote sends.
        address: u8,
    },
}

/// A microcontroller: its model and what the model needs, checked when the netlist is
/// read.
#[derive(Debug, Clone, PartialEq)]
pub enum McuSpec {
    /// An AVR chip (`simf_avr::AvrChip`).
    Avr {
        /// Which.
        part: AvrPart,
        /// Its program.
        firmware: Firmware,
        /// Its clock and fuses.
        config: simf_avr::Config,
        /// The EEPROM's contents read from the file `eeprom` names
        /// (as many bytes as the chip's has), or `None`: erased.
        eeprom: Option<Arc<[u8]>>,
        /// The node of VCC.
        vcc: String,
        /// The node of AVCC, which supplies the ADC and the pins beside it.
        avcc: String,
        /// The node of AREF, the ADC's external reference (the ground's when the
        /// component does not connect it).
        aref: String,
        /// The node of GND, its ground.
        ground: String,
        /// The node of each I/O pin, in the order of the package's pins, then RESET's
        /// when it is a pin of its own.
        pins: Vec<String>,
        /// The node of each pin that is only an input of the ADC.
        analog: Vec<String>,
    },
    /// An ESP32-C3 (`simf_esp32c3::Esp32c3`), started as a board starts it: after the
    /// ROM and ESP-IDF's second-stage bootloader.
    Esp32c3 {
        /// Its program.
        firmware: Esp32c3Firmware,
        /// What is around it: a USB host or none, its MAC address.
        options: simf_esp32c3::Options,
        /// Its MAC address, as `mac=` gives it; without one, SimF gives each chip its own.
        mac: Option<[u8; 6]>,
        /// The node of each GPIO, GPIO0 to GPIO21.
        gpio: Vec<String>,
        /// The node of EN (CHIP_EN).
        en: String,
        /// The node of VDD, its supply pins tied together.
        vdd: String,
        /// The node of GND, its ground.
        ground: String,
    },
    /// An ESP32 (`simf_esp32::Esp32`), started as a board starts it: after the ROM and
    /// ESP-IDF's second-stage bootloader.
    Esp32 {
        /// Its program.
        firmware: Esp32Firmware,
        /// Its MAC address, as `mac=` gives it; without one, SimF gives each chip its own.
        mac: Option<[u8; 6]>,
        /// The node of each GPIO, in the order of `simf_esp32::PADS`.
        gpio: Vec<String>,
        /// The node of EN (CHIP_PU).
        en: String,
        /// The node of VDD, its supply pins tied together.
        vdd: String,
        /// The node of GND, its ground.
        ground: String,
    },
}

/// An ESP32's program: a file with the whole flash, or an Arduino sketch compiled.
#[derive(Clone)]
pub struct Esp32Firmware {
    path: std::path::PathBuf,
    program: Arc<simf_esp32::Firmware>,
    build: Option<Arc<simf_mcu::arduino::Build>>,
}

impl Esp32Firmware {
    /// `program`, from `path`: a flash image, or the source code that `build` compiled.
    pub(crate) fn new(
        path: std::path::PathBuf,
        program: Arc<simf_esp32::Firmware>,
        build: Option<Arc<simf_mcu::arduino::Build>>,
    ) -> Self {
        Self {
            path,
            program,
            build,
        }
    }

    /// The file the firmware names: its flash image, or its source code.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The program.
    pub fn program(&self) -> &simf_esp32::Firmware {
        &self.program
    }

    /// How it was compiled, if from source code.
    pub fn build(&self) -> Option<&simf_mcu::arduino::Build> {
        self.build.as_deref()
    }
}

impl PartialEq for Esp32Firmware {
    /// The same file, compiled in the same way: read again, it holds what it held.
    fn eq(&self, other: &Self) -> bool {
        (&self.path, &self.build) == (&other.path, &other.build)
    }
}

impl std::fmt::Debug for Esp32Firmware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Esp32Firmware").field(&self.path).finish()
    }
}

impl McuSpec {
    /// The source code its program was compiled from with arduino-cli, and how, if it was.
    pub fn compiled(&self) -> Option<(&std::path::Path, &simf_mcu::arduino::Build)> {
        match self {
            McuSpec::Avr { firmware, .. } => Some((firmware.path(), firmware.build()?)),
            McuSpec::Esp32 { firmware, .. } => Some((firmware.path(), firmware.build()?)),
            McuSpec::Esp32c3 { firmware, .. } => Some((firmware.path(), firmware.build()?)),
        }
    }
}

/// An ESP32-C3's program: an ELF file, a program of a Cargo project that cargo built, a
/// file with the whole flash, or an Arduino sketch compiled.
#[derive(Clone)]
pub struct Esp32c3Firmware {
    path: std::path::PathBuf,
    bin: Option<String>,
    elf: std::path::PathBuf,
    program: Arc<simf_esp32c3::Firmware>,
    build: Option<Arc<simf_mcu::arduino::Build>>,
}

impl Esp32c3Firmware {
    /// The program `program`, read from `elf`; `path` is what the netlist names (the ELF,
    /// the Cargo project's folder, the flash image or the sketch), `bin` the project's
    /// program, if cargo built it, and `build` how the sketch was compiled.
    pub(crate) fn new(
        path: std::path::PathBuf,
        bin: Option<String>,
        elf: std::path::PathBuf,
        program: Arc<simf_esp32c3::Firmware>,
        build: Option<Arc<simf_mcu::arduino::Build>>,
    ) -> Self {
        Self {
            path,
            bin,
            elf,
            program,
            build,
        }
    }

    /// What the netlist names: the ELF file, the Cargo project's folder, the flash image or
    /// the sketch.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The Cargo project's program (its bin target), if cargo built it.
    pub fn bin(&self) -> Option<&str> {
        self.bin.as_deref()
    }

    /// The ELF file the program was read from.
    pub fn elf(&self) -> &std::path::Path {
        &self.elf
    }

    /// The program.
    pub fn program(&self) -> &simf_esp32c3::Firmware {
        &self.program
    }

    /// How it was compiled, if from an Arduino sketch.
    pub fn build(&self) -> Option<&simf_mcu::arduino::Build> {
        self.build.as_deref()
    }
}

impl PartialEq for Esp32c3Firmware {
    /// The same files: a file read again holds what it held.
    fn eq(&self, other: &Self) -> bool {
        (&self.path, &self.bin, &self.elf, &self.build)
            == (&other.path, &other.bin, &other.elf, &other.build)
    }
}

impl std::fmt::Debug for Esp32c3Firmware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Esp32c3Firmware")
            .field("path", &self.path)
            .field("bin", &self.bin)
            .field("elf", &self.elf)
            .finish_non_exhaustive()
    }
}

/// A program: read from its `.hex` file, or compiled from its source code.
#[derive(Clone, PartialEq)]
pub struct Firmware {
    path: std::path::PathBuf,
    program: Arc<simf_avr::Program>,
    build: Option<Arc<simf_mcu::arduino::Build>>,
}

impl Firmware {
    /// The program read from `path`.
    pub fn new(path: std::path::PathBuf, program: simf_avr::Program) -> Self {
        Self::shared(path, Arc::new(program), None)
    }

    /// `program`, from `path`: a `.hex` file, or the source code that `build` compiled.
    pub(crate) fn shared(
        path: std::path::PathBuf,
        program: Arc<simf_avr::Program>,
        build: Option<Arc<simf_mcu::arduino::Build>>,
    ) -> Self {
        Self {
            path,
            program,
            build,
        }
    }

    /// The file the firmware names: its `.hex` file, or its source code (a sketch
    /// folder, a `.ino`, `.cpp` or `.c` file).
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The flash image.
    pub fn program(&self) -> &simf_avr::Program {
        &self.program
    }

    /// How it was compiled, if from source code: the `.hex` arduino-cli wrote, the board,
    /// the versions.
    pub fn build(&self) -> Option<&simf_mcu::arduino::Build> {
        self.build.as_deref()
    }
}

impl std::fmt::Debug for Firmware {
    /// Its file: the flash image is 32 KB.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Firmware").field(&self.path).finish()
    }
}

/// What a digital part does: the models of LTspice's `A` devices that SimF reads, and
/// those that only component files make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigitalModel {
    /// `BUF`: its input; through pin 6, an inverter.
    Buf,
    /// `AND`; through pin 6, a NAND.
    And,
    /// `OR`; through pin 6, a NOR.
    Or,
    /// `XOR`: high when exactly one input is; through pin 6, an XNOR.
    Xor,
    /// `SCHMITT`: a buffer with hysteresis; through pin 6, inverting.
    Schmitt,
    /// `DFLOP`: a D flip-flop.
    DFlop,
    /// `SRFLOP`: a set-reset flip-flop.
    SrFlop,
    /// A tri-state buffer (component files only): inputs data and enable.
    Tristate,
    /// A truth table (component files' `[[expression]]`).
    Table(simf_digital::TruthTable),
}

impl DigitalModel {
    /// The model's name in a netlist, or its kind in a component file.
    pub fn name(self) -> &'static str {
        match self {
            DigitalModel::Buf => "BUF",
            DigitalModel::And => "AND",
            DigitalModel::Or => "OR",
            DigitalModel::Xor => "XOR",
            DigitalModel::Schmitt => "SCHMITT",
            DigitalModel::DFlop => "DFLOP",
            DigitalModel::SrFlop => "SRFLOP",
            DigitalModel::Tristate => "tristate",
            DigitalModel::Table(_) => "expression",
        }
    }
}

/// A digital part, as an `A` line gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct DigitalSpec {
    /// What it does.
    pub model: DigitalModel,
    /// The node of each input slot, `None` for an unused one: pins 1 to 5 for a gate,
    /// pin 1 for `SCHMITT`, D, CLK, PRE and CLR (pins 1, 3, 4, 5) for `DFLOP`, S and R
    /// (pins 1, 2) for `SRFLOP`.
    pub inputs: Vec<Option<String>>,
    /// The node of the output Q (pin 7), if it is used.
    pub q: Option<String>,
    /// The node of the complementary output /Q (pin 6), if it is used.
    pub q_bar: Option<String>,
    /// The common terminal (pin 8), which levels and thresholds are relative to.
    pub com: String,
    /// The instance parameters.
    pub params: DigitalParams,
    /// For a digital part of a component file: the supply it follows. Its levels are
    /// then 0 and 1, fractions of the supply, and `params` gives only `start_high`.
    pub supply: Option<Box<DigitalSupply>>,
}

/// The supply that a digital part of a component file follows (its `[logic]` table),
/// and what follows from it.
///
/// Its outputs switch between `com` and the supply through `rlow` and `rhigh`; its
/// thresholds are fractions of the supply's voltage, `V(node) - V(com)`. Thresholds,
/// timing and output resistances are formulas of that voltage, whose only inputs are the
/// voltages of `node` and `com`.
#[derive(Debug, Clone, PartialEq)]
pub struct DigitalSupply {
    /// The supply node.
    pub node: String,
    /// The input threshold, the middle of the hysteresis, as a fraction of the supply.
    pub threshold: simf_expr::Expr,
    /// The width of the hysteresis, as a fraction of the supply: an input reads high from
    /// `threshold + hysteresis/2` up and low from `threshold - hysteresis/2` down.
    pub hysteresis: simf_expr::Expr,
    /// The propagation delay, from an input crossing its threshold to the output crossing
    /// the middle of its swing.
    pub tpd: simf_expr::Expr,
    /// The transition time, from 10 % to 90 % of the swing.
    pub tt: simf_expr::Expr,
    /// The enable time of a tri-state output: from the enable crossing its threshold to
    /// the output turning on, at the middle of its swing.
    pub ten: simf_expr::Expr,
    /// The disable time of a tri-state output: from the enable crossing its threshold to
    /// the output letting go.
    pub tdis: simf_expr::Expr,
    /// The output resistance when high.
    pub rhigh: simf_expr::Expr,
    /// The output resistance when low.
    pub rlow: simf_expr::Expr,
}

impl DigitalSupply {
    /// The value of `formula`, one of this part's, at a supply voltage `vs`.
    pub fn at(&self, formula: &simf_expr::Expr, vs: f64) -> f64 {
        formula.value(&mut |input| match input {
            simf_expr::Input::Voltage(node) if node.eq_ignore_ascii_case(&self.node) => vs,
            _ => 0.0,
        })
    }
}

/// The instance parameters of a digital part, with LTspice's defaults where it does not
/// give them.
#[derive(Debug, Clone, PartialEq)]
pub struct DigitalParams {
    /// `Vhigh`: the high level (1 V).
    pub vhigh: f64,
    /// `Vlow`: the low level (0 V).
    pub vlow: f64,
    /// `Ref`: the input threshold; (Vhigh+Vlow)/2 if not given.
    pub reference: Option<f64>,
    /// `Vt`: a Schmitt trigger's center threshold; (Vhigh+Vlow)/2 if not given.
    pub vt: Option<f64>,
    /// `Vh`: a Schmitt trigger's half hysteresis, its trip points being Vt ± Vh; 2.5 %
    /// of Vhigh−Vlow if not given.
    pub vh: Option<f64>,
    /// `Trise`: the rise time (0).
    pub trise: f64,
    /// `Tfall`: the fall time; Trise if not given.
    pub tfall: Option<f64>,
    /// `Tau`: the output level's RC time constant (0: none).
    pub tau: f64,
    /// `Cout`: a capacitance from the output to the common (0).
    pub cout: f64,
    /// `Rout`: the output resistance (1 Ω).
    pub rout: f64,
    /// `Rhigh`: the output resistance when high; Rout if not given.
    pub rhigh: Option<f64>,
    /// `Rlow`: the output resistance when low; Rout if not given.
    pub rlow: Option<f64>,
    /// `Td`: the propagation delay (0).
    pub td: f64,
    /// `ic=1` (SimF's own): a flip-flop starts with Q high.
    pub start_high: bool,
}

impl Default for DigitalParams {
    fn default() -> Self {
        Self {
            vhigh: 1.0,
            vlow: 0.0,
            reference: None,
            vt: None,
            vh: None,
            trise: 0.0,
            tfall: None,
            tau: 0.0,
            cout: 0.0,
            rout: 1.0,
            rhigh: None,
            rlow: None,
            td: 0.0,
            start_high: false,
        }
    }
}

/// What a controlled source produces, whether a polynomial or a formula gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolyOutput {
    /// A voltage between its nodes (`E`, `H`).
    Voltage,
    /// A current through it (`G`, `F`).
    Current,
}

/// The variables of a polynomial source.
#[derive(Debug, Clone, PartialEq)]
pub enum PolyControls {
    /// Voltages between pairs of nodes (`E`, `G`).
    Voltages(Vec<(String, String)>),
    /// Currents through voltage sources (`F`, `H`).
    Currents(Vec<String>),
}

impl PolyControls {
    /// How many variables the polynomial has.
    pub fn len(&self) -> usize {
        match self {
            Self::Voltages(pairs) => pairs.len(),
            Self::Currents(sources) => sources.len(),
        }
    }

    /// Whether there are no variables.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An analysis command and the line it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// Line number (1-based).
    pub line: usize,
    /// The analysis to run.
    pub command: AnalysisCommand,
}

/// The supported analysis commands.
#[derive(Debug, Clone, PartialEq)]
pub enum AnalysisCommand {
    /// `.op`
    Op,
    /// `.dc SRC start stop step`
    Dc(DcSweep),
    /// `.tran [tstep] tstop [tstart [tmax]] [uic]`
    Tran(Transient),
    /// `.ac dec|oct|lin N fstart fstop` or `.ac list f1 f2 ...`
    Ac(FrequencySweep),
    /// `.noise OUTPUT SRC` and the frequencies as in `.ac`
    Noise(Noise),
    /// `.tf OUTPUT SRC`
    Tf(TransferFunction),
}

/// The value of an independent source as written: an optional DC value, an optional
/// waveform and an optional AC stimulus.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourceSpec {
    /// The DC value (`value` or `DC value`), if given.
    pub dc: Option<f64>,
    /// The waveform, if given.
    pub waveform: Option<WaveformSpec>,
    /// The stimulus of an AC analysis (`AC magnitude [phase]`), if given: the
    /// magnitude, and the phase in degrees.
    pub ac: Option<(f64, f64)>,
    /// For a `uart()` waveform (a PWL), its serial line (see [`Netlist::uart`]).
    pub uart: Option<Uart>,
}

impl SourceSpec {
    /// A source with only a DC value.
    pub fn dc(value: f64) -> Self {
        Self {
            dc: Some(value),
            ..Self::default()
        }
    }
}

/// A waveform with its values exactly as written. Values left out (or written as 0
/// where SPICE3 treats 0 as "not given") get SPICE3's defaults when the circuit is
/// built, because those defaults depend on the `.tran` line.
#[derive(Debug, Clone, PartialEq)]
pub enum WaveformSpec {
    /// `PULSE(V1 V2 [TD [TR [TF [PW [PER [Ncycles]]]]]])`
    Pulse(Vec<f64>),
    /// `SIN(VO VA [FREQ [TD [THETA [PHASE [Ncycles]]]]])`
    Sine(Vec<f64>),
    /// `EXP(V1 V2 [TD1 [TAU1 [TD2 [TAU2]]]])`
    Exponential(Vec<f64>),
    /// `PWL(t1 v1 t2 v2 ...)`
    PiecewiseLinear(Vec<(f64, f64)>),
    /// A function generator's output, from a component's `[[generator]]` (no netlist
    /// line writes one): every value explicit.
    Function(FunctionSettings),
}
