//! A chip in a circuit: its pins read watches and drive a supplied driver, with the delays
//! and strengths of its datasheet.

use simf_core::elements::DigitalDriver;
use simf_core::{
    AcSolution, Characters, Complex64, DriverOutput, NodeId, Screen, Segment, Settling, SimError,
    Solution, Subsystem, Watch,
};

use crate::font;
use crate::hd44780::{Hd44780, is_lit, next_blink};
use crate::pcf8574::Pcf8574;

/// The conductance of a pin that drives nothing, 1 TΩ.
const FLOATING: f64 = 1e-12;
/// An input's capacitance (an assumption: neither sheet gives a typical one). It also makes
/// a run take short steps where the pin's level jumps.
const PIN_FARADS: f64 = 10e-12;
/// How long a display's text must stay for the run's events to tell it.
const SETTLED: f64 = 5e-3;
/// The glass is slow: it follows the mean of its voltage with this time constant, so a PWM on
/// VO dims it (an assumption: the controller's sheet leaves the glass out).
const GLASS: f64 = 50e-3;

/// Where a PCF8574 is in a circuit.
#[derive(Debug, Clone)]
pub struct Pcf8574Nodes {
    /// The supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The bus's clock.
    pub scl: NodeId,
    /// The bus's data.
    pub sda: NodeId,
    /// A0 to A2.
    pub address: [NodeId; 3],
    /// P0 to P7.
    pub port: [NodeId; 8],
}

/// Where an HD44780 is in a circuit.
#[derive(Debug, Clone)]
pub struct Hd44780Nodes {
    /// The supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The contrast: the display's supply is from `vdd` to here.
    pub vo: NodeId,
    /// Enable.
    pub e: NodeId,
    /// High for data, low for instructions.
    pub rs: NodeId,
    /// High to read.
    pub rw: NodeId,
    /// DB0 to DB7.
    pub db: [NodeId; 8],
}

/// What a pin drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drive {
    Off,
    Low,
    High,
    /// A PCF8574's current source.
    Weak,
}

#[derive(Debug, Clone)]
struct Display {
    lcd: Hd44780,
    columns: usize,
    rows: usize,
    /// What the window was last told, and whether the characters blinked then.
    told: Option<Characters>,
    lit: bool,
    /// How dark its dots are, and what makes them so.
    contrast: f64,
    glass: Glass,
    codes: Vec<u8>,
    /// When `codes` changed, until the run's events tell them.
    changed: Option<f64>,
    lost: bool,
}

/// The voltage on the glass, from VO to VDD.
#[derive(Debug, Clone, Default)]
struct Glass {
    /// At the last solution.
    now: f64,
    /// At the last time point: when, the voltage, and its mean.
    last: Option<(f64, f64, f64)>,
}

impl Glass {
    /// Its mean at `time`, where the voltage is `now`; it is taken as a straight line since
    /// the last time point.
    fn follow(&mut self, time: f64) -> f64 {
        let v = self.now;
        let mean = match self.last {
            Some((t, _, mean)) if time <= t => mean,
            Some((t, from, mean)) => {
                let lag = (v - from) / (time - t) * GLASS;
                v - lag + (mean - from + lag) * (-(time - t) / GLASS).exp()
            }
            None => v,
        };
        self.last = Some((time, v, mean));
        mean
    }
}

#[derive(Debug, Clone)]
enum Logic {
    Port(Pcf8574),
    Display(Box<Display>),
}

/// The inputs, in the order of the watches: the supply first, then these.
mod input {
    pub(super) const POWER: usize = 0;
    // The PCF8574's. The clock comes before the data, so that when both fall at once it is
    // no start.
    pub(super) const SCL: usize = 1;
    pub(super) const SDA: usize = 2;
    pub(super) const ADDRESS: usize = 3;
    pub(super) const PORT: usize = 6;
    // The HD44780's. E comes first: what changes as it falls is taken as it was.
    pub(super) const E: usize = 1;
    pub(super) const RS: usize = 2;
    pub(super) const RW: usize = 3;
    pub(super) const DB: usize = 4;
}

