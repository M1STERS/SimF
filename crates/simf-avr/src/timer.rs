//! The timer/counters' counting, compare units, input capture and flags (DS40002061B
//! §15 Timer/Counter0, §16 Timer/Counter1, §18 Timer/Counter2).
//!
//! **Slots.** A timer clock (a tap of the prescaler, an edge of the I/O clock, or an edge
//! of the T0/T1 pin) ends a slot: the time TCNT holds one value. Whatever that value
//! decides happens at the timer clock that ends its slot, as the datasheet's timing
//! figures draw it (Figures 15-8 to 15-11, 16-10 to 16-13, 18-8 to 18-11): a compare
//! match sets its flag and acts on its output there, TOP and BOTTOM update the
//! double-buffered OCRx and set their flags there, and the counter takes its next value
//! there.
//!
//! **Lazily.** Between such events the counter moves by one per timer clock, so a timer
//! is only brought up to date when an event is due or a register is read or written:
//! its state is kept at an edge of the I/O clock (`base`), and TCNT at a later edge is
//! counted from there.
//!
//! **Writes** take effect at the edge that ends the writing instruction, for the timer
//! clocks after it; a write to TCNT also overrides a count at that edge (the
//! datasheet's "a CPU write overrides all counter clear or count operations"), and
//! blocks the compare matches of the timer clock after it (§15.5.2, §16.7.2).
//!
//! **Inputs.** The edges of a timer's clock pin and its input captures come from the
//! core, which samples the pins: each at the I/O clock edge where it acts (see
//! [`Inputs`]).

use std::collections::VecDeque;

use crate::port::{Pin, PortId};
use crate::prescaler::Prescaler;

/// A timer's registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reg {
    Tifr,
    Tccra,
    Tccrb,
    /// Timer1's TCCR1C: the FOC1A and FOC1B strobes.
    Tccrc,
    /// TCNT, or its low byte.
    Tcnt,
    TcntH,
    Ocra,
    OcraH,
    Ocrb,
    OcrbH,
    /// The ATmega2560's third compare unit of its 16-bit timers.
    Ocrc,
    OcrcH,
    /// Timer1's ICR1, its low byte.
    Icr,
    IcrH,
    Timsk,
}

/// What clocks a timer, from its clock select bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Stopped,
    /// The I/O clock divided by N (1 is the clock itself).
    Divided(u64),
    /// Its clock pin's (T0, T1) rising or falling edges.
    Pin {
        rising: bool,
    },
}

/// How a mode counts (Tables 15-8, 16-4 and 18-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    Ctc,
    Fast,
    PhaseCorrect,
    /// Timer1's phase and frequency correct PWM: as phase correct, with the double
    /// buffer taken at BOTTOM.
    PhaseFreqCorrect,
}

/// Where TOP is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Top {
    Fixed(u16),
    OcrA,
    Icr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mode {
    kind: Kind,
    top: Top,
}

impl Mode {
    const fn new(kind: Kind, top: Top) -> Option<Self> {
        Some(Self { kind, top })
    }

    fn pwm(self) -> bool {
        matches!(
            self.kind,
            Kind::Fast | Kind::PhaseCorrect | Kind::PhaseFreqCorrect
        )
    }

    fn dual_slope(self) -> bool {
        matches!(self.kind, Kind::PhaseCorrect | Kind::PhaseFreqCorrect)
    }
}

/// What is fixed about a timer.
#[derive(Debug)]
pub(crate) struct Spec {
    /// The datasheet's name.
    pub(crate) name: &'static str,
    /// MAX, its counter's largest value.
    max: u16,
    /// Its registers: data address, which, and the datasheet's name.
    registers: &'static [(u16, Reg, &'static str)],
    /// The waveform generation modes by WGMn3:0; `None` is reserved.
    modes: [Option<Mode>; 16],
    /// The tables the modes are from, for the messages.
    tables: &'static str,
    /// The pins of its compare units: OCnA, OCnB and, on the ATmega2560's 16-bit
    /// timers, OCnC.
    pub(crate) pins: &'static [Pin],
    /// The pin that can clock it (Tn), and the timers whose outputs share that pin.
    pub(crate) clock_pin: Option<Pin>,
    pub(crate) clock_pin_drivers: &'static [usize],
    /// The pin of its input capture (ICPn).
    pub(crate) capture_pin: Option<Pin>,
    /// Its bit in PRR (PRR0), or 8 places to the left in PRR1.
    pub(crate) power: u16,
    /// The interrupt vectors of TOV, OCFA, OCFB, OCFC and ICF (the flags' bits 0 to 3
    /// and 5),
    /// as [`Avr::raise_interrupt`](crate::Avr::raise_interrupt) numbers them: vector k
    /// at word 2k, the reset 0 (Table 12-6 numbers them from 1, at the same addresses).
    pub(crate) vectors: [Option<usize>; 5],
    /// The clock select bits' sources (Tables 15-9, 16-5 and 18-9).
    sources: [Source; 8],
    /// The modes in which COMnA = 01 toggles OCnA in a PWM mode (Tables 15-3, 15-4,
    /// 16-2, 16-3, 18-3, 18-4); elsewhere in PWM it is normal port operation.
    toggle_a: u16,
    /// Whether COMnB = 01 is reserved in a PWM mode (Tables 15-6, 15-7, 18-6, 18-7);
    /// Timer1's is normal port operation (Tables 16-2, 16-3).
    reserved_b_toggle: bool,
    /// The register holding the FOC strobes (bits 7 and 6).
    foc: Reg,
    /// TCCRB's writable bits, and the flags' (TIFR's and TIMSK's).
    tccrb_bits: u8,
    flag_bits: u8,
}

impl Spec {
    /// Its register at data address `address`, if there is one.
    #[inline]
    pub(crate) fn register(&self, address: u16) -> Option<Reg> {
        self.registers
            .iter()
            .find(|&&(a, _, _)| a == address)
            .map(|&(_, reg, _)| reg)
    }

    /// The datasheet's name of its register at data address `address`.
    #[inline]
    pub(crate) fn register_name(&self, address: u16) -> &'static str {
        self.registers
            .iter()
            .find(|&&(a, _, _)| a == address)
            .map_or("a timer register", |&(_, _, name)| name)
    }
}

