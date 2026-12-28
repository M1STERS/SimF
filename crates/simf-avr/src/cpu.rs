//! The core: registers, data space, execution and interrupts (DS40002061B §7; the AVR
//! Instruction Set Manual DS40002198C, AVRe+ with the AVRe timing).

mod fast;

use std::fmt;
use std::sync::Arc;

use simf_mcu::Framing;

use crate::analog::{self, Adc, AdcReport, Comparator, Kind, Source as AdcSource, Volts};
use crate::clock::Clock;
use crate::decode::{Mode, Op, Ptr, decode};
use crate::eeprom::{self, Eeprom, ticks_of};
use crate::model::{List, M328p, M2560, MAX_PORTS, MAX_TIMERS, MAX_USARTS, Model, Word};
use crate::port::{Drive, Override, Pin, PinChange, Port, Ticks};
use crate::prescaler::Prescaler;
use crate::registers::Warning;
use crate::serial::{
    ALL_UNITS, Fault, Inputs as SerialInputs, Serial, SerialReport, SerialWarning, Units, sooner,
};
use crate::timer::{self, Edges, Inputs, Output, Problem, Report, Timer};
use crate::tosc::{ExternalClock, TimerOscillator};
use crate::usart::usart_sent_by;
use crate::watchdog::{WDTCSR, Watchdog};
use crate::{AvrError, ClockSource, Program};

/// The ATmega328P's last SRAM address, where the stack pointer starts.
pub const RAMEND: u16 = M328p::CHIP.ramend;

// Data addresses of the I/O registers the core uses.
const PCIFR: u16 = 0x3b;
const EIFR: u16 = 0x3c;
const EIMSK: u16 = 0x3d;
const TIFR2: u16 = 0x37;
const TCNT2: u16 = 0xb2;
/// The two registers that lengthen Z on a chip with a long program counter: for ELPM and
/// for EIJMP and EICALL.
const RAMPZ: u16 = 0x5b;
const EIND: u16 = 0x5c;
const GTCCR: u16 = 0x43;
const ASSR: u16 = 0xb6;
const SMCR: u16 = 0x53;
const MCUSR: u16 = 0x54;
const MCUCR: u16 = 0x55;
const SPL: u16 = 0x5d;
const SPH: u16 = 0x5e;
const SREG: u16 = 0x5f;
const CLKPR: u16 = 0x61;
/// PRR (§10.11.3): bit 4 reserved; PRTIM2, PRTIM0, PRTIM1 stop the timers.
const PRR: u16 = 0x64;
/// PRR1, which the ATmega2560 has.
const PRR1: u16 = 0x65;
const PCICR: u16 = 0x68;
/// EICRA for INT3:0 and EICRB, which follows, for INT7:4: two bits each.
const EICRA: u16 = 0x69;
/// PCMSK0, PCMSK1 and PCMSK2 follow.
const PCMSK0: u16 = 0x6b;
/// PRR's PRADC (§10.11.3).
const PRADC: u16 = 0x01;

/// From the falling edge that latches a pin's change to the rising edge that sets its
/// interrupt flag: three rising edges, as Figure 13-1 shows for PCIF (DS40002061B
/// §13.1). INTn's take the chip's own `external_edges`.
const FLAG_EDGES: u64 = 3;

/// MCUCR's PUD bit: every pull-up off.
const PUD: u8 = 1 << 4;
/// MCUCR's IVSEL and IVCE: the interrupt vectors moved to the boot section.
const IVSEL_IVCE: u8 = 0b11;
/// MCUCR's BODS and BODSE: the BOD turned off while asleep, by a timed sequence
/// (§10.11.2).
const BODS: u8 = 0x40;
const BODSE: u8 = 0x20;
/// MCUCR's JTD, of a chip with a JTAG interface.
const JTD: u8 = 0x80;
/// How long the wake-up takes with the BOD turned off: "approximately 60µs to ensure
/// that the BOD is working correctly before the MCU continues executing code" (§10.2).
const BOD_WAKE_UP: f64 = 60e-6;
/// SMCR's SE bit: SLEEP sleeps; SM2:0 above it choose the mode (000: Idle).
const SE: u8 = 1;
const SM: u8 = 0b1110;
/// CLKPR's CLKPCE bit.
const CLKPCE: u8 = 0x80;
/// MCUSR's PORF: a power-on reset.
pub(crate) const PORF: u8 = 1;
/// MCUSR's WDRF: a watchdog reset.
pub(crate) const WDRF: u8 = 1 << 3;
/// A store that is not one: WDR, which the watchdog takes at the instruction's end
/// with the stores (no register is at this address).
const WDR: u16 = u16::MAX;
/// GTCCR's bits (§17.4.1): TSM holds the prescalers' resets, PSRASY resets Timer2's,
/// PSRSYNC the one of Timer0 and Timer1.
const TSM: u8 = 0x80;
const PSRASY: u8 = 0b10;
const PSRSYNC: u8 = 0b01;

/// Timer/Counter2, the one that can run asynchronously, among a chip's timers. It has a
/// prescaler of its own (§18.10); the others share one (§17).
const TIMER2: usize = 2;

/// The prescaler of timer `k` in [`Core::prescalers`].
const fn prescaler_of(k: usize) -> usize {
    if k == TIMER2 { 1 } else { 0 }
}

/// The pins a timer samples itself: Tn, its clock, and ICPn, its input capture. Each has
/// its own synchronizer and edge detector (Figure 17-1, §16.6.1): a change latched at a
/// falling edge acts at the third rising edge after it.
const CLOCK: usize = 0;
const CAPTURE: usize = 1;
/// The timer whose input capture the comparator can take over (ACIC).
const TIMER1: usize = 1;

/// A timer pin as its synchronizer last latched it.
#[derive(Debug, Clone, Copy, Default)]
struct Latched {
    /// The first tick whose change it has not latched yet.
    from: Ticks,
    /// The level it latched.
    level: bool,
}

/// ICPn's noise canceler (§16.6.2): its output, and the run of equal samples that differ
/// from it, by the falling edge of its first sample and its level. "The noise canceler
/// input is monitored over four samples, and all four must be equal for changing the
/// output": it monitors whatever ICNC1 says, which chooses its output or the pin's.
#[derive(Debug, Clone, Copy, Default)]
struct Canceler {
    output: bool,
    run: Option<(Ticks, bool)>,
}

/// ASSR's bits (§18.11.8): EXCLK and AS2, and the busy flags TCN2UB, OCR2AUB, OCR2BUB,
/// TCR2AUB, TCR2BUB of [`LATCHED`]'s registers, from bit 4 down.
const EXCLK: u8 = 0x40;
const AS2: u8 = 0x20;

/// The registers whose writes Timer2 latches when it runs asynchronously, in the order
/// of their busy flags in ASSR (bit 4 down to bit 0), with their names.
const LATCHED: [(timer::Reg, &str); 5] = [
    (timer::Reg::Tcnt, "TCNT2"),
    (timer::Reg::Ocra, "OCR2A"),
    (timer::Reg::Ocrb, "OCR2B"),
    (timer::Reg::Tccra, "TCCR2A"),
    (timer::Reg::Tccrb, "TCCR2B"),
];

/// Timer/Counter2's asynchronous side (DS40002061B §18.9, ASSR §18.11.8).
#[derive(Debug, Clone, Default)]
struct Async {
    /// ASSR's AS2 and EXCLK.
    as2: bool,
    exclk: bool,
    /// The writes on their way to [`LATCHED`]'s registers: each value with the edge of
    /// the asynchronous clock that latches it.
    latches: [Option<(u8, u64)>; 5],
    /// The byte address of the instruction that wrote each: an error the latched value
    /// makes names it.
    writers: [u32; 5],
    /// PSRASY written while asynchronous: the edge where the prescaler is reset.
    psrasy: Option<u64>,
    /// The rising edges on TOSC1, Timer2's clock with EXCLK.
    external: ExternalClock,
    /// With EXCLK, TOSC1 is read up to `read_to` (not included), where it was `tosc1`.
    read_to: Ticks,
    tosc1: bool,
}

// SREG bits.
const C: u8 = 0;
const Z: u8 = 1;
const N: u8 = 2;
const V: u8 = 3;
const S: u8 = 4;
const H: u8 = 5;
const T: u8 = 6;
const I: u8 = 7;

/// What does not change as a program runs, shared by the copies of a processor: the flash,
/// its decoded instructions, and what is at each address below SRAM.
#[derive(Debug)]
struct Flash {
    bytes: Vec<u8>,
    code: Vec<fast::Decoded>,
    registers: Vec<Register>,
}

/// Whose register an I/O address is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// PINx, DDRx and PORTx (0, 1 and 2) of a port, by its index.
    Port(u8, u8),
    Clkpr,
    Mcucr,
    /// GTCCR and ASSR.
    Prescalers,
    Timer(u8, timer::Reg),
    Serial,
    Adc,
    Comparator,
    Eeprom,
    Watchdog,
    /// The core's, or a plain byte.
    Data,
}

/// What an address below SRAM is.
#[derive(Debug, Clone, Copy)]
struct Register {
    place: Place,
    /// A store to it acts at the instruction's end, where the peripherals take it.
    at_end: bool,
}

/// What one call of [`Avr::step`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// It executed an instruction.
    Instruction,
    /// It entered the interrupt with this vector number (its address is 2·vector).
    Interrupt(usize),
    /// It is asleep and nothing woke it. On its own (not in a circuit), time passed to
    /// the next change a timer makes to a pin, if one is coming; else no time passed.
    /// (When an interrupt wakes it, the step enters it: [`Step::Interrupt`].)
    Asleep,
    /// A watchdog time-out reset it (DS40002061B §11.6). On its own it has reset itself:
    /// MCUSR's WDRF set, the program starting again from the reset vector one clock
    /// cycle later. In a circuit the chip carries the reset out, with its start-up.
    Reset,
}

/// What the chip around the core sets: whether its pins read a circuit, which pins are
/// I/O pins, where it starts, and how the clock is divided at reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CoreSetup {
    /// Joined to a circuit: every pin reads its node, outputs too (Figure 14-2).
    pub(crate) joined: bool,
    /// The I/O pins of its ports.
    pub(crate) masks: [u8; MAX_PORTS],
    /// How many of the ADC's inputs the package has.
    pub(crate) adc_inputs: usize,
    /// The reset vector, in words.
    pub(crate) reset_vector: u32,
    /// CKDIV8 programmed: CLKPS starts at 0011, a division by 8.
    pub(crate) ckdiv8: bool,
    /// The timer oscillator, which clocks Timer2 when ASSR's AS2 is set: there only when
    /// the calibrated RC oscillator is the clock (§9.10).
    pub(crate) timer_oscillator: Option<TimerOscillator>,
    /// WDTON programmed: the watchdog always on, in system reset mode (§11.8.2).
    pub(crate) wdton: bool,
    /// The clock source the fuses select: Standby needs a crystal or resonator (§10.7).
    pub(crate) source: ClockSource,
    /// The oscillator's start-up from Power-down and Power-save, in its cycles
    /// ([`StartUp::from_power_down`](crate::StartUp)).
    pub(crate) wake_cycles: u32,
    /// The BOD on (BODLEVEL): BODS can turn it off while asleep (§10.11.2).
    pub(crate) bod: bool,
}

impl CoreSetup {
    /// On its own: every pin an I/O pin read from the stimulus (an output reads what it
    /// drives), from address 0, undivided, with no timer oscillator unless one is set,
    /// WDTON unprogrammed, clocked by a low power crystal with the BOD on, as an Uno is
    /// (lfuse 0xFF, efuse 0xFD).
    pub(crate) fn standalone<M: Model>() -> CoreSetup {
        CoreSetup {
            joined: false,
            masks: Self::masks::<M>(),
            // The 28-pin package's, for the chip that has two.
            adc_inputs: if M::CHIP.adc_channels == 8 {
                6
            } else {
                M::CHIP.adc_channels
            },
            reset_vector: 0,
            ckdiv8: false,
            timer_oscillator: None,
            wdton: false,
            source: ClockSource::LowPowerCrystal,
            // A crystal's slowest (Table 9-4): an Uno's.
            wake_cycles: 16384,
            bod: true,
        }
    }

    /// Every pin the chip's ports have.
    pub(crate) fn masks<M: Model>() -> [u8; MAX_PORTS] {
        std::array::from_fn(|k| M::CHIP.port_pins.get(k).copied().unwrap_or(0))
    }

    fn clkps(&self) -> u8 {
        if self.ckdiv8 { 3 } else { 0 }
    }
}

/// The sleep modes SMCR's SM2:0 selects (DS40002061B Table 10-2; 100 and 101 are
/// reserved, refused when written).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SleepMode {
    Idle,
    AdcNoiseReduction,
    PowerDown,
    PowerSave,
    Standby,
    ExtendedStandby,
}

impl SleepMode {
    /// The mode of SMCR's value `smcr` (its SM2:0 not reserved).
    fn of(smcr: u8) -> Self {
        match smcr >> 1 & 0b111 {
            0b000 => SleepMode::Idle,
            0b001 => SleepMode::AdcNoiseReduction,
            0b010 => SleepMode::PowerDown,
            0b011 => SleepMode::PowerSave,
            0b110 => SleepMode::Standby,
            _ => SleepMode::ExtendedStandby,
        }
    }

    /// Its name, as §10 gives it.
    fn name(self) -> &'static str {
        match self {
            SleepMode::Idle => "Idle",
            SleepMode::AdcNoiseReduction => "ADC Noise Reduction",
            SleepMode::PowerDown => "Power-down",
            SleepMode::PowerSave => "Power-save",
            SleepMode::Standby => "Standby",
            SleepMode::ExtendedStandby => "Extended Standby",
        }
    }

    /// Whether it stops clkIO (Table 10-1): every mode but Idle.
    fn stops_io(self) -> bool {
        self != SleepMode::Idle
    }

    /// Whether it stops every clock but the asynchronous ones (Table 10-1): Power-down,
    /// Power-save, Standby and Extended Standby.
    fn deep(self) -> bool {
        !matches!(self, SleepMode::Idle | SleepMode::AdcNoiseReduction)
    }

    /// The units whose clock it stops, as PRR's bits for them (Table 10-1): with clkIO,
    /// the timers (Timer2 unless asynchronous), USART0, SPI and TWI; in the deep modes
    /// clkADC too (the 7g2b call C15). The comparator stops with clkIO (C6).
    fn gate(self) -> u16 {
        let io = if self.stops_io() { GATE_IO } else { 0 };
        let adc = if self.deep() { PRADC } else { 0 };
        io | adc
    }
}

/// PRR's bits of the units clkIO clocks: PRTWI, PRTIM2, PRTIM0, PRTIM1, PRSPI and
/// PRUSART0; and all of PRR1's, 8 places to the left.
const GATE_IO: u16 = 0x3fee;

/// The chip asleep: the mode, the CPU clock edge where the SLEEP ended and its tick (the
/// units a mode stops stand still from there), the pins the deep modes clamp, by port
/// (§10.10.6), whether BODS turned the BOD off, and once a wake-up has begun, the rising
/// edge where the CPU clock runs again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sleep {
    mode: SleepMode,
    edge: u64,
    from: Ticks,
    clamp: [u8; MAX_PORTS],
    bod_off: bool,
    restart: Option<Ticks>,
}

impl SleepMode {
    /// Whether the main oscillator stops (Table 10-1): Power-down and Power-save.
    fn stops_oscillator(self) -> bool {
        matches!(self, SleepMode::PowerDown | SleepMode::PowerSave)
    }
}

/// TWCR's TWEA and TWEN: the TWI on, acknowledging its own address (§22.9.2).
const TWEA_TWEN: u8 = 0x44;

/// On its own, the voltages the ADC reads at a tick.
#[derive(Clone)]
struct AnalogSource(Arc<dyn Fn(Ticks) -> Volts + Send + Sync>);

impl fmt::Debug for AnalogSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AnalogSource")
    }
}

/// In [`Core::ports_written`] and [`Core::stirred`]: every port.
const ALL_PORTS: u16 = !0;

/// The indices of the ports in a mask such as [`Core::stirred`].
#[inline(always)]
fn ports_in<M: Model>(mask: u16) -> impl Iterator<Item = usize> {
    let mut left = mask & ((1 << M::CHIP.ports.len()) - 1);
    std::iter::from_fn(move || {
        let k = left.trailing_zeros() as usize;
        left &= left.wrapping_sub(1);
        (k < 16).then_some(k)
    })
}

/// The serial interfaces' first bit and the ADC's in [`Core::warned_frozen`].
const FROZEN_SERIAL: usize = MAX_TIMERS;
const FROZEN_ADC: usize = FROZEN_SERIAL + MAX_USARTS + 2;

/// The ADC's clock frequencies within Table 29-15's range (hertz).
const ADC_CLOCK: std::ops::RangeInclusive<f64> = 50e3..=1e6;

/// The ATmega328P's core.
pub type Avr = Core<M328p>;
/// The ATmega2560's core.
pub type Avr2560 = Core<M2560>;

/// A chip's core, memories and ports, and its peripherals.
///
/// A copy (`clone`) is a snapshot: the flash is shared, everything else is copied (about
/// 7 KB for an ATmega328P and 20 KB for an ATmega2560, most of it the RAM and the ports).
#[derive(Debug, Clone)]
pub struct Core<M: Model> {
    flash: Arc<Flash>,
    data: Box<M::Data>,
    setup: CoreSetup,
    /// The program counter, in words.
    pc: u32,
    /// The address of the instruction executing, for errors.
    current: u32,
    /// The CPU cycles since the program started.
    cycle: u64,
    /// Where the next instruction starts: a rising edge of the clock. Asleep, the tick it
    /// has waited to.
    now: Ticks,
    /// Where the pins were last sampled: a change from here on is not read yet.
    sampled: Ticks,
    clock: Clock,
    /// CLKPS: the clock is divided by 2^clkps.
    clkps: u8,
    /// When the window CLKPCE opened closes.
    clkpce_until: Option<Ticks>,
    /// A store to CLKPR by the instruction executing: it takes effect at its end.
    clkpr_written: Option<u8>,
    /// When the window a store of BODS and BODSE opened closes (BODSE reads 1 in it).
    bodse_until: Option<Ticks>,
    /// When BODS, set by the timed sequence, clears itself.
    bods_until: Option<Ticks>,
    /// When the window in which a second store changes JTD closes.
    jtd_until: Option<Ticks>,
    /// The last time the BOD was off, asleep (C8): from the SLEEP's end to the restart
    /// (`Ticks::MAX` until it is decided).
    bod_off: Option<(Ticks, Ticks)>,
    /// TCNT2 as it read before a SLEEP into Power-save or Extended Standby with Timer2
    /// asynchronous, and the restart (`Ticks::MAX` asleep): [`Avr::stale_tcnt2`].
    tcnt2_stale: Option<(u8, Ticks)>,
    ports: M::PerPort<Port>,
    /// Interrupts requested with [`Avr::raise_interrupt`]: bit k is vector k.
    irq: u64,
    /// One more instruction must run before an interrupt (after RETI, and after an
    /// instruction that turned I on).
    inhibit: bool,
    /// Each port's pin levels as the interrupt logic last latched them.
    latched: M::PerPort<u8>,
    /// Interrupt flags on their way: (tick, data address, bit), each set at its tick.
    flags_due: Vec<(Ticks, u16, u8)>,
    /// Asleep: in which mode, since when.
    sleeping: Option<Sleep>,
    /// The units ([`Warning::Asleep`]'s, bit k of [`Serial::busy_units`]'s order, bit 3
    /// the ADC) a sleep has stopped with work under way, which a warning has said.
    warned_asleep: u8,
    /// The ports whose registers the instruction executing changed (bit k for port k;
    /// [`ALL_PORTS`] for what may change any pin's drive).
    ports_written: u16,
    /// The ports that may hold a change not sampled, latched or forgotten yet, bit k for
    /// port k: a port without its bit is still ([`Port::is_still`]).
    stirred: u16,
    /// Whether the interrupt logic, the timers' synchronizers, the noise cancelers and the
    /// comparator have nothing under way that the time alone moves on, as
    /// [`Core::sample_pins`] last found ([`Core::is_calm`]): then only a change of a pin or
    /// a store gives it something to do. What may end that sets it to false.
    calm: bool,
    /// The CPU cycles of the instructions run back to back ([`Core::run_fast`]).
    fast_cycles: u64,
    /// Every shortcut is left out: each step looks at everything
    /// ([`AvrChip::set_fast`](crate::AvrChip::set_fast)).
    thorough: bool,
    /// Each pin's drive, to find what changed.
    drives: M::PerPort<[Drive; 8]>,
    changes: Vec<PinChange>,
    /// The unmodeled peripherals a write has warned about (bit `Peripheral::bit`), and
    /// the reserved addresses (bit k of word k / 64 for address k).
    warned: u16,
    warned_reserved: [u64; 8],
    warnings: Vec<Warning>,
    /// The timers, and their prescalers (see [`prescaler_of`]).
    timers: M::PerTimer<Timer>,
    prescalers: [Prescaler; 2],
    /// The changes of each timer's Tn, each at the edge where the timer clocked by them
    /// counts it, and those of its ICPn at the edge where they capture.
    clock_edges: M::PerTimer<Edges>,
    captures: M::PerTimer<Edges>,
    /// Each timer's Tn and ICPn as their synchronizers last latched them.
    timer_pins: M::PerTimer<[Latched; 2]>,
    canceler: M::PerTimer<Canceler>,
    /// The timers with an input capture and their prescaler as they were when the pins
    /// were last sampled: a capture found later, at an edge the timer has passed since
    /// (inside a long instruction), takes TCNTn from there.
    anchor: M::PerTimer<Timer>,
    anchor_prescaler: Prescaler,
    gtccr: u8,
    /// Stores to the peripherals' registers (the timers', GTCCR, ASSR, PRR, the serial
    /// interfaces') by the instruction executing: (data address, value, bits written).
    /// They take effect at its end.
    io_writes: Vec<(u16, u8, u8)>,
    /// The USARTs, SPI and TWI, and the tick of their next event (`Ticks::MAX` if none).
    serial: Serial<M>,
    serial_due: Ticks,
    /// [`Serial::input_pins`] as of their last change, kept so each step need not ask.
    serial_inputs: M::PerPort<u8>,
    /// Whether they read any pin.
    serial_reads: bool,
    /// Those with a change of a pin that [`Core::note_serial_read`] has passed and they may
    /// not have read (one inside an instruction): the next event of any brings them up to
    /// date too. The others miss nothing when they are left behind.
    serial_owing: Units,
    /// What the two timers of the output compare modulator put into it: OC1C and OC0A,
    /// `None` for one not connected to the pin.
    modulator: [Option<bool>; 2],
    /// The first tick of their input pins they have not read yet: a change of RXD from
    /// here on makes the interrupt logic bring them up to date before the port forgets
    /// the pin's past.
    serial_read: Ticks,
    /// A report of theirs to fill again, empty between uses: it keeps its room.
    serial_report: SerialReport,
    /// What the peripherals did for the simulation's events, not taken yet: (tick,
    /// words), in the order they were found.
    events: Vec<(Ticks, String)>,
    /// How each USART sends its frames, as the last event that said so.
    framing: [Option<Framing>; MAX_USARTS],
    /// Whether a timer counts its clock pin.
    pin_clocked: bool,
    /// The tick of the timers' next event (`Ticks::MAX` if none).
    timers_due: Ticks,
    /// Timer2's asynchronous side.
    asynch: Async,
    /// An error found while the timers were brought up to date (a write latched into
    /// a reserved setting, an external clock too fast): the step returns it.
    fault: Option<AvrError>,
    /// The units whose registers were accessed while PRR stopped them, which a warning has
    /// said: the timers from bit 0, [`FROZEN_SERIAL`], [`FROZEN_ADC`].
    warned_frozen: u16,
    /// The ADC, and the tick of its next event (`Ticks::MAX` if none).
    adc: Adc,
    analog_due: Ticks,
    /// On its own, what the ADC reads (0 V everywhere without one); joined, the circuit
    /// gives it ([`Avr::set_sample`]).
    analog_source: Option<AnalogSource>,
    /// The clock source's frequency, in hertz: for the ADC clock's warning, and the
    /// EEPROM's and the watchdog's times, which are in seconds.
    clock_hz: f64,
    /// Whether the ADC clock's warning has been given.
    warned_adc_clock: bool,
    /// The other warnings given, by their register and words: a loop would repeat each
    /// for ever.
    warned_words: Vec<(&'static str, &'static str)>,
    /// The analog comparator, and the tick at which its synchronizer next shows a change
    /// that its interrupt or the ADC's trigger waits for (`Ticks::MAX` if none).
    comparator: Comparator,
    comparator_due: Ticks,
    /// The tick at which its synchronizer next shows a change, waited for or not
    /// (`Ticks::MAX` if none known; 0 to look again).
    comparator_seen_due: Ticks,
    /// The EEPROM: its contents and registers.
    eeprom: Eeprom,
    /// The cycles the CPU halts after the instruction executing (an EEPROM access).
    halt: u64,
    /// The watchdog, and where the CPU sees its next time-out (`Ticks::MAX` if stopped).
    watchdog: Watchdog,
    watchdog_due: Ticks,
    /// A time-out that resets the chip, seen at this tick: on its own the core resets
    /// itself; joined, the chip takes it ([`Avr::take_watchdog_reset`]).
    watchdog_reset: Option<Ticks>,
}

