//! The chip: its two cores, their bus, and time.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::sync::Arc;

use simf_mcu::{Change, Drive, Mcu, SerialEvent};
use simf_xtensa::{Config, Cpu, DecodeCache, Exit, FETCH_PROHIBITED};

use crate::error::Esp32Error;
use crate::firmware::{self, Firmware, LoadError, Part};
use crate::map;
use crate::memory::Paged;
use crate::peripherals::gpio::Gpio;
use crate::peripherals::{ANALOG, Peripherals};
use crate::rom;
use crate::soc::{FlashMap, Soc, Turns};

pub use simf_mcu::Ticks;

/// Ticks a second: one is a period of the 480 MHz PLL, so that 240, 160, 80, 40 and 1 MHz
/// are whole numbers of ticks.
pub const TICK_HZ: u64 = 480_000_000;

/// How far one busy core may run ahead of the other: what they do to each other through
/// memory is that late at most. (Their accesses to peripherals are in order.)
const AHEAD: Ticks = 2000;

/// The chip's pads, by their GPIO numbers: pin and input `k` of [`Mcu`] is `PADS[k]`.
pub const PADS: [usize; 34] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 21, 22, 23, 25, 26, 27,
    32, 33, 34, 35, 36, 37, 38, 39,
];
/// The pin and input of CHIP_PU, which boards call EN.
pub const EN: usize = PADS.len();
/// The input of VDD against the brown-out detector's level.
pub const VDD_INPUT: usize = EN + 1;

/// The names of its serial lines, as its events name them.
pub const SERIAL_LINES: [&str; 3] = ["UART0", "UART1", "UART2"];

/// What an event of a byte sent or received on one of [`SERIAL_LINES`] says; `None` for
/// any other event.
pub fn serial_event(words: &str) -> Option<SerialEvent<'_>> {
    SerialEvent::read(words, &SERIAL_LINES)
}

/// How long EN must be low to reset the chip (datasheet v5.3, Table 2-4's tRST).
const T_RST: Ticks = TICK_HZ / 20_000;

/// Why the chip starts, as RTC_CNTL_RESET_STATE tells it (TRM Table 7.1-1).
const POWER_ON: u8 = 1;
const BROWN_OUT: u8 = 15;
/// The resets a program makes, of the digital core and of a CPU: the RTC's registers, the
/// strapping pins' latches and the memories outlive them.
const BY_SOFTWARE: [u8; 2] = [3, 12];

/// How long after its reset the first core starts the chip again: an assumption, more than a
/// program takes to stall it.
const ROM_START: Ticks = TICK_HZ / 100_000;

/// The voltages of the pads the ADCs read, in [`ANALOG_PADS`]' order, at an instant.
type Source = Arc<dyn Fn(Ticks) -> [f64; 18] + Send + Sync>;

/// The pads the ADCs read, by GPIO number, in the order their voltages are given.
pub const ANALOG_PADS: [usize; 18] = ANALOG;

#[derive(Clone)]
enum Voltages {
    /// From the circuit: the sample given last, and when it is of.
    Circuit(Option<(Ticks, [f64; 18])>),
    Source(Source),
}

impl fmt::Debug for Voltages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Voltages::Circuit(s) => f.debug_tuple("Circuit").field(s).finish(),
            Voltages::Source(_) => f.write_str("Source"),
        }
    }
}

/// Whether the chip runs its program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    /// Held in reset by EN or VDD; the reason it restarts with.
    Held(u8),
    /// In its download mode, where the ROM waits for a program: nothing runs.
    Downloading,
}

/// An ESP32 running a program.
#[derive(Debug, Clone)]
pub struct Esp32 {
    /// Whether it has not run yet: its first levels then choose its boot mode.
    fresh: bool,
    pub(crate) cpus: [Cpu; 2],
    /// Each core's time.
    pub(crate) times: [Ticks; 2],
    /// Whether each runs (the second starts in reset), and waits for its turn to reach a
    /// peripheral.
    runs: [bool; 2],
    blocked: [bool; 2],
    pub(crate) soc: Soc,
    /// The second core has reset the first: from when that starts the chip again.
    pro_reset: Option<Ticks>,
    /// Ticks a CPU cycle.
    pub(crate) cycle: Ticks,
    pub(crate) firmware: Firmware,
    pub(crate) analog: HashMap<(u8, u8, u8), u8>,
    pub(crate) putc1: u32,
    pub(crate) console: usize,
    cache: DecodeCache,
    state: State,
    /// The circuit's inputs still to come, in time order.
    coming: VecDeque<(Ticks, usize, bool)>,
    /// EN's and VDD's levels, and since when EN is low enough to count for a reset.
    en: bool,
    vdd: bool,
    en_low: Option<Ticks>,
    volts: Voltages,
    /// What each pin drives, and its changes not taken yet.
    drives: [Drive; PADS.len()],
    changes: Vec<Change>,
}