/// The flags' bits in TIFR and TIMSK: TOV, OCFA, OCFB, OCFC, ICF.
const TOV: u8 = 1;
const OCF: [u8; 3] = [2, 4, 8];
const ICF: u8 = 0x20;
pub(crate) const FLAGS: [u8; 5] = [TOV, OCF[0], OCF[1], OCF[2], ICF];

use Kind::{Ctc, Fast, Normal, PhaseCorrect, PhaseFreqCorrect};
use Top::{Fixed, Icr, OcrA};

/// Tables 15-8 and 18-8.
const EIGHT_BIT_MODES: [Option<Mode>; 16] = [
    Mode::new(Normal, Fixed(0xff)),
    Mode::new(PhaseCorrect, Fixed(0xff)),
    Mode::new(Ctc, OcrA),
    Mode::new(Fast, Fixed(0xff)),
    None,
    Mode::new(PhaseCorrect, OcrA),
    None,
    Mode::new(Fast, OcrA),
    None,
    None,
    None,
    None,
    None,
    None,
    None,
    None,
];

const DIVIDED_BY_PRESCALER_1: [Source; 8] = [
    Source::Stopped,
    Source::Divided(1),
    Source::Divided(8),
    Source::Divided(64),
    Source::Divided(256),
    Source::Divided(1024),
    Source::Pin { rising: false },
    Source::Pin { rising: true },
];

pub(crate) const TIMER0: Spec = Spec {
    name: "Timer/Counter0",
    max: 0xff,
    registers: &[
        (0x35, Reg::Tifr, "TIFR0"),
        (0x44, Reg::Tccra, "TCCR0A"),
        (0x45, Reg::Tccrb, "TCCR0B"),
        (0x46, Reg::Tcnt, "TCNT0"),
        (0x47, Reg::Ocra, "OCR0A"),
        (0x48, Reg::Ocrb, "OCR0B"),
        (0x6e, Reg::Timsk, "TIMSK0"),
    ],
    modes: EIGHT_BIT_MODES,
    tables: "Tables 15-8 and 18-8",
    pins: &[Pin::d(6), Pin::d(5)],
    clock_pin: Some(Pin::d(4)),
    clock_pin_drivers: &[],
    capture_pin: None,
    power: 0x20,
    // TIMER0_OVF at 0x0020, COMPA at 0x001C, COMPB at 0x001E.
    vectors: [Some(16), Some(14), Some(15), None, None],
    sources: DIVIDED_BY_PRESCALER_1,
    toggle_a: 1 << 5 | 1 << 7,
    reserved_b_toggle: true,
    foc: Reg::Tccrb,
    tccrb_bits: 0x0f,
    flag_bits: 0x07,
};

pub(crate) const TIMER1: Spec = Spec {
    name: "Timer/Counter1",
    max: 0xffff,
    registers: &[
        (0x36, Reg::Tifr, "TIFR1"),
        (0x80, Reg::Tccra, "TCCR1A"),
        (0x81, Reg::Tccrb, "TCCR1B"),
        (0x82, Reg::Tccrc, "TCCR1C"),
        (0x84, Reg::Tcnt, "TCNT1L"),
        (0x85, Reg::TcntH, "TCNT1H"),
        (0x86, Reg::Icr, "ICR1L"),
        (0x87, Reg::IcrH, "ICR1H"),
        (0x88, Reg::Ocra, "OCR1AL"),
        (0x89, Reg::OcraH, "OCR1AH"),
        (0x8a, Reg::Ocrb, "OCR1BL"),
        (0x8b, Reg::OcrbH, "OCR1BH"),
        (0x6f, Reg::Timsk, "TIMSK1"),
    ],
    // Table 16-4.
    modes: [
        Mode::new(Normal, Fixed(0xffff)),
        Mode::new(PhaseCorrect, Fixed(0x00ff)),
        Mode::new(PhaseCorrect, Fixed(0x01ff)),
        Mode::new(PhaseCorrect, Fixed(0x03ff)),
        Mode::new(Ctc, OcrA),
        Mode::new(Fast, Fixed(0x00ff)),
        Mode::new(Fast, Fixed(0x01ff)),
        Mode::new(Fast, Fixed(0x03ff)),
        Mode::new(PhaseFreqCorrect, Icr),
        Mode::new(PhaseFreqCorrect, OcrA),
        Mode::new(PhaseCorrect, Icr),
        Mode::new(PhaseCorrect, OcrA),
        Mode::new(Ctc, Icr),
        None,
        Mode::new(Fast, Icr),
        Mode::new(Fast, OcrA),
    ],
    tables: "Table 16-4",
    pins: &[Pin::b(1), Pin::b(2)],
    // T1 is PD5, Timer0's OC0B; Timer2's OC2B is PD3, on the same port.
    clock_pin: Some(Pin::d(5)),
    clock_pin_drivers: &[0, 2],
    capture_pin: Some(Pin::b(0)),
    power: 0x08,
    // TIMER1_OVF at 0x001A, COMPA at 0x0016, COMPB at 0x0018, CAPT at 0x0014.
    vectors: [Some(13), Some(11), Some(12), None, Some(10)],
    sources: DIVIDED_BY_PRESCALER_1,
    toggle_a: 1 << 9 | 1 << 11 | 1 << 14 | 1 << 15,
    reserved_b_toggle: false,
    foc: Reg::Tccrc,
    tccrb_bits: 0xdf,
    flag_bits: 0x27,
};

pub(crate) const TIMER2: Spec = Spec {
    name: "Timer/Counter2",
    max: 0xff,
    registers: &[
        (0x37, Reg::Tifr, "TIFR2"),
        (0xb0, Reg::Tccra, "TCCR2A"),
        (0xb1, Reg::Tccrb, "TCCR2B"),
        (0xb2, Reg::Tcnt, "TCNT2"),
        (0xb3, Reg::Ocra, "OCR2A"),
        (0xb4, Reg::Ocrb, "OCR2B"),
        (0x70, Reg::Timsk, "TIMSK2"),
    ],
    modes: EIGHT_BIT_MODES,
    tables: "Tables 15-8 and 18-8",
    pins: &[Pin::b(3), Pin::d(3)],
    clock_pin: None,
    clock_pin_drivers: &[],
    capture_pin: None,
    power: 0x40,
    // TIMER2_OVF at 0x0012, COMPA at 0x000E, COMPB at 0x0010.
    vectors: [Some(9), Some(7), Some(8), None, None],
    sources: [
        Source::Stopped,
        Source::Divided(1),
        Source::Divided(8),
        Source::Divided(32),
        Source::Divided(64),
        Source::Divided(128),
        Source::Divided(256),
        Source::Divided(1024),
    ],
    toggle_a: 1 << 5 | 1 << 7,
    reserved_b_toggle: true,
    foc: Reg::Tccrb,
    tccrb_bits: 0x0f,
    flag_bits: 0x07,
};