impl<M: Model> Core<M> {
    /// What the timer pin `s` ([`CLOCK`] or [`CAPTURE`]) of timer `k` is, if it has one:
    /// the port's index and the bit.
    #[inline(always)]
    fn timer_pin(k: usize, s: usize) -> Option<(usize, u8)> {
        let spec = M::CHIP.timers[k];
        let pin = if s == CLOCK {
            spec.clock_pin
        } else {
            spec.capture_pin
        };
        pin.map(|p| (M::CHIP.port(p.port), p.bit))
    }

    /// The timer whose register is at data address `address`, and which it is.
    #[inline]
    fn timer_register(address: u16) -> Option<(usize, timer::Reg)> {
        M::CHIP
            .timers
            .iter()
            .enumerate()
            .find_map(|(k, spec)| Some((k, spec.register(address)?)))
    }

    /// TOSC1, as the port's index and the bit; TOSC2 is the port's bit beside it: PB6 and
    /// PB7 on the ATmega328P, PG4 and PG3 on the ATmega2560.
    fn tosc1() -> (usize, u8) {
        M::CHIP.tosc1
    }

    /// What timer `k` takes from its pins.
    fn inputs_of(&self, k: usize) -> Inputs<'_> {
        Inputs {
            clocks: &self.clock_edges[k],
            captures: &self.captures[k],
        }
    }

    /// The ports the timers' pins are on, bit k for port k.
    const TIMER_PORTS: u16 = {
        let mut ports = 0;
        let mut k = 0;
        while k < M::CHIP.timers.len() {
            let spec = M::CHIP.timers[k];
            if let Some(pin) = spec.clock_pin {
                ports |= 1 << M::CHIP.port(pin.port);
            }
            if let Some(pin) = spec.capture_pin {
                ports |= 1 << M::CHIP.port(pin.port);
            }
            k += 1;
        }
        ports
    };
    /// The program counter's words: a power of two, less one.
    const PC_MASK: u32 = (M::CHIP.flash_bytes / 2 - 1) as u32;
    /// The cycles a program counter of three bytes adds to each push or pop of it.
    const LONG: u64 = if M::CHIP.long_pc { 1 } else { 0 };

    fn adc_kind(setup: &CoreSetup) -> Kind {
        Kind {
            inputs: setup.adc_inputs,
            channels: M::CHIP.adc_channels,
            wide: M::CHIP.wide_mux,
        }
    }

    /// A processor with `program` in its flash, out of reset.
    pub fn new(program: &Program) -> Self {
        let mut avr = Self::with_setup(program, CoreSetup::standalone::<M>());
        avr.reset();
        avr
    }

    /// On its own, gives it a timer oscillator of `period` ticks (2 ticks a cycle of the
    /// undivided clock), as a chip clocked by its calibrated RC oscillator has: Timer2
    /// can then run asynchronously (ASSR's AS2). Its edge k is at k periods from tick 0.
    ///
    /// # Panics
    ///
    /// If `period` is not a positive number of ticks.
    pub fn set_timer_oscillator(&mut self, period: f64) {
        let oscillator = TimerOscillator::new(period);
        assert!(oscillator.is_some(), "a timer oscillator of {period} ticks");
        self.setup.timer_oscillator = oscillator;
    }

    /// On its own, the voltages the ADC reads: `source` gives its inputs' (ADC0 to ADC5
    /// for an ATmega328P in its 28-pin package, ADC0 to ADC15 for an ATmega2560), AREF's
    /// and AVCC's at a tick, which the ADC asks for at each sample's tick. Without one it
    /// reads 0 V everywhere.
    ///
    /// # Panics
    ///
    /// At a sample, if `source` gives fewer.
    pub fn set_analog_source<const N: usize>(
        &mut self,
        source: impl Fn(Ticks) -> [f64; N] + Send + Sync + 'static,
    ) {
        let inputs = self.setup.adc_inputs;
        assert!(
            N >= inputs + 2,
            "the ADC reads {inputs} inputs, AREF and AVCC"
        );
        self.analog_source = Some(AnalogSource(Arc::new(move |t| {
            Volts::from_slice(&source(t), inputs).unwrap_or(Volts::ZERO)
        })));
    }

    /// The clock source's frequency, in hertz (16 MHz unless set): the ADC clock's
    /// warning uses it, and the EEPROM's and the watchdog's times, in seconds, are
    /// counted in ticks of it.
    pub fn set_clock_hz(&mut self, hz: f64) {
        self.clock_hz = hz;
        self.watchdog.set_ticks_per_second(2.0 * hz);
    }

    /// On its own, the clock source the fuses would select (a low power crystal unless
    /// set): it sets the start-up from Power-down and Power-save, and whether Standby can
    /// be entered.
    pub fn set_clock_source(&mut self, source: ClockSource) {
        self.setup.source = source;
    }

    /// On its own, the oscillator's start-up from Power-down and Power-save, in its
    /// cycles (the tables' column "Start-up Time from Power-down and Power-save"; 16K CK
    /// unless set, a crystal's slowest).
    pub fn set_power_down_start_up(&mut self, cycles: u32) {
        self.setup.wake_cycles = cycles;
    }

    /// Joined to a circuit: the tick of the ADC's sample whose voltages it needs and has
    /// not been given ([`Avr::set_sample`]), if any. It does not run past that tick
    /// until it has them.
    pub fn sample_needed(&self) -> Option<Ticks> {
        self.adc.hold_needed().map(|h| self.clock.edge(h))
    }

    /// The voltages of the ADC's inputs, AREF and AVCC at tick `at`, the sample
    /// [`Avr::sample_needed`] named (others are ignored).
    pub fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        if self.sample_needed() == Some(at)
            && let Some(v) = Volts::from_slice(volts, self.setup.adc_inputs)
        {
            self.adc.give_sample(at, v);
            self.refresh_analog_due();
        }
    }

    /// From `at` on, the analog comparator's comparison `k` reads `high`: the positive
    /// input `k / (n + 1)` (0: AIN0, 1: the bandgap) at or above the negative input
    /// `k % (n + 1)` (0: AIN1, 1 to n: the ADC's n inputs), its propagation delay included.
    /// (An ATmega328P in its 28-pin package has n = 6.)
    ///
    /// # Panics
    ///
    /// If there is no comparison `k`.
    pub fn set_compare(&mut self, k: usize, high: bool, at: Ticks) {
        self.calm = false;
        self.comparator.set_input(k, high, at);
        self.refresh_comparator_due();
    }

    /// The comparison `k` (as [`Avr::set_compare`]) read `high` from before the start: no
    /// change.
    pub fn set_initial_compare(&mut self, k: usize, high: bool) {
        self.calm = false;
        self.comparator.set_initial(k, high);
        self.refresh_comparator_due();
    }

    /// The EEPROM's contents ([`crate::EEPROM_BYTES`] bytes in an ATmega328P; erased, 0xff, unless loaded
    /// or written).
    pub fn eeprom(&self) -> &[u8] {
        self.eeprom.bytes()
    }

    /// Loads the EEPROM's contents, as a programmer would before the chip runs.
    ///
    /// # Panics
    ///
    /// If `bytes` is not as long as the EEPROM ([`crate::EEPROM_BYTES`] in an ATmega328P,
    /// as [`eeprom_from_hex`](crate::eeprom_from_hex) gives it).
    pub fn load_eeprom(&mut self, bytes: &[u8]) {
        self.eeprom.load(bytes);
    }

    /// Whether it waits for a sample's voltages: the sample's tick is at or before now.
    pub(crate) fn sample_blocked(&self) -> bool {
        self.sample_needed().is_some_and(|t| t <= self.now)
    }

    /// A processor with `program` for the chip `setup` describes, as it powers up: held
    /// in reset until [`Avr::start`].
    pub(crate) fn for_chip(program: &Program, setup: CoreSetup) -> Self {
        let mut avr = Self::with_setup(program, setup);
        avr.internal_reset(0, true);
        avr
    }

    fn with_setup(program: &Program, setup: CoreSetup) -> Self {
        // (A program for a smaller flash leaves the rest erased.)
        let mut bytes = program.bytes().to_vec();
        bytes.resize(M::CHIP.flash_bytes, 0xff);
        let words = M::CHIP.flash_bytes / 2;
        let word = |k: usize| u16::from_le_bytes([bytes[2 * k], bytes[2 * k + 1]]);
        let mut code: Vec<_> = (0..words)
            .map(|k| decode(word(k), word((k + 1) % words), M::CHIP.long_pc))
            .map(Self::decoded)
            .collect();
        Self::mark_waits(&mut code);
        let registers = (0..M::CHIP.sram_start).map(Self::register_at).collect();
        Self {
            flash: Arc::new(Flash {
                bytes,
                code,
                registers,
            }),
            data: Box::new(M::Data::from_fn(|_| 0)),
            setup,
            pc: 0,
            current: 0,
            cycle: 0,
            now: 0,
            sampled: 0,
            clock: Clock::new(0, 1),
            clkps: 0,
            clkpce_until: None,
            clkpr_written: None,
            bodse_until: None,
            bods_until: None,
            jtd_until: None,
            bod_off: None,
            tcnt2_stale: None,
            ports: Self::ports(setup),
            irq: 0,
            inhibit: false,
            latched: List::from_fn(|_| 0),
            flags_due: Vec::new(),
            sleeping: None,
            warned_asleep: 0,
            ports_written: 0,
            stirred: ALL_PORTS,
            calm: false,
            fast_cycles: 0,
            thorough: false,
            drives: List::from_fn(|_| [Drive::Input { pull_up: false }; 8]),
            changes: Vec::new(),
            warned: 0,
            warned_words: Vec::new(),
            warned_reserved: [0; 8],
            warnings: Vec::new(),
            timers: Self::new_timers(),
            prescalers: [Prescaler::new(); 2],
            clock_edges: List::from_fn(|_| Edges::new()),
            captures: List::from_fn(|_| Edges::new()),
            timer_pins: List::from_fn(|_| [Latched::default(); 2]),
            canceler: List::from_fn(|_| Canceler::default()),
            anchor: Self::new_timers(),
            anchor_prescaler: Prescaler::new(),
            gtccr: 0,
            io_writes: Vec::new(),
            serial: Serial::new(),
            serial_due: Ticks::MAX,
            serial_inputs: List::from_fn(|_| 0),
            serial_reads: false,
            serial_owing: 0,
            modulator: [None; 2],
            serial_read: 0,
            serial_report: SerialReport::default(),
            events: Vec::new(),
            framing: [None; MAX_USARTS],
            pin_clocked: false,
            timers_due: Ticks::MAX,
            asynch: Async::default(),
            fault: None,
            warned_frozen: 0,
            adc: Adc::new(Self::adc_kind(&setup)),
            analog_due: Ticks::MAX,
            analog_source: None,
            clock_hz: 16e6,
            warned_adc_clock: false,
            comparator: Comparator::new(setup.adc_inputs),
            comparator_due: Ticks::MAX,
            comparator_seen_due: Ticks::MAX,
            eeprom: Eeprom::new(M::CHIP.eeprom_bytes),
            halt: 0,
            watchdog: Watchdog::new(setup.wdton, 32e6),
            watchdog_due: Ticks::MAX,
            watchdog_reset: None,
        }
    }

    /// The CPU cycles of the instructions run back to back since it was made.
    pub(crate) fn fast_cycles(&self) -> u64 {
        self.fast_cycles
    }

    /// Leaves out every shortcut from now on, or takes them again.
    pub(crate) fn set_thorough(&mut self, thorough: bool) {
        self.thorough = thorough;
        self.stirred = ALL_PORTS;
        self.calm = false;
    }

    /// What is at address `address`, below SRAM.
    fn register_at(address: u16) -> Register {
        let timer = Self::timer_register(address);
        let place = if let Some((k, register)) = M::CHIP.port_register(address) {
            Place::Port(k as u8, register as u8)
        } else if address == CLKPR {
            Place::Clkpr
        } else if address == MCUCR {
            Place::Mcucr
        } else if address == GTCCR || address == ASSR {
            Place::Prescalers
        } else if let Some((k, reg)) = timer {
            Place::Timer(k as u8, reg)
        } else if Serial::<M>::owns(address) {
            Place::Serial
        } else if analog::owns(address) {
            Place::Adc
        } else if address == analog::ACSR {
            Place::Comparator
        } else if eeprom::owns(address) {
            Place::Eeprom
        } else if address == WDTCSR {
            Place::Watchdog
        } else {
            Place::Data
        };
        let at_end = !matches!(
            place,
            Place::Port(..) | Place::Clkpr | Place::Mcucr | Place::Data
        ) || Self::is_prr(address)
            || M::CHIP.didr.iter().any(|d| d.address == address)
            || address == MCUSR;
        Register { place, at_end }
    }

    /// Port `k` may hold something to sample or to forget from now on.
    #[inline(always)]
    fn stir(&mut self, k: usize) {
        self.stirred |= 1 << k;
    }

    fn new_timers() -> M::PerTimer<Timer> {
        List::from_fn(|k| Timer::new(M::CHIP.timers[k]))
    }

    /// The timers and the serial interfaces as a reset leaves them: stopped, every
    /// register at its initial value, the prescalers (and the baud rate counter)
    /// counting from the program's first edge.
    fn reset_timers(&mut self) {
        self.timers = Self::new_timers();
        self.prescalers = [Prescaler::new(); 2];
        self.clock_edges = List::from_fn(|_| Edges::new());
        self.captures = List::from_fn(|_| Edges::new());
        self.anchor = Self::new_timers();
        self.anchor_prescaler = self.prescalers[0];
        self.gtccr = 0;
        self.io_writes.clear();
        self.serial = Serial::new();
        self.serial_due = Ticks::MAX;
        self.serial_inputs = List::from_fn(|_| 0);
        self.serial_reads = false;
        self.modulator = [None; 2];
        self.serial_read = 0;
        self.pin_clocked = false;
        self.timers_due = Ticks::MAX;
        self.adc = Adc::new(Self::adc_kind(&self.setup));
        self.analog_due = Ticks::MAX;
        // ASSR to 0; the edges on TOSC1 are the circuit's, and stay.
        let external = std::mem::take(&mut self.asynch.external);
        self.asynch = Async {
            external,
            ..Async::default()
        };
        self.fault = None;
    }

    /// The unmodeled registers whose reset value is not 0 get it.
    fn reset_unmodeled(&mut self) {
        for register in M::CHIP.unmodeled.iter().filter(|r| r.reset != 0) {
            self.data[register.address as usize] = register.reset;
        }
    }

    fn ports(setup: CoreSetup) -> M::PerPort<Port> {
        List::from_fn(|k| Port::new(setup.masks[k], setup.joined))
    }

    /// Resets the processor: the program counter to 0, the stack pointer to RAMEND, the
    /// registers, SRAM and I/O registers to 0 but MCUSR's PORF (a power-on reset) and
    /// the unmodeled registers' reset values, every pin an input, the time to 0. (The
    /// datasheet leaves the registers' and SRAM's contents undefined; 0 here.) What
    /// drives the inputs from outside is forgotten too: [`Avr::set_input`] gives it
    /// again, from tick 0. So are the warnings: the program's first writes warn again.
    pub fn reset(&mut self) {
        self.data.all_mut().fill(0);
        self.reset_unmodeled();
        self.warned = 0;
        self.warned_reserved = [0; 8];
        self.warned_frozen = 0;
        self.warned_asleep = 0;
        self.warned_adc_clock = false;
        self.warned_words.clear();
        self.warnings.clear();
        self.events.clear();
        self.set_sp(M::CHIP.ramend);
        self.data[MCUSR as usize] = PORF;
        self.pc = self.setup.reset_vector;
        self.current = self.pc;
        self.cycle = 0;
        self.now = 0;
        self.sampled = 0;
        self.clkps = self.setup.clkps();
        self.clock = Clock::new(0, 1 << self.clkps);
        self.clkpce_until = None;
        self.clkpr_written = None;
        self.bodse_until = None;
        self.bods_until = None;
        self.jtd_until = None;
        self.bod_off = None;
        self.tcnt2_stale = None;
        self.ports = Self::ports(self.setup);
        self.irq = 0;
        self.inhibit = false;
        self.latched = List::from_fn(|_| 0);
        self.flags_due.clear();
        self.sleeping = None;
        self.ports_written = 0;
        self.stirred = ALL_PORTS;
        self.calm = false;
        self.drives = List::from_fn(|_| [Drive::Input { pull_up: false }; 8]);
        self.changes.clear();
        self.reset_timers();
        self.asynch.external = ExternalClock::default();
        self.timer_pins = List::from_fn(|_| [Latched::default(); 2]);
        self.canceler = List::from_fn(|_| Canceler::default());
        // What the comparisons read from outside is forgotten too, as the pins'.
        self.comparator = Comparator::new(self.setup.adc_inputs);
        self.comparator_due = Ticks::MAX;
        self.comparator_seen_due = Ticks::MAX;
        // The EEPROM keeps its contents; its time starts again, with no write under way.
        self.eeprom.power_up();
        self.halt = 0;
        self.reset_watchdog();
        // WDTON keeps it on from the start.
        self.watchdog.start(0, false);
        self.refresh_watchdog_due();
    }

    /// The watchdog stopped, as a reset leaves it until the program starts.
    fn reset_watchdog(&mut self) {
        self.watchdog = Watchdog::new(self.setup.wdton, 2.0 * self.clock_hz);
        self.watchdog_due = Ticks::MAX;
        self.watchdog_reset = None;
    }

    /// MCUSR's WDRF.
    fn wdrf(&self) -> bool {
        self.data[MCUSR as usize] & WDRF != 0
    }

    fn refresh_watchdog_due(&mut self) {
        self.watchdog_due = self.watchdog.due(self.watchdog_sync());
    }

    /// The clock the watchdog's time-outs are seen on: the CPU's, but asleep in a mode
    /// that stops the clocks, where it acts at its own tick (C3).
    fn watchdog_sync(&self) -> Option<&Clock> {
        match self.sleeping {
            Some(s) if s.mode.deep() => None,
            _ => Some(&self.clock),
        }
    }

    /// Brings the watchdog up to `t`: the time-outs seen by then set WDIF, or one resets
    /// the chip (`watchdog_reset`).
    fn catch_up_watchdog(&mut self, t: Ticks) {
        let wdrf = self.wdrf();
        // (As `watchdog_sync`, borrowing the clock alone.)
        let sync = match self.sleeping {
            Some(s) if s.mode.deep() => None,
            _ => Some(&self.clock),
        };
        if let Some(at) = self.watchdog.catch_up(t, wdrf, sync) {
            self.watchdog_reset.get_or_insert(at);
        }
        self.refresh_watchdog_due();
    }

    /// Joined to a circuit: the tick of a watchdog time-out that resets the chip, which
    /// [`Avr::step`] has reported with [`Step::Reset`]; the chip carries the reset out.
    pub(crate) fn take_watchdog_reset(&mut self) -> Option<Ticks> {
        self.watchdog_reset.take()
    }

    /// A watchdog reset seen at the step starting at `now`: on its own, the core resets
    /// (not a power-on reset), sets WDRF and starts the program again one clock cycle
    /// later (the reset pulse of "one CK cycle", §11.6; a core on its own has no
    /// start-up). Joined, the chip does that with its start-up.
    fn watchdog_resets(&mut self) -> Step {
        if !self.setup.joined {
            let at = self.now;
            self.internal_reset(at, false);
            self.reset_flags(WDRF, 0);
            // From the clock source's next rising edge (an even tick): asleep with the
            // clocks stopped, the time-out comes at its own tick (C14).
            self.start(((at + 1) & !1) + 2);
        }
        Step::Reset
    }

    /// A reset becoming active at `at` (DS40002061B §11.1): the I/O registers to their
    /// initial values, the program counter to the reset vector, every pin floating from
    /// `at` (with the changes that makes), the clock stopped until [`Avr::start`]. A
    /// power-on reset clears the registers and SRAM too (the datasheet leaves them
    /// undefined); another keeps them, and MCUSR's flags, which the caller sets. What
    /// drives the pins from outside stays, and so does what has been warned: a reset
    /// during a run does not repeat a warning. The EEPROM keeps its contents and a write
    /// under way, which completes; a power-on reset during one is an error, taken with
    /// [`Avr::take_fault`] (answer 5 of the 7g2a plan: the datasheet completes it only
    /// "provided that the power supply voltage is sufficient", §8.4.2).
    pub(crate) fn internal_reset(&mut self, at: Ticks, power_on: bool) {
        let cut = power_on && self.eeprom.busy(at);
        let address = self.address();
        let flags = self.data[MCUSR as usize];
        if power_on {
            self.data.all_mut().fill(0);
        } else {
            self.data.all_mut()[0x20..M::CHIP.sram_start as usize].fill(0);
            self.data[MCUSR as usize] = flags;
        }
        self.reset_unmodeled();
        self.set_sp(M::CHIP.ramend);
        self.pc = self.setup.reset_vector;
        self.current = self.pc;
        self.now = at;
        self.clkps = self.setup.clkps();
        self.clkpce_until = None;
        self.clkpr_written = None;
        self.bodse_until = None;
        self.bods_until = None;
        self.jtd_until = None;
        self.tcnt2_stale = None;
        if let Some((_, end)) = &mut self.bod_off {
            // A reset ends the sleep: the BOD is on from here.
            *end = (*end).min(at);
        }
        self.irq = 0;
        self.inhibit = false;
        self.flags_due.clear();
        self.sleeping = None;
        self.ports_written = 0;
        self.stirred = ALL_PORTS;
        self.calm = false;
        self.reset_timers();
        for port in self.ports.all_mut() {
            port.reset(at);
        }
        // A sleep that stopped the comparator ends here.
        self.comparator.thaw(at, &self.clock);
        self.comparator.reset(at);
        self.comparator_due = Ticks::MAX;
        // Its inputs stay: the next step looks again for what it shows next.
        self.comparator_seen_due = 0;
        self.halt = 0;
        self.reset_watchdog();
        if cut {
            self.fault = Some(AvrError::Unspecified {
                address,
                what: "a power-on reset came while an EEPROM write ran: the datasheet completes \
                       the write only \"provided that the power supply voltage is sufficient\" \
                       (§8.4.2) and does not say what the byte becomes"
                    .into(),
            });
        }
        self.eeprom.reset(at);
        let floats = Drive::Input { pull_up: false };
        for (k, &id) in M::CHIP.ports.iter().enumerate() {
            for bit in 0..8 {
                if self.drives[k][bit as usize] != floats {
                    self.drives[k][bit as usize] = floats;
                    self.changes.push(PinChange {
                        ticks: at,
                        pin: Pin { port: id, bit },
                        drive: floats,
                    });
                }
            }
        }
    }

    /// Whether it has changes of its pins not taken yet.
    pub(crate) fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Sets the flags of `set` in MCUSR and clears those of `clear`.
    pub(crate) fn reset_flags(&mut self, set: u8, clear: u8) {
        let mcusr = &mut self.data[MCUSR as usize];
        *mcusr = (*mcusr & !clear | set) & 0x0f;
    }

    /// Starts the program at `t0`, the end of the start-up: the prescaler's counter and
    /// the CPU clock from there, the synchronizer from the pins' levels just before.
    pub(crate) fn start(&mut self, t0: Ticks) {
        self.clock = Clock::new(t0, 1 << self.clkps);
        self.now = t0;
        self.sampled = t0;
        self.cycle = 0;
        self.stirred = ALL_PORTS;
        self.calm = false;
        self.reset_timers();
        let latch = self.clock.falling_before(t0).unwrap_or(0);
        for k in 0..M::CHIP.ports.len() {
            self.latched[k] = self.ports[k].start(latch);
        }
        for k in 0..M::CHIP.timers.len() {
            for s in [CLOCK, CAPTURE] {
                if let Some((port, bit)) = Self::timer_pin(k, s) {
                    self.timer_pins[k][s] = Latched {
                        from: latch + 1,
                        level: self.latched[port] & 1 << bit != 0,
                    };
                }
            }
            self.canceler[k] = Canceler {
                output: self.timer_pins[k][CAPTURE].level,
                run: None,
            };
        }
        // The watchdog counts from the program's start if WDRF or WDTON keep it on.
        let wdrf = self.wdrf();
        self.watchdog.start(t0, wdrf);
        self.refresh_watchdog_due();
    }

    /// Forgets what drove the pins from outside before `t`, while the program does not
    /// run (held in reset).
    pub(crate) fn forget_inputs_before(&mut self, t: Ticks) {
        for port in self.ports.all_mut() {
            port.forget_while_held(t);
        }
    }

    /// Executes one instruction, or enters a pending interrupt, or reports that it sleeps
    /// with nothing to wake it.
    pub fn step(&mut self) -> Result<Step, AvrError> {
        M::step(self)
    }

    /// [`Core::step`], compiled in this crate for each chip ([`Model::step`]).
    pub(crate) fn step_here(&mut self) -> Result<Step, AvrError> {
        let step = self.step_once();
        match self.fault.take() {
            Some(e) => Err(e),
            None => step,
        }
    }

    /// [`Avr::step`], but for the errors the timers found on the way.
    fn step_once(&mut self) -> Result<Step, AvrError> {
        let start = self.now;
        self.sample_pins();
        if start >= self.timers_due {
            self.catch_up_timers(start);
        }
        if start >= self.serial_due {
            self.catch_up_serial(start, 0);
        }
        if start >= self.comparator_due {
            self.catch_up_comparator(start);
        }
        if start >= self.analog_due {
            self.catch_up_analog(start);
        }
        if start >= self.watchdog_due {
            // A time-out seen by now; one that resets acts here, at the end of the
            // instruction it fell in.
            self.catch_up_watchdog(start);
            if self.watchdog_reset.is_some() {
                return Ok(self.watchdog_resets());
            }
        }
        let pending = self.pending();
        if pending != 0 && self.sleeping.is_some() {
            // A request here begins the wake-up, if none has (C12: one already made as the
            // SLEEP ends).
            self.wake_edge(start);
        }
        // Asleep in a mode other than Idle, the CPU clock runs again at the restart.
        let restart = self.sleeping.and_then(|s| s.restart);
        if pending != 0 && restart.is_none_or(|r| r <= start) {
            let vector = pending.trailing_zeros() as usize;
            self.irq &= !(1 << vector);
            self.clear_flag_of(vector);
            // Four cycles to push the PC and jump; four more to wake from sleep (five each
            // with a program counter of three bytes: DS40002211A §7.8.1).
            let mut cycles = 4 + Self::LONG;
            if let Some(sleep) = self.sleeping.take() {
                // The units the mode stopped go on from here, where the CPU clock runs
                // again.
                self.wake(sleep, start);
                cycles += 4 + Self::LONG;
            }
            self.current = self.pc;
            self.push_pc(self.pc).map_err(|e| *e)?;
            self.set_flag(I, false);
            self.pc = 2 * vector as u32;
            self.cycle += cycles;
            self.now = self.clock.after(start, cycles);
            // The timers up to the entry's end, so a pin they change in it is reported
            // now, not after the next instruction.
            self.sample_clock_pins(self.now);
            if self.now >= self.timers_due {
                self.catch_up_timers(self.now);
            }
            if self.now >= self.serial_due {
                self.catch_up_serial(self.now, 0);
            }
            if self.now >= self.analog_due {
                self.catch_up_analog(self.now);
            }
            if self.serial_reads {
                self.note_serial_read(self.clock.edges_until(self.now));
            }
            return Ok(Step::Interrupt(vector));
        }
        if let Some(sleep) = self.sleeping
            && restart.is_some_and(|r| r <= start)
        {
            // Woken, with the request gone (a low level released before the clock ran
            // again, C4): "the MCU will still wake up, but no interrupt will be
            // generated" (§13.2.1). The 4-cycle halt, then the instruction after SLEEP.
            self.sleeping = None;
            self.wake(sleep, start);
            let halt = 4 + Self::LONG;
            self.cycle += halt;
            self.now = self.clock.after(start, halt);
            return self.step_once();
        }
        if self.sleeping.is_some() {
            // On its own, time passes to the next thing it does: a timer changing a pin,
            // or an interrupt waking it, which it then enters.
            if !self.setup.joined
                && let Some(t) = self.next_while_asleep()
                && (self.wait(t + 1) || self.watchdog_reset.is_some())
            {
                return self.step();
            }
            return Ok(Step::Asleep);
        }
        self.run_instruction(self.flash.code[self.pc as usize].op)?;
        Ok(Step::Instruction)
    }

    /// Runs the instruction `op` at the program counter, starting now with everything around
    /// the CPU brought up to now; brings up to its end what acts by then.
    fn run_instruction(&mut self, op: Op) -> Result<(), AvrError> {
        let start = self.now;
        self.inhibit = false;
        self.current = self.pc;
        // A store takes effect at the instruction's end: what the timers do to a pin
        // before then sees the port as it was.
        if let Some(cycles) = store_cycles(op, Self::LONG) {
            let before_end = self.clock.after(start, cycles) - 1;
            self.sample_clock_pins(before_end);
            if before_end >= self.timers_due {
                self.catch_up_timers(before_end);
            }
            if before_end >= self.serial_due {
                self.catch_up_serial(before_end, 0);
            }
            if before_end >= self.analog_due {
                self.catch_up_analog(before_end);
            }
        }
        let cycles = self.execute(op, op.words()).map_err(|e| *e)?;
        let end = self.clock.after(start, cycles);
        if let Some(value) = self.clkpr_written.take() {
            self.write_clkpr(value, end)?;
            self.refresh_timers_due();
            self.refresh_serial_due();
            // The ADC's and the comparator's next events fall on other ticks now, and a
            // sample given for the old tick of its edge is asked for again.
            self.forget_stale_sample();
            self.refresh_analog_due();
            self.refresh_comparator_due();
            // The watchdog's time-out is seen at another edge.
            self.refresh_watchdog_due();
        }
        // The timers up to the end, before the ports take what the instruction wrote.
        self.sample_clock_pins(end);
        if !self.io_writes.is_empty() {
            self.write_io(end)?;
        } else {
            if end >= self.timers_due {
                self.catch_up_timers(end);
            }
            if end >= self.serial_due {
                self.catch_up_serial(end, 0);
            }
            if end >= self.analog_due {
                self.catch_up_analog(end);
            }
        }
        if op == Op::Sleep && self.sleeping.is_some() {
            self.enter_sleep(end);
        }
        self.cycle += cycles;
        self.now = end;
        // A serial interface reacts to its pins at the edge that sees a change, inside an
        // instruction too: a change it would have seen by now is no longer an input this
        // state can take (the scheduler rolls back instead). (Only then: the edge costs a
        // search of the clock.)
        if self.serial_reads {
            self.note_serial_read(self.clock.edges_until(end));
        }
        self.clock.forget_before(start, self.adc.hold());
        if self.ports_written != 0 {
            self.settle_ports();
        }
        if self.halt != 0 {
            // An EEPROM access halts the CPU before the next instruction (§8.4.1); the
            // peripherals count on.
            let halt = std::mem::take(&mut self.halt);
            self.now = self.clock.after(self.now, halt);
            self.cycle += halt;
        }
        Ok(())
    }

    /// The interrupts it would take now: those requested, while I is set and no
    /// instruction must run first.
    fn pending(&self) -> u64 {
        if !self.inhibit && self.flag(I) {
            self.requests()
        } else {
            0
        }
    }

    /// Asleep, lets time pass up to `until`, or to the rising edge before it where an
    /// interrupt wakes it (then [`Avr::step`] enters it), or to where a timer changes a
    /// pin; returns whether it woke. The interrupt logic samples the pins and the timers
    /// count as time passes.
    pub(crate) fn wait(&mut self, until: Ticks) -> bool {
        self.wait_for(until, Ticks::MAX)
    }

    /// The error the timers found while it waited, if any (a step returns its own).
    pub(crate) fn take_fault(&mut self) -> Option<AvrError> {
        self.fault.take()
    }

    /// As [`Avr::wait`], with the timers' events waited for only before `timers_until`.
    fn wait_for(&mut self, until: Ticks, timers_until: Ticks) -> bool {
        let changes = self.changes.len();
        loop {
            self.sample_pins();
            if self.now >= self.timers_due {
                self.catch_up_timers(self.now);
                if self.changes.len() > changes {
                    return false;
                }
            }
            if self.now >= self.serial_due {
                self.catch_up_serial(self.now, 0);
                if self.changes.len() > changes {
                    return false;
                }
            }
            if self.now >= self.comparator_due {
                self.catch_up_comparator(self.now);
            }
            if self.now >= self.analog_due {
                self.catch_up_analog(self.now);
                if self.sample_blocked() {
                    // Joined, it waits here for the sample's voltages.
                    return false;
                }
            }
            if self.now >= self.watchdog_due {
                self.catch_up_watchdog(self.now);
                if self.watchdog_reset.is_some() {
                    // The watchdog resets the chip here: the next step says so.
                    return false;
                }
            }
            if self.pending() != 0 {
                self.wake_edge(self.now);
            }
            // Woken: the clock runs again at the restart (a mode other than Idle), or at
            // the next edge.
            let restart = self.sleeping.and_then(|s| s.restart);
            let woken = match restart {
                Some(r) => (r <= self.now).then_some(r),
                None => (self.pending() != 0).then(|| self.wake_edge(self.now)),
            };
            if let Some(edge) = woken {
                if edge < until {
                    self.now = edge.max(self.now);
                    return true;
                }
                break;
            }
            // Where a request may begin: just after the next latch of a change (at it,
            // asleep with no clock to latch it), or at the next flag.
            let latch = self
                .ports
                .all()
                .iter()
                .filter_map(|p| p.first_unsampled())
                .map(|t| {
                    if self.asynchronous(t) {
                        t + 1
                    } else {
                        self.clock.falling_from(t).saturating_add(1)
                    }
                })
                .min();
            let flag = self.flags_due.iter().map(|&(t, _, _)| t).min();
            // Just after the noise canceler's fourth sample of a run, which no pin
            // change marks: its capture may wake it.
            let runs = self.canceler.all().iter().filter_map(|c| c.run);
            let runs = runs.map(|(first, _)| {
                let fourth = self.clock.rising_after(first, 3);
                if fourth == Ticks::MAX {
                    fourth
                } else {
                    self.clock.falling_from(fourth).saturating_add(1)
                }
            });
            // The timers' next event, if what they do can be seen; they count anyway, as
            // time passes. The prescaled ones up to `timers_until`; those the pins drive
            // (counts of a pin-clocked timer, captures) are finite: always.
            let timers = if self.timers_seen() {
                let periodic = (self.timers_due < timers_until).then_some(self.timers_due);
                periodic.into_iter().chain(self.input_driven_due()).min()
            } else {
                None
            };
            // The serial interfaces' next event: a transfer under way ends, and a byte
            // received or sent may wake it or change a pin; idle, they have none.
            let serial = (self.serial_due < Ticks::MAX).then_some(self.serial_due);
            // The ADC's: a sample, a conversion's end (whose interrupt may wake it); the
            // comparator's: a change its interrupt or the ADC waits for.
            let analog = (self.analog_due < Ticks::MAX).then_some(self.analog_due);
            let compared = (self.comparator_due < Ticks::MAX).then_some(self.comparator_due);
            // EE_READY's: the end of an EEPROM write, with EERIE set. The watchdog's: a
            // time-out that resets, or whose interrupt can wake it.
            let ready = self.eeprom.next_request(self.now);
            let watchdog =
                self.watchdog
                    .next_visible(self.flag(I), self.wdrf(), self.watchdog_sync());
            let next = latch
                .into_iter()
                .chain(flag)
                .chain(runs)
                .chain(timers)
                .chain(serial)
                .chain(analog)
                .chain(compared)
                .chain(ready)
                .chain(watchdog)
                .chain(restart);
            match next.min() {
                Some(next) if next < until => self.now = next.max(self.now),
                _ => break,
            }
        }
        self.now = until.max(self.now);
        self.sample_pins();
        false
    }

    /// Asleep: when it next does something, from the inputs and flags it has been given
    /// and its timers: waking, or a timer changing a pin.
    ///
    /// Its prescaled timers are periodic and read nothing from outside: once each has
    /// run past what a write may leave (TCNT above TOP: up to MAX + 1 timer clocks) and
    /// through a whole period (up to 2·(MAX + 1) in phase correct), what it does next
    /// has all been done before. So the timers are waited for over 4·(MAX + 1) + 1 timer
    /// clocks of N I/O clocks each (1025·N for an 8-bit timer; the first timer clock
    /// comes within N) of the slowest; if nothing is seen by then, nothing will be. A
    /// timer clocked from its pin counts only the edges given, which are events.
    pub(crate) fn next_while_asleep(&self) -> Option<Ticks> {
        let mut copy = self.clone();
        let changes = copy.changes.len();
        let horizon = copy.timers_horizon();
        // Stopped at a sample it does not have (joined): that instant is its next step.
        // A watchdog reset: that instant too.
        (copy.wait_for(Ticks::MAX, horizon)
            || copy.changes.len() > changes
            || copy.sample_blocked()
            || copy.watchdog_reset.is_some())
        .then_some(copy.now)
    }

    /// Asleep, whether what the timers do can be seen: an interrupt of theirs that can
    /// wake it (I set, one of theirs enabled), a compare output that drives an output
    /// pin, or a flag of theirs the ADC's auto trigger listens to.
    fn timers_seen(&self) -> bool {
        let woken = self.flag(I) && self.timers.all().iter().any(Timer::enabled);
        woken
            || self.ports.all().iter().any(Port::compare_drives_an_output)
            || self
                .adc
                .listens_to()
                .and_then(AdcSource::timer_flag)
                .is_some()
    }

    /// The tick of the next event the pins drive: of a timer clocked by its pin, or a
    /// timer's next input capture.
    fn input_driven_due(&self) -> Option<Ticks> {
        let timers = self.timers.all().iter().enumerate();
        let counts = timers
            .clone()
            .filter(|(_, timer)| timer.clocked_by_pin())
            .filter_map(|(k, timer)| {
                timer.next_event(&self.prescalers[prescaler_of(k)], self.inputs_of(k))
            })
            .map(|e| self.clock.edge(e));
        // (One that stands still takes none.)
        let captures = timers.filter(|(_, timer)| !timer.is_frozen());
        let captures = captures.filter_map(|(k, timer)| {
            let base = timer.base();
            let queue = self.captures[k].iter();
            queue
                .copied()
                .find(|&(e, _)| e > base)
                .map(|(e, _)| self.clock.edge(e))
        });
        // Timer2 counting TOSC1's edges: only those given are known.
        let tosc1 = (self.asynch.as2 && self.asynch.exclk)
            .then(|| {
                let event = self.timers[TIMER2].next_event(&self.prescalers[1], Inputs::none());
                let latches = self.asynch.latches.iter().flatten().map(|&(_, e)| e);
                event
                    .into_iter()
                    .chain(latches)
                    .chain(self.asynch.psrasy)
                    .filter_map(|e| self.timer_tick(2, e))
                    .min()
            })
            .flatten();
        counts.chain(captures).chain(tosc1).min()
    }

    /// Where waiting for the timers can stop: 4·(MAX + 1) + 1 timer clocks of the
    /// prescaled timer that takes longest, from now, each on its own clock.
    fn timers_horizon(&self) -> Ticks {
        // The asynchronous Timer2 with a write on its way: from the last latch on, with
        // the slowest division, as the clock select it gets is not known yet.
        let latched = self.asynch.latches.iter().flatten().map(|&(_, e)| e).max();
        (0..M::CHIP.timers.len())
            .filter_map(|k| {
                if k == TIMER2
                    && let Some(last) = latched
                {
                    return self.timer_tick(2, last + (4 * 256 + 1) * 1024);
                }
                let clocks = self.timers[k].horizon()?;
                self.timer_tick(k, self.timer_edges_until(k, self.now) + clocks)
            })
            .max()
            .unwrap_or(self.now)
    }

    // --- The timers (DS40002061B §15, §16, §17, §18) ---

    /// The tick of edge `e` of timer `k`'s clock: the I/O clock, or Timer2's asynchronous
    /// clock (the timer oscillator, or TOSC1's edges with EXCLK); `None` for an edge of
    /// TOSC1 not given yet.
    fn timer_tick(&self, k: usize, e: u64) -> Option<Ticks> {
        if k == TIMER2 && self.asynch.as2 {
            if self.asynch.exclk {
                self.asynch.external.edge(e)
            } else {
                self.setup.timer_oscillator.map(|o| o.edge(e))
            }
        } else {
            Some(self.clock.edge(e))
        }
    }

    /// How many edges of timer `k`'s clock there are up to tick `t`.
    fn timer_edges_until(&self, k: usize, t: Ticks) -> u64 {
        if k == TIMER2 && self.asynch.as2 {
            if self.asynch.exclk {
                self.asynch.external.edges_until(t)
            } else {
                self.setup.timer_oscillator.map_or(0, |o| o.edges_until(t))
            }
        } else {
            self.clock.edges_until(t)
        }
    }

    /// A CPU cycle, in ticks.
    fn cycle_ticks(&self) -> Ticks {
        2 << self.clkps
    }

    /// Notes an error found while the timers were brought up to date: the step returns
    /// it (the first, if there are more).
    fn fail(&mut self, e: AvrError) {
        self.fault.get_or_insert(e);
    }

    /// With EXCLK, TOSC1's rising edges up to tick `t` join Timer2's clock, each at the
    /// tick the pin crossed its threshold: the asynchronous timer has no synchronizer
    /// (the ruling). Each must come more than four CPU cycles after the one before
    /// (§18.9), strictly, as the crystal's period must be.
    /// Reading them reads the pin up to `t`: [`Avr::sampled`] moves past it.
    fn sample_tosc1(&mut self, t: Ticks) {
        if !(self.asynch.as2 && self.asynch.exclk) || t < self.asynch.read_to {
            return;
        }
        let (port, _) = Self::tosc1();
        let changes = self.ports[port].outside_changes(Self::tosc1().1, self.asynch.read_to, t);
        let mut any = false;
        for (at, high) in changes {
            if high && !self.asynch.tosc1 {
                if let Some(last) = self.asynch.external.last()
                    && at - last <= 4 * self.cycle_ticks()
                {
                    self.fail(AvrError::Forbidden {
                        address: self.address(),
                        what: format!(
                            "rising edges on TOSC1 at ticks {last} and {at}, not more than four \
                             CPU cycles apart, clocking Timer/Counter2 (§18.9: \"The CPU \
                             main clock frequency must be more than four times the \
                             Oscillator frequency\")"
                        ),
                    });
                }
                self.asynch.external.push(at);
                any = true;
            }
            self.asynch.tosc1 = high;
        }
        self.asynch.read_to = t + 1;
        self.sampled = self.sampled.max(t + 1);
        if any {
            self.refresh_timers_due();
        }
    }

    /// Brings timer `k` up to tick `t`: its events at its clock's edges up to it. The
    /// pins it changes go to `shown`, at their ticks; asynchronously, its flags go on
    /// their way to the CPU. Returns the flags it set at the last of those edges.
    fn catch_up_timer(&mut self, k: usize, t: Ticks, shown: &mut Vec<(Ticks, Output)>) -> u8 {
        if k == TIMER2 {
            self.sample_tosc1(t);
        }
        let edge = self.timer_edges_until(k, t);
        let mut report = Report::default();
        let set = if k == TIMER2 && self.asynch.as2 {
            self.catch_up_async(edge, &mut report);
            0
        } else {
            let inputs = Inputs {
                clocks: &self.clock_edges[k],
                captures: &self.captures[k],
            };
            let prescaler = &self.prescalers[prescaler_of(k)];
            self.timers[k].catch_up(edge, prescaler, inputs, &mut report)
        };
        self.take_report(k, report, shown);
        set
    }

    /// What timer `k` reported: its outputs' changes, at their ticks, and its flags on
    /// their way. The CPU sees an asynchronous flag at the third rising edge of its clock
    /// after the edge that set it (§18.9: "3 processor cycles plus one timer cycle", the
    /// timer cycle being the one that ends the slot: the ruling).
    fn take_report(&mut self, k: usize, report: Report, shown: &mut Vec<(Ticks, Output)>) {
        // The rises of the flag the ADC's auto trigger listens to.
        if let Some(source) = self.adc.listens_to()
            && let Some((timer, bit)) = source.timer_flag()
            && timer == k
        {
            for &(e, bits) in &report.raised {
                if bits & bit != 0 {
                    self.adc.raise(source, e);
                }
            }
            if !report.raised.is_empty() {
                self.refresh_analog_due();
            }
        }
        for o in report.outputs {
            let ticks = self.timer_tick(k, o.edge).unwrap_or(self.now);
            shown.push((ticks, o));
        }
        for (e, bits) in report.flags {
            let ticks = self.timer_tick(k, e).unwrap_or(self.now);
            let seen = self.timer2_flag_seen(e, ticks);
            self.flags_due.push((seen, TIFR2, bits));
            self.calm = false;
        }
    }

    /// Where the CPU sees the asynchronous Timer2's flag set at its clock's edge `e`, at
    /// tick `t`: at its own clock's third rising edge after; asleep in a mode whose CPU
    /// clock stands still, at the timer clock's next edge, where the wake-up starts
    /// (§18.9: "the wake up process is started on the following cycle of the timer
    /// clock", C3).
    fn timer2_flag_seen(&self, e: u64, t: Ticks) -> Ticks {
        let synced = self.clock.rising_after(t, FLAG_EDGES);
        match self.sleeping {
            Some(s) if s.mode.deep() && synced > s.from && s.restart.is_none_or(|r| t < r) => {
                self.timer_tick(2, e + 1).unwrap_or(synced)
            }
            _ => synced,
        }
    }

    /// TCNT2 of the asynchronous Timer2 as the CPU reads it at `t`: after a wake from
    /// Power-save or Extended Standby at `r`, the value from before the SLEEP "until the
    /// next rising TOSC1 edge" (§18.9, C10).
    fn stale_tcnt2(&self, t: Ticks) -> Option<u8> {
        let (value, r) = self.tcnt2_stale?;
        (r != Ticks::MAX && self.timer_edges_until(2, t) <= self.timer_edges_until(2, r))
            .then_some(value)
    }

    /// TCNT2 as Timer2 counts it at `t` (asynchronous, with no write waiting).
    fn tcnt2_at(&self, t: Ticks) -> u8 {
        let Some((_, reg)) = Self::timer_register(TCNT2) else {
            return 0;
        };
        let mut timer = self.timers[TIMER2];
        timer.catch_up(
            self.timer_edges_until(2, t),
            &self.prescalers[1],
            Inputs::none(),
            &mut Report::default(),
        );
        timer.peek(reg)
    }

    /// Timer2, asynchronous, up to edge `edge` of its clock: its counting, and on the way
    /// the writes latched and the prescaler reset PSRASY asked for, each at its edge
    /// after that edge's count (a write there as a synchronous write at a timer edge).
    fn catch_up_async(&mut self, edge: u64, report: &mut Report) {
        loop {
            let next = self
                .asynch
                .latches
                .iter()
                .flatten()
                .map(|&(_, e)| e)
                .chain(self.asynch.psrasy)
                .min();
            let Some(at) = next.filter(|&e| e <= edge) else {
                break;
            };
            self.timers[TIMER2].catch_up(at, &self.prescalers[1], Inputs::none(), report);
            for (i, &(reg, _)) in LATCHED.iter().enumerate() {
                if let Some((value, e)) = self.asynch.latches[i]
                    && e == at
                {
                    self.asynch.latches[i] = None;
                    if let Err(Problem::Reserved(what)) =
                        self.timers[TIMER2].write(reg, value, 0xff, at, 0, report)
                    {
                        self.fail(AvrError::Reserved {
                            address: self.asynch.writers[i],
                            what,
                        });
                    }
                }
            }
            if self.asynch.psrasy == Some(at) {
                self.asynch.psrasy = None;
                self.prescalers[1].reset(at);
                self.gtccr &= !PSRASY;
            }
        }
        self.timers[TIMER2].catch_up(edge, &self.prescalers[1], Inputs::none(), report);
    }

    /// Brings the timers up to tick `t`: their events at their clocks' edges up to it,
    /// with the pins they change. Returns the flags each set at the last of those edges.
    fn catch_up_timers(&mut self, t: Ticks) -> [u8; MAX_TIMERS] {
        let mut outputs = Vec::new();
        let mut set = [0; MAX_TIMERS];
        for (k, s) in set.iter_mut().enumerate().take(M::CHIP.timers.len()) {
            *s = self.catch_up_timer(k, t, &mut outputs);
        }
        // TOSC1's edges Timer2 has passed are done with.
        if self.asynch.exclk {
            let base = self.timers[TIMER2].base();
            self.asynch.external.forget_through(base.saturating_sub(1));
        }
        // The pins' edges and captures a timer has passed are done with.
        for (k, spec) in M::CHIP.timers.iter().enumerate() {
            let base = self.timers[k].base();
            for queue in [
                spec.clock_pin.map(|_| &mut self.clock_edges[k]),
                spec.capture_pin.map(|_| &mut self.captures[k]),
            ]
            .into_iter()
            .flatten()
            {
                while queue.front().is_some_and(|&(e, _)| e <= base) {
                    queue.pop_front();
                }
            }
        }
        self.show_outputs(outputs);
        self.refresh_timers_due();
        set
    }

    /// When the timers' next event is: each timer's, and the asynchronous Timer2's
    /// latches and prescaler reset.
    fn refresh_timers_due(&mut self) {
        let mut next = Ticks::MAX;
        for k in 0..M::CHIP.timers.len() {
            let prescaler = &self.prescalers[prescaler_of(k)];
            let event = self.timers[k].next_event(prescaler, self.inputs_of(k));
            if let Some(t) = event.and_then(|e| self.timer_tick(k, e)) {
                next = next.min(t);
            }
        }
        if self.asynch.as2 {
            let latches = self.asynch.latches.iter().flatten().map(|&(_, e)| e);
            for e in latches.chain(self.asynch.psrasy) {
                if let Some(t) = self.timer_tick(2, e) {
                    next = next.min(t);
                }
            }
        }
        self.timers_due = next;
        self.pin_clocked = self.timers.all().iter().any(Timer::clocked_by_pin);
    }

    /// The level of the output compare modulator's pin (DS40002211A §19): one timer's
    /// output, or of both the AND with the pin's PORT bit at 0 and the OR with it at 1.
    fn modulated(&self) -> Option<bool> {
        let (k, bit) = M::CHIP.modulated?;
        match self.modulator {
            [Some(a), Some(b)] if self.ports[k].port & 1 << bit != 0 => Some(a || b),
            [Some(a), Some(b)] => Some(a && b),
            [a, b] => a.or(b),
        }
    }

    /// The timers' outputs take over their pins (or give them back), in time order, with
    /// the changes of drive that makes.
    fn show_outputs(&mut self, mut outputs: Vec<(Ticks, Output)>) {
        if outputs.is_empty() {
            return;
        }
        outputs.sort_by_key(|&(ticks, _)| ticks);
        for (ticks, o) in outputs {
            let k = M::CHIP.port(o.pin.port);
            let mut level = o.level;
            if M::CHIP.modulated == Some((k, o.pin.bit)) {
                self.modulator[usize::from(o.narrow)] = level;
                level = self.modulated();
            }
            self.ports[k].set_override(o.pin.bit, level, ticks);
            self.stir(k);
            self.note_drive(o.pin, ticks);
        }
    }

    /// The serial interfaces' overrides take over their pins (or give them back), in
    /// time order, with the changes of drive that makes.
    fn show_serial_pins(&mut self, pins: &mut Vec<(u64, Pin, Override)>) {
        if pins.is_empty() {
            return;
        }
        pins.sort_by_key(|&(edge, _, _)| edge);
        for (edge, pin, o) in pins.drain(..) {
            let ticks = self.clock.edge(edge);
            let k = M::CHIP.port(pin.port);
            self.ports[k].set_serial(pin.bit, o, ticks);
            self.stir(k);
            self.note_drive(pin, ticks);
        }
    }

    /// Pin `pin` may drive something else from `ticks` on: a change if it does.
    fn note_drive(&mut self, pin: Pin, ticks: Ticks) {
        let k = M::CHIP.port(pin.port);
        let bit = pin.bit;
        let drive = self.ports[k].drive(bit, self.pull_ups_disabled());
        if drive != self.drives[k][bit as usize] {
            self.drives[k][bit as usize] = drive;
            // In time order, though a peripheral brought up to date first may have
            // reported a later change.
            let change = PinChange { ticks, pin, drive };
            if self.changes.last().is_none_or(|c| c.ticks <= ticks) {
                self.changes.push(change);
            } else {
                let at = self.changes.partition_point(|c| c.ticks <= ticks);
                self.changes.insert(at, change);
            }
        }
    }

    // --- The ADC (DS40002061B §24) ---

    /// Brings the ADC up to tick `t`: the flags it listens to for its auto trigger first
    /// (a timer's, INT0's), so it has their rises up to `t`.
    fn catch_up_analog(&mut self, t: Ticks) {
        match self.adc.listens_to() {
            Some(AdcSource::Int0) => self.apply_eifr_due(t),
            Some(AdcSource::Comparator) => self.catch_up_comparator(t),
            Some(s) if s.timer_flag().is_some() && t >= self.timers_due => {
                self.catch_up_timers(t);
            }
            _ => {}
        }
        self.forget_stale_sample();
        let edge = self.clock.edges_until(t);
        let clock = &self.clock;
        let source = self.analog_source.clone();
        let joined = self.setup.joined;
        let mut sample = |hold: u64| {
            let tick = clock.edge(hold);
            match &source {
                Some(s) => Some((tick, (s.0)(tick))),
                None if joined => None,
                None => Some((tick, Volts::ZERO)),
            }
        };
        let mut report = AdcReport::default();
        self.adc.catch_up(edge, &mut sample, &mut report);
        self.take_adc_report(report);
        self.refresh_analog_due();
    }

    /// A sample given for a tick its edge no longer falls on (CLKPR moved it) is asked
    /// for again.
    fn forget_stale_sample(&mut self) {
        if let Some((hold, at)) = self.adc.given()
            && self.clock.edge(hold) != at
        {
            self.adc.forget_sample();
        }
    }

    /// When the ADC's next event is.
    fn refresh_analog_due(&mut self) {
        self.analog_due = self
            .adc
            .next_event()
            .map_or(Ticks::MAX, |e| self.clock.edge(e));
    }

    /// What the ADC reported.
    fn take_adc_report(&mut self, report: AdcReport) {
        if let Some(what) = report.forbidden {
            self.fail(AvrError::Forbidden {
                address: self.address(),
                what,
            });
        }
        if let Some(what) = report.not_modeled {
            self.fail(AvrError::NotModeled {
                address: self.address(),
                what,
            });
        }
        if let Some(register) = report.frozen
            && self.warned_frozen & 1 << FROZEN_ADC == 0
        {
            self.warned_frozen |= 1 << FROZEN_ADC;
            self.warnings.push(Warning::Frozen {
                ticks: self.now,
                register,
                peripheral: "the ADC",
            });
        }
        for (edge, d) in report.started {
            if self.warned_adc_clock {
                break;
            }
            let period = self.clock.edge(edge + 1) - self.clock.edge(edge);
            let hertz = 2.0 * self.clock_hz / period as f64 / d as f64;
            if !ADC_CLOCK.contains(&hertz) {
                self.warned_adc_clock = true;
                self.warnings.push(Warning::AdcClock {
                    ticks: self.now,
                    hertz: hertz.round() as u64,
                });
            }
        }
    }

    /// INT0's flag on its way up to tick `t`: set now, at its own tick, so the ADC sees
    /// its rise there.
    fn apply_eifr_due(&mut self, t: Ticks) {
        let mut k = 0;
        while k < self.flags_due.len() {
            let (at, address, bits) = self.flags_due[k];
            if address == EIFR && at <= t {
                self.flags_due.remove(k);
                self.set_eifr(at, bits);
            } else {
                k += 1;
            }
        }
    }

    /// EIFR's flags `bits` set at tick `at`: INTF0 rising is the ADC's trigger when it
    /// listens to INT0.
    fn set_eifr(&mut self, at: Ticks, bits: u8) {
        if bits & 1 != 0 && self.data[EIFR as usize] & 1 == 0 {
            self.adc.raise(AdcSource::Int0, self.clock.edges_until(at));
            self.refresh_analog_due();
        }
        self.data[EIFR as usize] |= bits;
    }

    /// The timers report the rises of the flag the ADC's auto trigger listens to, if
    /// one of theirs.
    fn watch_adc_sources(&mut self) {
        let watched = self.adc.listens_to().and_then(AdcSource::timer_flag);
        for k in 0..2 {
            let bits = watched.filter(|&(t, _)| t == k).map_or(0, |(_, b)| b);
            self.timers[k].set_watched(bits);
        }
    }

    /// A store to an ADC register ending at `end`: the ADC is brought up to `end` as it
    /// was, then takes it.
    fn write_adc(&mut self, address: u16, value: u8, mask: u8, end: Ticks) -> Result<(), AvrError> {
        // INT0's flag as it is at the end, for a change of the trigger source.
        self.apply_eifr_due(end);
        self.catch_up_analog(end);
        let edge = self.clock.edges_until(end);
        self.catch_up_comparator(end);
        let tifr = [self.timers[0].tifr(), self.timers[1].tifr()];
        let eifr = self.data[EIFR as usize];
        let aci = self.comparator.flag();
        let level = move |s: AdcSource| match s {
            AdcSource::FreeRunning => false,
            AdcSource::Comparator => aci,
            AdcSource::Int0 => eifr & 1 != 0,
            s => s.timer_flag().is_some_and(|(k, bit)| tifr[k] & bit != 0),
        };
        let mut report = AdcReport::default();
        let written = self
            .adc
            .write(address, value, mask, edge, &level, &mut report);
        self.take_adc_report(report);
        self.watch_adc_sources();
        self.refresh_analog_due();
        written.map_err(|what| AvrError::Reserved {
            address: self.address(),
            what,
        })
    }

    /// An ADC register as an instruction starting now reads it.
    fn read_adc(&mut self, address: u16) -> u8 {
        // (A program waits for a conversion by reading ADCSRA over and over: between
        // events there is nothing to bring up to date.)
        if self.now >= self.analog_due || self.adc.listens_to().is_some() {
            self.catch_up_analog(self.now);
        }
        let mut report = AdcReport::default();
        let value = self.adc.read(address, &mut report);
        self.take_adc_report(report);
        value
    }

    /// An ADC register now, without side effects.
    fn peek_adc(&self, address: u16) -> u8 {
        if self.now >= self.analog_due || self.adc.listens_to().is_some() {
            let mut copy = self.clone();
            copy.catch_up_analog(copy.now);
            return copy.adc.peek(address);
        }
        self.adc.peek(address)
    }

    // --- The analog comparator (DS40002061B §23) ---

    /// Brings the comparator's synchronizer up to tick `t`: the rises of ACI on the way
    /// are the ADC's trigger when it listens to the comparator.
    fn catch_up_comparator(&mut self, t: Ticks) {
        let risen = self.comparator.catch_up(t, &self.clock);
        if !risen.is_empty() && self.adc.listens_to() == Some(AdcSource::Comparator) {
            for seen in risen {
                self.adc
                    .raise(AdcSource::Comparator, self.clock.edges_until(seen));
            }
            self.refresh_analog_due();
        }
        self.refresh_comparator_due();
    }

    /// When the comparator next shows a change, and when it shows one something waits
    /// for: its interrupt, or the ADC's trigger.
    fn refresh_comparator_due(&mut self) {
        let next = self
            .comparator
            .next_event(&self.clock)
            .unwrap_or(Ticks::MAX);
        self.comparator_seen_due = next;
        let waited =
            self.comparator.enabled() || self.adc.listens_to() == Some(AdcSource::Comparator);
        self.comparator_due = if waited { next } else { Ticks::MAX };
    }

    /// From `at` on, the comparator reads what ACSR, ACME, ADEN, PRADC and MUX2:0 select
    /// (Table 23-1): ADC`n` with ACME set while the ADC is off and not stopped. One the
    /// package does not have (ADC6 and ADC7 in the 28-pin one) is an error.
    fn reselect_comparator(&mut self, at: Ticks) {
        let stopped = u16::from(self.data[PRR as usize]) & PRADC != 0;
        let acme = (self.adc.acme() && !self.adc.is_enabled() && !stopped).then(|| self.adc.mux());
        if let Some(mux) = acme
            && self.comparator.chosen(Some(mux)).is_some()
            && let Some(what) = analog::missing_channel(
                mux,
                &Self::adc_kind(&self.setup),
                "the analog comparator compares with",
            )
        {
            self.fail(AvrError::Forbidden {
                address: self.address(),
                what,
            });
            return;
        }
        self.comparator.reselect(acme, at);
        self.refresh_comparator_due();
    }

    /// A store to ACSR ending at `end`: the comparator brought up to `end` as it was,
    /// then takes it.
    fn write_comparator(&mut self, value: u8, mask: u8, end: Ticks) -> Result<(), AvrError> {
        self.catch_up_comparator(end);
        let written = self.comparator.write(value, mask, end);
        let written = written.map_err(|what| AvrError::Reserved {
            address: self.address(),
            what,
        })?;
        if let Some(what) = written.warning
            && self.warns_first("ACSR", what)
        {
            self.warnings.push(Warning::Analog {
                ticks: self.now,
                register: "ACSR",
                what,
            });
        }
        self.reselect_comparator(end);
        Ok(())
    }

    /// ACSR as an instruction starting now reads it.
    fn read_comparator(&mut self) -> u8 {
        self.catch_up_comparator(self.now);
        self.comparator.read()
    }

    /// ACSR now, without side effects.
    fn peek_comparator(&self) -> u8 {
        let mut copy = self.comparator.clone();
        copy.catch_up(self.now, &self.clock);
        copy.read()
    }

    /// Whether the comparator's output may take the place of pin `s` of timer `k`: ICP1
    /// (ACIC).
    fn comparator_captures(&self, k: usize, s: usize) -> bool {
        k == TIMER1 && s == CAPTURE && self.comparator.ever_captures()
    }

    /// Whether pin `s` of timer `k`, at `at`, may have changed at or after `from`: ICP1's
    /// input is the comparator's output while ACIC routes it there.
    fn timer_pin_changed_since(&self, k: usize, s: usize, at: (usize, u8), from: Ticks) -> bool {
        self.ports[at.0].changed_since(at.1, from)
            || (self.comparator_captures(k, s)
                && (self.comparator.next_output_change(from).is_some()
                    || self.comparator.acic_change_from(from).is_some()))
    }

    /// The first tick at or after `from` at which the input of pin `s` of timer `k`, at
    /// `at`, may change.
    fn timer_pin_next_change(
        &self,
        k: usize,
        s: usize,
        at: (usize, u8),
        from: Ticks,
    ) -> Option<Ticks> {
        let port = self.ports[at.0].next_change_from(at.1, from);
        if !self.comparator_captures(k, s) {
            return port;
        }
        [
            port,
            self.comparator.next_output_change(from),
            self.comparator.acic_change_from(from),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The input of pin `s` of timer `k`, at `at`, at tick `t`.
    fn timer_pin_level(&self, k: usize, s: usize, at: (usize, u8), t: Ticks) -> bool {
        if k == TIMER1 && s == CAPTURE && self.comparator.captures_at(t) {
            self.comparator.output(t)
        } else {
            self.ports[at.0].level(at.1, t)
        }
    }

    // --- The serial interfaces (DS40002061B §19, §20, §21, §22) ---

    /// Brings the serial interfaces up to tick `t`, with the pins they change: those of
    /// `units`, those that read a pin that changed, and those with something to do.
    fn catch_up_serial(&mut self, t: Ticks, units: Units) {
        let edge = self.clock.edges_until(t);
        let units = if self.thorough || !self.setup.joined {
            // (On its own, what one drives another reads.)
            ALL_UNITS
        } else {
            units | self.serial_units_changed() | std::mem::take(&mut self.serial_owing)
        };
        self.advance_serial(edge, units);
        self.refresh_serial_due();
        self.note_serial_read(edge);
    }

    /// Which pins the serial interfaces read now.
    fn refresh_serial_inputs(&mut self) {
        self.serial_inputs = self.serial.input_pins();
        self.serial_reads = self.serial_inputs.all().iter().any(|&pins| pins != 0);
    }

    /// Brings the serial interfaces up to CPU clock edge `edge` one event at a time,
    /// giving the ports the pins each changed before they read on: a TWI reads back the
    /// lines it drives (its own SCL rising, its own bit on SDA). At `edge`, again until
    /// nothing changes: what they changed there sets when they next look.
    fn advance_serial(&mut self, edge: u64, units: Units) {
        // Only the TWI reads back its own pins: the others go in one pass.
        let stepped = self.serial.reads_own_pins();
        let mut last = None;
        loop {
            let to = self
                .serial
                .next_event()
                .filter(|&e| stepped && e < edge && Some(e) > last)
                .unwrap_or(edge);
            let inputs = PinView::<M> {
                ports: &self.ports,
                clock: &self.clock,
            };
            self.serial
                .catch_up(to, units, &inputs, &mut self.serial_report);
            let mut changed = false;
            if !self.serial_report.is_empty() {
                changed = !self.serial_report.pins.is_empty();
                let mut report = std::mem::take(&mut self.serial_report);
                self.take_serial_report(&mut report);
                // (Emptied, with its room.)
                self.serial_report = report;
            }
            if to == edge && !(stepped && changed) {
                break;
            }
            if to < edge {
                last = Some(to);
            }
        }
    }

    /// Whether a pin the serial interfaces read may have changed since they last read it.
    fn serial_inputs_changed(&self) -> bool {
        self.serial_pins_changed().next().is_some()
    }

    /// The ports with such pins, and those pins.
    fn serial_pins_changed(&self) -> impl Iterator<Item = (usize, u8)> {
        // (A still port's changes were all read before it forgot them.)
        let ports = if self.serial_reads {
            self.looked_at()
        } else {
            0
        };
        ports_in::<M>(ports).filter_map(|k| {
            let mask = self.serial_inputs[k];
            if mask == 0 {
                return None;
            }
            let changed = (0..8)
                .filter(|bit| {
                    mask & 1 << bit != 0 && self.ports[k].changed_since(*bit, self.serial_read)
                })
                .fold(0, |pins, bit| pins | 1 << bit);
            (changed != 0).then_some((k, changed))
        })
    }

    /// The serial interfaces that read one of those pins.
    fn serial_units_changed(&self) -> Units {
        self.serial_pins_changed()
            .fold(0, |units, (k, pins)| units | self.serial.readers(k, pins))
    }

    /// The ports to look at for changes: the stirred ones, or without shortcuts all.
    #[inline(always)]
    fn looked_at(&self) -> u16 {
        if self.thorough {
            ALL_PORTS
        } else {
            self.stirred
        }
    }

    /// The first change of a pin the serial interfaces read that they have not read yet: it
    /// may lie ahead.
    fn serial_inputs_change(&self) -> Option<Ticks> {
        let from = self.serial_read;
        let mut first = None;
        for (k, pins) in self.serial_pins_changed() {
            for bit in (0..8).filter(|bit| pins & 1 << bit != 0) {
                // (One the port no longer has is in the past.)
                let at = self.ports[k]
                    .next_change_from(bit, from)
                    .unwrap_or(self.now);
                first = sooner(first, Some(at));
            }
        }
        first
    }

    /// The serial interfaces have read their input pins up to CPU clock edge `edge`: a
    /// change before the latch they read there is no longer theirs to find, and an
    /// input given before it is late ([`Avr::sampled`] moves past it, as for the timers'
    /// pins).
    fn note_serial_read(&mut self, edge: u64) {
        if self.serial_reads {
            let read = PinView::<M> {
                ports: &self.ports,
                clock: &self.clock,
            }
            .latch(edge)
                + 1;
            if read > self.serial_read && self.looked_at() != 0 {
                self.serial_owing |= self.serial_units_changed();
            }
            self.serial_read = self.serial_read.max(read);
            self.sampled = self.sampled.max(read);
        }
    }

    /// What the serial interfaces reported.
    fn take_serial_report(&mut self, report: &mut SerialReport) {
        if report.is_empty() {
            return;
        }
        if let Some(what) = report.forbidden.take() {
            self.fail(AvrError::Forbidden {
                address: self.address(),
                what,
            });
        }
        for (register, peripheral, place) in report.frozen.drain(..) {
            let bit = 1 << (FROZEN_SERIAL + place);
            if self.warned_frozen & bit == 0 {
                self.warned_frozen |= bit;
                self.warnings.push(Warning::Frozen {
                    ticks: self.now,
                    register,
                    peripheral,
                });
            }
        }
        self.show_serial_pins(&mut report.pins);
        for (k, mut framing) in report.framing.drain(..) {
            framing.baud *= self.clock_hz / f64::from(self.clock_division());
            if self.framing[k] != Some(framing) {
                let name = M::CHIP.usarts[k].name;
                // Before the first byte sent so (the frames of one report are alike: a
                // store brings the USART up to date before it changes them).
                self.framing[k] = Some(framing);
                let first = report
                    .events
                    .iter()
                    .find(|(_, w)| usart_sent_by(w, name).is_some());
                let at = first.map_or(self.now, |&(edge, _)| self.clock.edge(edge));
                self.events.push((at, framing.event(name)));
            }
        }
        for (edge, words) in report.events.drain(..) {
            self.events.push((self.clock.edge(edge), words));
        }
        for SerialWarning { register, what } in report.warnings.drain(..) {
            if self.warns_first(register, what) {
                self.warnings.push(Warning::Serial {
                    ticks: self.now,
                    register,
                    what,
                });
            }
        }
    }

    /// Whether the warning `what` about `register` comes for the first time in this run,
    /// and is to be given.
    fn warns_first(&mut self, register: &'static str, what: &'static str) -> bool {
        let first = !self.warned_words.contains(&(register, what));
        if first {
            self.warned_words.push((register, what));
        }
        first
    }

    /// When the serial interfaces' next event is.
    fn refresh_serial_due(&mut self) {
        self.refresh_serial_inputs();
        self.serial_due = self
            .serial
            .next_event()
            .map_or(Ticks::MAX, |e| self.clock.edge(e));
    }

    /// A store to a serial interface's register ending at `end`: they are brought up to
    /// `end` as they were, then take it.
    fn write_serial(
        &mut self,
        address: u16,
        value: u8,
        mask: u8,
        end: Ticks,
    ) -> Result<(), AvrError> {
        let edge = self.clock.edges_until(end);
        self.advance_serial(edge, ALL_UNITS);
        let mut report = SerialReport::default();
        let inputs = PinView::<M> {
            ports: &self.ports,
            clock: &self.clock,
        };
        let written = self
            .serial
            .write(address, value, mask, edge, &inputs, &mut report);
        // Brought up to the same edge again: an interface the store enabled finds the
        // changes already known on the pins it now follows, for its next event. (The
        // next step's start would too; this keeps the due right in between.)
        self.serial.catch_up(edge, ALL_UNITS, &inputs, &mut report);
        self.refresh_serial_inputs();
        self.note_serial_read(edge);
        self.take_serial_report(&mut report);
        self.refresh_serial_due();
        written.map_err(|Fault::Reserved(what)| AvrError::Reserved {
            address: self.address(),
            what,
        })
    }

    /// A serial interface's register at the present tick, without side effects.
    fn peek_serial(&self, address: u16) -> u8 {
        let edge = self.clock.edges_until(self.now);
        if self.now >= self.serial_due || self.serial_reads {
            // On a copy of the whole processor: the ports take the pins they change.
            let mut copy = self.clone();
            copy.advance_serial(edge, ALL_UNITS);
            return copy.serial.peek(address, edge);
        }
        self.serial.peek(address, edge)
    }

    /// A serial interface's register as an instruction starting now reads it.
    fn read_serial(&mut self, address: u16) -> u8 {
        if !self.thorough
            && self.now < self.serial_due
            && Serial::<M>::only_reads(address)
            && !self.serial_inputs_changed()
        {
            // (A program waits for a byte by reading a register over and over: between
            // events there is nothing to bring up to date.)
            let mut report = SerialReport::default();
            let value = self.serial.read(address, 0, &mut report);
            self.take_serial_report(&mut report);
            return value;
        }
        self.catch_up_serial(self.now, ALL_UNITS);
        let mut report = SerialReport::default();
        let value = self
            .serial
            .read(address, self.clock.edges_until(self.now), &mut report);
        self.take_serial_report(&mut report);
        self.refresh_serial_due();
        value
    }

    /// A store to the EEPROM's registers by an instruction ending at `end`: the write or
    /// read it starts, and the CPU's halt after it.
    fn write_eeprom(
        &mut self,
        address: u16,
        value: u8,
        mask: u8,
        end: Ticks,
    ) -> Result<(), AvrError> {
        let close = self.clock.after(end, 4);
        let outcome = self
            .eeprom
            .write(address, value, mask, end, close, 2.0 * self.clock_hz)
            .map_err(|problem| match problem {
                eeprom::Problem::Reserved(what) => AvrError::Reserved {
                    address: self.address(),
                    what,
                },
                eeprom::Problem::Unspecified(what) => AvrError::Unspecified {
                    address: self.address(),
                    what,
                },
            })?;
        self.halt += outcome.halt;
        if let Some((register, what)) = outcome.warning
            && self.warns_first(register, what)
        {
            self.warnings.push(Warning::Eeprom {
                ticks: self.now,
                register,
                what,
            });
        }
        Ok(())
    }

    /// What SLEEP into `mode` refuses, at the SLEEP's end: what the datasheet gives no
    /// outcome for (7g2b's answers A3, A5, A6 and call C9), and the TWI's address watch,
    /// which SimF does not model (answer 6).
    fn check_sleep(&self, mode: SleepMode) -> Result<(), AvrError> {
        let end = self.clock.after(self.now, 1);
        let name = mode.name();
        let unspecified = |what: String| {
            Err(AvrError::Unspecified {
                address: self.address(),
                what,
            })
        };
        let crystal = matches!(
            self.setup.source,
            ClockSource::LowPowerCrystal
                | ClockSource::FullSwingCrystal
                | ClockSource::LowFrequencyCrystal
        );
        if matches!(mode, SleepMode::Standby | SleepMode::ExtendedStandby) && !crystal {
            let section = if mode == SleepMode::Standby {
                "§10.7"
            } else {
                "§10.8"
            };
            return unspecified(format!(
                "SLEEP into {name} with the clock from {:?}: the chip enters it only \"when ... \
                 an external crystal/resonator clock option is selected\" ({section}), and the \
                 datasheet does not say what SLEEP does otherwise",
                self.setup.source
            ));
        }
        if mode.deep() && self.eeprom.busy(end) {
            return unspecified(format!(
                "SLEEP into {name} while an EEPROM write runs: the datasheet does not say \
                 whether the write completes with the clocks stopped (§8.4)"
            ));
        }
        if matches!(mode, SleepMode::PowerDown | SleepMode::Standby) && self.asynch.as2 {
            return unspecified(format!(
                "SLEEP into {name} with Timer2 asynchronous (AS2): its oscillator stops, and \
                 Timer2's registers \"must be considered lost\" after the wake (§18.9)"
            ));
        }
        if matches!(mode, SleepMode::PowerSave | SleepMode::ExtendedStandby)
            && self.asynch.as2
            && self.assr(end) & 0x1f != 0
        {
            return unspecified(format!(
                "SLEEP into {name} while a write to Timer2 is still busy in ASSR: the change \
                 is not effective before the sleep, and the datasheet does not say what \
                 becomes of it (§18.9)"
            ));
        }
        if mode.stops_io() && self.peek_serial(crate::twi::TWCR) & TWEA_TWEN == TWEA_TWEN {
            return Err(AvrError::NotModeled {
                address: self.address(),
                what: "the TWI's address watch in a sleep mode that stops clkIO (TWEN and TWEA \
                       set: its own address would wake the chip)",
            });
        }
        Ok(())
    }

    /// A store to WDTCSR or MCUSR, or WDR, by an instruction ending at `end`: the
    /// watchdog up to the end first (a time-out seen there comes before the store). One
    /// that resets the chip there leaves the store nothing to do: the reset comes at the
    /// next step, whatever the store would have done to the count.
    fn write_watchdog(
        &mut self,
        address: u16,
        value: u8,
        mask: u8,
        end: Ticks,
    ) -> Result<(), AvrError> {
        self.catch_up_watchdog(end);
        if self.watchdog_reset.is_some() {
            return Ok(());
        }
        let wdrf = self.wdrf();
        match address {
            WDR => self.watchdog.restart(end),
            MCUSR => {
                // A plain register (the reset flags; writing 0 clears one): WDRF set
                // turns the watchdog on.
                let byte = &mut self.data[MCUSR as usize];
                *byte = (*byte & !mask | value & mask) & 0x0f;
                let wdrf = self.wdrf();
                self.watchdog.wdrf_written(end, wdrf);
            }
            _ => {
                let close = self.clock.after(end, 4);
                if let Err(what) = self.watchdog.write(value, mask, end, close, wdrf) {
                    return Err(AvrError::Reserved {
                        address: self.address(),
                        what,
                    });
                }
            }
        }
        self.refresh_watchdog_due();
        Ok(())
    }

    /// The stores to the peripherals' registers of the instruction ending at `end`: the
    /// timers count up to `end` as they were, then take theirs; so do the serial
    /// interfaces.
    fn write_io(&mut self, end: Ticks) -> Result<(), AvrError> {
        self.calm = false;
        if end >= self.serial_due {
            self.catch_up_serial(end, 0);
        }
        // The timers before the ADC: the flags they set at the end are the writes' to
        // lose against ("setting wins"), whether the ADC listens to them or not.
        // (With none of their events by the end, stores to the serial interfaces alone need
        // not have them there.)
        let for_serial = !self.thorough
            && end < self.timers_due
            && self
                .io_writes
                .iter()
                .all(|&(address, _, _)| Serial::<M>::owns(address));
        let mut set = if for_serial {
            [0; MAX_TIMERS]
        } else {
            self.catch_up_timers(end)
        };
        if end >= self.analog_due {
            self.catch_up_analog(end);
        }
        // The asynchronous Timer2's flags the CPU sees by the end are there before the
        // writes, as a synchronous timer's set inside the instruction; one seen at the
        // end itself as a flag set then (a clear does not take it).
        let timer2 = &mut self.timers[TIMER2];
        let set2 = &mut set[2];
        self.flags_due.retain(|&(at, address, bits)| {
            let due = address == TIFR2 && at <= end;
            if due {
                timer2.set_flags(bits);
                if at == end {
                    *set2 |= bits;
                }
            }
            !due
        });
        let mut outputs = Vec::new();
        let mut writes = std::mem::take(&mut self.io_writes);
        for (address, value, mask) in writes.drain(..) {
            if Serial::<M>::owns(address) {
                self.write_serial(address, value, mask, end)?;
                continue;
            }
            if address == GTCCR {
                self.write_gtccr(value, mask, end);
                continue;
            }
            if address == ASSR {
                self.write_assr(value, mask, end, &mut outputs)?;
                continue;
            }
            if analog::owns(address) {
                self.write_adc(address, value, mask, end)?;
                // ACME, ADEN and MUX2:0 select the comparator's negative input.
                self.reselect_comparator(end);
                continue;
            }
            if address == analog::ACSR {
                self.write_comparator(value, mask, end)?;
                continue;
            }
            if eeprom::owns(address) {
                self.write_eeprom(address, value, mask, end)?;
                continue;
            }
            if address == WDTCSR || address == WDR || address == MCUSR {
                self.write_watchdog(address, value, mask, end)?;
                continue;
            }
            if address == MCUCR {
                if M::CHIP.bod_sleep {
                    self.write_bods(value & mask, end);
                } else {
                    self.write_jtd(value & JTD, end);
                }
                continue;
            }
            if let Some(didr) = M::CHIP.didr.iter().find(|d| d.address == address) {
                // The inputs are disabled from the end of the write, like a port's.
                let byte = &mut self.data[address as usize];
                *byte = (*byte & !mask | value & mask) & didr.bits;
                let disabled = *byte << didr.shift;
                self.ports[didr.port].set_disabled(disabled, end);
                self.stir(didr.port);
                continue;
            }
            if Self::is_prr(address) {
                let [low, high] = M::CHIP.power_bits.to_le_bytes();
                let prr = &mut self.data[address as usize];
                *prr = (*prr & !mask | value & mask) & if address == PRR { low } else { high };
                let what = "to stop the ADC while it was enabled: the datasheet says \"The ADC \
                            must be disabled before shut down\" (§10.11.3); SimF stops it as it \
                            is";
                if self.apply_power(end) && self.warns_first("PRR", what) {
                    self.warnings.push(Warning::Analog {
                        ticks: self.now,
                        register: "PRR",
                        what,
                    });
                }
                continue;
            }
            let Some((k, reg)) = Self::timer_register(address) else {
                continue;
            };
            if self.timers[k].is_frozen() {
                self.warn_frozen(k, address);
                continue;
            }
            if k == TIMER2
                && self.asynch.as2
                && let Some(i) = LATCHED.iter().position(|&(r, _)| r == reg)
            {
                self.latch(i, address, value, mask, end)?;
                continue;
            }
            let edge = self.timer_edges_until(k, end);
            let mut report = Report::default();
            let written = self.timers[k].write(reg, value, mask, edge, set[k], &mut report);
            self.take_report(k, report, &mut outputs);
            if let Err(Problem::Reserved(what)) = written {
                return Err(AvrError::Reserved {
                    address: self.address(),
                    what,
                });
            }
        }
        self.io_writes = writes;
        if !for_serial {
            self.show_outputs(outputs);
            self.refresh_timers_due();
        }
        Ok(())
    }

    /// Whether data address `address` is PRR, or PRR1 on a chip that has it.
    fn is_prr(address: u16) -> bool {
        address == PRR || (address == PRR1 && M::CHIP.power_bits > 0xff)
    }

    /// The units stopped, as PRR's bits (PRR1's 8 places to the left): PRR's own, and
    /// those the sleep mode stops.
    fn power(&self) -> u16 {
        let high = if M::CHIP.power_bits > 0xff {
            u16::from(self.data[PRR1 as usize]) << 8
        } else {
            0
        };
        high | u16::from(self.data[PRR as usize]) | self.sleeping.map_or(0, |s| s.mode.gate())
    }

    /// The units [`Avr::power`] stops, from `end` on (the timers brought up to `end`
    /// already): the timers, the serial interfaces and the ADC are brought up to `end` as
    /// they were, then stopped or let go; the comparator's input is chosen again (PRADC
    /// takes the ADC multiplexer from it). Returns whether the ADC was stopped while
    /// enabled.
    fn apply_power(&mut self, end: Ticks) -> bool {
        self.refreeze();
        let stop = self.power();
        self.catch_up_serial(end, ALL_UNITS);
        let inputs = PinView::<M> {
            ports: &self.ports,
            clock: &self.clock,
        };
        let edge = self.clock.edges_until(end);
        self.serial.set_power(stop, edge, &inputs);
        let mut report = SerialReport::default();
        self.serial.catch_up(edge, ALL_UNITS, &inputs, &mut report);
        self.take_serial_report(&mut report);
        self.refresh_serial_due();
        self.catch_up_analog(end);
        let stopped_enabled = self.adc.set_power(stop & PRADC != 0, edge);
        self.watch_adc_sources();
        self.refresh_analog_due();
        self.reselect_comparator(end);
        self.refresh_timers_due();
        stopped_enabled
    }

    /// SLEEP ends at `end`: the units the mode stops are brought up to `end` and stand
    /// still from there (Table 10-1), with the warning A8 for one stopped with work under
    /// way; in Idle and ADC Noise Reduction an ADC conversion starts as the CPU halts
    /// (§24.6).
    fn enter_sleep(&mut self, end: Ticks) {
        self.calm = false;
        let edge = self.clock.edges_until(end);
        let clamp = self.clamped();
        let Some(sleep) = &mut self.sleeping else {
            return;
        };
        sleep.edge = edge;
        sleep.from = end;
        let mode = sleep.mode;
        if sleep.bod_off {
            self.bod_off = Some((end, Ticks::MAX));
        }
        if mode.deep() {
            // What the synchronizer latches by the SLEEP's end, while the clock still
            // runs, is latched now, unclamped: its flags come at their ticks, as those
            // latched before (a change at the SLEEP's own falling edge would otherwise
            // wait for an edge of the stopped clock forever).
            self.latch_pins(end - 1);
            // The clamped pins' latches read 0 from here, setting no flag: no clock runs
            // to see the change (C5).
            if let Some(sleep) = &mut self.sleeping {
                sleep.clamp = clamp;
            }
            for (latched, clamp) in self.latched.all_mut().iter_mut().zip(clamp) {
                *latched &= !clamp;
            }
        }
        self.catch_up_analog(end);
        if !mode.deep() {
            self.adc.sleep(edge);
            self.refresh_analog_due();
        }
        if mode.gate() == 0 {
            return;
        }
        self.warn_asleep(mode);
        self.catch_up_timers(end);
        if mode.deep() && self.asynch.as2 {
            // What TCNT2 reads after the wake, for a while (C10).
            self.tcnt2_stale = Some((self.tcnt2_at(end), Ticks::MAX));
        }
        self.catch_up_comparator(end);
        self.comparator.freeze();
        self.refresh_comparator_due();
        self.apply_power(end);
        if mode.stops_oscillator() {
            // No edge from here until the wake-up's start-up ends (C2).
            self.clock.stop(end);
        }
        // The watchdog acts at its own ticks now.
        self.refresh_watchdog_due();
    }

    /// The pins the deep sleep modes clamp, by port (§10.10.6, A4): all but the external
    /// interrupts' enabled in EIMSK, and the pins PCMSKk enables whose PCIEk is set.
    fn clamped(&self) -> [u8; MAX_PORTS] {
        let pcicr = self.data[PCICR as usize];
        let mut clamp = [0xff; MAX_PORTS];
        for pins in M::CHIP.pin_changes {
            if pcicr & 1 << pins.group != 0 {
                let mask = self.data[PCMSK0 as usize + pins.group];
                clamp[pins.port] &= !pins.enabled(mask);
            }
        }
        let eimsk = self.data[EIMSK as usize];
        for (n, &(port, bit)) in M::CHIP.external.iter().enumerate() {
            if eimsk & 1 << n != 0 {
                clamp[port] &= !(1 << bit);
            }
        }
        clamp
    }

    /// INTn's sense control, ISCn1:0: 00 a low level, 01 any edge, 10 a falling one, 11 a
    /// rising one.
    fn sense(&self, n: usize) -> u8 {
        self.data[EICRA as usize + n / 4] >> (2 * (n % 4)) & 0b11
    }

    /// Whether a pin change at `t` reaches the interrupt logic asynchronously (A2, C3):
    /// asleep in a mode that stops clkIO, a change the synchronizer did not latch before
    /// the SLEEP ended, before the CPU clock runs again.
    fn asynchronous(&self, t: Ticks) -> bool {
        self.sleeping.is_some_and(|s| {
            s.mode.stops_io()
                && s.restart.is_none_or(|r| t < r)
                && self.clock.falling_from(t) >= s.from
        })
    }

    /// The flags a change of the pins `changed` of port `k` to `levels` sets: the PCIF of
    /// a changed pin its PCMSK enables, and for INTn's pin the INTF of an edge that its
    /// sense control selects; as PCIFR's and EIFR's bits.
    fn flags_of(&self, k: usize, changed: u8, levels: u8) -> (u8, u8) {
        let mut pcif = 0;
        for pins in M::CHIP.pin_changes.iter().filter(|p| p.port == k) {
            let mask = self.data[PCMSK0 as usize + pins.group];
            if changed & pins.enabled(mask) != 0 {
                pcif |= 1 << pins.group;
            }
        }
        let mut intf = 0;
        for (n, &(port, bit)) in M::CHIP.external.iter().enumerate() {
            if port != k || changed & 1 << bit == 0 {
                continue;
            }
            let high = levels & 1 << bit != 0;
            let fires = match self.sense(n) {
                0b01 => true,
                0b10 => !high,
                0b11 => high,
                _ => false,
            };
            if fires {
                intf |= 1 << n;
            }
        }
        (pcif, intf)
    }

    /// Port `k`'s latch takes `levels` at `at` with no clock (asleep, A2, C4; or as the
    /// clamp lets go, C5): the flags the change selects are set at once, and a request
    /// they or a low level make begins the wake-up there.
    fn latch_asynchronously(&mut self, k: usize, at: Ticks, levels: u8) {
        let changed = levels ^ self.latched[k];
        self.latched[k] = levels;
        if changed == 0 {
            return;
        }
        let (pcif, intf) = self.flags_of(k, changed, levels);
        // Without the I/O clock only INT3:0 detect an edge (DS40002211A §15; the
        // ATmega328P has no other).
        let intf = intf & 0x0f;
        self.data[PCIFR as usize] |= pcif;
        if intf != 0 {
            self.set_eifr(at, intf);
        }
        if self.sleeping.is_some() && self.pending() != 0 {
            self.wake_edge(at);
        }
    }

    /// Asleep, an interrupt is requested at `w`: the rising edge `r` where the CPU clock
    /// runs again (C2, A7), decided once. Idle and ADC Noise Reduction: the next edge.
    /// Power-down and Power-save: the oscillator starts at its first edge at or after `w`
    /// (the even ticks) and runs its start-up, [`CoreSetup::wake_cycles`]; the CPU clock
    /// starts there. Standby and Extended Standby: the first edge at or after six of its
    /// cycles from there. The four-cycle halt follows `r` (§10.1).
    fn wake_edge(&mut self, w: Ticks) -> Ticks {
        let Some(sleep) = self.sleeping else {
            return self.clock.edge_from(w);
        };
        if let Some(r) = sleep.restart {
            return r;
        }
        let oscillator = (w + 1) & !1;
        // With the BOD off, the wake-up takes 60 µs at least (§10.2), from the
        // oscillator's edge, to a source edge.
        let span = |cycles: u32| {
            let span = 2 * Ticks::from(cycles);
            if sleep.bod_off {
                let bod = ticks_of(BOD_WAKE_UP, 2.0 * self.clock_hz);
                span.max((bod + 1) & !1)
            } else {
                span
            }
        };
        let r = match sleep.mode {
            SleepMode::Idle => return self.clock.edge_from(w),
            // The clock runs on: its first edge from here (a pin's change at an edge is
            // seen asynchronously just after it, the wait being past it).
            SleepMode::AdcNoiseReduction => self.clock.edge_from(w.max(self.now)),
            SleepMode::PowerDown | SleepMode::PowerSave => {
                let r = oscillator + span(self.setup.wake_cycles);
                self.clock.restart(r, 1 << self.clkps);
                r
            }
            SleepMode::Standby | SleepMode::ExtendedStandby => {
                self.clock.edge_from(oscillator + span(6))
            }
        };
        self.sleeping = Some(Sleep {
            restart: Some(r),
            ..sleep
        });
        if let Some((_, end)) = &mut self.bod_off
            && sleep.bod_off
        {
            *end = r;
        }
        r
    }

    /// The CPU clock runs again at rising edge `r` after `sleep`: the units the mode
    /// stopped go on from there. The timers' prescalers count clkIO, which stood still
    /// too: their taps come later by the edges it stood still.
    fn wake(&mut self, sleep: Sleep, r: Ticks) {
        self.calm = false;
        if sleep.mode.gate() == 0 {
            return;
        }
        // The stopped timers up to `r`, counting nothing on the way.
        self.catch_up_timers(r);
        let stopped = self.clock.edges_until(r) - sleep.edge;
        self.prescalers[0].shift(stopped);
        if !self.asynch.as2 {
            self.prescalers[1].shift(stopped);
        }
        if let Some((_, restart)) = &mut self.tcnt2_stale
            && *restart == Ticks::MAX
        {
            *restart = r;
        }
        self.comparator.thaw(r, &self.clock);
        self.refresh_comparator_due();
        self.apply_power(r);
        // The watchdog is seen at the CPU clock's edges again.
        self.refresh_watchdog_due();
        // The clamp lets go: the latches take the clamped pins' levels, and a 0 → 1
        // there sets the flags of a rising edge or any change (§14.2.5, C5). A change
        // after `r` goes through the synchronizer.
        for k in 0..M::CHIP.ports.len() {
            let clamp = sleep.clamp[k];
            if clamp != 0 {
                let levels = self.latched[k] & !clamp | self.ports[k].peek_pins(r) & clamp;
                self.latch_asynchronously(k, r, levels);
            }
        }
    }

    /// SLEEP into `mode` stops units with work under way: the warning A8, once per unit
    /// per run. A unit PRR stops already is not stopped by the sleep.
    fn warn_asleep(&mut self, mode: SleepMode) {
        let mut units = self.serial.busy_units();
        units.push(("the ADC", mode.deep() && self.adc.converting()));
        for (k, (unit, busy)) in units.into_iter().enumerate() {
            if busy && self.warned_asleep & 1 << k == 0 {
                self.warned_asleep |= 1 << k;
                self.warnings.push(Warning::Asleep {
                    ticks: self.now,
                    unit,
                    mode: mode.name(),
                });
            }
        }
    }

    /// The timers PRR's PRTIMn or the sleep mode stop, which have been brought up to date
    /// (§10.9): from here on they count nothing, and from where they are when let go.
    /// PRTIM2 stops Timer2 "in synchronous mode (AS2 is 0)" only; so does a sleep mode
    /// (Timer2 asynchronous runs on its own clock).
    fn refreeze(&mut self) {
        let stop = self.power();
        for (k, spec) in M::CHIP.timers.iter().enumerate() {
            let asynchronous = k == TIMER2 && self.asynch.as2;
            self.timers[k].set_frozen(stop & spec.power != 0 && !asynchronous);
        }
    }

    /// A read or write of a register of timer `k`, which PRR stops: the first time, a
    /// warning.
    fn warn_frozen(&mut self, k: usize, address: u16) {
        if self.warned_frozen & 1 << k == 0 {
            self.warned_frozen |= 1 << k;
            self.warnings.push(Warning::Frozen {
                ticks: self.now,
                register: M::CHIP.timers[k].register_name(address),
                peripheral: M::CHIP.timers[k].name,
            });
        }
    }

    /// A store to the asynchronous Timer2's register `i` of [`LATCHED`], ending at `end`
    /// (§18.9): the value waits in its temporary register, latched at the second rising
    /// edge of the clock after `end`, an edge at `end` itself not counted; its busy flag
    /// is set meanwhile. A store while it is set is an error.
    fn latch(
        &mut self,
        i: usize,
        address: u16,
        value: u8,
        mask: u8,
        end: Ticks,
    ) -> Result<(), AvrError> {
        let name = LATCHED[i].1;
        if self.asynch.latches[i].is_some() {
            let flag = ["TCN2UB", "OCR2AUB", "OCR2BUB", "TCR2AUB", "TCR2BUB"][i];
            return Err(AvrError::Forbidden {
                address: self.address(),
                what: format!(
                    "a write to {name} while its busy flag {flag} in ASSR is set: its value \
                     \"might get corrupted and cause an unintentional interrupt\" (§18.11.8)"
                ),
            });
        }
        let old = self.peek_timer(address);
        let at = self.timer_edges_until(2, end) + 2;
        self.asynch.latches[i] = Some((old & !mask | value & mask, at));
        self.asynch.writers[i] = self.address();
        Ok(())
    }

    /// The value waiting to be latched into the asynchronous Timer2's register `reg`, as
    /// it reads: OCR2x and TCCR2x read their temporary register, TCNT2 the counter
    /// (§18.11.8).
    fn waiting(&self, reg: timer::Reg) -> Option<u8> {
        let i = LATCHED.iter().position(|&(r, _)| r == reg)?;
        let (value, _) = self.asynch.latches[i]?;
        match reg {
            timer::Reg::Tcnt => None,
            // FOC2A/B read 0; the reserved bits too.
            timer::Reg::Tccra => Some(value & 0xf3),
            timer::Reg::Tccrb => Some(value & 0x0f),
            _ => Some(value),
        }
    }

    /// ASSR at tick `t`: EXCLK, AS2, and the busy flags of the writes not latched by then.
    fn assr(&self, t: Ticks) -> u8 {
        let mut value = (u8::from(self.asynch.exclk) * EXCLK) | (u8::from(self.asynch.as2) * AS2);
        for (i, latch) in self.asynch.latches.iter().enumerate() {
            if let Some((_, e)) = *latch
                && self.timer_tick(2, e).is_none_or(|at| at > t)
            {
                value |= 0x10 >> i;
            }
        }
        value
    }

    /// GTCCR at tick `t`: PSRASY, written while asynchronous, reads 1 until the
    /// prescaler's reset.
    fn gtccr(&self, t: Ticks) -> u8 {
        match self.asynch.psrasy.and_then(|e| self.timer_tick(2, e)) {
            Some(at) if at <= t => self.gtccr & !PSRASY,
            _ => self.gtccr,
        }
    }

    /// A store to ASSR ending at `end` (§18.11.8), Timer2 brought up to it. EXCLK may not
    /// change while AS2 is set; AS2 needs the timer oscillator, and a CPU clock more
    /// than four times faster. When AS2 changes, Timer2 keeps its registers and its
    /// count, and counts the new clock from `end`: a write on its way completes there,
    /// the prescaler restarts there (the rulings; the datasheet says only that the
    /// registers "might be corrupted", and a warning says so when the clock ran or a
    /// write was on its way).
    fn write_assr(
        &mut self,
        value: u8,
        mask: u8,
        end: Ticks,
        outputs: &mut Vec<(Ticks, Output)>,
    ) -> Result<(), AvrError> {
        let old = self.assr(end) & (EXCLK | AS2);
        let new = (old & !mask | value & mask) & (EXCLK | AS2);
        let (as2, exclk) = (new & AS2 != 0, new & EXCLK != 0);
        // EXCLK may change with AS2 cleared in the same write, the mirror of setting both
        // together (the ruling); not while AS2 stays set.
        if self.asynch.as2 && as2 && exclk != self.asynch.exclk {
            return Err(AvrError::Forbidden {
                address: self.address(),
                what: "a change of ASSR's EXCLK while AS2 is set (§18.11.8: \"Writing to \
                       EXCLK should be done before asynchronous operation is selected\")"
                    .into(),
            });
        }
        if as2 && !self.asynch.as2 {
            let Some(oscillator) = self.setup.timer_oscillator else {
                return Err(AvrError::Forbidden {
                    address: self.address(),
                    what: "Timer/Counter2's asynchronous clock (ASSR's AS2) with a clock \
                           source other than the calibrated internal RC oscillator (§9.10: \
                           \"the Timer/Counter Oscillator can only be used when the \
                           Calibrated Internal RC Oscillator is selected as system clock \
                           source\")"
                        .into(),
                });
            };
            if !exclk && !oscillator.allows_cycle(self.cycle_ticks()) {
                return Err(self.too_slow());
            }
        }
        if as2 == self.asynch.as2 {
            self.asynch.exclk = exclk;
            return Ok(());
        }
        let busy = self.asynch.latches.iter().any(Option::is_some);
        if (busy || self.timers[TIMER2].running()) && self.warns_first("ASSR", "AS2") {
            self.warnings.push(Warning::As2Changed { ticks: self.now });
        }
        // The writes on their way complete at the change, on the old clock.
        let edge = self.timer_edges_until(2, end);
        let mut report = Report::default();
        for (i, &(reg, _)) in LATCHED.iter().enumerate() {
            if let Some((v, _)) = self.asynch.latches[i].take()
                && let Err(Problem::Reserved(what)) =
                    self.timers[TIMER2].write(reg, v, 0xff, edge, 0, &mut report)
            {
                return Err(AvrError::Reserved {
                    address: self.address(),
                    what,
                });
            }
        }
        self.take_report(2, report, outputs);
        // A PSRASY on its way is done by the restart.
        if self.asynch.psrasy.take().is_some() {
            self.gtccr &= !PSRASY;
        }
        self.asynch.as2 = as2;
        self.asynch.exclk = exclk;
        if as2 && exclk {
            // TOSC1 is read from here on: its edges before do not count.
            self.asynch.read_to = end + 1;
            let (port, bit) = Self::tosc1();
            self.asynch.tosc1 = self.ports[port].outside_level(bit, end);
        }
        let edge = self.timer_edges_until(2, end);
        self.timers[TIMER2].rebase(edge);
        self.timers[TIMER2].set_deferred(as2);
        self.prescalers[1].reset(edge);
        // PRTIM2 stops the synchronous Timer2 only.
        self.refreeze();
        let (port, bit) = Self::tosc1();
        // TOSC2 is in the same port.
        let pins = 1 << bit | 1 << M::CHIP.tosc2;
        // TOSC1 and TOSC2 leave their port, EXCLK or not (Table 14-4: PUOE and DDOE are AS2
        // for both; the ruling), or come back.
        if as2 {
            self.ports[port].take(pins, end);
        } else {
            self.ports[port].give(pins, end);
        }
        self.ports_written = ALL_PORTS;
        self.stir(port);
        Ok(())
    }

    /// The error of a CPU clock not more than four times the timer oscillator's.
    fn too_slow(&self) -> AvrError {
        AvrError::Forbidden {
            address: self.address(),
            what: "Timer/Counter2 asynchronous with a CPU clock not more than four times its \
                   clock (§18.9: \"The CPU main clock frequency must be more than four times \
                   the Oscillator frequency\")"
                .into(),
        }
    }

    /// A write to GTCCR ending at `end` (§17.4.1, §18.11.9): PSRSYNC and PSRASY reset
    /// their prescalers, and read 0 again at once; with TSM set they keep what is
    /// written, holding the resets, until TSM is written 0. Asynchronously, PSRASY resets
    /// Timer2's prescaler at the next edge of its clock, and reads 1 until then.
    fn write_gtccr(&mut self, value: u8, mask: u8, end: Ticks) {
        let new = (self.gtccr & !mask | value & mask) & (TSM | PSRASY | PSRSYNC);
        let tsm = new & TSM != 0;
        if tsm {
            // TSM holds the reset from now on: a PSRASY on its way is held with it, "not
            // cleared by hardware if the TSM bit is set" (§18.11.9).
            self.asynch.psrasy = None;
        }
        for (k, bit) in [(0, PSRSYNC), (1, PSRASY)] {
            let on = new & bit != 0;
            let edge = self.timer_edges_until(if k == 0 { 0 } else { 2 }, end);
            let prescaler = &mut self.prescalers[k];
            if tsm {
                prescaler.hold(on, edge);
            } else {
                prescaler.hold(false, edge);
                if on {
                    if k == 1 && self.asynch.as2 {
                        self.asynch.psrasy.get_or_insert(edge + 1);
                    } else {
                        prescaler.reset(edge);
                    }
                }
            }
        }
        self.gtccr = if tsm {
            new
        } else if self.asynch.psrasy.is_some() {
            PSRASY
        } else {
            0
        };
    }

    /// A timer's register as an instruction starting now reads it.
    fn read_timer(&mut self, address: u16, k: usize, reg: timer::Reg) -> u8 {
        // With EXCLK, an edge on TOSC1 at now is read here: its events are due now.
        self.sample_tosc1(self.now);
        if self.now >= self.timers_due {
            self.catch_up_timers(self.now);
        }
        if self.timers[k].is_frozen() {
            // "the I/O registers can not be read or written" (§10.9): 0 (the ruling).
            self.warn_frozen(k, address);
            return 0;
        }
        if k == TIMER2
            && let Some(value) = self.waiting(reg)
        {
            return value;
        }
        if address == TCNT2 && self.tcnt2_stale.is_some() {
            match self.stale_tcnt2(self.now) {
                Some(value) => return value,
                None => self.tcnt2_stale = None,
            }
        }
        // No event is left up to now: this only counts.
        let mut outputs = Vec::new();
        self.catch_up_timer(k, self.now, &mut outputs);
        debug_assert!(outputs.is_empty());
        self.timers[k].read(reg)
    }

    /// A timer's register at the present tick, without side effects.
    fn peek_timer(&self, address: u16) -> u8 {
        let Some((k, reg)) = Self::timer_register(address) else {
            return 0;
        };
        if self.timers[k].is_frozen() {
            return 0;
        }
        if k == TIMER2
            && let Some(value) = self.waiting(reg)
        {
            return value;
        }
        if address == TCNT2
            && let Some(value) = self.stale_tcnt2(self.now)
        {
            return value;
        }
        if k == 2 && self.asynch.as2 && self.asynch.exclk && self.asynch.read_to <= self.now {
            // As a read now would: with TOSC1's edges up to now.
            let mut copy = self.clone();
            copy.sample_tosc1(copy.now);
            return copy.peek_timer(address);
        }
        let mut timer = self.timers[k];
        let edge = self.timer_edges_until(k, self.now);
        timer.catch_up(
            edge,
            &self.prescalers[prescaler_of(k)],
            self.inputs_of(k),
            &mut Report::default(),
        );
        timer.peek(reg)
    }

    /// The tick up to which it has sampled its pins: an input may change from there on
    /// without changing what it has done.
    pub(crate) fn sampled(&self) -> Ticks {
        self.sampled
    }

    /// The clock's division: 1, 2, 4 … 256 (CLKPR's CLKPS, from reset by CKDIV8).
    pub fn clock_division(&self) -> u32 {
        1 << self.clkps
    }

    /// MCUCR as it reads at `t`: BODSE in its window, BODS while it is set.
    fn mcucr(&self, t: Ticks) -> u8 {
        let bit = |until: Option<Ticks>, mask: u8| {
            if until.is_some_and(|u| t < u) {
                mask
            } else {
                0
            }
        };
        self.data[MCUCR as usize] | bit(self.bodse_until, BODSE) | bit(self.bods_until, BODS)
    }

    /// A store of `bits` (BODS and BODSE as written) to MCUCR by an instruction ending at
    /// `end` (§10.11.2): both set open a window of four cycles (counted as CLKPCE's, C8),
    /// in which BODS set with BODSE clear sets BODS, which clears itself three cycles
    /// later; anything else is ignored.
    fn write_bods(&mut self, bits: u8, end: Ticks) {
        let open = self.bodse_until.is_some_and(|close| end <= close);
        if bits == BODS | BODSE {
            // Rewriting it in its window neither extends nor clears it.
            if !open {
                self.bodse_until = Some(self.clock.after(end, 4));
            }
        } else if bits == BODS && open {
            self.bodse_until = None;
            self.bods_until = Some(self.clock.after(end, 3));
        }
    }

    /// A store of `bit` (JTD as written) to MCUCR by an instruction ending at `end`: it
    /// takes the value that is stored twice within four cycles (DS40002211A §28.6.2;
    /// counted as BODS's). SimF has no JTAG interface, so nothing else follows it.
    fn write_jtd(&mut self, bit: u8, end: Ticks) {
        let byte = &mut self.data[MCUCR as usize];
        if *byte & JTD == bit {
            self.jtd_until = None;
        } else if self.jtd_until.take().is_some_and(|close| end <= close) {
            *byte = *byte & !JTD | bit;
        } else {
            self.jtd_until = Some(self.clock.after(end, 4));
        }
    }

    /// The last time the BOD was off, asleep: from the SLEEP's end to the restart
    /// (`Ticks::MAX` until a wake-up decides it); what a brown-out does then is not
    /// seen (C8).
    pub(crate) fn bod_off(&self) -> Option<(Ticks, Ticks)> {
        self.bod_off
    }

    /// CLKPR as it reads at `t`.
    fn clkpr(&self, t: Ticks) -> u8 {
        let open = self.clkpce_until.is_some_and(|close| t < close);
        self.clkps | if open { CLKPCE } else { 0 }
    }

    /// A store of `value` to CLKPR by an instruction ending at `end` (DS40002061B §9.12.2):
    /// CLKPCE is set only with the other bits written 0, and lets CLKPS be written in the
    /// four cycles after, by a store with CLKPCE 0; anything else is ignored.
    fn write_clkpr(&mut self, value: u8, end: Ticks) -> Result<(), AvrError> {
        let open = self.clkpce_until.is_some_and(|close| end <= close);
        if value & CLKPCE != 0 {
            // Rewriting it in its window neither extends nor clears it.
            if value & !CLKPCE == 0 && !open {
                self.clkpce_until = Some(self.clock.after(end, 4));
            }
            return Ok(());
        }
        if !open {
            return Ok(());
        }
        let clkps = value & 0x0f;
        if clkps > 8 {
            return Err(AvrError::Reserved {
                address: self.address(),
                what: format!("the reserved CLKPS value {clkps:04b} (Table 9-17)"),
            });
        }
        self.clkpce_until = None;
        // Timer2 asynchronous needs a CPU clock more than four times its own (§18.9).
        if self.asynch.as2
            && !self.asynch.exclk
            && let Some(oscillator) = self.setup.timer_oscillator
            && !oscillator.allows_cycle(2 << clkps)
        {
            return Err(self.too_slow());
        }
        if clkps != self.clkps {
            self.clkps = clkps;
            self.clock.divide(end, 1 << clkps);
        }
        Ok(())
    }

    /// The program counter, in words.
    pub fn pc(&self) -> M::Pc {
        M::Pc::from_u32(self.pc)
    }

    /// Moves the program counter (words).
    pub fn set_pc(&mut self, pc: M::Pc) {
        self.pc = pc.to_u32() & Self::PC_MASK;
    }

    /// The CPU cycles since the program started.
    pub fn cycle(&self) -> u64 {
        self.cycle
    }

    /// The time, in ticks (half periods of the clock source): where the next instruction
    /// starts. On its own, from reset, undivided, twice the cycles.
    pub fn ticks(&self) -> Ticks {
        self.now
    }

    /// Register `r` (0–31).
    pub fn register(&self, r: usize) -> u8 {
        self.data[r]
    }

    /// Sets register `r` (0–31).
    pub fn set_register(&mut self, r: usize, value: u8) {
        self.data[r] = value;
    }

    /// The status register.
    pub fn sreg(&self) -> u8 {
        self.data[SREG as usize]
    }

    /// Sets the status register.
    pub fn set_sreg(&mut self, value: u8) {
        self.data[SREG as usize] = value;
    }

    /// The stack pointer.
    pub fn sp(&self) -> u16 {
        u16::from(self.data[SPL as usize]) | u16::from(self.data[SPH as usize]) << 8
    }

    /// The byte at data address `address`, without side effects: a PINx register gives
    /// its pins' levels at the present tick, not as the synchronizer delays them.
    pub fn data(&self, address: u16) -> u8 {
        // Interrupt flags due by now, which the next step sets first.
        let due = self
            .flags_due
            .iter()
            .filter(|&&(at, a, _)| a == address && at <= self.now)
            .fold(0, |m, &(_, _, bits)| m | bits);
        due | match M::CHIP.port_register(address) {
            Some((k, 0)) => self.ports[k].peek_pins(self.now),
            Some((k, 1)) => self.ports[k].ddr,
            Some((k, _)) => self.ports[k].port,
            None if address == CLKPR => self.clkpr(self.now),
            None if address == MCUCR => self.mcucr(self.now),
            None if address == GTCCR => self.gtccr(self.now),
            None if address == ASSR => self.assr(self.now),
            None if Self::timer_register(address).is_some() => self.peek_timer(address),
            None if Serial::<M>::owns(address) => self.peek_serial(address),
            None if analog::owns(address) => self.peek_adc(address),
            None if address == analog::ACSR => self.peek_comparator(),
            None if eeprom::owns(address) => self.eeprom.read(address, self.now),
            None if address == WDTCSR => {
                // The time-outs seen by now, on a copy.
                let mut watchdog = self.watchdog.clone();
                let wdrf = self.wdrf();
                watchdog.catch_up(self.now, wdrf, self.watchdog_sync());
                watchdog.read(self.now, wdrf)
            }
            None => self.data[address as usize],
        }
    }

    /// Writes the byte at data address `address` directly, for loading memory: no
    /// register's side effect runs (a port register is not written).
    pub fn set_data(&mut self, address: u16, value: u8) {
        self.calm = false;
        self.data[address as usize] = value;
    }

    /// Requests the interrupt with vector number `vector` (1–25 on the ATmega328P, 1–56 on
    /// the ATmega2560; 0 is the reset): it is
    /// taken when I is set, lowest vector first, and its request is then cleared, as a
    /// flag that the hardware clears when its vector runs.
    ///
    /// # Panics
    ///
    /// If the chip has no such vector.
    pub fn raise_interrupt(&mut self, vector: usize) {
        assert!(
            (1..M::CHIP.vectors.count).contains(&vector),
            "the {}'s interrupt vectors are 1 to {}, not {vector}",
            M::CHIP.name,
            M::CHIP.vectors.count - 1
        );
        self.irq |= 1 << vector;
    }

    /// Whether it sleeps (after SLEEP with SE set, until an interrupt).
    pub fn is_sleeping(&self) -> bool {
        self.sleeping.is_some()
    }

    /// What `pin` drives now.
    pub fn drive(&self, pin: Pin) -> Drive {
        self.ports[M::CHIP.port(pin.port)].drive(pin.bit, self.pull_ups_disabled())
    }

    /// From `at` on, `pin` is driven `high` (or low) from outside: what an input reads.
    ///
    /// `at` must not lie before the last instruction's start, nor, while a timer counts
    /// its T0/T1 pin, before the ticks that instruction read that pin at (up to 2.5
    /// cycles before its end): the pins up to then are already read and latched, and a
    /// change there would be latched late, at the next step. (Joined to a circuit, the
    /// processor rolls back to a snapshot instead.)
    pub fn set_input(&mut self, pin: Pin, high: bool, at: Ticks) {
        let k = M::CHIP.port(pin.port);
        self.ports[k].set_external(pin.bit, high, at);
        self.stir(k);
        // A serial interface reading the pin sees the change at the first CPU clock edge
        // whose latch reads it, and may act there (an SPI slave's MISO, say): its next
        // event is due there at the latest. (The next step's start, which catches the
        // interfaces up when a pin they read changes, finds the same due; this keeps it
        // right in between.)
        if self.serial_inputs[k] & 1 << pin.bit != 0 {
            let inputs = PinView::<M> {
                ports: &self.ports,
                clock: &self.clock,
            };
            let seen = self.clock.edge(inputs.first_edge_reading(at));
            self.serial_due = self.serial_due.min(seen);
        }
    }

    /// `pin` was driven `high` (or low) from outside from before the start: no change.
    pub(crate) fn set_initial_input(&mut self, pin: Pin, high: bool) {
        self.ports[M::CHIP.port(pin.port)].set_base(pin.bit, high);
    }

    /// The pins' changes of drive since the last call, in time order.
    pub fn take_changes(&mut self) -> Vec<PinChange> {
        std::mem::take(&mut self.changes)
    }

    /// [`Core::take_changes`], each given to `take`.
    pub(crate) fn drain_changes(&mut self, take: impl FnMut(PinChange)) {
        self.changes.drain(..).for_each(take);
    }

    /// What the program did that SimF does not model, since the last call, in time
    /// order (see [`Warning`]).
    pub fn take_warnings(&mut self) -> Vec<Warning> {
        std::mem::take(&mut self.warnings)
    }

    /// What the serial interfaces did since the last call, for the simulation's events:
    /// (tick, words such as "USART0 sent 0x48 'H'"), in the order they were found. An
    /// interface brought up to date late finds what it did late: an event may be dated
    /// before [`Avr::ticks`] and before one found earlier.
    pub fn take_events(&mut self) -> Vec<(Ticks, String)> {
        std::mem::take(&mut self.events)
    }

    /// Warns, the first time, of a write to an unmodeled peripheral's register that left
    /// `new` where `old` was with a bit more set, or of any write to a reserved address.
    fn note_write(&mut self, address: u16, old: u8, new: u8) {
        if let Some(register) = M::CHIP.unmodeled(address) {
            let bit = register.peripheral.bit();
            if new & !old != 0 && self.warned & bit == 0 {
                self.warned |= bit;
                self.warnings.push(Warning::Unmodeled {
                    ticks: self.now,
                    register,
                });
            }
        } else if M::CHIP.is_reserved(address) {
            let (word, bit) = (address as usize / 64, address % 64);
            if self.warned_reserved[word] & 1 << bit == 0 {
                self.warned_reserved[word] |= 1 << bit;
                self.warnings.push(Warning::Reserved {
                    ticks: self.now,
                    address,
                });
            }
        }
    }

    fn pull_ups_disabled(&self) -> bool {
        self.data[MCUCR as usize] & PUD != 0
    }

    // --- External and pin change interrupts (DS40002061B §13) ---

    /// Whether nothing is under way that [`Core::sample_pins`] moves on as time passes, but
    /// for the changes the stirred ports hold.
    fn is_calm(&self) -> bool {
        self.sleeping.is_none()
            && self.flags_due.is_empty()
            && !(self.asynch.as2 && self.asynch.exclk)
            && !self.comparator.holds_changes()
            && self.canceler.all().iter().all(|c| c.run.is_none())
            && !self.pin_clocked
    }

    /// Where a capture found late takes TCNTn from: the timers as they are now.
    fn move_anchor(&mut self) {
        for (k, spec) in M::CHIP.timers.iter().enumerate() {
            if spec.capture_pin.is_some() {
                self.anchor[k] = self.timers[k];
            }
        }
        self.anchor_prescaler = self.prescalers[0];
    }

    /// Brings the interrupt logic up to now: latches the pins' levels at every falling
    /// edge before now where one may have changed, starts the flags those changes set
    /// ([`FLAG_EDGES`] rising edges later), and sets the flags due by now.
    #[inline]
    fn sample_pins(&mut self) {
        if self.calm && self.stirred == 0 && !self.thorough {
            debug_assert!(self.is_calm() && self.ports.all().iter().all(Port::is_still));
            self.sampled = self.sampled.max(self.now);
            // The anchor stays while the timers only count: from there they count again to
            // the same. (A late capture has them do so once, and moves it.)
            if self.now >= self.timers_due {
                self.move_anchor();
            }
            return;
        }
        self.sample_moving_pins();
    }

    /// [`Core::sample_pins`] with something to look at.
    fn sample_moving_pins(&mut self) {
        let now = self.now;
        // The timers' pins may have been read further, inside the last instruction.
        self.sampled = self.sampled.max(now);
        if let Some(until) = now.checked_sub(1) {
            // TOSC1's edges, before the schedules are pruned below.
            self.sample_tosc1(until);
            // The timers' own synchronizers first: the schedules are pruned below. A
            // capture found here whose edge Timer1 has passed takes TCNT1 from the
            // anchor, which is then moved here.
            // (On still ports, only a run of a noise canceler or the comparator, through
            // ACIC, may have something for them.)
            let moving = self.looked_at() & Self::TIMER_PORTS != 0
                || self.comparator.ever_captures()
                || self.canceler.all().iter().any(|c| c.run.is_some());
            if moving && self.sample_timer_pins(until, true, true) {
                self.refresh_timers_due();
            }
            // A timer counting its pin with no event coming would keep every edge
            // queued until it is next brought up to date: bring it up to now once edges
            // of its queue lie behind, so only those in flight stay.
            let edge = self.clock.edges_until(now);
            let counting = self.pin_clocked;
            let behind = (0..M::CHIP.timers.len()).any(|k| {
                counting
                    && self.timers[k].clocked_by_pin()
                    && self.clock_edges[k].front().is_some_and(|&(e, _)| e <= edge)
            });
            if behind {
                self.catch_up_timers(now);
            }
            self.move_anchor();
            // The serial interfaces read their input pins' samples as they come: before
            // the ports forget the pins' past below, they read those up to now.
            if self.serial_inputs_changed() {
                self.catch_up_serial(now, 0);
            }
            // The latch's last edge before now, where PINx reads too.
            let latch = self.clock.falling_until(until);
            self.latch_pins(until);
            if let Some(latch) = latch {
                for k in ports_in::<M>(self.looked_at()) {
                    // Without this, a program that never reads PINx would keep every
                    // outside change.
                    self.ports[k].forget_until(latch);
                    if self.ports[k].is_still() {
                        self.stirred &= !(1 << k);
                    }
                }
                self.stirred &= (1 << M::CHIP.ports.len()) - 1;
            }
            if self.comparator.holds_changes() {
                self.sample_comparator(now, latch);
            }
            // With the oscillator stopped, the latch above stays the last falling edge
            // before the SLEEP ended: every change from there to the restart is latched
            // at the first falling edge after it, which reads only the level they leave.
            // Without this, a pin that changes all through a long sleep keeps every
            // change until the wake (and each wait copies them all).
            if let Some(latch) = latch
                && let Some(s) = self.sleeping
                && s.mode.stops_oscillator()
            {
                let to = s.restart.map_or(until, |r| until.min(r - 1));
                if to > latch {
                    for port in self.ports.all_mut() {
                        port.squash(latch, to);
                    }
                    self.comparator.squash(latch, to);
                }
            }
        }
        if !self.flags_due.is_empty() {
            let mut k = 0;
            while k < self.flags_due.len() {
                let (at, address, bit) = self.flags_due[k];
                if at > now {
                    k += 1;
                    continue;
                }
                self.flags_due.remove(k);
                if address == TIFR2 {
                    // The asynchronous Timer2's, through their synchronizer.
                    self.timers[TIMER2].set_flags(bit);
                } else if address == EIFR {
                    self.set_eifr(at, bit);
                } else {
                    self.data[address as usize] |= bit;
                }
            }
        }
        self.clear_level_flags();
        self.calm = self.is_calm();
    }

    /// The pins' changes up to `until` into the interrupt logic: through the synchronizer,
    /// latched at its falling edges; asleep in a mode that stops clkIO, at their own ticks
    /// ([`Avr::asynchronous`]), in time order across the ports, so that the first request
    /// begins the wake-up. Asleep in a deep mode, a clamped pin's latch reads 0 until the
    /// CPU clock runs again (C5).
    fn latch_pins(&mut self, until: Ticks) {
        loop {
            for k in ports_in::<M>(self.looked_at()) {
                while self.ports[k]
                    .first_unsampled()
                    .is_some_and(|t| !self.asynchronous(t))
                {
                    let Some((edge, levels)) = self.ports[k].next_latched(until, &self.clock)
                    else {
                        break;
                    };
                    let levels = levels & !self.clamp_at(k, edge);
                    let changed = levels ^ self.latched[k];
                    self.latched[k] = levels;
                    if changed != 0 {
                        self.detect(k, edge, changed, levels);
                    }
                }
            }
            let next = ports_in::<M>(self.looked_at())
                .filter_map(|k| {
                    let t = self.ports[k].first_unsampled()?;
                    (t <= until && self.asynchronous(t)).then_some((t, k))
                })
                .min();
            let Some((t, k)) = next else {
                break;
            };
            let levels = self.ports[k].take_at(t) & !self.clamp_at(k, t);
            self.latch_asynchronously(k, t, levels);
        }
    }

    /// The pins of port `k` clamped at `t`: asleep in a deep mode, before the CPU clock
    /// runs again.
    fn clamp_at(&self, k: usize, t: Ticks) -> u8 {
        match self.sleeping {
            Some(s) if s.restart.is_none_or(|r| t < r) => s.clamp[k],
            _ => 0,
        }
    }

    /// The timers' pins through their synchronizers, their clocks' or their captures' or
    /// both, at every falling edge up to `until` where one may have changed: each change
    /// latched at a falling edge F acts at the third rising edge after F, 2.5 to 3.5 cycles
    /// after the pin changed (§17.3; the ruling: as INT0's flag). Returns whether one
    /// changed.
    fn sample_timer_pins(&mut self, until: Ticks, clocks: bool, captures: bool) -> bool {
        let mut any = false;
        for (s, wanted) in [(CLOCK, clocks), (CAPTURE, captures)] {
            if !wanted {
                continue;
            }
            for k in 0..M::CHIP.timers.len() {
                if let Some(at) = Self::timer_pin(k, s) {
                    any |= self.sample_timer_pin(k, s, at, until);
                }
            }
        }
        any
    }

    /// As [`Core::sample_timer_pins`], pin `s` of timer `k`, at `at`.
    #[inline]
    fn sample_timer_pin(&mut self, k: usize, s: usize, at: (usize, u8), until: Ticks) -> bool {
        let mut any = false;
        if !self.timer_pin_changed_since(k, s, at, self.timer_pins[k][s].from) {
            // Nothing new on the pin; a run of the canceler may still complete.
            return s == CAPTURE && self.complete_run(k, until);
        }
        while let Some(t) = self.timer_pin_next_change(k, s, at, self.timer_pins[k][s].from) {
            let latch = self.clock.falling_from(t);
            if latch > until {
                break;
            }
            if s == CAPTURE {
                // A run of samples completed before this one.
                any |= self.complete_run(k, latch - 1);
            }
            let level = self.timer_pin_level(k, s, at, latch);
            let pin = &mut self.timer_pins[k][s];
            pin.from = latch + 1;
            if level != pin.level {
                pin.level = level;
                any |= self.timer_pin_changed(k, s, latch, level);
            }
        }
        if s == CAPTURE {
            any |= self.complete_run(k, until);
        }
        any
    }

    /// Pin `s` of timer `k` latched at `latch` with `level`: Tn's edge is queued at the
    /// edge where the timer counts it, if its clock select then takes it; ICPn's goes to
    /// the input capture (without the noise canceler) and to the canceler. Returns
    /// whether an event was queued.
    fn timer_pin_changed(&mut self, k: usize, s: usize, latch: Ticks, level: bool) -> bool {
        let acts = self.clock.rising_after(latch, FLAG_EDGES);
        if s == CAPTURE {
            let canceler = &mut self.canceler[k];
            canceler.run = (level != canceler.output).then_some((latch, level));
            return !self.timers[k].cancels_noise() && self.capture(k, acts, level);
        }
        let at = self.clock.edges_until(acts);
        let queue = &mut self.clock_edges[k];
        if !self.timers[k].clocked_by_pin() {
            // A clock select written from now on takes the edges after its write only.
            let now = self.clock.edges_until(self.now);
            while queue.front().is_some_and(|&(e, _)| e <= now) {
                queue.pop_front();
            }
        }
        queue.push_back((at, level));
        true
    }

    /// The run of equal samples of timer `k`'s canceler, if its fourth sample is latched
    /// by `until`: the canceler's output changes, and with ICNCn its change captures four
    /// cycles after the pin's change would have. Returns whether a capture was queued.
    fn complete_run(&mut self, k: usize, until: Ticks) -> bool {
        let Some((first, level)) = self.canceler[k].run else {
            return false;
        };
        let fourth = self.clock.falling_from(self.clock.rising_after(first, 3));
        if fourth > until {
            return false;
        }
        self.canceler[k] = Canceler {
            output: level,
            run: None,
        };
        self.timers[k].cancels_noise()
            && self.capture(k, self.clock.rising_after(first, FLAG_EDGES + 4), level)
    }

    /// An input capture of sense `rising` at tick `at`: queued for timer `n` if it has not
    /// passed it; else taken at once, with TCNT1 as it was before `at` (from
    /// [`Avr::anchor`]). Returns whether it was queued.
    fn capture(&mut self, n: usize, at: Ticks, rising: bool) -> bool {
        let edge = self.clock.edges_until(at);
        if edge > self.timers[n].base() {
            let queue = &mut self.captures[n];
            let k = queue.partition_point(|&(e, _)| e <= edge);
            queue.insert(k, (edge, rising));
            return true;
        }
        // Only an instruction of three cycles or more can hide a capture's edge: one
        // that writes no timer register, so nothing written after `at` is overwritten.
        let mut then = self.anchor[n];
        let prescaler = self.anchor_prescaler;
        then.catch_up(edge - 1, &prescaler, Inputs::none(), &mut Report::default());
        if then.takes_capture(rising) {
            let risen = self.timers[n].tifr() & 0x20 == 0;
            self.timers[n].capture_late(then.count());
            // ICF1 rising at the capture's edge: the ADC's trigger, if it listens to it.
            if risen && n == TIMER1 && self.adc.listens_to() == Some(AdcSource::Timer1Capture) {
                self.adc.raise(AdcSource::Timer1Capture, edge);
                self.refresh_analog_due();
            }
        }
        false
    }

    /// While a timer counts its clock pin (CSn2:0 = 6, 7), its pin's edges that it
    /// counts by tick `t` are sampled now, even inside an instruction: those latched up
    /// to 2.5 cycles before `t`. The levels read then lie after the instruction's start,
    /// so [`Avr::sampled`] moves past them: an input given before it is late (joined to a
    /// circuit, the scheduler rolls back to a snapshot instead).
    /// The comparator's synchronizer as the pins' (in [`Avr::sample_pins`]): up to `now`
    /// once a change is due (each refresh of the due ticks finds it) or when none is
    /// coming (so its latches move on), then what it read before the last latch is
    /// forgotten (but what Timer1's capture may still read through ACIC). Out of line:
    /// the step's common path stays small.
    #[inline(never)]
    fn sample_comparator(&mut self, now: Ticks, latch: Option<Ticks>) {
        if now >= self.comparator_seen_due || self.comparator_seen_due == Ticks::MAX {
            self.catch_up_comparator(now);
        }
        if let Some(latch) = latch {
            let keep = if self.comparator.ever_captures() {
                latch.min(self.timer_pins[TIMER1][CAPTURE].from.saturating_sub(1))
            } else {
                latch
            };
            self.comparator.forget_until(keep);
        }
    }

    fn sample_clock_pins(&mut self, t: Ticks) {
        debug_assert_eq!(
            self.pin_clocked,
            self.timers.all().iter().any(Timer::clocked_by_pin)
        );
        if !self.pin_clocked {
            return;
        }
        let Some(latch) = self.latest_latch_counted_by(t) else {
            return;
        };
        // Those no timer drives first (T0, PD4): a timer must have its edges before it is
        // brought up to date below.
        let mut any = false;
        let mut driven = false;
        for (k, spec) in M::CHIP.timers.iter().enumerate() {
            if !self.timers[k].clocked_by_pin() {
                continue;
            }
            if !spec.clock_pin_drivers.is_empty() {
                driven = true;
            } else if let Some(at) = Self::timer_pin(k, CLOCK) {
                any |= self.sample_timer_pin(k, CLOCK, at, latch);
            }
        }
        for (k, spec) in M::CHIP.timers.iter().enumerate() {
            if !driven || spec.clock_pin_drivers.is_empty() || !self.timers[k].clocked_by_pin() {
                continue;
            }
            // T1 is PD5, Timer0's OC0B: what Timer0 (and Timer2) drive up to the last
            // latch read must be on the pins first. Up to the latch only, before `t`, so
            // the flags they set at `t` are still found where the instruction ends.
            let mut outputs = Vec::new();
            for &driver in spec.clock_pin_drivers {
                self.catch_up_timer(driver, latch, &mut outputs);
            }
            self.show_outputs(outputs);
            if let Some(at) = Self::timer_pin(k, CLOCK) {
                self.sample_timer_pin(k, CLOCK, at, latch);
            }
            any = true;
        }
        // ICPn too: a capture inside the instruction then takes the count from the edges
        // just read.
        for k in 0..M::CHIP.timers.len() {
            if self.timers[k].clocked_by_pin()
                && let Some(at) = Self::timer_pin(k, CAPTURE)
            {
                any |= self.sample_timer_pin(k, CAPTURE, at, latch);
            }
        }
        if any {
            self.refresh_timers_due();
        }
        self.sampled = self.sampled.max(latch + 1);
    }

    /// The last falling edge whose latch acts (three rising edges later) by tick `t`.
    fn latest_latch_counted_by(&self, t: Ticks) -> Option<Ticks> {
        let mut latch = self.clock.falling_until(t)?;
        loop {
            if self.clock.rising_after(latch, FLAG_EDGES) <= t {
                return Some(latch);
            }
            latch = self.clock.falling_until(latch.checked_sub(1)?)?;
        }
    }

    /// The flags that a change of the pins `changed` of port `k`, latched at `edge` with
    /// `levels`, sets: its port's PCIF if a changed pin is in PCMSKk ([`FLAG_EDGES`]
    /// rising edges later), and for a pin of INTn the INTF of an edge that its sense
    /// control selects (the chip's `external_edges`). A flag is set
    /// whether its interrupt is enabled or not.
    ///
    /// PCMSKk and EICRA are read as they are when the change is sampled, at the start of
    /// the next instruction: a write to them by the instruction during which the change
    /// is latched already counts. (Figure 13-1 gates PCMSK a clock after the latch; the
    /// datasheet does not say more, so this is a ruling.)
    fn detect(&mut self, k: usize, edge: Ticks, changed: u8, levels: u8) {
        let at = self.clock.rising_after(edge, FLAG_EDGES);
        let (pcif, intf) = self.flags_of(k, changed, levels);
        if pcif != 0 {
            self.flags_due.push((at, PCIFR, pcif));
        }
        for n in 0..M::CHIP.external.len() {
            if intf & 1 << n != 0 {
                let at = self.clock.rising_after(edge, M::CHIP.external_edges[n]);
                self.flags_due.push((at, EIFR, 1 << n));
            }
        }
    }

    /// The interrupts requested now, bit k for vector k: those raised with
    /// [`Avr::raise_interrupt`]; INT0 and INT1 when enabled in EIMSK and flagged, or in
    /// low-level mode while their pin is latched low; the pin change interrupts when
    /// enabled in PCICR and flagged.
    fn requests(&self) -> u64 {
        let mut pending = self.irq;
        let eimsk = self.data[EIMSK as usize];
        if eimsk != 0 {
            let eifr = self.data[EIFR as usize];
            for (n, &(port, bit)) in M::CHIP.external.iter().enumerate() {
                if eimsk & 1 << n == 0 {
                    continue;
                }
                let on = if self.sense(n) == 0 {
                    self.latched[port] & 1 << bit == 0
                } else {
                    eifr & 1 << n != 0
                };
                if on {
                    pending |= 1 << (1 + n);
                }
            }
        }
        let pin_changes = self.data[PCICR as usize] & self.data[PCIFR as usize] & 0b111;
        pending |= u64::from(pin_changes) << M::CHIP.vectors.pin_change_0;
        for timer in self.timers.all() {
            let requests = timer.requests();
            if requests == 0 {
                continue;
            }
            for (flag, vector) in timer::FLAGS.into_iter().zip(timer.spec().vectors) {
                if let Some(vector) = vector
                    && requests & flag != 0
                {
                    pending |= 1 << vector;
                }
            }
        }
        if self.adc.requests() {
            pending |= 1 << M::CHIP.vectors.adc;
        }
        if self.comparator.requests() {
            pending |= 1 << M::CHIP.vectors.comparator;
        }
        if self.eeprom.requests(self.now) {
            pending |= 1 << M::CHIP.vectors.eeprom;
        }
        if self.watchdog.requests() {
            pending |= 1 << M::CHIP.vectors.watchdog;
        }
        pending | self.serial.requests()
    }

    /// Entering a vector clears its flag: INTFn, PCIFk (a low-level INTn has none), the
    /// timers' flags, and SPIF and TXCn (RXCn, UDREn and TWINT stay: the program clears
    /// them).
    fn clear_flag_of(&mut self, vector: usize) {
        let vectors = &M::CHIP.vectors;
        let external = 1..=M::CHIP.external.len();
        let pin_changes = vectors.pin_change_0..vectors.pin_change_0 + 3;
        if external.contains(&vector) {
            self.data[EIFR as usize] &= !(1 << (vector - 1));
        } else if pin_changes.contains(&vector) {
            self.data[PCIFR as usize] &= !(1 << (vector - vectors.pin_change_0));
        } else if Serial::<M>::is_vector(vector) {
            self.serial.enter(vector);
            self.refresh_serial_due();
        } else if vector == vectors.adc {
            self.adc.enter();
        } else if vector == vectors.comparator {
            self.comparator.enter();
        } else if vector == vectors.watchdog {
            let wdrf = self.wdrf();
            self.watchdog.enter(wdrf);
            self.refresh_watchdog_due();
        } else {
            for timer in self.timers.all_mut() {
                let vectors = timer.spec().vectors;
                if let Some(k) = vectors.iter().position(|&v| v == Some(vector)) {
                    timer.clear_flag(timer::FLAGS[k]);
                }
            }
        }
    }

    /// After an instruction wrote a port: its registers take effect from the
    /// instruction's end, and the pins whose drive changed are recorded. Returns whether a
    /// serial interface had to be told of a direction, which may change its next event.
    fn settle_ports(&mut self) -> bool {
        let end = self.now;
        let mut written = std::mem::take(&mut self.ports_written);
        if self.thorough {
            written = ALL_PORTS;
        }
        // XCKn's direction tells a USART's synchronous master from its slave (§20.3); SS's
        // whether a master SPI follows it (§19.3.2).
        let output = |pin: Pin| self.ports[M::CHIP.port(pin.port)].ddr & 1 << pin.bit != 0;
        let ss_output = output(M::CHIP.spi.ss);
        let units = M::CHIP.usarts.iter().enumerate();
        let mut turned = units.filter(|&(k, u)| output(u.xck) != self.serial.xck_output(k));
        let told = turned.next().is_some() || ss_output != self.serial.ss_output();
        if told {
            self.catch_up_serial(end, ALL_UNITS);
            let edge = self.clock.edges_until(end);
            let mut report = SerialReport::default();
            let inputs = PinView::<M> {
                ports: &self.ports,
                clock: &self.clock,
            };
            for (k, unit) in M::CHIP.usarts.iter().enumerate() {
                let xck = &self.ports[M::CHIP.port(unit.xck.port)];
                let xck_output = xck.ddr & 1 << unit.xck.bit != 0;
                if xck_output != self.serial.xck_output(k) {
                    self.serial
                        .set_xck_output(k, xck_output, edge, &inputs, &mut report);
                }
            }
            if ss_output != self.serial.ss_output() {
                self.serial
                    .set_ss_output(ss_output, edge, &inputs, &mut report);
            }
            self.serial.catch_up(edge, ALL_UNITS, &inputs, &mut report);
            self.take_serial_report(&mut report);
            self.refresh_serial_due();
        }
        if let Some((k, bit)) = M::CHIP.modulated
            && self.modulator.iter().all(Option::is_some)
        {
            // The PORT bit chooses between AND and OR.
            let level = self.modulated();
            self.ports[k].set_override(bit, level, end);
            self.stir(k);
            written |= 1 << k;
        }
        let disabled = self.pull_ups_disabled();
        for k in ports_in::<M>(written) {
            let id = M::CHIP.ports[k];
            if !self.setup.joined {
                // (Joined, a pin changes only as its node does.)
                self.stir(k);
            }
            self.ports[k].commit(end);
            let pins = M::CHIP.port_pins[k];
            for bit in 0..8 - pins.leading_zeros() as u8 {
                let drive = self.ports[k].drive(bit, disabled);
                if drive != self.drives[k][bit as usize] {
                    self.drives[k][bit as usize] = drive;
                    self.changes.push(PinChange {
                        ticks: end,
                        pin: Pin { port: id, bit },
                        drive,
                    });
                }
            }
        }
        told
    }

    // --- The data space ---

    fn address(&self) -> u32 {
        2 * self.current
    }

    fn read_data(&mut self, address: u16) -> Result<u8, Box<AvrError>> {
        if address > M::CHIP.ramend {
            return Err(Box::new(AvrError::DataAddress {
                address: self.address(),
                data: u32::from(address),
            }));
        }
        if address >= M::CHIP.sram_start {
            return Ok(self.data[address as usize]);
        }
        Ok(match self.flash.registers[address as usize].place {
            Place::Data => self.data[address as usize],
            Place::Port(k, 0) => self.ports[k as usize].read_pins(self.now, &self.clock),
            Place::Port(k, 1) => self.ports[k as usize].ddr,
            Place::Port(k, _) => self.ports[k as usize].port,
            Place::Clkpr => self.clkpr(self.now),
            Place::Mcucr => self.mcucr(self.now),
            Place::Prescalers => {
                // As a timer's register (`read_timer`): TOSC1 up to now first.
                self.sample_tosc1(self.now);
                if self.now >= self.timers_due {
                    self.catch_up_timers(self.now);
                }
                if address == GTCCR {
                    self.gtccr(self.now)
                } else {
                    self.assr(self.now)
                }
            }
            Place::Timer(k, reg) => self.read_timer(address, k as usize, reg),
            Place::Serial => self.read_serial(address),
            Place::Adc => self.read_adc(address),
            Place::Comparator => self.read_comparator(),
            Place::Eeprom => self.eeprom.read(address, self.now),
            Place::Watchdog => {
                if self.now >= self.watchdog_due {
                    self.catch_up_watchdog(self.now);
                }
                self.watchdog.read(self.now, self.wdrf())
            }
        })
    }

    fn write_data(&mut self, address: u16, value: u8) -> Result<(), Box<AvrError>> {
        self.write_bits(address, value, 0xff)
    }

    /// Writes the bits of `mask` of the register or byte at `address`: every bit for a
    /// store (`mask` 0xff), one bit for SBI and CBI, which operate on that bit alone
    /// (DS40002061B §8). An interrupt flag is cleared by writing 1 to it, and kept by
    /// writing 0; writing 1 to a PINx bit toggles that PORTx bit.
    fn write_bits(&mut self, address: u16, value: u8, mask: u8) -> Result<(), Box<AvrError>> {
        if address > M::CHIP.ramend {
            return Err(Box::new(AvrError::DataAddress {
                address: self.address(),
                data: u32::from(address),
            }));
        }
        if !(0x20..M::CHIP.sram_start).contains(&address) {
            // SRAM, or a register r0–r31: plain bytes.
            let byte = &mut self.data[address as usize];
            *byte = *byte & !mask | value & mask;
            return Ok(());
        }
        let Register { place, at_end } = self.flash.registers[address as usize];
        if let Place::Port(k, register) = place {
            let port = &mut self.ports[k as usize];
            let pins = port.pins();
            port.before_write();
            match register {
                0 => port.port ^= value & mask & pins,
                1 => port.ddr = (port.ddr & !mask | value & mask) & pins,
                _ => port.port = (port.port & !mask | value & mask) & pins,
            }
            self.ports_written |= 1 << k;
            return Ok(());
        }
        if !matches!(address, SPL | SPH | SREG) {
            // (An interrupt's sense, or a flag, may have changed.)
            self.calm = false;
        }
        if address == CLKPR {
            // At the instruction's end, where the timed sequence is counted.
            self.clkpr_written = Some(value & mask);
            return Ok(());
        }
        if at_end {
            // At the instruction's end, where the peripherals take them.
            self.io_writes.push((address, value, mask));
            return Ok(());
        }
        if address == MCUCR && value & mask & IVSEL_IVCE != 0 {
            return Err(Box::new(AvrError::NotModeled {
                address: self.address(),
                what: "moving the interrupt vectors to the boot section (MCUCR's IVCE and IVSEL)",
            }));
        }
        let timed = if M::CHIP.bod_sleep { BODS | BODSE } else { JTD };
        if address == MCUCR && mask & timed != 0 {
            // BODS's and JTD's timed sequences are counted at the instruction's end, as
            // CLKPR's; the other bits are written here.
            self.io_writes.push((MCUCR, value, mask & timed));
        }
        let flags = Self::write_one_clears(address);
        let plain = mask & !flags & Self::writable(address);
        let old = self.data[address as usize];
        let new = (old & !plain | value & plain) & !(value & mask & flags);
        if address == SMCR && matches!(new & SM, 0b1000 | 0b1010) {
            // SM2:0 100 and 101 are reserved (Table 10-2), as CLKPS's reserved values.
            return Err(Box::new(AvrError::Reserved {
                address: self.address(),
                what: format!(
                    "the reserved SM2:0 value {:03b} in SMCR (Table 10-2)",
                    new >> 1 & 0b111
                ),
            }));
        }
        self.data[address as usize] = new;
        self.note_write(address, old, new);
        if address == MCUCR {
            self.ports_written = ALL_PORTS;
        }
        if address == SREG && old & 1 << I == 0 && new & 1 << I != 0 {
            // As after SEI: the next instruction runs before any pending interrupt.
            self.inhibit = true;
        }
        Ok(())
    }

    fn push(&mut self, value: u8) -> Result<(), Box<AvrError>> {
        let sp = self.sp();
        self.write_data(sp, value)?;
        self.set_sp(sp.wrapping_sub(1));
        Ok(())
    }

    fn pop(&mut self) -> Result<u8, Box<AvrError>> {
        let sp = self.sp().wrapping_add(1);
        self.set_sp(sp);
        self.read_data(sp)
    }

    /// Pushes a return address: its low byte first, so it sits high byte first above SP.
    fn push_pc(&mut self, pc: u32) -> Result<(), Box<AvrError>> {
        self.push(pc as u8)?;
        self.push((pc >> 8) as u8)?;
        if M::CHIP.long_pc {
            self.push((pc >> 16) as u8)?;
        }
        Ok(())
    }

    fn pop_pc(&mut self) -> Result<u32, Box<AvrError>> {
        let top = if M::CHIP.long_pc { self.pop()? } else { 0 };
        let high = self.pop()?;
        let low = self.pop()?;
        Ok(u32::from_be_bytes([0, top, high, low]) & Self::PC_MASK)
    }

    #[inline(always)]
    fn set_sp(&mut self, sp: u16) {
        self.data[SPL as usize] = sp as u8;
        self.data[SPH as usize] = (sp >> 8) as u8;
    }

    #[inline(always)]
    fn pointer(&self, p: Ptr) -> u16 {
        let low = p.low();
        u16::from(self.data[low]) | u16::from(self.data[low + 1]) << 8
    }

    #[inline(always)]
    fn set_pointer(&mut self, p: Ptr, v: u16) {
        let low = p.low();
        self.data[low] = v as u8;
        self.data[low + 1] = (v >> 8) as u8;
    }

    // --- Flags ---

    #[inline(always)]
    fn flag(&self, bit: u8) -> bool {
        self.sreg() & 1 << bit != 0
    }

    #[inline(always)]
    fn set_flag(&mut self, bit: u8, on: bool) {
        let s = self.sreg() & !(1 << bit) | u8::from(on) << bit;
        self.set_sreg(s);
    }

    /// Sets the flags in `mask` to the bits of `value`.
    #[inline(always)]
    fn set_flags(&mut self, mask: u8, value: u8) {
        let s = self.sreg() & !mask | value & mask;
        self.set_sreg(s);
    }

    #[inline(always)]
    fn reg(&self, r: u8) -> u8 {
        self.data[r as usize]
    }

    #[inline(always)]
    fn set_reg(&mut self, r: u8, v: u8) {
        self.data[r as usize] = v;
    }

    /// An addition, with its flags (the Instruction Set Manual's equations, worked on whole
    /// bytes: bit 4 of `a ^ b ^ r` is the carry out of bit 3).
    #[inline(always)]
    fn add8(&mut self, a: u8, b: u8, carry: bool) -> u8 {
        let sum = u16::from(a) + u16::from(b) + u16::from(carry);
        let r = sum as u8;
        self.set_arithmetic(a ^ b ^ r, (a ^ r) & (b ^ r), r, r == 0, sum);
        r
    }

    /// A subtraction; with `keep_z`, Z stays set only if it was and the result is 0
    /// (SBC, SBCI, CPC).
    #[inline(always)]
    fn sub8(&mut self, a: u8, b: u8, carry: bool, keep_z: bool) -> u8 {
        let difference = u16::from(a)
            .wrapping_sub(u16::from(b))
            .wrapping_sub(u16::from(carry));
        let r = difference as u8;
        let z = r == 0 && (!keep_z || self.flag(Z));
        self.set_arithmetic(a ^ b ^ r, (a ^ b) & (a ^ r), r, z, difference);
        r
    }

    /// H, S, V, N, Z and C after an addition or a subtraction: H is bit 4 of `half`, V bit 7
    /// of `overflow`, N bit 7 of the result `r`, C bit 8 of `wide`.
    #[inline(always)]
    fn set_arithmetic(&mut self, half: u8, overflow: u8, r: u8, z: bool, wide: u16) {
        let (n, v) = (r >> 7, overflow >> 7);
        let set = (half >> 4 & 1) << H
            | (n ^ v) << S
            | v << V
            | n << N
            | u8::from(z) << Z
            | (wide >> 8) as u8 & 1;
        self.set_flags(0b0011_1111, set);
    }

    /// AND, OR, EOR and their immediates: S, V (cleared), N and Z.
    #[inline(always)]
    fn logic(&mut self, r: u8) -> u8 {
        let n = r >> 7;
        self.set_flags(
            1 << S | 1 << V | 1 << N | 1 << Z,
            n << S | n << N | u8::from(r == 0) << Z,
        );
        r
    }

    /// The flags of ASR, LSR and ROR, from the operand and the result.
    fn shift_flags(&mut self, a: u8, r: u8) {
        let c = a & 1 != 0;
        let n = r & 0x80 != 0;
        let v = n ^ c;
        self.set_flags(0b0001_1111, flags(false, n ^ v, v, n, r == 0, c));
    }

    /// Skips the next instruction; returns the cycles that adds (1 or 2).
    fn skip(&mut self) -> u64 {
        let words = self.flash.code[self.pc as usize].op.words();
        self.pc = self.pc.wrapping_add(words) & Self::PC_MASK;
        u64::from(words)
    }

    /// The multiplications: R1:R0 ← the product (shifted left for the fractional ones);
    /// C is bit 15 of the product before any shift, Z whether the result is 0.
    fn multiply(&mut self, product: u16, fractional: bool) {
        let c = product & 0x8000 != 0;
        let r = if fractional { product << 1 } else { product };
        self.data[0] = r as u8;
        self.data[1] = (r >> 8) as u8;
        self.set_flags(1 << Z | 1 << C, u8::from(r == 0) << Z | u8::from(c) << C);
    }

    /// Runs `op`, of `words` words, at the program counter; returns the cycles it takes.
    #[inline(always)]
    fn execute(&mut self, op: Op, words: u32) -> Result<u64, Box<AvrError>> {
        let next = self.pc.wrapping_add(words) & Self::PC_MASK;
        self.pc = next;
        Ok(match op {
            Op::Add(d, r) => {
                let v = self.add8(self.reg(d), self.reg(r), false);
                self.set_reg(d, v);
                1
            }
            Op::Adc(d, r) => {
                let v = self.add8(self.reg(d), self.reg(r), self.flag(C));
                self.set_reg(d, v);
                1
            }
            Op::Sub(d, r) => {
                let v = self.sub8(self.reg(d), self.reg(r), false, false);
                self.set_reg(d, v);
                1
            }
            Op::Sbc(d, r) => {
                let v = self.sub8(self.reg(d), self.reg(r), self.flag(C), true);
                self.set_reg(d, v);
                1
            }
            Op::Subi(d, k) => {
                let v = self.sub8(self.reg(d), k, false, false);
                self.set_reg(d, v);
                1
            }
            Op::Sbci(d, k) => {
                let v = self.sub8(self.reg(d), k, self.flag(C), true);
                self.set_reg(d, v);
                1
            }
            Op::Cp(d, r) => {
                self.sub8(self.reg(d), self.reg(r), false, false);
                1
            }
            Op::Cpc(d, r) => {
                self.sub8(self.reg(d), self.reg(r), self.flag(C), true);
                1
            }
            Op::Cpi(d, k) => {
                self.sub8(self.reg(d), k, false, false);
                1
            }
            Op::And(d, r) => {
                let v = self.logic(self.reg(d) & self.reg(r));
                self.set_reg(d, v);
                1
            }
            Op::Or(d, r) => {
                let v = self.logic(self.reg(d) | self.reg(r));
                self.set_reg(d, v);
                1
            }
            Op::Eor(d, r) => {
                let v = self.logic(self.reg(d) ^ self.reg(r));
                self.set_reg(d, v);
                1
            }
            Op::Andi(d, k) => {
                let v = self.logic(self.reg(d) & k);
                self.set_reg(d, v);
                1
            }
            Op::Ori(d, k) => {
                let v = self.logic(self.reg(d) | k);
                self.set_reg(d, v);
                1
            }
            Op::Mov(d, r) => {
                self.set_reg(d, self.reg(r));
                1
            }
            Op::Movw(d, r) => {
                self.set_reg(d, self.reg(r));
                self.set_reg(d + 1, self.reg(r + 1));
                1
            }
            Op::Ldi(d, k) => {
                self.set_reg(d, k);
                1
            }
            Op::Cpse(d, r) => {
                if self.reg(d) == self.reg(r) {
                    1 + self.skip()
                } else {
                    1
                }
            }
            Op::Com(d) => {
                let r = !self.reg(d);
                let n = r & 0x80 != 0;
                self.set_flags(0b0001_1111, flags(false, n, false, n, r == 0, true));
                self.set_reg(d, r);
                1
            }
            Op::Neg(d) => {
                let a = self.reg(d);
                let r = 0u8.wrapping_sub(a);
                let (n, v) = (r & 0x80 != 0, r == 0x80);
                let h = (r | a) & 0x08 != 0;
                self.set_flags(0b0011_1111, flags(h, n ^ v, v, n, r == 0, r != 0));
                self.set_reg(d, r);
                1
            }
            Op::Inc(d) => {
                let r = self.reg(d).wrapping_add(1);
                let (n, v) = (r & 0x80 != 0, r == 0x80);
                self.set_flags(0b0001_1110, flags(false, n ^ v, v, n, r == 0, false));
                self.set_reg(d, r);
                1
            }
            Op::Dec(d) => {
                let r = self.reg(d).wrapping_sub(1);
                let (n, v) = (r & 0x80 != 0, r == 0x7f);
                self.set_flags(0b0001_1110, flags(false, n ^ v, v, n, r == 0, false));
                self.set_reg(d, r);
                1
            }
            Op::Asr(d) => {
                let a = self.reg(d);
                let r = a >> 1 | a & 0x80;
                self.shift_flags(a, r);
                self.set_reg(d, r);
                1
            }
            Op::Lsr(d) => {
                let a = self.reg(d);
                let r = a >> 1;
                self.shift_flags(a, r);
                self.set_reg(d, r);
                1
            }
            Op::Ror(d) => {
                let a = self.reg(d);
                let r = a >> 1 | u8::from(self.flag(C)) << 7;
                self.shift_flags(a, r);
                self.set_reg(d, r);
                1
            }
            Op::Swap(d) => {
                let a = self.reg(d);
                self.set_reg(d, a.rotate_left(4));
                1
            }
            Op::Adiw(d, k) | Op::Sbiw(d, k) => {
                let w = u16::from(self.reg(d)) | u16::from(self.reg(d + 1)) << 8;
                let add = matches!(op, Op::Adiw(..));
                let r = if add {
                    w.wrapping_add(u16::from(k))
                } else {
                    w.wrapping_sub(u16::from(k))
                };
                let rdh7 = w & 0x8000 != 0;
                let r15 = r & 0x8000 != 0;
                let (v, c) = if add {
                    (!rdh7 & r15, !r15 & rdh7)
                } else {
                    (rdh7 & !r15, r15 & !rdh7)
                };
                self.set_flags(0b0001_1111, flags(false, r15 ^ v, v, r15, r == 0, c));
                self.set_reg(d, r as u8);
                self.set_reg(d + 1, (r >> 8) as u8);
                2
            }
            Op::Mul(d, r) => {
                self.multiply(u16::from(self.reg(d)) * u16::from(self.reg(r)), false);
                2
            }
            Op::Muls(d, r) => {
                let p = i16::from(self.reg(d) as i8) * i16::from(self.reg(r) as i8);
                self.multiply(p as u16, false);
                2
            }
            Op::Mulsu(d, r) => {
                let p = i16::from(self.reg(d) as i8) * i16::from(self.reg(r));
                self.multiply(p as u16, false);
                2
            }
            Op::Fmul(d, r) => {
                self.multiply(u16::from(self.reg(d)) * u16::from(self.reg(r)), true);
                2
            }
            Op::Fmuls(d, r) => {
                let p = i16::from(self.reg(d) as i8) * i16::from(self.reg(r) as i8);
                self.multiply(p as u16, true);
                2
            }
            Op::Fmulsu(d, r) => {
                let p = i16::from(self.reg(d) as i8) * i16::from(self.reg(r));
                self.multiply(p as u16, true);
                2
            }
            Op::Bset(s) => {
                if s == I && !self.flag(I) {
                    // The instruction after SEI runs before any pending interrupt.
                    self.inhibit = true;
                }
                self.set_flag(s, true);
                1
            }
            Op::Bclr(s) => {
                self.set_flag(s, false);
                1
            }
            Op::Bst(d, b) => {
                self.set_flag(T, self.reg(d) & 1 << b != 0);
                1
            }
            Op::Bld(d, b) => {
                let v = self.reg(d) & !(1 << b) | u8::from(self.flag(T)) << b;
                self.set_reg(d, v);
                1
            }
            Op::Sbrc(r, b) => {
                if self.reg(r) & 1 << b == 0 {
                    1 + self.skip()
                } else {
                    1
                }
            }
            Op::Sbrs(r, b) => {
                if self.reg(r) & 1 << b != 0 {
                    1 + self.skip()
                } else {
                    1
                }
            }
            Op::Brbs(s, k) | Op::Brbc(s, k) => {
                let set = self.flag(s);
                if set == matches!(op, Op::Brbs(..)) {
                    self.pc = next.wrapping_add(k as u32) & Self::PC_MASK;
                    2
                } else {
                    1
                }
            }
            Op::Rjmp(k) => {
                self.pc = next.wrapping_add(k as u32) & Self::PC_MASK;
                2
            }
            Op::Rcall(k) => {
                self.push_pc(next)?;
                self.pc = next.wrapping_add(k as u32) & Self::PC_MASK;
                3 + Self::LONG
            }
            Op::Jmp(k) => {
                self.pc = k & Self::PC_MASK;
                3
            }
            Op::Call(k) => {
                self.push_pc(next)?;
                self.pc = k & Self::PC_MASK;
                4 + Self::LONG
            }
            Op::Ijmp => {
                self.pc = u32::from(self.pointer(Ptr::Z)) & Self::PC_MASK;
                2
            }
            Op::Icall => {
                self.push_pc(next)?;
                self.pc = u32::from(self.pointer(Ptr::Z)) & Self::PC_MASK;
                3 + Self::LONG
            }
            Op::Eijmp => {
                self.pc = self.extended(EIND) & Self::PC_MASK;
                2
            }
            Op::Eicall => {
                self.push_pc(next)?;
                self.pc = self.extended(EIND) & Self::PC_MASK;
                4
            }
            Op::Ret => {
                self.pc = self.pop_pc()?;
                4 + Self::LONG
            }
            Op::Reti => {
                self.pc = self.pop_pc()?;
                self.set_flag(I, true);
                // One instruction of the program runs before the next interrupt.
                self.inhibit = true;
                4 + Self::LONG
            }
            Op::Ld(d, p, mode) => {
                let ptr = self.pointer(p);
                let address = match mode {
                    Mode::PreDecrement => ptr.wrapping_sub(1),
                    _ => ptr,
                };
                let v = self.read_data(address)?;
                match mode {
                    Mode::Plain => {}
                    Mode::PostIncrement => self.set_pointer(p, ptr.wrapping_add(1)),
                    Mode::PreDecrement => self.set_pointer(p, address),
                }
                self.set_reg(d, v);
                2
            }
            Op::Ldd(d, p, q) => {
                let v = self.read_data(self.pointer(p).wrapping_add(u16::from(q)))?;
                self.set_reg(d, v);
                2
            }
            Op::Lds(d, k) => {
                let v = self.read_data(k)?;
                self.set_reg(d, v);
                2
            }
            Op::St(p, mode, r) => {
                let ptr = self.pointer(p);
                let address = match mode {
                    Mode::PreDecrement => ptr.wrapping_sub(1),
                    _ => ptr,
                };
                self.write_data(address, self.reg(r))?;
                match mode {
                    Mode::Plain => {}
                    Mode::PostIncrement => self.set_pointer(p, ptr.wrapping_add(1)),
                    Mode::PreDecrement => self.set_pointer(p, address),
                }
                2
            }
            Op::Std(p, q, r) => {
                self.write_data(self.pointer(p).wrapping_add(u16::from(q)), self.reg(r))?;
                2
            }
            Op::Sts(k, r) => {
                self.write_data(k, self.reg(r))?;
                2
            }
            Op::Push(r) => {
                self.push(self.reg(r))?;
                2
            }
            Op::Pop(d) => {
                let v = self.pop()?;
                self.set_reg(d, v);
                2
            }
            Op::In(d, a) => {
                let v = self.read_data(u16::from(a) + 0x20)?;
                self.set_reg(d, v);
                1
            }
            Op::Out(a, r) => {
                self.write_data(u16::from(a) + 0x20, self.reg(r))?;
                1
            }
            Op::Sbi(a, b) => {
                self.write_bits(u16::from(a) + 0x20, 0xff, 1 << b)?;
                2
            }
            Op::Cbi(a, b) => {
                self.write_bits(u16::from(a) + 0x20, 0x00, 1 << b)?;
                2
            }
            Op::Sbic(a, b) | Op::Sbis(a, b) => {
                let set = self.read_data(u16::from(a) + 0x20)? & 1 << b != 0;
                if set == matches!(op, Op::Sbis(..)) {
                    1 + self.skip()
                } else {
                    1
                }
            }
            Op::Lpm(d, increment) => {
                let z = self.pointer(Ptr::Z);
                let v = self.flash.bytes[z as usize % M::CHIP.flash_bytes];
                self.set_reg(d, v);
                if increment {
                    self.set_pointer(Ptr::Z, z.wrapping_add(1));
                }
                3
            }
            Op::Elpm(d, increment) => {
                let at = self.extended(RAMPZ);
                let v = self.flash.bytes[at as usize % M::CHIP.flash_bytes];
                self.set_reg(d, v);
                if increment {
                    let next = at.wrapping_add(1);
                    self.set_pointer(Ptr::Z, next as u16);
                    self.data[RAMPZ as usize] = (next >> 16) as u8 & Self::writable(RAMPZ);
                }
                3
            }
            Op::Spm => {
                return Err(Box::new(AvrError::NotModeled {
                    address: self.address(),
                    what: "self-programming of the flash (SPM)",
                }));
            }
            Op::Wdr => {
                // The watchdog restarts at the instruction's end, with the stores.
                self.io_writes.push((WDR, 0, 0));
                1
            }
            Op::Nop | Op::Break => 1,
            Op::Sleep => {
                let smcr = self.data[SMCR as usize];
                if smcr & SE != 0 {
                    let mode = SleepMode::of(smcr);
                    self.check_sleep(mode)?;
                    // A SLEEP while BODS reads 1 turns the BOD off in the deep modes
                    // (Table 10-1's note; §10.11.2: "A sleep instruction must be executed
                    // while BODS is active").
                    let bods = self.bods_until.is_some_and(|until| self.now < until);
                    // Its edge is set at the instruction's end ([`Avr::enter_sleep`]).
                    self.sleeping = Some(Sleep {
                        mode,
                        edge: 0,
                        from: 0,
                        clamp: [0; MAX_PORTS],
                        bod_off: bods && mode.deep() && self.setup.bod,
                        restart: None,
                    });
                }
                1
            }
            Op::Invalid(note) => {
                return Err(Box::new(AvrError::InvalidOpcode {
                    address: self.address(),
                    opcode: self.word(self.current),
                    note: note.text(),
                }));
            }
            Op::Undefined(what) => {
                return Err(Box::new(AvrError::Undefined {
                    address: self.address(),
                    what: what.text().to_string(),
                }));
            }
        })
    }

    /// Z lengthened by RAMPZ or EIND.
    fn extended(&self, register: u16) -> u32 {
        u32::from(self.data[register as usize]) << 16 | u32::from(self.pointer(Ptr::Z))
    }

    fn word(&self, k: u32) -> u16 {
        let k = k as usize;
        u16::from(self.flash.bytes[2 * k]) | u16::from(self.flash.bytes[2 * k + 1]) << 8
    }
}

/// SREG's H, S, V, N, Z and C bits.
fn flags(h: bool, s: bool, v: bool, n: bool, z: bool, c: bool) -> u8 {
    u8::from(h) << H
        | u8::from(s) << S
        | u8::from(v) << V
        | u8::from(n) << N
        | u8::from(z) << Z
        | u8::from(c) << C
}

/// The cycles of an instruction that may write the data space (a port among it), all
/// fixed: OUT, SBI and CBI, the stores, PUSH and the calls, which push (`long`: the cycle
/// a program counter of three bytes adds).
fn store_cycles(op: Op, long: u64) -> Option<u64> {
    match op {
        Op::Out(..) => Some(1),
        Op::Sbi(..) | Op::Cbi(..) | Op::St(..) | Op::Std(..) | Op::Sts(..) | Op::Push(..) => {
            Some(2)
        }
        Op::Rcall(..) | Op::Icall => Some(3 + long),
        Op::Call(..) | Op::Eicall => Some(4 + if matches!(op, Op::Eicall) { 0 } else { long }),
        _ => None,
    }
}

impl<M: Model> Core<M> {
    /// The bits of the register at a data address that are interrupt flags cleared by
    /// writing 1 to them: PCIFR's and EIFR's, and those of the unmodeled registers. The
    /// peripherals' registers are theirs.
    fn write_one_clears(address: u16) -> u8 {
        match address {
            PCIFR => 0b111,
            EIFR => Self::external_bits(),
            _ => M::CHIP.unmodeled(address).map_or(0, |r| r.flags),
        }
    }

    /// One bit for each external interrupt, as in EIMSK and EIFR.
    fn external_bits() -> u8 {
        ((1u16 << M::CHIP.external.len()) - 1) as u8
    }

    /// The bits of the register at a data address that a store writes: its reserved and
    /// read-only bits keep their value, and a register of flags only has no others
    /// (PCIFR, EIFR). The unmodeled registers' bits are in [`Chip`](crate::model::Chip);
    /// the other registers not listed have all their bits written.
    fn writable(address: u16) -> u8 {
        if let Some(register) = M::CHIP.unmodeled(address) {
            return register.stored;
        }
        match address {
            PCIFR | EIFR => 0,
            EIMSK => Self::external_bits(),
            MCUSR => 0x0f,
            // BODS and BODSE are kept apart ([`Avr::mcucr`]), and JTD has its sequence.
            MCUCR => 0x13,
            RAMPZ if M::CHIP.long_pc => 0b11,
            EIND if M::CHIP.long_pc => 0b1,
            PCICR => 0b111,
            EICRA => (1u16 << (2 * M::CHIP.external.len()).min(8)).wrapping_sub(1) as u8,
            // PCMSK1: PC7 is not a pin of the ATmega328P.
            0x6c if !M::CHIP.long_pc => 0x7f,
            _ => 0xff,
        }
    }
}

/// The pins as the serial interfaces read them: through the port's synchronizer, as
/// PINx.
struct PinView<'a, M: Model> {
    ports: &'a M::PerPort<Port>,
    clock: &'a Clock,
}