/// PS as a C function's caller leaves it: windows on, user mode, after a CALL8.
const PS_C: u32 = 1 << 18 | 1 << 5 | 2 << 16;

const FLOATING: Drive = Drive::Input { pull_up: false };

impl Esp32 {
    /// A chip that runs `firmware`, as the bootloader leaves it, with EN and VDD up. Its
    /// ADCs read the circuit's voltages, unless [`set_analog_source`](Self::set_analog_source)
    /// gives others.
    pub fn new(firmware: &Firmware) -> Result<Self, LoadError> {
        let flash = Arc::clone(&firmware.flash);
        let (soc, cpus) = start(flash, POWER_ON, 1, None)?;
        let cycle = soc.peripherals.cpu_cycle();
        let mut chip = Esp32 {
            cpus,
            times: [0; 2],
            runs: [true, false],
            blocked: [false; 2],
            soc,
            pro_reset: None,
            cycle,
            firmware: firmware.clone(),
            analog: HashMap::new(),
            putc1: rom::UART_PUTC,
            console: 0,
            cache: DecodeCache::default(),
            state: State::Running,
            coming: VecDeque::new(),
            en: true,
            vdd: true,
            en_low: None,
            volts: Voltages::Circuit(None),
            drives: [FLOATING; PADS.len()],
            changes: Vec::new(),
            fresh: true,
        };
        for (function, radio) in [
            ("esp_wifi_start", "Wi-Fi"),
            ("esp_bt_controller_enable", "Bluetooth"),
        ] {
            if firmware.has(function) {
                chip.soc.peripherals.tell(format!(
                    "the program has Espressif's {radio} driver, and SimF does not model the \
                     ESP32's radio: the run stops where the program first uses it"
                ));
            }
        }
        chip.show(0);
        chip.changes.clear();
        Ok(chip)
    }

    /// On its own, the voltages the ADCs read at a tick, in [`ANALOG_PADS`]' order.
    pub fn set_analog_source(
        &mut self,
        source: impl Fn(Ticks) -> [f64; 18] + Send + Sync + 'static,
    ) {
        self.volts = Voltages::Source(Arc::new(source));
    }

    /// The program it runs.
    pub fn firmware(&self) -> &Firmware {
        &self.firmware
    }

    /// The time it has run to: every core and peripheral is there or later.
    fn time(&self) -> Ticks {
        if self.runs[1] {
            self.times[0].min(self.times[1])
        } else {
            self.times[0]
        }
    }

    /// A core, to look at.
    pub fn cpu(&self, core: usize) -> &Cpu {
        &self.cpus[core]
    }

    /// A byte of memory, as a debugger reads it.
    pub fn peek(&self, address: u32) -> Option<u8> {
        self.soc.peek(address)
    }

    /// The flash's contents, with what the program has written.
    pub fn flash(&self) -> &[u8] {
        &self.soc.flash
    }

    /// The bytes a UART has sent since the last call, each with its frame's start. (They are
    /// events too.)
    pub fn take_sent(&mut self, uart: usize) -> Vec<(Ticks, u8)> {
        std::mem::take(&mut self.soc.peripherals.uart[uart].sent)
    }

    /// The registers nothing models, with how often each was read or written.
    pub fn unknown(&self) -> &BTreeMap<(u32, bool), u32> {
        &self.soc.peripherals.unknown
    }