/// A chip of [`crate`] in a circuit, as a [`Subsystem`].
#[derive(Debug)]
pub struct ChipSystem {
    name: String,
    gnd: NodeId,
    vdd: NodeId,
    outputs: Vec<NodeId>,
    driver: Vec<DriverOutput>,
    watches: Vec<Watch>,
    supplies: Vec<(NodeId, NodeId)>,
    pristine: Logic,
    logic: Logic,
    levels: Vec<bool>,
    /// What each output drives, once every change is made.
    drives: Vec<Drive>,
    /// The changes to come, in time order: when, which output, what.
    pending: Vec<(f64, usize, Drive)>,
    changes: Vec<(usize, Segment)>,
    warnings: Vec<String>,
    events: Vec<(f64, String)>,
    screens: Vec<(f64, Screen)>,
    /// The last time point.
    now: f64,
}

impl ChipSystem {
    /// A PCF8574 named `name`, whose address is `base` with A2 to A0 low.
    pub fn pcf8574(name: impl Into<String>, nodes: &Pcf8574Nodes, base: u8) -> Self {
        // SCPS068K: VIH 0.7 and VIL 0.3 of the supply (5.3); VPORR 1.3 V and VPORF 1.14 V,
        // the middle of their ranges (Table 8-1).
        let input = |p| Watch {
            p,
            n: nodes.gnd,
            supply: Some(nodes.vdd),
            rising: 0.7,
            falling: 0.3,
        };
        let mut watches = vec![power(nodes.vdd, nodes.gnd, 1.3, 1.14)];
        watches.extend([nodes.scl, nodes.sda].map(input));
        watches.extend(nodes.address.map(input));
        watches.extend(nodes.port.map(input));
        let mut outputs = vec![nodes.sda];
        outputs.extend(nodes.port);
        let supplies = Vec::new();
        let logic = Logic::Port(Pcf8574::new(base));
        Self::new(
            name.into(),
            (nodes.vdd, nodes.gnd),
            outputs,
            watches,
            supplies,
            logic,
        )
    }

    /// An HD44780 named `name`, with a display of `columns` by `rows` characters.
    pub fn hd44780(
        name: impl Into<String>,
        nodes: &Hd44780Nodes,
        columns: usize,
        rows: usize,
    ) -> Self {
        // ADE-207-272(Z), pp. 48 and 51: high from 2.2 V and low to 0.6 V at 5 V. Between
        // them the sheet promises nothing: here it switches about 1.4 V. It works from 2.7 V.
        let input = |p| Watch {
            p,
            n: nodes.gnd,
            supply: None,
            rising: 1.6,
            falling: 1.2,
        };
        let mut watches = vec![power(nodes.vdd, nodes.gnd, 2.7, 2.5)];
        watches.extend([nodes.e, nodes.rs, nodes.rw].map(input));
        watches.extend(nodes.db.map(input));
        let logic = Logic::Display(Box::new(Display {
            lcd: Hd44780::default(),
            columns,
            rows,
            told: None,
            lit: false,
            contrast: 0.0,
            glass: Glass::default(),
            codes: vec![b' '; columns * rows],
            changed: None,
            lost: false,
        }));
        let outputs = nodes.db.to_vec();
        let supplies = vec![(nodes.vdd, nodes.vo)];
        Self::new(
            name.into(),
            (nodes.vdd, nodes.gnd),
            outputs,
            watches,
            supplies,
            logic,
        )
    }

    fn new(
        name: String,
        (vdd, gnd): (NodeId, NodeId),
        outputs: Vec<NodeId>,
        watches: Vec<Watch>,
        supplies: Vec<(NodeId, NodeId)>,
        logic: Logic,
    ) -> Self {
        let driver = (0..outputs.len())
            .map(|output| DriverOutput {
                device: name.clone(),
                output,
            })
            .collect();
        Self {
            gnd,
            vdd,
            driver,
            levels: vec![false; watches.len()],
            drives: vec![Drive::Off; outputs.len()],
            outputs,
            watches,
            supplies,
            pristine: logic.clone(),
            logic,
            pending: Vec::new(),
            changes: Vec::new(),
            warnings: Vec::new(),
            events: Vec::new(),
            screens: Vec::new(),
            now: 0.0,
            name,
        }
    }

