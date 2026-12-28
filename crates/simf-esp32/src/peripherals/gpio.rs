//! The pads: GPIO, the GPIO matrix and the IO MUX (TRM v5.9 chapter 6), and the pulls of
//! the pads the RTC domain has.
//!
//! - **What a pad drives**: with IO MUX function 2, or a function 0 that Table 6.11-1 names
//!   GPIOn, the GPIO matrix's output FUNCn_OUT_SEL: 256 is GPIO_OUT's and GPIO_ENABLE's
//!   bit n; another signal is its peripheral's, enabled by it unless OEN_SEL takes
//!   GPIO_ENABLE's bit. The UARTs' own functions (GPIO1 function 0; GPIO10 and GPIO17
//!   function 4) drive directly. Any other function drives nothing in SimF. PAD_DRIVER
//!   (open drain) drives low or nothing. GPIO34 to 39 have no output driver.
//! - **Pulls**: the RTC pads' (Table 6.11-1's note R) are RTC_IO's RUE and RDE bits, which
//!   Espressif's driver uses for them; the others' the IO MUX's FUN_WPU and FUN_WPD.
//! - **What a pad reads**: the circuit's level at once, 0 while FUN_IE is clear (the
//!   synchronizers' two APB cycles are not modeled).
//! - **Interrupts**: PINn_INT_TYPE sets STATUS's bit at an edge, or while the level is
//!   there; INT_ENA's bits 0 (APP_CPU) and 2 (PRO_CPU) let it reach each core.

use simf_mcu::Drive;

/// How many GPIO numbers there are, 0 to 39 (20, 24 and 28 to 31 are not pads).
const GPIOS: usize = 40;
const ALL: u64 = (1 << GPIOS) - 1;
/// The first input-only pad.
const INPUT_ONLY: usize = 34;

/// Each pad's IO MUX register (Table 6.12-2); 0 for a number with no pad.
const IO_MUX: [u8; GPIOS] = [
    0x44, 0x88, 0x40, 0x84, 0x48, 0x6c, 0x60, 0x64, 0x68, 0x54, 0x58, 0x5c, 0x34, 0x38, 0x30, 0x3c,
    0x4c, 0x50, 0x70, 0x74, 0, 0x7c, 0x80, 0x8c, 0, 0x24, 0x28, 0x2c, 0, 0, 0, 0, 0x1c, 0x20, 0x14,
    0x18, 0x04, 0x08, 0x0c, 0x10,
];

const FUN_WPD: u32 = 1 << 7;
const FUN_WPU: u32 = 1 << 8;
const FUN_IE: u32 = 1 << 9;

const PAD_DRIVER: u32 = 1 << 2;

const OUT_INV: u32 = 1 << 9;
const OEN_SEL: u32 = 1 << 10;
const OEN_INV: u32 = 1 << 11;
const IN_INV: u32 = 1 << 6;
const IN_MATRIX: u32 = 1 << 7;
/// GPIO_OUT itself, as a signal.
const SIMPLE: u32 = 256;

/// Table 6.11-1's reset column: 0 nothing, 1 the input, 2 and a pull-down, 3 and a pull-up.
fn reset(n: usize) -> u32 {
    match n {
        0 | 1 | 3 | 5..=11 | 14 | 15 => 3,
        2 | 4 | 12 | 13 => 2,
        16..=23 => 1,
        _ => 0,
    }
}

/// Where RTC_IO has a pad's pulls (offset, RUE's bit, RDE's bit) and its MUX_SEL's bit,
/// which gives the pad to the RTC domain (Registers 6.47 to 6.52).
fn rtc_pad(n: usize) -> Option<(usize, u32, u32, u32)> {
    let touch = |k: usize| Some((0x94 + 4 * k, 27, 28, 19));
    match n {
        4 => touch(0),
        0 => touch(1),
        2 => touch(2),
        15 => touch(3),
        13 => touch(4),
        12 => touch(5),
        14 => touch(6),
        27 => touch(7),
        25 => Some((0x84, 27, 28, 17)),
        26 => Some((0x88, 27, 28, 17)),
        32 => Some((0x8c, 22, 23, 17)),
        33 => Some((0x8c, 27, 28, 18)),
        _ => None,
    }
}