    /// Looks at what a register's write or an event changed for the cores and the pins.
    fn settle(&mut self, now: Ticks) {
        if !std::mem::take(&mut self.soc.peripherals.dirty) {
            return;
        }
        let app = self.soc.peripherals.app_cpu();
        // The ROM waits for an address; a program that runs may clear it.
        let start = app.runs && (self.runs[1] || app.boot != 0);
        if start && !self.runs[1] {
            let mut cpu = Cpu::new(Config::esp32(true), app.boot);
            cpu.set_ps(PS_C);
            cpu.set_a(1, 0x3ffe_7e00);
            caller(&mut self.soc, 0x3ffe_7e00);
            self.cpus[1] = cpu;
            self.times[1] = now;
            self.blocked[1] = false;
        }
        self.runs[1] = start;
        let lines = self.soc.peripherals.lines();
        for (cpu, lines) in self.cpus.iter_mut().zip(lines) {
            cpu.set_lines(lines);
        }
        self.cycle = self.soc.peripherals.cpu_cycle();
        self.report();
        self.show(now);
    }

    /// The bytes the UARTs sent and received, as events.
    fn report(&mut self) {
        let p = &mut self.soc.peripherals;
        for (k, name) in SERIAL_LINES.into_iter().enumerate() {
            let first = p.uart[k].sent.first().map(|s| s.0);
            if let Some(at) = first
                && let Some(framing) = p.uart[k].new_framing()
            {
                p.events.push((at, framing.event(name)));
            }
            for (at, byte) in std::mem::take(&mut p.uart[k].sent) {
                let text = format!("{name} sent {}", describe(byte));
                p.events.push((at, text));
            }
            for (at, byte) in std::mem::take(&mut p.uart[k].received) {
                let text = format!("{name} received {}", describe(byte));
                p.events.push((at, text));
            }
        }
    }

    /// The pins drive what they should from `now` on.
    fn show(&mut self, now: Ticks) {
        self.soc.set_now(now);
        let signals = self.soc.peripherals.signals();
        let held = matches!(self.state, State::Held(_));
        for (pin, &n) in PADS.iter().enumerate() {
            let drive = if held {
                Gpio::in_reset(n)
            } else {
                self.soc.peripherals.gpio.drive(n, &signals)
            };
            if drive != self.drives[pin] {
                self.drives[pin] = drive;
                self.changes.push(Change {
                    ticks: now,
                    pin,
                    drive,
                });
            }
        }
    }

    /// Holds the chip in reset from `now`, to restart by `reason`.
    fn hold(&mut self, now: Ticks, reason: u8, why: &str) {
        self.state = State::Held(reason);
        self.times = [now; 2];
        self.runs = [true, false];
        self.soc
            .peripherals
            .events
            .push((now, format!("reset: {why}")));
        self.show(now);
    }

    /// The boot mode the strapping pins choose at a reset's end (datasheet, Table 3-3).
    fn boot_mode(&mut self) {
        let level = self.soc.peripherals.gpio.level;
        if level & 1 == 0 {
            self.state = State::Downloading;
            let mode = if level >> 2 & 1 == 0 {
                "GPIO0 was low at the reset's end (the BOOT button?): the chip waits for a \
                 program to be uploaded and does not run its own"
            } else {
                "GPIO0 was low and GPIO2 high at the reset's end, which starts no boot mode \
                 the datasheet gives: the chip does not run its program"
            };
            self.soc.peripherals.tell(mode.into());
        }
    }

    /// Starts the program again at `now`, by `reason`; unless, after a reset that latches
    /// the strapping pins, GPIO0 is low.
    ///
    /// A real chip that a program restarted had its RTC and `__NOINIT_ATTR` memories as they
    /// were, its `RTC_DATA_ATTR` ones as the image has them, the panic's reason, and ran
    /// again with GPIO0 held low.
    fn restart(&mut self, now: Ticks, reason: u8) {
        let kept = BY_SOFTWARE.contains(&reason);
        let old = &mut self.soc.peripherals;
        let level = old.gpio.level;
        let (warnings, events) = (
            std::mem::take(&mut old.warnings),
            std::mem::take(&mut old.events),
        );
        let told = std::mem::take(&mut old.told);
        let flash = Arc::clone(&self.soc.flash);
        let started = start(flash, reason, level, kept.then_some(&self.soc));
        let (mut soc, cpus) = match started {
            Ok(s) => s,
            Err(e) => {
                let p = &mut self.soc.peripherals;
                (p.warnings, p.events, p.told) = (warnings, events, told);
                p.tell(format!(
                    "the program changed its flash so that it cannot start again ({}): the chip \
                     stays in reset",
                    e.reason
                ));
                self.state = State::Downloading;
                return;
            }
        };
        soc.peripherals.now = now;
        soc.peripherals.warnings = warnings;
        soc.peripherals.events = events;
        soc.peripherals.told = told;
        self.soc = soc;
        self.cpus = cpus;
        self.times = [now; 2];
        self.runs = [true, false];
        self.blocked = [false; 2];
        self.pro_reset = None;
        self.cycle = self.soc.peripherals.cpu_cycle();
        self.console = 0;
        self.putc1 = rom::UART_PUTC;
        self.analog.clear();
        self.state = State::Running;
        self.soc.peripherals.follow_lines();
        if !kept {
            self.boot_mode();
        }
        self.soc.peripherals.dirty = true;
    }

