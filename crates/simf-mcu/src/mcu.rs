//! What a microcontroller is to the scheduler: a program that runs in ticks, reads
//! inputs and drives pins.

use std::fmt;

use simf_core::{NetworkInput, NetworkOutput};

/// A time in a microcontroller's own unit, counted from its start: see [`Mcu::tick`].
pub type Ticks = u64;

/// What a pin drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drive {
    /// An input: nothing, or the pull-up resistor to its supply.
    Input {
        /// Whether the pull-up is on.
        pull_up: bool,
    },
    /// An output, low.
    Low,
    /// An output, high.
    High,
    /// A pad with an output stage of four strengths and both pulls, such as the
    /// ESP32-C3's: whatever is on makes one source (an output with a pull left on
    /// drives through both).
    Pad {
        /// What the output drives, if it is on.
        out: Option<bool>,
        /// Its strength, 0 (weakest) to 3: an index in
        /// [`Electrical::strengths`](crate::Electrical::strengths).
        strength: u8,
        /// Whether the pull-up is on.
        pull_up: bool,
        /// Whether the pull-down is on.
        pull_down: bool,
        /// A stronger pull-up that is on, if any: an index in
        /// [`Electrical::strong_pull_ups`](crate::Electrical::strong_pull_ups), such as
        /// the ESP32-C3's USB pull-up on GPIO18/19. With the weak one also on, both
        /// pull.
        strong_pull_up: Option<u8>,
    },
}

/// A pin's drive changing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    /// When.
    pub ticks: Ticks,
    /// Which pin: its index.
    pub pin: usize,
    /// What it drives from then on.
    pub drive: Drive,
}