/// The levels of the peripherals' outputs, by the matrix's signal number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Signals {
    driven: [u128; 2],
    high: [u128; 2],
}

impl Signals {
    pub(crate) fn set(&mut self, signal: usize, high: bool) {
        let (word, bit) = (signal / 128, signal % 128);
        self.driven[word] |= 1 << bit;
        self.high[word] = self.high[word] & !(1 << bit) | u128::from(high) << bit;
    }

    fn get(&self, signal: usize) -> Option<bool> {
        let (word, bit) = (signal / 128, signal % 128);
        (word < 2 && self.driven[word] >> bit & 1 != 0).then(|| self.high[word] >> bit & 1 != 0)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Gpio {
    mux: [u32; GPIOS],
    out: u64,
    enable: u64,
    status: u64,
    pin: [u32; GPIOS],
    in_sel: [u32; 256],
    out_sel: [u32; GPIOS],
    /// RTC_IO's registers, 0x3ff4_8400 on.
    rtc: [u32; 64],
    /// The pads' levels in the circuit.
    pub(crate) level: u64,
    pub(crate) strap: u32,
    // Of the registers above, a bit for each pad: FUN_IE, and the level interrupts, low
    // (or no kind the manual gives) and high.
    reads: u64,
    holds_low: u64,
    holds_high: u64,
}

impl Gpio {
    pub(crate) fn new(level: u64) -> Self {
        let mut rtc = [0; 64];
        for n in 0..GPIOS {
            if let Some((offset, rue, rde, _)) = rtc_pad(n) {
                rtc[offset / 4] |= match reset(n) {
                    3 => 1 << rue,
                    2 => 1 << rde,
                    _ => 0,
                };
            }
        }
        let mut gpio = Gpio {
            mux: std::array::from_fn(|n| {
                2 << 10
                    | match reset(n) {
                        0 => 0,
                        1 => FUN_IE,
                        2 => FUN_IE | FUN_WPD,
                        _ => FUN_IE | FUN_WPU,
                    }
            }),
            out: 0,
            enable: 0,
            status: 0,
            pin: [0; GPIOS],
            in_sel: [0; 256],
            out_sel: [SIMPLE; GPIOS],
            rtc,
            level,
            strap: 0,
            reads: 0,
            holds_low: 0,
            holds_high: 0,
        };
        for n in 0..GPIOS {
            gpio.sort(n);
        }
        gpio
    }

    /// Pad `n`'s bits in `reads` and the two after it, by its registers.
    fn sort(&mut self, n: usize) {
        let set = |bits: &mut u64, on: bool| *bits = *bits & !(1 << n) | u64::from(on) << n;
        let kind = self.pin[n] >> 7 & 7;
        set(&mut self.reads, self.mux[n] & FUN_IE != 0);
        set(&mut self.holds_low, kind >= 4 && kind != 5);
        set(&mut self.holds_high, kind == 5);
    }

    /// GPIO_STRAPPING at a reset's end: MTDI, GPIO0, GPIO2, GPIO4, MTDO and GPIO5, in bits
    /// 5 to 0.
    pub(crate) fn latch_strap(&mut self) {
        self.strap = [5, 15, 4, 2, 0, 12]
            .into_iter()
            .enumerate()
            .fold(0, |bits, (k, n)| bits | ((self.level >> n & 1) as u32) << k);
    }

    pub(crate) fn mux_load(&self, offset: u32) -> u32 {
        pad_of(offset).map_or(0, |n| self.mux[n])
    }

    /// False for a register that is no pad's.
    pub(crate) fn mux_store(&mut self, offset: u32, value: u32) -> bool {
        let Some(n) = pad_of(offset) else {
            return false;
        };
        self.mux[n] = value & 0x7fff;
        self.sort(n);
        true
    }

    pub(crate) fn rtc_load(&self, offset: u32) -> u32 {
        self.rtc[(offset as usize / 4) & 63]
    }

    pub(crate) fn rtc_store(&mut self, offset: u32, value: u32) {
        self.rtc[(offset as usize / 4) & 63] = value;
    }

    pub(crate) fn load(&self, offset: u32) -> Option<u32> {
        let low = |v: u64| v as u32;
        let high = |v: u64| (v >> 32) as u32;
        Some(match offset {
            0x04 => low(self.out),
            0x10 => high(self.out),
            0x20 => low(self.enable),
            0x2c => high(self.enable),
            0x38 => self.strap,
            0x3c => low(self.seen()),
            0x40 => high(self.seen()),
            0x44 => low(self.status),
            0x50 => high(self.status),
            0x08 | 0x0c | 0x14 | 0x18 | 0x24 | 0x28 | 0x30 | 0x34 | 0x48 | 0x4c | 0x54 | 0x58 => 0,
            0x60 => low(self.pending(1)),
            0x68 => low(self.pending(0)),
            0x74 => high(self.pending(1)),
            0x7c => high(self.pending(0)),
            0x88..0x128 => self.pin[(offset as usize - 0x88) / 4],
            0x130..0x530 => self.in_sel[(offset as usize - 0x130) / 4],
            0x530..0x5d0 => self.out_sel[(offset as usize - 0x530) / 4],
            _ => return None,
        })
    }

    /// False for a register SimF does not model.
    pub(crate) fn store(&mut self, offset: u32, value: u32) -> bool {
        const LOW: u64 = 0xffff_ffff;
        let v = u64::from(value);
        match offset {
            0x04 => self.out = self.out & !LOW | v,
            0x08 => self.out |= v,
            0x0c => self.out &= !v,
            0x10 => self.out = self.out & LOW | v << 32 & ALL,
            0x14 => self.out |= v << 32 & ALL,
            0x18 => self.out &= !(v << 32),
            0x20 => self.enable = self.enable & !LOW | v,
            0x24 => self.enable |= v,
            0x28 => self.enable &= !v,
            0x2c => self.enable = self.enable & LOW | v << 32 & ALL,
            0x30 => self.enable |= v << 32 & ALL,
            0x34 => self.enable &= !(v << 32),
            0x44 => self.status = self.status & !LOW | v,
            0x48 => self.status |= v,
            0x4c => self.status &= !v,
            0x50 => self.status = self.status & LOW | v << 32 & ALL,
            0x54 => self.status |= v << 32 & ALL,
            0x58 => self.status &= !(v << 32),
            0x88..0x128 => {
                let n = (offset as usize - 0x88) / 4;
                self.pin[n] = value;
                self.sort(n);
            }
            0x130..0x530 => self.in_sel[(offset as usize - 0x130) / 4] = value,
            0x530..0x5d0 => self.out_sel[(offset as usize - 0x530) / 4] = value,
            _ => return false,
        }
        self.hold_levels();
        true
    }

    /// The pads whose input is enabled, at their levels.
    fn seen(&self) -> u64 {
        self.level & self.reads
    }

    /// Pad `n` is at `high` from now on.
    pub(crate) fn set_level(&mut self, n: usize, high: bool) {
        let was = self.level >> n & 1 != 0;
        self.level = self.level & !(1 << n) | u64::from(high) << n;
        if was != high && self.mux[n] & FUN_IE != 0 {
            let kind = self.pin[n] >> 7 & 7;
            if kind == 3 || kind == if high { 1 } else { 2 } {
                self.status |= 1 << n;
            }
        }
        self.hold_levels();
    }

    /// The level interrupts: STATUS stays set while the level is there.
    pub(crate) fn hold_levels(&mut self) {
        let seen = self.seen();
        self.status |= seen & self.holds_high | !seen & self.holds_low;
    }

    /// The pads that interrupt a core.
    fn pending(&self, core: usize) -> u64 {
        let bit = if core == 0 { 15 } else { 13 };
        let mut left = self.status;
        let mut out = 0;
        while left != 0 {
            let n = left.trailing_zeros() as usize;
            left &= left - 1;
            if n < GPIOS && self.pin[n] >> bit & 1 != 0 {
                out |= 1 << n;
            }
        }
        out
    }

    pub(crate) fn requests(&self, core: usize) -> bool {
        self.status != 0 && self.pending(core) != 0
    }

    /// A peripheral's input signal: through the matrix, or from the pad `direct` whose IO
    /// MUX function `function` it is.
    pub(crate) fn input(&self, signal: usize, direct: (usize, u32)) -> bool {
        let select = self.in_sel[signal];
        if select & IN_MATRIX == 0 {
            let (n, function) = direct;
            return self.function(n) != function || self.seen() >> n & 1 != 0;
        }
        let level = match select & 63 {
            0x30 => false,
            0x38 => true,
            n => self.seen() >> n & 1 != 0,
        };
        level != (select & IN_INV != 0)
    }

    fn function(&self, n: usize) -> u32 {
        self.mux[n] >> 12 & 7
    }

    /// Whether pad `n` is the RTC domain's, as the ADC and the DAC take it.
    fn analog(&self, n: usize) -> bool {
        rtc_pad(n).is_some_and(|(offset, _, _, mux)| self.rtc[offset / 4] >> mux & 1 != 0)
    }

    /// What pad `n` drives while the chip is held in reset: nothing, with the pulls of the
    /// datasheet's IO_MUX table, "At Reset" (v5.3, appendix A.4). They are what makes GPIO0
    /// read high at the reset's end where nothing else drives it.
    pub(crate) fn in_reset(n: usize) -> Drive {
        Drive::Pad {
            out: None,
            strength: 2,
            pull_up: matches!(n, 0 | 1 | 3 | 5..=11 | 15),
            pull_down: matches!(n, 2 | 4 | 12),
            strong_pull_up: None,
        }
    }

    /// What pad `n` drives, with the peripherals' outputs at `signals`.
    pub(crate) fn drive(&self, n: usize, signals: &Signals) -> Drive {
        let (pull_up, pull_down) = match rtc_pad(n) {
            Some((offset, rue, rde, _)) => {
                let r = self.rtc[offset / 4];
                (r >> rue & 1 != 0, r >> rde & 1 != 0)
            }
            None if n >= INPUT_ONLY => (false, false),
            None => (self.mux[n] & FUN_WPU != 0, self.mux[n] & FUN_WPD != 0),
        };
        Drive::Pad {
            out: if n >= INPUT_ONLY || self.analog(n) {
                None
            } else {
                self.output(n, signals)
            },
            strength: (self.mux[n] >> 10 & 3) as u8,
            pull_up,
            pull_down,
            strong_pull_up: None,
        }
    }

    fn output(&self, n: usize, signals: &Signals) -> Option<bool> {
        // The UARTs' TXD signals: 14, 17 and 198; HSPI's and VSPI's clock, D and CS0.
        match (n, self.function(n)) {
            (1, 0) => return signals.get(14),
            (10, 4) => return signals.get(17),
            (17, 4) => return signals.get(198),
            (14, 1) => return signals.get(8),
            (13, 1) => return signals.get(10),
            (15, 1) => return signals.get(11),
            (18, 1) => return signals.get(63),
            (23, 1) => return signals.get(65),
            (5, 1) => return signals.get(68),
            (_, 2) | (0 | 2 | 4 | 5 | 16..=33, 0) => {}
            _ => return None,
        }
        let select = self.out_sel[n];
        let signal = select & 0x1ff;
        let own = self.enable >> n & 1 != 0;
        let (level, enable) = if signal == SIMPLE {
            (self.out >> n & 1 != 0, own)
        } else {
            let level = signals.get(signal as usize)?;
            (level, select & OEN_SEL == 0 || own)
        };
        if enable == (select & OEN_INV != 0) {
            return None;
        }
        let level = level != (select & OUT_INV != 0);
        (!level || self.pin[n] & PAD_DRIVER == 0).then_some(level)
    }
}

fn pad_of(offset: u32) -> Option<usize> {
    (offset != 0)
        .then(|| IO_MUX.iter().position(|&o| u32::from(o) == offset))
        .flatten()
}

/// The IO MUX register of a pad, as an offset.
pub(crate) fn mux_offset(n: usize) -> Option<u32> {
    IO_MUX.get(n).filter(|&&o| o != 0).map(|&o| o.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FUNCn_OUT_INV_SEL and FUNCn_IN_INV_SEL (Registers 6.32 and 6.31) turn a level over on
    /// its way through the matrix.
    #[test]
    fn the_matrix_inverts() {
        let mut g = Gpio::new(0);
        let out = |g: &Gpio| match g.drive(18, &Signals::default()) {
            Drive::Pad { out, .. } => out,
            _ => None,
        };
        assert_eq!(out(&g), None);
        g.store(0x24, 1 << 18);
        assert_eq!(out(&g), Some(false));
        g.store(0x530 + 4 * 18, SIMPLE | OUT_INV);
        assert_eq!(out(&g), Some(true));
        g.store(0x08, 1 << 18);
        assert_eq!(out(&g), Some(false));

        // Signal 14 from GPIO19, whose own pad GPIO3 is low.
        g.store(0x130 + 4 * 14, IN_MATRIX | 19);
        assert!(!g.input(14, (3, 0)));
        g.set_level(19, true);
        assert!(g.input(14, (3, 0)));
        g.store(0x130 + 4 * 14, IN_MATRIX | IN_INV | 19);
        assert!(!g.input(14, (3, 0)));
    }

    /// GPIO_PINn_INT_TYPE (TRM, GPIO_PINn_REG): 1 a rising edge, 2 a falling one, 3 any, 4 a low
    /// level, 5 a high one. STATUS cleared by the program is set again while the level is there.
    #[test]
    fn each_kind_of_interrupt_comes_at_its_edge_or_level() {
        const STATUS_W1TC: u32 = 0x4c;
        for (kind, rises, stays_high, falls, stays_low) in [
            (0, false, false, false, false),
            (1, true, false, false, false),
            (2, false, false, true, false),
            (3, true, false, true, false),
            // (STATUS, set by the level before, stays set until it is cleared.)
            (4, true, false, true, true),
            (5, true, true, true, false),
        ] {
            for enabled in [true, false] {
                let mut g = Gpio::new(0);
                g.mux_store(
                    IO_MUX[18].into(),
                    2 << 12 | if enabled { FUN_IE } else { 0 },
                );
                g.store(0x88 + 4 * 18, 1 << 15 | kind << 7);
                let mut seen = Vec::new();
                for high in [true, false] {
                    g.store(STATUS_W1TC, 1 << 18);
                    g.set_level(18, high);
                    seen.push(g.requests(0));
                    g.store(STATUS_W1TC, 1 << 18);
                    seen.push(g.requests(0));
                }
                // Without FUN_IE the input reads 0, whatever the pad's level.
                let wanted = if enabled {
                    vec![rises, stays_high, falls, stays_low]
                } else {
                    vec![kind == 4; 4]
                };
                assert_eq!(seen, wanted, "kind {kind}, FUN_IE {enabled}");
                assert!(!g.requests(1));
            }
        }
    }

    /// PAD_DRIVER (PINn's bit 2) leaves a high level to the circuit, and FUN_DRV is the
    /// strength.
    #[test]
    fn an_open_drain_drives_low_only() {
        let mut g = Gpio::new(0);
        g.store(0x24, 1 << 18);
        g.store(0x88 + 4 * 18, PAD_DRIVER);
        for (level, expected) in [(0x0c, Some(false)), (0x08, None)] {
            g.store(level, 1 << 18);
            for drive in 0..4 {
                g.mux_store(IO_MUX[18].into(), 2 << 12 | drive << 10);
                let Drive::Pad { out, strength, .. } = g.drive(18, &Signals::default()) else {
                    panic!();
                };
                assert_eq!((out, u32::from(strength)), (expected, drive));
            }
        }
    }
}