    /// The ROM's `software_reset_cpu(cpu)`, which core `by` calls at `now`: the first core
    /// starts the chip again when it resets itself. The other way round ESP-IDF resets a
    /// core, stalls it at once, lets the UARTs finish, and in the end resets and unstalls the
    /// first: the ROM code a core runs by itself after its reset does nothing before the
    /// stall.
    pub(crate) fn reset_cpu(&mut self, cpu: usize, by: usize, now: Ticks) {
        if cpu == 0 && by == 0 {
            self.soc.peripherals.reset = Some(12);
            return;
        }
        let mut stopped = Cpu::new(Config::esp32(cpu == 1), 0x4000_0400);
        stopped.wait();
        self.cpus[cpu] = stopped;
        self.blocked[cpu] = false;
        if cpu == 0 {
            self.pro_reset = Some(now + ROM_START);
        }
    }

    /// Whether the program holds the first core (RTC_CNTL_SW_CPU_STALL_REG: 0x21 in C1 and 2
    /// in C0).
    fn pro_stalled(&self) -> bool {
        let get = |address| self.soc.peripherals.get(address);
        get(0x3ff4_8000) >> 2 & 3 == 2 && get(0x3ff4_80ac) >> 26 == 0x21
    }

    /// When something other than the cores is next due.
    fn next_due(&self) -> Option<Ticks> {
        let input = self.coming.front().map(|c| c.0);
        let reset = self.en_low.map(|t| t + T_RST);
        let own = if self.state == State::Running {
            self.own_due()
        } else {
            None
        };
        [input, reset, own].into_iter().flatten().min()
    }

    fn own_due(&self) -> Option<Ticks> {
        let p = &self.soc.peripherals;
        let pro = self.pro_reset.filter(|_| !self.pro_stalled());
        [p.next_event(), p.adc.next_event(), pro]
            .into_iter()
            .flatten()
            .min()
    }

    /// Whether the ADC needs the circuit's voltages at `at` and does not have them.
    fn lacks_sample(&self, at: Ticks) -> bool {
        matches!(&self.volts, Voltages::Circuit(s) if s.is_none_or(|(t, _)| t != at))
    }

    /// Does what is due at `at`, all but the cores.
    fn fire(&mut self, at: Ticks) {
        // (Asked before the time moves: a UART's next edge is the first one later than it.)
        let own = self.soc.peripherals.next_event().is_some_and(|t| t <= at);
        // (What a register's write made already due is due now: the time only goes on.)
        let at = at.max(self.soc.peripherals.now);
        self.soc.set_now(at);
        while let Some((_, input, high)) = self.coming.front().copied().filter(|c| c.0 <= at) {
            self.coming.pop_front();
            self.input(at, input, high);
        }
        if self.en_low.is_some_and(|t| t + T_RST <= at) {
            self.en_low = None;
            if self.state != State::Held(POWER_ON) {
                self.hold(at, POWER_ON, "EN low");
            }
        }
        if let State::Held(reason) = self.state {
            if self.en && self.vdd {
                self.restart(at, reason);
                self.settle(at);
            }
            return;
        }
        if self.state != State::Running {
            return;
        }
        if self
            .soc
            .peripherals
            .adc
            .next_event()
            .is_some_and(|t| t <= at)
        {
            let volts = match &self.volts {
                Voltages::Circuit(s) => s.map_or([0.0; 18], |(_, v)| v),
                Voltages::Source(f) => f(at),
            };
            self.soc.peripherals.adc.sample(at, &volts);
        }
        if own {
            self.soc.peripherals.advance();
        }
        if self.pro_reset.is_some_and(|t| t <= at) && !self.pro_stalled() {
            self.pro_reset = None;
            self.soc.peripherals.reset = Some(12);
        }
        self.settle(at);
    }