    /// The driver of its pins, to add to the circuit with it.
    pub fn device(&self) -> Result<DigitalDriver, SimError> {
        let mut device = DigitalDriver::new(self.name.clone(), self.gnd).supplied_by(self.vdd);
        for &node in &self.outputs {
            device.add_output(node, PIN_FARADS)?;
        }
        Ok(device)
    }

    fn powered(&self) -> bool {
        self.levels[input::POWER]
    }

    /// The levels of eight inputs from `first`, the first in bit 0.
    fn byte(&self, first: usize) -> u8 {
        (0..8).fold(0, |byte, k| byte | u8::from(self.levels[first + k]) << k)
    }

    /// The strength of a pin that drives `drive`.
    fn segment(&self, drive: Drive, start: f64) -> Segment {
        let ohms = match (&self.logic, drive) {
            (_, Drive::Off) => 1.0 / FLOATING,
            // SCPS068K 5.5: SDA 3 mA at 0.4 V, but a port's pin 25 mA at 1 V (typical), so
            // the port's 40 Ω stands for both; high, 1 mA (typical) with the pin at 0 V, and
            // the 100 µA of Fig. 7-2 once SCL has fallen, both at 5 V.
            (Logic::Port(_), Drive::Low) => 40.0,
            (Logic::Port(_), Drive::High) => 4.5e3,
            (Logic::Port(_), Drive::Weak) => 50e3,
            // p. 48: at most 0.4 V at 1.2 mA, and at least 2.4 V at 0.205 mA.
            (Logic::Display(_), Drive::Low) => 330.0,
            (Logic::Display(_), _) => 12e3,
        };
        let level = match drive {
            Drive::Off | Drive::Low => 0.0,
            Drive::High | Drive::Weak => 1.0,
        };
        Segment {
            start,
            from: level,
            to: level,
            duration: 0.0,
            tau: 0.0,
            conductance: 1.0 / ohms,
        }
    }

    /// What its pins should drive now.
    fn wanted(&self) -> Vec<Drive> {
        let mut wanted = vec![Drive::Off; self.outputs.len()];
        if !self.powered() {
            return wanted;
        }
        if let Logic::Port(chip) = &self.logic {
            if chip.pulls_sda() {
                wanted[0] = Drive::Low;
            }
            for (k, drive) in wanted[1..].iter_mut().enumerate() {
                *drive = match (chip.port() >> k & 1, chip.strong() >> k & 1) {
                    (0, _) => Drive::Low,
                    (_, 0) => Drive::Weak,
                    _ => Drive::High,
                };
            }
        }
        wanted
    }