/// A microcontroller as the scheduler of [`McuSystem`](crate::McuSystem) runs it: its
/// time in ticks, its pins (what each drives), and its inputs (each a logic level read
/// from the circuit: a pin, or a supply against fixed thresholds).
///
/// A copy (`clone`) and the original do the same when they get the same calls: run to the
/// same ticks, with the same inputs and samples between. The scheduler runs it ahead of the
/// circuit's solver, and goes back to a **snapshot** when an input changes at a time it has
/// passed: a copy taken before, on which it repeats the calls made since. What it does may
/// depend on where its runs are cut (two cores that take turns at a memory), but should not
/// where it can be avoided: the cuts follow the solver's steps.
///
/// The scheduler relies on these too:
/// - **Causality**: a change at tick `c` depends only on the inputs' levels before `c`,
///   and an instruction starting at `s` reads no input level after `s`, unless
///   [`earliest_input`](Self::earliest_input) says so: a peripheral that must read a pin
///   inside an instruction (the ATmega328P's T0/T1 counter clocks) moves it past what it
///   read. Running ahead, an input given behind it sends the scheduler back to a
///   snapshot; in lockstep ([`Speculation::Off`](crate::Speculation::Off)) it is read
///   late, from there.
/// - [`earliest_input`](Self::earliest_input) is at most [`now`](Self::now), and does
///   not decrease as it runs.
/// - Inputs may be given out of tick order across inputs; a second change of one input
///   at the same tick replaces the first.
pub trait Mcu: Clone + fmt::Debug + Send + Sync + 'static {
    /// What stops its program, such as an instruction it does not have.
    type Error: fmt::Display;

    /// The length of a tick, in seconds.
    fn tick(&self) -> f64;

    /// The ticks of the shortest period of its clock (a prescaler may make it longer
    /// as it runs). The crossings of its inputs are located to a quarter of it, and the
    /// scheduler's snapshots and horizon are counted in it.
    fn cycle(&self) -> Ticks;

    /// How many pins it drives; pin `k` is the `k`-th.
    fn pins(&self) -> usize;

    /// How many inputs it reads; input `k` is the `k`-th.
    fn inputs(&self) -> usize;

    /// The time it has run to.
    fn now(&self) -> Ticks;

    /// The earliest tick whose input levels it may not have read yet: an input may
    /// still change from there on without changing what it has done. Before it, the
    /// scheduler goes back to a snapshot instead.
    fn earliest_input(&self) -> Ticks;

    /// When it next does something by itself, at or after [`now`](Self::now): the start
    /// of its next instruction; while it waits (asleep, or held in reset), when it
    /// wakes, from the inputs it has been given (they may lie ahead of it) or its own
    /// clocks; `None` if nothing it knows of wakes it.
    fn next_step(&self) -> Option<Ticks>;

    /// Runs from now on: executes the instructions that start before `until`, and stops
    /// as soon as a pin's drive changes, whatever changes it (an instruction, or a
    /// peripheral, also while it waits). While it waits, time passes up to `until`, or
    /// to the first of its clock's ticks at or after it, unless it wakes before. The
    /// changes it reports are at or before `now` when it returns. An error leaves
    /// `now` at the start of the instruction that failed.
    fn run(&mut self, until: Ticks) -> Result<(), Self::Error>;

    /// Input `input`'s level from before the start: what it has read all along, which
    /// is not a change (no edge). Given before it first runs.
    fn set_initial_input(&mut self, input: usize, high: bool);

    /// From `at` on, input `input` reads `high` (or low). `at` is at or after
    /// [`earliest_input`](Self::earliest_input).
    fn set_input(&mut self, input: usize, high: bool, at: Ticks);

    /// Whether a computer can send bytes to its port `port` (named as its events name
    /// it, such as `USB Serial/JTAG`), and if not, why, in words that follow the
    /// processor's name. This is a port that is no pin of the circuit; none by default.
    fn takes_bytes(&self, port: &str) -> Result<(), String> {
        Err(format!(
            "it has no port {port} that a computer sends bytes to"
        ))
    }

    /// The computer on port `port`, which [`takes_bytes`](Self::takes_bytes), sends
    /// `bytes` from `at` on, after any it has not sent yet. `at` is at or after
    /// [`earliest_input`](Self::earliest_input), and the bytes are an input as any other:
    /// what the processor does before `at` does not depend on them.
    fn send_bytes(&mut self, port: &str, bytes: &[u8], at: Ticks) {
        let _ = (port, bytes, at);
    }

    /// Whether its program can use a radio, and if not, why, in words that follow the
    /// processor's name. None by default.
    fn takes_network(&self) -> Result<(), String> {
        Err("it has no radio".into())
    }

    /// The network outside does `input` at `at`, which is at or after
    /// [`earliest_input`](Self::earliest_input): an input as any other. Given only to a
    /// processor that [`takes_network`](Self::takes_network).
    fn send_network(&mut self, input: &NetworkInput, at: Ticks) {
        let _ = (input, at);
    }

    /// Pushes what it did on the network outside since the last call, in time order,
    /// under the same rules as [`take_events`](Self::take_events). None by default.
    fn take_network(&mut self, out: &mut Vec<(Ticks, NetworkOutput)>) {
        let _ = out;
    }

    /// Whether it is held in reset at [`now`](Self::now): its supply is then not checked
    /// against its range ([`SupplyRange`](crate::SupplyRange)). Never by default.
    fn in_reset(&self) -> bool {
        false
    }

    /// Pushes its pins' changes of drive since the last call, in time order.
    fn take_changes(&mut self, out: &mut Vec<Change>);

    /// Pushes what it did since the last call that the simulation should warn of, in
    /// time order: the tick, and a sentence such as "the program wrote ..." (the
    /// scheduler adds the processor's name and the time). Like its changes, a warning
    /// depends only on what it has read, and a snapshot keeps what it has warned of.
    /// None by default.
    fn take_warnings(&mut self, out: &mut Vec<(Ticks, String)>) {
        let _ = out;
    }

    /// Pushes what it did since the last call that the simulation lists as events, in
    /// the order it found them: the tick, and words such as "USART0 sent 0x48 'H'" (the
    /// scheduler adds the processor's name). An event may be dated before
    /// [`now`](Self::now) and before events pushed earlier (a peripheral brought up to
    /// date late), but a snapshot taken after an event was pushed must not push it
    /// again, and the same run from a snapshot must push the same events in the same
    /// order. None by default.
    fn take_events(&mut self, out: &mut Vec<(Ticks, String)>) {
        let _ = out;
    }

    /// The instant whose voltages it needs and has not been given, if any: an ADC's
    /// sample-and-hold. The scheduler puts a time point of the solver there and gives
    /// them ([`set_sample`](Self::set_sample)); until then [`run`](Self::run) stops
    /// before whatever uses them, and what it does before does not depend on them. None
    /// by default.
    fn sample_needed(&self) -> Option<Ticks> {
        None
    }

    /// The voltages of [`Wiring::analog`](crate::Wiring::analog)'s nodes at `at`, the
    /// instant [`sample_needed`](Self::sample_needed) named.
    fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        let _ = (at, volts);
    }

    /// What pin `pin` drives now.
    fn drive(&self, pin: usize) -> Drive;
}