// The ATmega2560's (DS40002211A §16, §17, §20; Table 14-1 for the vectors, §13.3 for the
// pins, §11.10 for PRR0 and PRR1): Timer0 and Timer2 as the ATmega328P's on other pins,
// and four 16-bit timers as its Timer1 with a third compare unit. None of its Tn pins is
// a compare output.
pub(crate) const MEGA_TIMER0: Spec = Spec {
    pins: &[Pin::b(7), Pin::new(PortId::G, 5)],
    clock_pin: Some(Pin::d(7)),
    vectors: [Some(23), Some(21), Some(22), None, None],
    ..TIMER0
};
pub(crate) const MEGA_TIMER2: Spec = Spec {
    pins: &[Pin::b(4), Pin::new(PortId::H, 6)],
    vectors: [Some(15), Some(13), Some(14), None, None],
    ..TIMER2
};
const MEGA_16_BIT: Spec = Spec {
    tables: "Table 17-2",
    clock_pin_drivers: &[],
    flag_bits: 0x2f,
    ..TIMER1
};
pub(crate) const MEGA_TIMER1: Spec = Spec {
    name: "Timer/Counter1",
    registers: &[
        (0x36, Reg::Tifr, "TIFR1"),
        (0x80, Reg::Tccra, "TCCR1A"),
        (0x81, Reg::Tccrb, "TCCR1B"),
        (0x82, Reg::Tccrc, "TCCR1C"),
        (0x84, Reg::Tcnt, "TCNT1L"),
        (0x85, Reg::TcntH, "TCNT1H"),
        (0x86, Reg::Icr, "ICR1L"),
        (0x87, Reg::IcrH, "ICR1H"),
        (0x88, Reg::Ocra, "OCR1AL"),
        (0x89, Reg::OcraH, "OCR1AH"),
        (0x8a, Reg::Ocrb, "OCR1BL"),
        (0x8b, Reg::OcrbH, "OCR1BH"),
        (0x8c, Reg::Ocrc, "OCR1CL"),
        (0x8d, Reg::OcrcH, "OCR1CH"),
        (0x6f, Reg::Timsk, "TIMSK1"),
    ],
    pins: &[
        Pin::new(PortId::B, 5),
        Pin::new(PortId::B, 6),
        Pin::new(PortId::B, 7),
    ],
    clock_pin: Some(Pin::new(PortId::D, 6)),
    clock_pin_drivers: &[],
    capture_pin: Some(Pin::new(PortId::D, 4)),
    power: 0x0008,
    vectors: [Some(20), Some(17), Some(18), Some(19), Some(16)],
    ..MEGA_16_BIT
};
pub(crate) const MEGA_TIMER3: Spec = Spec {
    name: "Timer/Counter3",
    registers: &[
        (0x38, Reg::Tifr, "TIFR3"),
        (0x90, Reg::Tccra, "TCCR3A"),
        (0x91, Reg::Tccrb, "TCCR3B"),
        (0x92, Reg::Tccrc, "TCCR3C"),
        (0x94, Reg::Tcnt, "TCNT3L"),
        (0x95, Reg::TcntH, "TCNT3H"),
        (0x96, Reg::Icr, "ICR3L"),
        (0x97, Reg::IcrH, "ICR3H"),
        (0x98, Reg::Ocra, "OCR3AL"),
        (0x99, Reg::OcraH, "OCR3AH"),
        (0x9a, Reg::Ocrb, "OCR3BL"),
        (0x9b, Reg::OcrbH, "OCR3BH"),
        (0x9c, Reg::Ocrc, "OCR3CL"),
        (0x9d, Reg::OcrcH, "OCR3CH"),
        (0x71, Reg::Timsk, "TIMSK3"),
    ],
    pins: &[
        Pin::new(PortId::E, 3),
        Pin::new(PortId::E, 4),
        Pin::new(PortId::E, 5),
    ],
    clock_pin: Some(Pin::new(PortId::E, 6)),
    clock_pin_drivers: &[],
    capture_pin: Some(Pin::new(PortId::E, 7)),
    power: 0x0800,
    vectors: [Some(35), Some(32), Some(33), Some(34), Some(31)],
    ..MEGA_16_BIT
};
pub(crate) const MEGA_TIMER4: Spec = Spec {
    name: "Timer/Counter4",
    registers: &[
        (0x39, Reg::Tifr, "TIFR4"),
        (0xa0, Reg::Tccra, "TCCR4A"),
        (0xa1, Reg::Tccrb, "TCCR4B"),
        (0xa2, Reg::Tccrc, "TCCR4C"),
        (0xa4, Reg::Tcnt, "TCNT4L"),
        (0xa5, Reg::TcntH, "TCNT4H"),
        (0xa6, Reg::Icr, "ICR4L"),
        (0xa7, Reg::IcrH, "ICR4H"),
        (0xa8, Reg::Ocra, "OCR4AL"),
        (0xa9, Reg::OcraH, "OCR4AH"),
        (0xaa, Reg::Ocrb, "OCR4BL"),
        (0xab, Reg::OcrbH, "OCR4BH"),
        (0xac, Reg::Ocrc, "OCR4CL"),
        (0xad, Reg::OcrcH, "OCR4CH"),
        (0x72, Reg::Timsk, "TIMSK4"),
    ],
    pins: &[
        Pin::new(PortId::H, 3),
        Pin::new(PortId::H, 4),
        Pin::new(PortId::H, 5),
    ],
    clock_pin: Some(Pin::new(PortId::H, 7)),
    clock_pin_drivers: &[],
    capture_pin: Some(Pin::new(PortId::L, 0)),
    power: 0x1000,
    vectors: [Some(45), Some(42), Some(43), Some(44), Some(41)],
    ..MEGA_16_BIT
};
pub(crate) const MEGA_TIMER5: Spec = Spec {
    name: "Timer/Counter5",
    registers: &[
        (0x3a, Reg::Tifr, "TIFR5"),
        (0x120, Reg::Tccra, "TCCR5A"),
        (0x121, Reg::Tccrb, "TCCR5B"),
        (0x122, Reg::Tccrc, "TCCR5C"),
        (0x124, Reg::Tcnt, "TCNT5L"),
        (0x125, Reg::TcntH, "TCNT5H"),
        (0x126, Reg::Icr, "ICR5L"),
        (0x127, Reg::IcrH, "ICR5H"),
        (0x128, Reg::Ocra, "OCR5AL"),
        (0x129, Reg::OcraH, "OCR5AH"),
        (0x12a, Reg::Ocrb, "OCR5BL"),
        (0x12b, Reg::OcrbH, "OCR5BH"),
        (0x12c, Reg::Ocrc, "OCR5CL"),
        (0x12d, Reg::OcrcH, "OCR5CH"),
        (0x73, Reg::Timsk, "TIMSK5"),
    ],
    pins: &[
        Pin::new(PortId::L, 3),
        Pin::new(PortId::L, 4),
        Pin::new(PortId::L, 5),
    ],
    clock_pin: Some(Pin::new(PortId::L, 2)),
    clock_pin_drivers: &[],
    capture_pin: Some(Pin::new(PortId::L, 1)),
    power: 0x2000,
    vectors: [Some(50), Some(47), Some(48), Some(49), Some(46)],
    ..MEGA_16_BIT
};