impl<M: Model> SerialInputs for PinView<'_, M> {
    fn latch(&self, edge: u64) -> Ticks {
        let tick = self.clock.edge(edge);
        tick.checked_sub(1)
            .and_then(|t| self.clock.falling_until(t))
            .unwrap_or(0)
    }

    fn level(&self, pin: Pin, latch: Ticks) -> bool {
        self.ports[M::CHIP.port(pin.port)].level(pin.bit, latch)
    }

    fn next_change(&self, pin: Pin, from: Ticks) -> Option<Ticks> {
        let port = &self.ports[M::CHIP.port(pin.port)];
        if !port.changed_since(pin.bit, from) {
            return None;
        }
        port.next_change_from(pin.bit, from)
    }

    fn first_edge_reading(&self, t: Ticks) -> u64 {
        // A sample at edge e reads a latch at or after `t` when a falling edge lies in
        // [t, edge(e)): when edge(e) comes after the first falling edge from `t`.
        self.clock.edges_until(self.clock.falling_from(t)) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_changes_are_forgotten_once_latched_even_if_pinx_is_never_read() {
        // 200 changes of PD2, at the odd ticks 1 to 399, and NOPs only: nothing reads
        // PIND. The 150th NOP starts at tick 298, which samples the pins up to tick 297:
        // only the 51 changes from tick 299 on are still needed.
        let mut avr = Avr::new(&Program::from_words(&[0; 300]));
        for k in 0..200 {
            avr.set_input(Pin::d(2), k % 2 == 0, 2 * k + 1);
        }
        for _ in 0..150 {
            avr.step().unwrap();
        }
        assert_eq!(avr.ports[2].held_changes(), 51);
    }

    #[test]
    fn comparisons_the_comparator_does_not_read_are_forgotten_too() {
        // 200 changes of comparison 13 (the bandgap against ADC5), at the odd ticks 1 to
        // 399, while the one read (AIN0 against AIN1) never changes, and NOPs only: once
        // past them, the comparator holds none of them.
        let mut avr = Avr::new(&Program::from_words(&[0; 300]));
        for k in 0..200 {
            avr.set_compare(13, k % 2 == 0, 2 * k + 1);
        }
        for _ in 0..250 {
            avr.step().unwrap();
        }
        assert!(!avr.comparator.holds_changes());
    }

    #[test]
    fn asleep_with_the_oscillator_stopped_only_the_last_change_is_kept() {
        // SMCR = Power-down | SE (LDI r16, 0x05; OUT 0x33, r16), SLEEP ending at tick 6,
        // nothing to wake it: the clock has no edge from there. 2000 changes of PD5 and of
        // comparison 0 at ticks 100, 110, ..., 20090 (the last low): each latches at the
        // first falling edge after the restart, where only the level then matters, so
        // once past them, only the last change of each is kept.
        let mut avr = Avr::new(&Program::from_words(&[0xe005, 0xbf03, 0x9588, 0, 0]));
        for _ in 0..3 {
            avr.step().unwrap();
        }
        assert_eq!((avr.now, avr.is_sleeping()), (6, true));
        for k in 0..2000 {
            avr.set_input(Pin::d(5), k % 2 == 0, 100 + 10 * k);
            avr.set_compare(0, k % 2 == 0, 100 + 10 * k);
        }
        assert!(!avr.wait(30_000));
        assert!(
            avr.ports[2].held_changes() <= 1,
            "{} pin changes held",
            avr.ports[2].held_changes()
        );
        assert!(
            avr.comparator.held_inputs() <= 1,
            "{} comparator changes held",
            avr.comparator.held_inputs()
        );
        assert_eq!(avr.ports[2].peek_pins(30_000) & 1 << 5, 0);
        assert!(!avr.comparator.output(30_000));
    }

    #[test]
    fn a_pin_clocked_timer_without_events_keeps_only_the_edges_in_flight() {
        // Timer1 on T1's rising edges (LDI r16, 7; STS TCCR1B, r16), normal mode: no event
        // for 65536 counts. 400 changes of PD5, two cycles apart, and NOPs: every rise is
        // counted, and the queue holds only the edges not yet counted, not all of them.
        let mut words = vec![0xe007, 0x9300, 0x0081];
        words.resize(1000, 0);
        let mut avr = Avr::new(&Program::from_words(&words));
        for k in 0..400 {
            avr.set_input(Pin::d(5), k % 2 == 0, 10 + 4 * k);
        }
        for _ in 0..900 {
            avr.step().unwrap();
        }
        assert_eq!(avr.data(0x84), 200);
        assert!(
            avr.clock_edges[1].len() <= 4,
            "{} edges held",
            avr.clock_edges[1].len()
        );
    }
}