    /// Input `input` is at `high` from `at` on.
    fn input(&mut self, at: Ticks, input: usize, high: bool) {
        match input {
            EN => {
                self.en = high;
                self.en_low = (!high).then_some(at);
            }
            VDD_INPUT => {
                self.vdd = high;
                if !high && !matches!(self.state, State::Held(_)) {
                    // RTC_CNTL_BROWN_OUT_ENA.
                    if self.soc.peripherals.get(0x3ff4_80d4) >> 30 & 1 != 0 {
                        self.hold(at, BROWN_OUT, "brown-out, VDD below 2.43 V");
                    } else {
                        self.soc.peripherals.tell(
                            "VDD fell below 2.43 V, the brown-out detector's level, with the \
                             detector off: SimF runs the chip on"
                                .into(),
                        );
                    }
                }
            }
            _ => self.soc.peripherals.set_level(PADS[input], high),
        }
    }

    /// Runs up to the time `until`, or to a change of a pin or a sample it lacks.
    fn advance(&mut self, until: Ticks) -> Result<(), Box<Esp32Error>> {
        if std::mem::take(&mut self.fresh) && self.state == State::Running {
            self.boot_mode();
        }
        loop {
            let running = self.state == State::Running;
            // The core that is behind.
            let core = usize::from(self.runs[1] && self.times[1] < self.times[0]);
            let now = self.times[core];
            // (Side by side, one that sleeps lets the other go first.)
            let core =
                if self.runs[1] && self.times[0] == self.times[1] && self.cpus[core].is_waiting() {
                    1 - core
                } else {
                    core
                };
            // What else happens by then.
            while let Some(t) = self.next_due().filter(|&t| t <= now) {
                let sample = self.soc.peripherals.adc.next_event();
                if self.state == State::Running && sample == Some(t) && self.lacks_sample(t) {
                    return Ok(());
                }
                self.fire(t);
                if self.state == State::Running && !running {
                    break;
                }
            }
            self.settle(now);
            if let Some(reason) = self.soc.peripherals.reset.take()
                && self.state == State::Running
            {
                let why = format!("reset: by the program (cause {reason})");
                self.soc.peripherals.events.push((now, why));
                self.restart(now, reason);
                self.settle(now);
                continue;
            }
            if !self.changes.is_empty() || self.time() >= until {
                return Ok(());
            }
            let due = self.next_due().unwrap_or(Ticks::MAX);
            if self.state != State::Running {
                self.times = [until.min(due).max(now); 2];
                continue;
            }
            if self.state == State::Running && !running {
                continue;
            }
            let other = 1 - core;
            let mut end = until.min(due);
            if self.runs[other] {
                if self.cpus[core].is_waiting() && !self.cpus[other].is_waiting() {
                    // Asleep, it never passes the one that runs, which may wake it.
                    end = end.min(self.times[other]);
                } else if !self.cpus[other].is_waiting() {
                    let ahead = if self.blocked[other] { 0 } else { AHEAD };
                    end = end.min(self.times[other] + ahead);
                } else if let Some(wakes) = self.timer(other) {
                    end = end.min(wakes);
                }
            }
            // Before `free`, nothing but this core reaches the peripherals.
            let free = if !self.runs[other] {
                due
            } else if self.cpus[other].is_waiting() {
                due.min(self.timer(other).unwrap_or(Ticks::MAX))
            } else {
                due.min(self.times[other])
            };
            self.slice(core, end.max(now + 1), free)?;
            self.wait(other, self.times[core].min(due));
        }
    }

    /// Core `core`, if it sleeps, sleeps on up to `until` or its own timer: what the other
    /// did by then is at the time it did it.
    fn wait(&mut self, core: usize, until: Ticks) {
        let cpu = &mut self.cpus[core];
        let left = until.saturating_sub(self.times[core]);
        if left == 0 || !self.runs[core] || !cpu.is_waiting() {
            return;
        }
        let mut cycles = left.div_ceil(self.cycle);
        if let Some(timer) = cpu.next_timer() {
            cycles = cycles.min(timer.saturating_sub(cpu.cycle()));
        }
        cpu.pass(cycles);
        self.times[core] += cycles * self.cycle;
    }