/// What a write did that the core must act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    /// A reserved setting (the description, with its table).
    Reserved(String),
}

/// An output's change: from edge `edge` on, an OCnx pin shows
/// `level`, or the port (`None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Output {
    pub(crate) edge: u64,
    pub(crate) pin: Pin,
    pub(crate) level: Option<bool>,
    /// Whether it is an 8-bit timer's, as OC0A on the pin it shares with OC1C.
    pub(crate) narrow: bool,
}

/// What bringing a timer up to date did that the core must act on: its outputs'
/// changes and, when its flags are synchronized to the CPU ([`Timer::set_deferred`]),
/// the flags it set, each `(edge, bits)`, in time order.
#[derive(Debug, Default)]
pub(crate) struct Report {
    pub(crate) outputs: Vec<Output>,
    pub(crate) flags: Vec<(u64, u8)>,
    /// The watched flags that rose ([`Timer::set_watched`]), each `(edge, bits)`.
    pub(crate) raised: Vec<(u64, u8)>,
}

/// Edges at I/O clock edges, each `(edge, rising)`, in time order.
pub(crate) type Edges = VecDeque<(u64, bool)>;

static NO_EDGES: Edges = VecDeque::new();

/// What a timer takes from its pins, as the core samples them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Inputs<'a> {
    /// The changes of its clock pin (T0, T1), each at the edge where a timer clocked by
    /// that edge's sense counts it.
    pub(crate) clocks: &'a Edges,
    /// The changes of its capture input (ICP1), each at the edge where it captures if
    /// its sense is ICESn's.
    pub(crate) captures: &'a Edges,
}

impl Inputs<'static> {
    /// No inputs.
    #[inline]
    pub(crate) fn none() -> Self {
        Self {
            clocks: &NO_EDGES,
            captures: &NO_EDGES,
        }
    }
}

/// A timer/counter.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timer {
    spec: &'static Spec,
    tccra: u8,
    /// TCCRB without the FOC strobes.
    tccrb: u8,
    tcnt: u16,
    /// The compare registers the comparators use, and their buffers, which the CPU
    /// reads and writes (the same outside the PWM modes).
    ocr: [u16; 3],
    buffer: [u16; 3],
    /// Timer1's input capture register.
    icr: u16,
    /// Timer1's TEMP, the high byte of a 16-bit access (§16.3).
    temp: u8,
    timsk: u8,
    tifr: u8,
    /// The OCnx registers of the waveform generator.
    oc: [bool; 3],
    /// Counting up (a dual-slope mode counts down from TOP to BOTTOM).
    up: bool,
    /// A write to TCNT blocks the compare matches of the next timer clock.
    blocked: bool,
    /// The edge of its clock source its state is at (the I/O clock's, or Timer2's
    /// asynchronous clock's): every timer clock up to it is handled.
    base: u64,
    /// What its outputs showed when last reported.
    shown: [Option<bool>; 3],
    /// Its flags reach TIFR through a synchronizer (Timer2 asynchronously, §18.9): they
    /// are reported, and the core sets them when the CPU sees them.
    deferred: bool,
    /// PRR stops its clock (§10.9): it counts nothing and captures nothing; its state
    /// stays as it is.
    frozen: bool,
    /// The flags whose rising edges are reported (the ADC's auto trigger listens to
    /// one): each time one of them goes from 0 to 1 as it counts.
    watched: u8,
}

impl Timer {
    /// A timer as reset leaves it: every register 0, stopped.
    pub(crate) fn new(spec: &'static Spec) -> Self {
        Self {
            spec,
            tccra: 0,
            tccrb: 0,
            tcnt: 0,
            ocr: [0; 3],
            buffer: [0; 3],
            icr: 0,
            temp: 0,
            timsk: 0,
            tifr: 0,
            oc: [false; 3],
            up: true,
            blocked: false,
            base: 0,
            shown: [None; 3],
            deferred: false,
            frozen: false,
            watched: 0,
        }
    }

    /// PRR stops its clock, or lets it run again, from where it is (brought up to date).
    #[inline]
    pub(crate) fn set_frozen(&mut self, frozen: bool) {
        self.frozen = frozen;
    }

    /// Whether PRR stops it.
    #[inline]
    pub(crate) fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// From here on its state is at edge `edge` of another clock (Timer2's change of
    /// clock source, ASSR's AS2): the count stays.
    #[inline]
    pub(crate) fn rebase(&mut self, edge: u64) {
        self.base = edge;
    }

    /// Whether its flags are reported instead of set ([`Report::flags`]).
    #[inline]
    pub(crate) fn set_deferred(&mut self, deferred: bool) {
        self.deferred = deferred;
    }

    /// Flags reaching TIFR from the synchronizer.
    #[inline]
    pub(crate) fn set_flags(&mut self, bits: u8) {
        self.tifr |= bits & self.spec().flag_bits;
    }

    /// Whether its clock select runs it (CSn2:0 ≠ 0), frozen or not.
    #[inline]
    pub(crate) fn running(&self) -> bool {
        self.tccrb & 0b111 != 0
    }