    /// Schedules what changes from what its pins drive (or will) to `wanted`.
    fn schedule(&mut self, wanted: &[Drive], time: f64) {
        for (output, &drive) in wanted.iter().enumerate() {
            if self.drives[output] == drive {
                continue;
            }
            // SCPS068K: SDA is valid at most 3.4 µs after SCL falls, and the port 4 µs after
            // it rises (no typical values): 0.5 and 1 µs here. ADE-207-272(Z): data 160 ns
            // at most after E rises, and held 5 ns at least after it falls.
            let delay = match (&self.logic, drive) {
                (Logic::Port(_), _) if output == 0 => 0.5e-6,
                (Logic::Port(_), Drive::Weak) => 0.0,
                (Logic::Port(_), _) => 1e-6,
                (Logic::Display(_), Drive::Off) => 10e-9,
                (Logic::Display(_), _) => 100e-9,
            };
            self.drives[output] = drive;
            self.pending.retain(|&(_, k, _)| k != output);
            self.pending.push((time + delay, output, drive));
        }
        self.pending.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    fn supply_changed(&mut self, on: bool, time: f64) {
        match &mut self.logic {
            Logic::Port(chip) => {
                chip.set_bus(self.levels[input::SDA], self.levels[input::SCL]);
                chip.power_on();
            }
            Logic::Display(display) => {
                display.lcd = Hd44780::default();
                if on {
                    display.lcd.power_on(time);
                }
            }
        }
        // Its pins change as the supply crosses, with no delay.
        let wanted = self.wanted();
        self.pending.clear();
        for (output, &drive) in wanted.iter().enumerate() {
            self.pending.push((time, output, drive));
        }
        self.drives = wanted;
        self.refresh(time);
    }

    /// E, RS or RW changed.
    fn bus_changed(&mut self, which: usize, high: bool, time: f64) {
        let (rs, rw, e) = (
            self.levels[input::RS],
            self.levels[input::RW],
            self.levels[input::E],
        );
        let db = self.byte(input::DB);
        let mut wanted = vec![Drive::Off; self.outputs.len()];
        let Logic::Display(display) = &mut self.logic else {
            return;
        };
        let mut done = Ok(());
        if which == input::E && !high {
            done = if rw {
                display.lcd.read_ends(rs, time)
            } else {
                display.lcd.write(rs, db, time)
            };
        }
        if e && rw {
            let first = if display.lcd.takes_eight_bits() { 0 } else { 4 };
            let byte = display.lcd.read(rs, time);
            for (k, drive) in wanted.iter_mut().enumerate().skip(first) {
                *drive = if byte >> k & 1 == 1 {
                    Drive::High
                } else {
                    Drive::Low
                };
            }
        }
        if done.is_err() && !display.lost {
            display.lost = true;
            self.warnings.push(format!(
                "{}: at {:.6} s an instruction or a character came while the display was busy, \
                 and was lost: clearing it takes 1.52 ms, anything else 37 µs, and starting 10 ms \
                 after its supply comes up",
                self.name, time
            ));
        }
        self.schedule(&wanted, time);
        self.refresh(time);
    }

    /// Tells the window and the run's events what the display shows, if it changed.
    fn refresh(&mut self, time: f64) {
        let powered = self.powered();
        let Logic::Display(display) = &mut self.logic else {
            return;
        };
        let (columns, rows) = (display.columns, display.rows);
        display.lit = is_lit(time);
        let screen = Characters {
            columns,
            rows,
            cells: display.lcd.dots(columns, rows, time),
            contrast: if powered { display.contrast } else { 0.0 },
        };
        if display.told.as_ref() != Some(&screen) {
            self.screens
                .push((time, Screen::Characters(screen.clone())));
            display.told = Some(screen);
        }
        let codes = display.lcd.codes(columns, rows);
        if codes != display.codes {
            display.codes = codes;
            display.changed = Some(time);
        }
    }

    /// Puts it at what its inputs read, with no edge, long after its supply came up (if it
    /// is up).
    fn restart(&mut self, inputs: &[bool]) {
        self.levels.copy_from_slice(inputs);
        self.logic = self.pristine.clone();
        self.pending.clear();
        self.changes.clear();
        self.warnings.clear();
        self.events.clear();
        self.screens.clear();
        self.now = 0.0;
        if let Logic::Port(chip) = &mut self.logic {
            chip.set_bus(inputs[input::SDA], inputs[input::SCL]);
        }
        self.drives = self.wanted();
        for output in 0..self.drives.len() {
            let segment = self.segment(self.drives[output], 0.0);
            self.changes.push((output, segment));
        }
    }
}

/// The watch of a supply.
fn power(vdd: NodeId, gnd: NodeId, rising: f64, falling: f64) -> Watch {
    Watch {
        p: vdd,
        n: gnd,
        supply: None,
        rising,
        falling,
    }
}

/// How dark the dots are with `volts` between VDD and VO, when they were `before`: in steps of
/// a sixteenth, 94 mV, that a ripple of 140 mV from top to bottom does not take back and forth.
/// The controller's sheet leaves this to the glass: these are an assumption, that a 5 V
/// display shows nothing below 2.5 V, and is at its best from 4 V.
fn contrast(volts: f64, before: f64) -> f64 {
    let steps = ((volts - 2.5) / 1.5).clamp(0.0, 1.0) * 16.0;
    if (steps - before * 16.0).abs() < 0.76 {
        before
    } else {
        steps.round() / 16.0
    }
}

impl Subsystem for ChipSystem {
    fn name(&self) -> &str {
        &self.name
    }

    fn watches(&self) -> &[Watch] {
        &self.watches
    }

    fn drivers(&self) -> &[DriverOutput] {
        &self.driver
    }