    /// When a core's own timer next asks for an interrupt.
    fn timer(&self, core: usize) -> Option<Ticks> {
        let cpu = &self.cpus[core];
        let timer = cpu.next_timer()?;
        let cycles = timer.saturating_sub(cpu.cycle());
        Some(self.times[core].saturating_add(cycles.saturating_mul(self.cycle)))
    }

    /// Runs one core from its time to `end`, or to where it must stop. Before `free` it need
    /// not wait for its turn at the peripherals.
    fn slice(&mut self, core: usize, end: Ticks, free: Ticks) -> Result<(), Box<Esp32Error>> {
        let now = self.times[core];
        let cycle = self.cycle;
        let cpu = &mut self.cpus[core];
        self.soc.core = core;
        self.soc.set_now(now);
        let start = cpu.cycle();
        let mut cycles = (end - now).div_ceil(cycle);
        if cpu.is_waiting() {
            // Asleep up to its own timer.
            if let Some(timer) = cpu.next_timer() {
                cycles = cycles.min(timer.saturating_sub(start).max(1));
            }
            cpu.pass(cycles);
            self.times[core] = now + cycles * cycle;
            return Ok(());
        }
        // A core blocked at a peripheral does one instruction there, now in its turn.
        let armed = std::mem::take(&mut self.blocked[core]);
        self.soc.armed = armed;
        if armed {
            cycles = 1;
        }
        self.soc.turns = Turns {
            cycle: start,
            time: now,
            ticks: cycle,
            end: free,
        };
        let exit = cpu.run(&mut self.soc, &mut self.cache, start + cycles);
        self.soc.armed = false;
        self.times[core] = now + (cpu.cycle() - start) * cycle;
        match exit {
            Exit::Limit | Exit::Waiting => {}
            Exit::Later => self.blocked[core] = true,
            Exit::Stop(e) => return Err(e),
            Exit::Hook | Exit::NoCode => {
                let pc = cpu.pc();
                if map::ROM.contains(pc) {
                    // It reaches peripherals too: in its turn.
                    if self.times[core] > now {
                        return Ok(());
                    }
                    let cycles = rom::call(self, core)?;
                    // What it did is at the call's start, whatever it then waits for.
                    self.settle(now);
                    let cycle = self.cycle;
                    self.cpus[core].pass(cycles);
                    self.times[core] += cycles * cycle;
                } else {
                    // (A cycle, so that the time goes on where the vector has no code
                    // either.)
                    cpu.raise(FETCH_PROHIBITED, Some(pc));
                    cpu.pass(1);
                    self.times[core] += cycle;
                }
            }
        }
        Ok(())
    }
}

/// The memories and cores of a chip whose bootloader has just loaded the flash's program,
/// with what a reset of `kept` leaves.
fn start(
    flash: Arc<Vec<u8>>,
    reason: u8,
    level: u64,
    kept: Option<&Soc>,
) -> Result<(Soc, [Cpu; 2]), LoadError> {
    let mut soc = Soc {
        dram: Paged::new(map::DRAM.end as usize - map::DRAM.start as usize),
        sram0: Paged::new(0x3_0000),
        rtc_fast: Paged::new(0x2000),
        rtc_slow: Paged::new(0x2000),
        flash,
        mmu: FlashMap::new(),
        peripherals: Peripherals::new(reason, level),
        core: 0,
        armed: false,
        turns: Turns::default(),
    };
    if let Some(old) = kept {
        soc.dram = old.dram.clone();
        soc.sram0 = old.sram0.clone();
        soc.rtc_fast = old.rtc_fast.clone();
        soc.rtc_slow = old.rtc_slow.clone();
        soc.peripherals.outlive(&old.peripherals);
    }
    rom::prepare(&mut soc);
    let entry = load(&mut soc)?;
    let mut pro = Cpu::new(Config::esp32(false), entry);
    pro.set_ps(PS_C);
    // The bootloader's stack.
    pro.set_a(1, 0x3ffe_3f00);
    caller(&mut soc, 0x3ffe_3f00);
    let app = Cpu::new(Config::esp32(true), 0x4000_0400);
    Ok((soc, [pro, app]))
}

impl Mcu for Esp32 {
    type Error = Box<Esp32Error>;

    fn tick(&self) -> f64 {
        1.0 / TICK_HZ as f64
    }

    /// 240 MHz, the fastest CPU clock.
    fn cycle(&self) -> Ticks {
        TICK_HZ / 240_000_000
    }