    #[inline]
    pub(crate) fn spec(&self) -> &'static Spec {
        self.spec
    }

    /// How many compare units it has.
    fn channels(&self) -> usize {
        self.spec.pins.len()
    }

    fn wide(&self) -> bool {
        self.spec().max == 0xffff
    }

    /// What clocks it: nothing while PRR stops it.
    fn source(&self) -> Source {
        if self.frozen {
            return Source::Stopped;
        }
        self.spec().sources[usize::from(self.tccrb & 0b111)]
    }

    /// WGMn3:0 (Timer0 and Timer2 have no WGMn3: their TCCRB bit 4 is always 0).
    fn wgm(&self) -> u8 {
        (self.tccrb >> 1 & 0b1100) | (self.tccra & 0b11)
    }

    /// The mode its WGM bits select; a reserved one counts as normal (a write that
    /// selects it is an error first).
    fn mode(&self) -> Mode {
        self.spec().modes[usize::from(self.wgm())].unwrap_or(Mode {
            kind: Kind::Normal,
            top: Top::Fixed(self.spec().max),
        })
    }

    fn top(&self, mode: Mode) -> u16 {
        match mode.top {
            Top::Fixed(v) => v,
            Top::OcrA => self.ocr[0],
            Top::Icr => self.icr,
        }
    }

    /// COMnx1:0 of channel `x`.
    fn com(&self, x: usize) -> u8 {
        self.tccra >> (6 - 2 * x) & 0b11
    }

    /// Whether channel `x`'s output overrides its port: COMnx not 0, but 01 where the
    /// tables give "normal port operation" (the PWM modes, but channel A in the modes of
    /// `toggle_a`).
    fn connected(&self, x: usize) -> bool {
        match self.com(x) {
            0 => false,
            1 => !self.mode().pwm() || (x == 0 && self.spec().toggle_a & 1 << self.wgm() != 0),
            _ => true,
        }
    }

    /// What channel `x`'s pin shows instead of its port, if anything.
    fn output(&self, x: usize) -> Option<bool> {
        self.connected(x).then_some(self.oc[x])
    }

    /// Reports the outputs that changed since they were last reported, at `edge`.
    fn report(&mut self, edge: u64, out: &mut Vec<Output>) {
        for x in 0..self.channels() {
            let level = self.output(x);
            if level != self.shown[x] {
                self.shown[x] = level;
                out.push(Output {
                    edge,
                    pin: self.spec().pins[x],
                    level,
                    narrow: self.spec().max == 0xff,
                });
            }
        }
    }

    /// The flags of the interrupts it requests: each flag with its enable.
    #[inline]
    pub(crate) fn requests(&self) -> u8 {
        self.tifr & self.timsk
    }

    /// Whether one of its interrupts is enabled.
    #[inline]
    pub(crate) fn enabled(&self) -> bool {
        self.timsk != 0
    }

    /// The prescaler's division that clocks it, if it runs from the prescaler.
    #[inline]
    pub(crate) fn division(&self) -> Option<u64> {
        match self.source() {
            Source::Divided(n) => Some(n),
            _ => None,
        }
    }

    /// Over how many I/O clocks, from now, what it does next has all been done before,
    /// if the prescaler clocks it: 4·(MAX + 1) + 1 timer clocks of N (see
    /// [`Avr::next_while_asleep`](crate::Avr)).
    #[inline]
    pub(crate) fn horizon(&self) -> Option<u64> {
        self.division()
            .map(|n| (4 * (u64::from(self.spec().max) + 1) + 1) * n)
    }

    /// Whether its clock pin clocks it (CSn2:0 = 6 or 7).
    #[inline]
    pub(crate) fn clocked_by_pin(&self) -> bool {
        matches!(self.source(), Source::Pin { .. })
    }

    /// Whether an input capture can happen: not while ICR1 is TOP (§16.6: "the ICP1 is
    /// disconnected and consequently the Input Capture function is disabled").
    #[inline]
    pub(crate) fn captures(&self) -> bool {
        self.mode().top != Top::Icr
    }

    /// Whether the input capture noise canceler is on (TCCR1B's ICNC1).
    #[inline]
    pub(crate) fn cancels_noise(&self) -> bool {
        self.spec.capture_pin.is_some() && self.tccrb & 0x80 != 0
    }

    /// The edge its state is at.
    #[inline]
    pub(crate) fn base(&self) -> u64 {
        self.base
    }

    /// Its flags now (TIFRn).
    #[inline]
    pub(crate) fn tifr(&self) -> u8 {
        self.tifr
    }

    /// Reports the rising edges of the flags `bits` from now on (none: 0).
    #[inline]
    pub(crate) fn set_watched(&mut self, bits: u8) {
        self.watched = bits;
    }

    /// The hardware clears flag `bit` as its vector runs.
    #[inline]
    pub(crate) fn clear_flag(&mut self, bit: u8) {
        self.tifr &= !bit;
    }

    /// TCNT now.
    #[inline]
    pub(crate) fn count(&self) -> u16 {
        self.tcnt
    }

    /// An input capture of `value`, outside the counting (the core's, for a capture it
    /// found after the timer had passed its edge): ICR1 takes `value` and ICF1 is set.
    #[inline]
    pub(crate) fn capture_late(&mut self, value: u16) {
        self.icr = value;
        self.tifr |= ICF;
    }

    /// Whether a capture of sense `rising` captures now: ICR1 is not TOP and the sense
    /// is ICESn's.
    #[inline]
    pub(crate) fn takes_capture(&self, rising: bool) -> bool {
        !self.frozen && self.captures() && rising == (self.tccrb & 0x40 != 0)
    }

    /// How many timer clocks after `base` the next event comes: the clock that ends a
    /// slot whose value decides something (a compare value, TOP, BOTTOM or MAX), or the
    /// first, while a TCNT write blocks it.
    fn clocks_to_event(&self) -> u64 {
        if self.blocked {
            return 1;
        }
        let mode = self.mode();
        let v = self.tcnt;
        // (A compare unit the timer does not have stays 0, as BOTTOM.)
        let values = [
            self.ocr[0],
            self.ocr[1],
            self.ocr[2],
            self.top(mode),
            0,
            self.spec().max,
        ];
        let distance = values
            .into_iter()
            .filter_map(|w| {
                if self.up {
                    w.checked_sub(v)
                } else {
                    v.checked_sub(w)
                }
            })
            .min()
            .unwrap_or(0);
        u64::from(distance) + 1
    }

    /// The edges of its pin's clock after `base`, of the sense it counts.
    fn pin_clocks<'a>(&self, inputs: Inputs<'a>) -> impl Iterator<Item = u64> + 'a {
        let base = self.base;
        let rising = match self.source() {
            Source::Pin { rising } => Some(rising),
            _ => None,
        };
        inputs
            .clocks
            .iter()
            .filter(move |&&(e, r)| e > base && Some(r) == rising)
            .map(|&(e, _)| e)
    }

    /// The edge of the `k`-th timer clock after `base` (k ≥ 1), if it is known.
    fn clock_edge(&self, k: u64, prescaler: &Prescaler, inputs: Inputs) -> Option<u64> {
        match self.source() {
            Source::Stopped => None,
            Source::Divided(n) => {
                let first = prescaler.next_tap(self.base, n)?;
                Some(first + (k - 1) * n)
            }
            Source::Pin { .. } => self.pin_clocks(inputs).nth(k as usize - 1),
        }
    }

    /// The edge of its next counting event, if it has one.
    fn next_count_event(&self, prescaler: &Prescaler, inputs: Inputs) -> Option<u64> {
        self.clock_edge(self.clocks_to_event(), prescaler, inputs)
    }

    /// Its next input capture after `base`, whatever its sense.
    fn next_capture(&self, inputs: Inputs) -> Option<(u64, bool)> {
        if self.frozen {
            return None;
        }
        let base = self.base;
        inputs.captures.iter().copied().find(|&(e, _)| e > base)
    }

    /// The I/O clock edge of its next event, if it has one.
    #[inline]
    pub(crate) fn next_event(&self, prescaler: &Prescaler, inputs: Inputs) -> Option<u64> {
        let count = self.next_count_event(prescaler, inputs);
        let capture = self.next_capture(inputs).map(|(e, _)| e);
        count.into_iter().chain(capture).min()
    }

    /// The timer clocks in (`base`, `edge`].
    fn clocks_until(&self, edge: u64, prescaler: &Prescaler, inputs: Inputs) -> u64 {
        match self.source() {
            Source::Stopped => 0,
            Source::Divided(n) => match prescaler.next_tap(self.base, n) {
                Some(first) if first <= edge => (edge - first) / n + 1,
                _ => 0,
            },
            Source::Pin { .. } => self.pin_clocks(inputs).take_while(|&e| e <= edge).count() as u64,
        }
    }

    /// Counts the timer clocks in (`base`, `edge`], where no event is.
    fn count_to(&mut self, edge: u64, prescaler: &Prescaler, inputs: Inputs) {
        let counted = self.clocks_until(edge, prescaler, inputs) as u16;
        self.tcnt = if self.up {
            self.tcnt.wrapping_add(counted)
        } else {
            self.tcnt.wrapping_sub(counted)
        };
        self.base = edge.max(self.base);
    }

    /// Brings it up to edge `edge`: handles every event up to it and counts the timer
    /// clocks after the last; returns the flags set at `edge` itself (none when they are
    /// deferred: they are in the report).
    pub(crate) fn catch_up(
        &mut self,
        edge: u64,
        prescaler: &Prescaler,
        inputs: Inputs,
        out: &mut Report,
    ) -> u8 {
        let mut at_edge = 0;
        loop {
            let count = self.next_count_event(prescaler, inputs);
            let capture = self.next_capture(inputs);
            let Some(at) = count.into_iter().chain(capture.map(|(e, _)| e)).min() else {
                break;
            };
            if at > edge {
                break;
            }
            let mut flags = 0;
            if let Some((e, rising)) = capture
                && e == at
            {
                // TCNT as it is in the cycle before the edge: its value then.
                self.count_to(at - 1, prescaler, inputs);
                flags |= self.capture(rising);
                if count != Some(at) {
                    self.count_to(at, prescaler, inputs);
                }
            }
            if count == Some(at) {
                let k = self.clocks_to_event();
                // The value of the slot that this clock ends.
                let step = (k - 1) as u16;
                self.tcnt = if self.up {
                    self.tcnt + step
                } else {
                    self.tcnt - step
                };
                self.base = at;
                flags |= self.end_slot();
            }
            if self.deferred {
                if flags != 0 {
                    out.flags.push((at, flags));
                }
                at_edge = 0;
            } else {
                let risen = flags & !self.tifr & self.watched;
                if risen != 0 {
                    out.raised.push((at, risen));
                }
                self.tifr |= flags;
                at_edge = if at == edge { flags } else { 0 };
            }
            self.report(at, &mut out.outputs);
        }
        self.count_to(edge, prescaler, inputs);
        at_edge
    }

    /// An input capture of sense `rising`: if it may capture and the sense is ICESn's,
    /// ICR1 takes TCNT1 and ICF1 is set. Returns the flag it sets.
    fn capture(&mut self, rising: bool) -> u8 {
        if !self.takes_capture(rising) {
            return 0;
        }
        self.icr = self.tcnt;
        ICF
    }

    /// The timer clock that ends the slot of value `tcnt`: its matches, TOP, BOTTOM or
    /// MAX, then the next value. Returns the flags it sets.
    fn end_slot(&mut self) -> u8 {
        let mode = self.mode();
        let top = self.top(mode);
        let v = self.tcnt;
        let blocked = std::mem::take(&mut self.blocked);
        let mut flags = 0;
        for (x, bit) in OCF.into_iter().enumerate().take(self.channels()) {
            if !blocked && v == self.ocr[x] {
                flags |= bit;
                self.on_match(x, mode);
            }
        }
        // A TOP that is a register (OCRnA, ICR1) is a compare match too, which a write
        // blocks.
        let at_top = v == top && (matches!(mode.top, Top::Fixed(_)) || !blocked);
        // With ICR1 as TOP, ICF1 is set there (§16.9): a dual-slope count reaches TOP
        // going up.
        if at_top && mode.top == Top::Icr && (self.up || !mode.dual_slope()) {
            flags |= ICF;
        }
        self.tcnt = match mode.kind {
            Kind::Normal => self.wrap(v, &mut flags, true),
            Kind::Ctc => {
                if v == self.spec().max {
                    flags |= TOV;
                }
                if at_top {
                    0
                } else {
                    self.wrap(v, &mut flags, false)
                }
            }
            Kind::Fast => {
                if at_top {
                    flags |= TOV;
                    self.ocr = self.buffer;
                    for x in 0..self.channels() {
                        if self.connected(x) {
                            match self.com(x) {
                                2 => self.oc[x] = true,
                                3 => self.oc[x] = false,
                                _ => {}
                            }
                        }
                    }
                    0
                } else {
                    self.wrap(v, &mut flags, false)
                }
            }
            Kind::PhaseCorrect | Kind::PhaseFreqCorrect => {
                let pfc = mode.kind == Kind::PhaseFreqCorrect;
                if !self.up {
                    if v == 0 {
                        flags |= TOV;
                        self.up = true;
                        if pfc {
                            self.update_at_bottom();
                        }
                        1
                    } else {
                        v - 1
                    }
                } else if at_top {
                    if !pfc {
                        self.ocr = self.buffer;
                    }
                    let top = self.top(mode);
                    for x in 0..self.channels() {
                        let com = self.com(x);
                        if com >= 2 {
                            // At TOP the output is the down-counting match's when OCRx
                            // is TOP, else the up-counting match's (§15.7.4, p.110).
                            let down = self.ocr[x] == top;
                            self.oc[x] = (com == 2) == down;
                        }
                    }
                    if v == 0 {
                        // TOP = BOTTOM = 0: it stays there, TOP and BOTTOM at once.
                        flags |= TOV;
                        if pfc {
                            self.update_at_bottom();
                        }
                        0
                    } else {
                        self.up = false;
                        v - 1
                    }
                } else {
                    self.wrap(v, &mut flags, false)
                }
            }
        };
        flags
    }

    /// Phase and frequency correct PWM at BOTTOM: the comparators take the double
    /// buffer, and each output takes what the up-counting match gives if its OCRnx is
    /// BOTTOM, else what the down-counting one gives: the level it has just after
    /// BOTTOM, as the phase-correct rule at TOP gives the level just after TOP (the
    /// ruling).
    fn update_at_bottom(&mut self) {
        self.ocr = self.buffer;
        for x in 0..self.channels() {
            let com = self.com(x);
            if com >= 2 {
                self.oc[x] = if self.ocr[x] == 0 { com == 3 } else { com == 2 };
            }
        }
    }

    /// The next value counting up: BOTTOM after MAX, with TOV if the mode sets it there.
    fn wrap(&self, v: u16, flags: &mut u8, tov_at_max: bool) -> u16 {
        if v == self.spec().max {
            if tov_at_max {
                *flags |= TOV;
            }
            0
        } else {
            v + 1
        }
    }

    /// A compare match of channel `x` acts on its output (Tables 15-2 to 15-7, 16-1 to
    /// 16-3, 18-2 to 18-7).
    ///
    /// In a dual-slope mode a match at TOP acts too, but the clock that ends the TOP slot
    /// then sets the output (see `end_slot`), as the tables' notes have it: "the Compare
    /// Match is ignored, but the set or clear is done at TOP".
    fn on_match(&mut self, x: usize, mode: Mode) {
        if !self.connected(x) {
            return;
        }
        let com = self.com(x);
        if com == 1 {
            self.oc[x] = !self.oc[x];
            return;
        }
        let set = com == 3;
        self.oc[x] = if mode.dual_slope() {
            // The BOTTOM slot counts as up-counting.
            if self.up || self.tcnt == 0 { set } else { !set }
        } else {
            set
        };
    }

    /// Register `reg` as the CPU would read it now, without the read's side effect.
    pub(crate) fn peek(&self, reg: Reg) -> u8 {
        match reg {
            Reg::Tifr => self.tifr,
            Reg::Tccra => self.tccra,
            Reg::Tccrb => self.tccrb,
            // The strobes read 0.
            Reg::Tccrc => 0,
            Reg::Tcnt => self.tcnt as u8,
            Reg::Icr => self.icr as u8,
            // The high bytes of TCNT1 and ICR1 are read through TEMP (§16.3).
            Reg::TcntH | Reg::IcrH => self.temp,
            Reg::Ocra => self.buffer[0] as u8,
            Reg::OcraH => (self.buffer[0] >> 8) as u8,
            Reg::Ocrb => self.buffer[1] as u8,
            Reg::OcrbH => (self.buffer[1] >> 8) as u8,
            Reg::Ocrc => self.buffer[2] as u8,
            Reg::OcrcH => (self.buffer[2] >> 8) as u8,
            Reg::Timsk => self.timsk,
        }
    }

    /// Register `reg` as the CPU reads it, at its state (brought up to the read's edge):
    /// a read of TCNT1L or ICR1L also copies the high byte into TEMP (§16.3).
    #[inline]
    pub(crate) fn read(&mut self, reg: Reg) -> u8 {
        let value = self.peek(reg);
        match reg {
            Reg::Tcnt if self.wide() => self.temp = (self.tcnt >> 8) as u8,
            Reg::Icr => self.temp = (self.icr >> 8) as u8,
            _ => {}
        }
        value
    }

    /// A write of the bits `mask` of `value` to `reg` at edge `edge`, which it has been
    /// brought up to; `set_now` are the flags its clock set at that edge, which a write
    /// of 1 does not clear (setting wins). Reports the outputs it changes.
    pub(crate) fn write(
        &mut self,
        reg: Reg,
        value: u8,
        mask: u8,
        edge: u64,
        set_now: u8,
        out: &mut Report,
    ) -> Result<(), Problem> {
        let merge = |old: u8, writable: u8| old & !(mask & writable) | value & mask & writable;
        // A 16-bit register takes TEMP as its high byte with its low byte's write.
        let full = |low: u8| -> u16 {
            if self.wide() {
                u16::from(self.temp) << 8 | u16::from(low)
            } else {
                u16::from(low)
            }
        };
        match reg {
            Reg::Tifr => {
                self.tifr &= !(value & mask & self.spec().flag_bits & !set_now);
            }
            Reg::Tccra => {
                let was_pwm = self.mode().pwm();
                let bits = if self.channels() == 3 { 0xff } else { 0xf3 };
                self.tccra = merge(self.tccra, bits);
                self.mode_changed(was_pwm)?;
            }
            Reg::Tccrb => {
                let was_pwm = self.mode().pwm();
                self.tccrb = merge(self.tccrb, self.spec().tccrb_bits);
                self.mode_changed(was_pwm)?;
                if self.spec().foc == Reg::Tccrb {
                    self.force(value & mask);
                }
            }
            Reg::Tccrc => self.force(value & mask),
            Reg::Tcnt => {
                self.tcnt = full(merge(self.tcnt as u8, 0xff));
                self.blocked = true;
            }
            Reg::TcntH | Reg::OcraH | Reg::OcrbH | Reg::OcrcH | Reg::IcrH => {
                self.temp = merge(self.temp, 0xff);
            }
            Reg::Ocra | Reg::Ocrb | Reg::Ocrc => {
                let x = match reg {
                    Reg::Ocra => 0,
                    Reg::Ocrb => 1,
                    _ => 2,
                };
                let mut new = full(merge(self.buffer[x] as u8, 0xff));
                let mode = self.mode();
                if let Top::Fixed(top) = mode.top
                    && mode.pwm()
                {
                    // "when using fixed TOP values, the unused bits are masked to zero
                    // when any of the OCR1x Registers are written" (§16.9.3, §16.9.4).
                    new &= top;
                }
                self.buffer[x] = new;
                if !mode.pwm() {
                    self.ocr[x] = new;
                }
            }
            Reg::Icr => {
                // "The ICR1 Register can only be written when using a Waveform
                // Generation mode that utilizes the ICR1 Register for defining the
                // counter's TOP value" (§16.6): elsewhere the write is lost (the
                // ruling).
                let new = full(merge(self.icr as u8, 0xff));
                if self.mode().top == Top::Icr {
                    self.icr = new;
                }
            }
            Reg::Timsk => self.timsk = merge(self.timsk, self.spec().flag_bits),
        }
        self.base = edge;
        self.report(edge, &mut out.outputs);
        Ok(())
    }

    /// The FOC strobes of `written` (FOCnA bit 7, FOCnB bit 6, FOCnC bit 5): outside the PWM modes, a
    /// match forced on the outputs alone (§15.5.1, §16.7.1).
    fn force(&mut self, written: u8) {
        if self.mode().pwm() {
            return;
        }
        for x in 0..self.channels() {
            if written & 0x80 >> x != 0 && self.connected(x) {
                self.oc[x] = match self.com(x) {
                    1 => !self.oc[x],
                    c => c == 3,
                };
            }
        }
    }

    /// After a write of TCCRA or TCCRB: a reserved mode or compare output mode is an
    /// error; leaving the PWM modes, the comparators take the buffered values.
    fn mode_changed(&mut self, was_pwm: bool) -> Result<(), Problem> {
        let wgm = self.wgm();
        let spec = self.spec();
        if spec.modes[usize::from(wgm)].is_none() {
            return Err(Problem::Reserved(format!(
                "the reserved waveform generation mode {wgm} of {} ({})",
                spec.name, spec.tables
            )));
        }
        let mode = self.mode();
        if spec.reserved_b_toggle && mode.pwm() && self.com(1) == 1 {
            return Err(Problem::Reserved(format!(
                "the reserved compare output mode COMnB1:0 = 01 of {} in a PWM mode \
                 (Tables 15-6, 15-7, 18-6 and 18-7)",
                spec.name
            )));
        }
        if was_pwm && !mode.pwm() {
            self.ocr = self.buffer;
        }
        // Only a dual-slope mode counts down: in another the count goes up from where
        // it is.
        if !mode.dual_slope() {
            self.up = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `timer` from edge 0 to `edges`, returning the edges at which each output
    /// changed and the flags it ended with.
    fn outputs(timer: &mut Timer, edges: u64) -> Vec<(u64, usize, Option<bool>)> {
        let p = Prescaler::new();
        let mut out = Report::default();
        timer.catch_up(edges, &p, Inputs::none(), &mut out);
        out.outputs
            .iter()
            .map(|o| (o.edge, usize::from(o.pin != timer.spec().pins[0]), o.level))
            .collect()
    }

    #[test]
    fn catching_up_in_pieces_is_catching_up_at_once() {
        // Fast PWM, both outputs, OCR0A 10 and OCR0B 200, undivided.
        let setup = |t: &mut Timer| {
            let mut out = Report::default();
            t.write(Reg::Ocra, 10, 0xff, 0, 0, &mut out).unwrap();
            t.write(Reg::Ocrb, 200, 0xff, 0, 0, &mut out).unwrap();
            t.write(Reg::Tccra, 0b1010_0011, 0xff, 0, 0, &mut out)
                .unwrap();
            t.write(Reg::Tccrb, 0b001, 0xff, 0, 0, &mut out).unwrap();
        };
        let mut once = Timer::new(&TIMER0);
        setup(&mut once);
        let all = outputs(&mut once, 1000);
        let mut pieces = Timer::new(&TIMER0);
        setup(&mut pieces);
        let p = Prescaler::new();
        let mut out = Report::default();
        for e in (0..=1000).step_by(7) {
            pieces.catch_up(e, &p, Inputs::none(), &mut out);
        }
        pieces.catch_up(1000, &p, Inputs::none(), &mut out);
        let stepped: Vec<_> = out
            .outputs
            .iter()
            .map(|o| (o.edge, usize::from(o.pin != pieces.spec().pins[0]), o.level))
            .collect();
        assert_eq!(all, stepped);
        assert_eq!((once.tcnt, once.tifr), (pieces.tcnt, pieces.tifr));
        // TCNT was 0 in slot 0 → at edge 1000 it is 1000 mod 256 = 232.
        assert_eq!(once.tcnt, 1000 % 256);
    }

    #[test]
    fn a_capture_takes_the_count_before_its_edge() {
        // Timer1 undivided from edge 0: TCNT = e at edge e. A rising capture at 50 (the
        // default ICES1 = 0 is falling: set it) takes 49, the value of the slot ending
        // there; the falling one at 60 takes nothing.
        let mut t = Timer::new(&TIMER1);
        let mut out = Report::default();
        t.write(Reg::Tccrb, 0x41, 0xff, 0, 0, &mut out).unwrap();
        let captures: Edges = [(50, true), (60, false)].into_iter().collect();
        let inputs = Inputs {
            clocks: &NO_EDGES,
            captures: &captures,
        };
        t.catch_up(100, &Prescaler::new(), inputs, &mut out);
        assert_eq!(t.icr, 49);
        assert_eq!(t.tifr & ICF, ICF);
        assert_eq!(t.tcnt, 100);
    }
}