    fn signals(&self) -> &[String] {
        &[]
    }

    fn reset(&mut self) {
        self.restart(&vec![false; self.watches.len()]);
        self.changes.clear();
    }

    fn settle(&mut self, inputs: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        let before = self.drives.clone();
        self.restart(inputs);
        Ok(if before == self.drives {
            Vec::new()
        } else {
            vec![self.name.clone()]
        })
    }

    fn start(&mut self, inputs: &[bool]) -> Result<(), SimError> {
        self.restart(inputs);
        if self.powered()
            && let Logic::Display(display) = &mut self.logic
        {
            // Everything has just been switched on.
            display.lcd.power_on(0.0);
        }
        Ok(())
    }

    fn input_changed(&mut self, watch: usize, value: bool, time: f64) {
        self.levels[watch] = value;
        if watch == input::POWER {
            self.supply_changed(value, time);
            return;
        }
        if !self.powered() {
            return;
        }
        if let Logic::Display(_) = self.logic {
            if watch < input::DB {
                self.bus_changed(watch, value, time);
            }
            return;
        }
        let address = (0..3).fold(0, |a, k| a | u8::from(self.levels[input::ADDRESS + k]) << k);
        let pins = self.byte(input::PORT);
        if let Logic::Port(chip) = &mut self.logic {
            match watch {
                input::SCL => chip.scl(value, address, pins),
                input::SDA => chip.sda(value),
                _ => return,
            }
            let wanted = self.wanted();
            self.schedule(&wanted, time);
        }
    }

    fn time_resolution(&self) -> Option<f64> {
        // Finer than the shortest times of their buses: E's pulse is 230 ns at least, and
        // the PCF8574 takes no pulse below 70 ns.
        Some(match self.logic {
            Logic::Port(_) => 50e-9,
            Logic::Display(_) => 20e-9,
        })
    }

    fn next_event(&mut self) -> Option<f64> {
        self.pending.first().map(|p| p.0)
    }

    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }

    fn next_look(&mut self) -> Option<f64> {
        match &self.logic {
            Logic::Display(d) if d.lcd.is_blinking() => Some(next_blink(self.now)),
            _ => None,
        }
    }

    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        self.now = time;
        let due = self.pending.partition_point(|p| p.0 <= time);
        let due: Vec<_> = self.pending.drain(..due).collect();
        for (at, output, drive) in due {
            let segment = self.segment(drive, at);
            self.changes.push((output, segment));
        }
        if let Logic::Display(display) = &mut self.logic {
            let volts = display.glass.follow(time);
            display.contrast = contrast(volts, display.contrast);
        }
        if let Logic::Display(display) = &self.logic {
            let first = display.told.is_none();
            let blinked = display.lcd.is_blinking() && display.lit != is_lit(time);
            let dimmed = self.powered()
                && display
                    .told
                    .as_ref()
                    .is_some_and(|s| s.contrast != display.contrast);
            if first || blinked || dimmed {
                self.refresh(time);
            }
        }
        if let Logic::Display(display) = &mut self.logic
            && let Some(at) = display.changed
            && time - at >= SETTLED
        {
            display.changed = None;
            let rows: Vec<String> = display
                .codes
                .chunks(display.columns)
                .map(|row| {
                    let text: String = row.iter().map(|&c| font::text(c)).collect();
                    format!("\"{}\"", text.trim_end())
                })
                .collect();
            self.events
                .push((at, format!("{} shows {}", self.name, rows.join(" / "))));
        }
        Ok(false)
    }

    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        out.append(&mut self.changes);
    }

    fn take_warnings(&mut self, out: &mut Vec<String>) {
        out.append(&mut self.warnings);
    }

    fn take_events(&mut self, out: &mut Vec<(f64, String)>) {
        out.append(&mut self.events);
    }

    fn take_screens(&mut self, out: &mut Vec<(f64, Screen)>) {
        out.append(&mut self.screens);
    }

    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}

    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<Complex64>) {}

    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &self.supplies
    }

    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        if let (Logic::Display(display), Some(&volts)) = (&mut self.logic, values.first()) {
            display.glass.now = volts;
        }
        Vec::new()
    }
}