    fn pins(&self) -> usize {
        EN + 1
    }

    fn inputs(&self) -> usize {
        VDD_INPUT + 1
    }

    fn now(&self) -> Ticks {
        self.time()
    }

    fn earliest_input(&self) -> Ticks {
        self.time()
    }

    fn in_reset(&self) -> bool {
        matches!(self.state, State::Held(_))
    }

    fn next_step(&self) -> Option<Ticks> {
        let now = self.time();
        let due = self.next_due();
        let core = |c: usize| {
            let cpu = &self.cpus[c];
            if !self.runs[c] || self.state != State::Running {
                None
            } else if !cpu.is_waiting() {
                Some(self.times[c])
            } else {
                self.timer(c)
            }
        };
        [due, core(0), core(1)]
            .into_iter()
            .flatten()
            .min()
            .map(|t| t.max(now))
    }

    fn run(&mut self, until: Ticks) -> Result<(), Box<Esp32Error>> {
        self.advance(until)
    }

    fn set_initial_input(&mut self, input: usize, high: bool) {
        match input {
            EN | VDD_INPUT => {
                if input == EN {
                    self.en = high;
                } else {
                    self.vdd = high;
                }
                if !high {
                    self.state = State::Held(POWER_ON);
                }
            }
            _ => {
                self.soc.peripherals.set_level(PADS[input], high);
                self.soc.peripherals.gpio.latch_strap();
            }
        }
        self.show(0);
        self.changes.clear();
    }

    fn set_input(&mut self, input: usize, high: bool, at: Ticks) {
        self.coming.retain(|c| (c.0, c.1) != (at, input));
        let k = self.coming.partition_point(|c| c.0 <= at);
        self.coming.insert(k, (at, input, high));
    }

    fn take_changes(&mut self, out: &mut Vec<Change>) {
        out.append(&mut self.changes);
    }

    fn take_warnings(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.soc.peripherals.warnings);
    }

    fn take_events(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.soc.peripherals.events);
    }

    fn sample_needed(&self) -> Option<Ticks> {
        self.soc
            .peripherals
            .adc
            .next_event()
            .filter(|&t| self.state == State::Running && self.lacks_sample(t))
    }

    fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        let volts = std::array::from_fn(|k| volts.get(k).copied().unwrap_or(0.0));
        self.volts = Voltages::Circuit(Some((at, volts)));
    }

    fn drive(&self, pin: usize) -> Drive {
        self.drives.get(pin).copied().unwrap_or(FLOATING)
    }
}

/// A byte as an event shows it: `0x48 'H'`, `0x0a '\n'`, or `0x00` alone when it has no
/// printable form.
fn describe(byte: u8) -> String {
    match byte {
        b'\n' | b'\r' | b'\t' | b'\'' | b'\\' => format!("0x{byte:02x} '{}'", byte.escape_ascii()),
        0x20..=0x7e => format!("0x{byte:02x} '{}'", byte as char),
        _ => format!("0x{byte:02x}"),
    }
}

/// Leaves the stack pointer of the caller's caller where a window's spill looks for it
/// (the ABI's base save area), as the ROM's own calls do.
fn caller(soc: &mut Soc, sp: u32) {
    soc.poke_word(sp - 12, sp + 0x40);
}

/// Loads the program as the bootloader does: its parts into memory, those of the flash
/// windows by the MMU. Its entry.
fn load(soc: &mut Soc) -> Result<u32, LoadError> {
    let flash = Arc::clone(&soc.flash);
    let (entry, parts) = firmware::program(&flash)?;
    for Part { address, at, size } in parts {
        if map::DROM.contains(address) || map::IROM.contains(address) {
            let first = FlashMap::index(address);
            let pages = (address as usize % 0x1_0000 + size).div_ceil(0x1_0000);
            for core in &mut soc.mmu.entries {
                for (k, entry) in core.iter_mut().skip(first).take(pages).enumerate() {
                    *entry = (at / 0x1_0000 + k) as u32;
                }
            }
        } else {
            for (k, b) in flash[at..at + size].iter().enumerate() {
                if !soc.poke(address.wrapping_add(k as u32), *b) {
                    return Err(firmware::wrong(format!(
                        "a part of the program is for 0x{address:08x}, where the chip has no \
                         memory"
                    )));
                }
            }
        }
    }
    Ok(entry)
}
