//! GPIO and the GPIO matrix (TRM v1.4 chapter 5, Registers 5.1–5.19), with the IO MUX
//! ([`IoMux`]) whose pads they drive and read.
//!
//! **What a pad drives** ([`Gpio::drive`], D3): through the GPIO matrix when its IO MUX
//! function is GPIO's: FUNCn_OUT_SEL 128 gives GPIO_OUT's and GPIO_ENABLE's bit n
//! (Register 5.17; OEN_SEL, whose effect there the TRM does not give, changes nothing),
//! signals 28–35 the CPU's dedicated GPIO CSRs (`cpu_gpio_out0–7`, enabled by
//! `cpu_gpio_oen0–7` unless OEN_SEL takes GPIO_ENABLE's bit), and the signals of the
//! peripherals SimF models ([`Signals`]: U0TXD 6 and U1TXD 9), enabled by their
//! peripheral unless OEN_SEL takes GPIO_ENABLE's bit; OUT_INV and OEN_INV invert them.
//! Any other signal drives nothing in SimF yet, warned of with the sub-step that brings
//! its peripheral. GPIO21's function 0 is U0TXD (§5.12, not through the matrix); other
//! functions drive nothing. PAD_DRIVER (open drain) drives low or nothing.
//! The USB pads, GPIO18 (D−) and GPIO19 (D+), are the USB-Serial-JTAG's while its
//! USB_PAD_ENABLE is set (Register 30.2), and drive nothing then. Its DP_PULLUP and
//! DM_PULLUP pull D+ and D− up through their own resistor, 2.2 kΩ, or 1.1 kΩ with
//! PULLUP_VALUE (Register 30.2), beside the pad's own pull-up, whatever USB_PAD_ENABLE
//! says; its pull-down bits add to the pad's own pull-down, the TRM giving no value for
//! them. PAD_PULL_OVERRIDE is not modeled. A pad's drive changes at the end of the
//! instruction that changed it (D4, an assumption: the TRM gives no timing).
//!
//! **What a pad reads** (D4): the circuit's level at the pad, 0 while FUN_IE is clear
//! (the TRM gives no value then). With FILTER_EN a level is seen once it has held for
//! more than 2 APB_CLK cycles (§5.4.3: "only the signals with a valid width of more than
//! two clock cycles"; the clock is not named, APB_CLK is assumed), from its start plus 2
//! cycles. PINn's SYNC1 and then SYNC2 stage each latch that, a tick before an APB_CLK
//! edge (falling for 1, rising for 2 and 3). The TRM draws the filter and the stages on
//! the path into the matrix (Figure 5.3-2) and places GPIO_IN nowhere; SimF reads
//! GPIO_IN, the matrix's inputs and the interrupts from the same signal. APB_CLK's edges
//! are counted from its last change of rate (rising ones there). FUN_IE and FILTER_EN
//! change what a pad reads at the end of the instruction that wrote them, as a pad's
//! drive changes. A peripheral's input
//! signal ([`Gpio::rx_line`]) comes through the matrix as IN_SEL says, or, with
//! IN_SEL's bit 6 clear, from the IO MUX: U0RXD from GPIO20 while its function is 0; a
//! signal with no pad there reads high (an idle line, as STATUS's reset shows).
//!
//! **Interrupts** (D5): INT_TYPE 1, 2 and 3 set a pad's STATUS bit at a rising, falling
//! or any edge of that signal, whatever INT_ENA says (the TRM does not say; esp-hal
//! clears STATUS before it enables one); 4 and 5 set it while the signal is low or high,
//! so that W1TC clears it only once the level has gone (the TRM is silent: an
//! assumption). PCPU_INT is STATUS gated by INT_ENA's bit 13; source 16 is high while it
//! is not 0. INT_ENA's bit 14 (the NMI, which no matrix source carries) is warned of.

use std::collections::VecDeque;

use simf_mcu::{Drive, Ticks};

use super::io_mux::{self, IoMux};
use crate::chip::GPIOS;

pub(crate) const BASE: u32 = 0x6000_4000;

const BT_SELECT: u32 = 0x00;
const OUT: u32 = 0x04;
const OUT_W1TS: u32 = 0x08;
const OUT_W1TC: u32 = 0x0C;
const ENABLE: u32 = 0x20;
const ENABLE_W1TS: u32 = 0x24;
const ENABLE_W1TC: u32 = 0x28;
const STRAP: u32 = 0x38;
const IN: u32 = 0x3C;
const STATUS: u32 = 0x44;
const STATUS_W1TS: u32 = 0x48;
const STATUS_W1TC: u32 = 0x4C;
const PCPU_INT: u32 = 0x5C;
const PIN0: u32 = 0x74;
const STATUS_NEXT: u32 = 0x14C;
const IN_SEL0: u32 = 0x154;
const OUT_SEL0: u32 = 0x554;
/// The registers that may change which pad an input signal comes from, or its delay: PINn
/// (SYNC1 and SYNC2) and IN_SEL.
pub(crate) const ROUTES: std::ops::Range<u32> = PIN0..OUT_SEL0;
const CLOCK_GATE: u32 = 0x62C;
const DATE: u32 = 0x6FC;
/// GPIO_DATE_REG's value (Register 5.19).
const DATE_VALUE: u32 = 0x0200_6130;

/// The 22 pads' bits.
const PADS: u32 = (1 << GPIOS) - 1;
/// The matrix's input signals (Register 5.16).
const SIGNALS: usize = 128;

// GPIO_PINn_REG (Register 5.14): SYNC2 1:0, PAD_DRIVER 2, SYNC1 4:3, INT_TYPE 9:7,
// WAKEUP_ENABLE 10, CONFIG 12:11, INT_ENA 17:13.
const PIN_BITS: u32 = 0x3_FF9F;
const PAD_DRIVER: u32 = 1 << 2;
const WAKEUP_ENABLE: u32 = 1 << 10;
const INT_CPU: u32 = 1 << 13;
const INT_NMI: u32 = 1 << 14;
const INT_UNDESCRIBED: u32 = 7 << 15;

// GPIO_FUNCy_IN_SEL_CFG_REG (Register 5.16).
const IN_INV: u8 = 1 << 5;
const IN_MATRIX: u8 = 1 << 6;
const IN_HIGH: u8 = 0x1E;
const IN_LOW: u8 = 0x1F;

// GPIO_FUNCn_OUT_SEL_CFG_REG (Register 5.17).
const OUT_SEL_RESET: u16 = 0x80;
const SIMPLE: u16 = 128;
const OUT_INV: u16 = 1 << 8;
const OEN_SEL: u16 = 1 << 9;
const OEN_INV: u16 = 1 << 10;
/// The CPU's dedicated GPIO signals, in and out (Table 5.11-1).
const CPU_GPIO: u16 = 28;

// USB_SERIAL_JTAG_CONF0_REG's bits (Register 30.2).
const DP_PULLUP: u32 = 1 << 9;
const DP_PULLDOWN: u32 = 1 << 10;
const DM_PULLUP: u32 = 1 << 11;
const DM_PULLDOWN: u32 = 1 << 12;
/// The USB pull-ups' resistance: 0 is 2.2 kΩ, 1 is 1.1 kΩ.
const PULLUP_VALUE: u32 = 1 << 13;
const USB_PAD_ENABLE: u32 = 1 << 14;

/// The pads wired to the SPI flash on most ESP32-C3 parts.
const FLASH_PADS: std::ops::RangeInclusive<usize> = 12..=17;

/// Table 5.11-1's output signal `s`, and the sub-step whose peripheral drives it.
fn output_signal(s: u16) -> (String, &'static str) {
    let named = |name: &str| name.to_string();
    let (name, plan) = match s {
        0 => (named("SPIQ_out"), ""),
        1 => (named("SPID_out"), ""),
        2 => (named("SPIHD_out"), ""),
        3 => (named("SPIWP_out"), ""),
        4 => (named("SPICLK_out_mux"), ""),
        5 => (named("SPICS0_out"), ""),
        6 => (named("U0TXD_out"), ""),
        7 => (named("U0RTS_out"), ""),
        8 => (named("U0DTR_out"), ""),
        9 => (named("U1TXD_out"), ""),
        10 => (named("U1RTS_out"), ""),
        11 => (named("U1DTR_out"), ""),
        12 => (named("I2S_MCLK_out"), ""),
        13 => (named("I2SO_BCK_out"), ""),
        14 => (named("I2SO_WS_out"), ""),
        15 => (named("I2SO_SD_out"), ""),
        16 => (named("I2SI_BCK_out"), ""),
        17 => (named("I2SI_WS_out"), ""),
        18 => (named("gpio_wlan_prio"), ""),
        19 => (named("gpio_wlan_active"), ""),
        36 => (named("usb_jtag_tck"), ""),
        37 => (named("usb_jtag_tms"), ""),
        38 => (named("usb_jtag_tdi"), ""),
        39 => (named("usb_jtag_tdo"), ""),
        45..=50 => (format!("ledc_ls_sig_out{}", s - 45), ""),
        51 | 52 => (format!("rmt_sig_out{}", s - 51), ""),
        53 => (named("I2CEXT0_SCL_out"), ""),
        54 => (named("I2CEXT0_SDA_out"), ""),
        55..=58 => (format!("gpio_sd{}_out", s - 55), ""),
        59 => (named("I2SO_SD1_out"), ""),
        63 => (named("FSPICLK_out_mux"), ""),
        64 => (named("FSPIQ_out"), ""),
        65 => (named("FSPID_out"), ""),
        66 => (named("FSPIHD_out"), ""),
        67 => (named("FSPIWP_out"), ""),
        68 => (named("FSPICS0_out"), ""),
        69..=73 => (format!("FSPICS{}_out", s - 68), ""),
        74 => (named("twai_tx"), ""),
        75 => (named("twai_bus_off_on"), ""),
        76 => (named("twai_clkout"), ""),
        89..=96 => (format!("ant_sel{}", s - 89), ""),
        97..=100 => (format!("sig_in_func{s}"), ""),
        123..=125 => (format!("CLK_OUT_out{}", s - 122), ""),
        126 => (named("SPICS1_out"), ""),
        127 => (named("usb_jtag_trst"), ""),
        _ => (String::new(), ""),
    };
    (name, plan)
}

/// " (it comes in 10e1)", or nothing.
fn comes_in(plan: &str) -> String {
    if plan.is_empty() {
        String::new()
    } else {
        format!(" (it comes in {plan})")
    }
}

/// The levels of the peripherals' output signals SimF drives, by signal number.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Signals {
    driven: u128,
    high: u128,
}

impl Signals {
    /// Signal `s` is driven, at `high`.
    pub(crate) fn set(&mut self, s: usize, high: bool) {
        self.driven |= 1 << s;
        self.high = self.high & !(1 << s) | u128::from(high) << s;
    }

    /// Signal `s`'s level, if a peripheral drives it.
    fn get(&self, s: usize) -> Option<bool> {
        (s < 128 && self.driven >> s & 1 != 0).then(|| self.high >> s & 1 != 0)
    }
}

/// Where a peripheral's input signal comes from.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// A pad's input signal, inverted if set.
    Pad(usize, bool),
    /// A level.
    Level(bool),
}

/// A peripheral's input signal over time ([`Gpio::rx_line`]).
pub(crate) struct InputLine<'a> {
    gpio: &'a Gpio,
    from: Source,
}

impl super::uart::Line for InputLine<'_> {
    fn level(&self, t: Ticks) -> bool {
        match self.from {
            Source::Pad(p, inv) => self.gpio.seen_at(p, t) ^ inv,
            Source::Level(l) => l,
        }
    }

    fn next_change(&self, t: Ticks) -> Option<Ticks> {
        let Source::Pad(p, _) = self.from else {
            return None;
        };
        self.gpio.inputs[p]
            .changes
            .iter()
            .map(|&(c, _)| self.gpio.seen_from(p, c))
            .filter(|&u| u > t)
            .min()
    }
}

/// A pad's level in the circuit over time: `base` until the first change, then each
/// change from its tick on, in time order, none to the level before it.
#[derive(Debug, Clone, Default)]
struct Input {
    base: bool,
    /// What the filter passes before every change.
    filtered_base: bool,
    changes: VecDeque<(Ticks, bool)>,
}

impl Input {
    fn set_base(&mut self, high: bool) {
        self.base = high;
        self.filtered_base = high;
        self.normalize();
    }

    /// From `at` on, `high` (until a later change); a change already at `at` is
    /// replaced.
    fn set(&mut self, at: Ticks, high: bool) {
        let k = self.changes.partition_point(|&(t, _)| t < at);
        if self.changes.get(k).is_some_and(|&(t, _)| t == at) {
            self.changes[k].1 = high;
        } else {
            self.changes.insert(k, (at, high));
        }
        self.normalize();
    }

    /// Drops each change to the level already there.
    fn normalize(&mut self) {
        let mut level = self.base;
        self.changes.retain(|&(_, l)| {
            let keep = l != level;
            level = l;
            keep
        });
    }

    /// The level at `t`; before every change if `t` is `None`.
    fn at(&self, t: Option<Ticks>) -> bool {
        let Some(t) = t else {
            return self.base;
        };
        let k = self.changes.partition_point(|&(at, _)| at <= t);
        if k == 0 {
            self.base
        } else {
            self.changes[k - 1].1
        }
    }

    /// What a filter passing levels held for more than `width` passes at `t`: the level
    /// of the last run that had held that long by `t`.
    fn filtered(&self, t: Option<Ticks>, width: Ticks) -> bool {
        let Some(t) = t else {
            return self.filtered_base;
        };
        let mut level = self.filtered_base;
        for (k, &(c, l)) in self.changes.iter().enumerate() {
            let passes = c.saturating_add(width);
            if passes > t {
                break;
            }
            if self.changes.get(k + 1).is_none_or(|&(end, _)| end > passes) {
                level = l;
            }
        }
        level
    }

    /// Forgets the runs that ended by `cut`: nothing reads before it any more.
    fn prune(&mut self, cut: Ticks, width: Ticks) {
        if self.changes.len() < 2 || self.changes[1].0 > cut {
            return;
        }
        self.filtered_base = self.filtered(Some(cut), width);
        while self.changes.len() >= 2 && self.changes[1].0 <= cut {
            self.base = self.changes.pop_front().expect("two or more").1;
        }
    }
}

/// The interrupt types (INT_TYPE).
const RISING: u32 = 1;
const FALLING: u32 = 2;
const ANY: u32 = 3;
const LOW: u32 = 4;
const HIGH: u32 = 5;

#[derive(Debug, Clone)]
pub(crate) struct Gpio {
    pub(crate) mux: IoMux,
    bt_select: u32,
    out: u32,
    enable: u32,
    status: u32,
    pin: [u32; GPIOS],
    in_sel: [u8; SIGNALS],
    out_sel: [u16; GPIOS],
    clock_gate: u32,
    /// The strapping pins' levels latched at the chip's reset (GPIO_STRAP).
    pub(crate) strap: u32,
    inputs: [Input; GPIOS],
    /// Ticks an APB_CLK cycle, and when its rate last changed.
    apb: Ticks,
    apb_origin: Ticks,
    /// The pads whose FUN_IE, and whose FILTER_EN, are in effect: the IO MUX's, from the
    /// end of the instruction that wrote them ([`Gpio::apply_mux`]).
    input_on: u32,
    filter_on: u32,
    /// The levels the pads with an interrupt type have been seen at, by `cursor`.
    seen: u32,
    cursor: Ticks,
}

impl Gpio {
    /// After reset at `now`, with APB_CLK cycles of `apb` ticks.
    pub(crate) fn reset(apb: Ticks, now: Ticks) -> Self {
        let mux = IoMux::default();
        Gpio {
            input_on: mux.inputs(),
            filter_on: mux.filters(),
            mux,
            bt_select: 0,
            out: 0,
            enable: 0,
            status: 0,
            pin: [0; GPIOS],
            in_sel: [0; SIGNALS],
            out_sel: [OUT_SEL_RESET; GPIOS],
            clock_gate: 1,
            strap: 0,
            inputs: Default::default(),
            apb,
            apb_origin: now,
            seen: 0,
            cursor: now,
        }
    }

    /// Takes what lies outside the chip from `old` (the pads' levels in the circuit) and
    /// what a core or system reset keeps (the latched strapping pins).
    pub(crate) fn keep_from(&mut self, old: &mut Gpio) {
        self.inputs = std::mem::take(&mut old.inputs);
        self.strap = old.strap;
        self.cursor = self.cursor.max(old.cursor);
    }

    pub(crate) fn set_initial_input(&mut self, n: usize, high: bool) {
        self.inputs[n].set_base(high);
        self.seen = self.seen & !(1 << n) | u32::from(high) << n;
    }

    pub(crate) fn set_input(&mut self, n: usize, high: bool, at: Ticks) {
        self.inputs[n].set(at, high);
    }

    /// Pad `n`'s level in the circuit at `now`, as the pad sees it before IE and the
    /// synchronization.
    pub(crate) fn pad_level(&self, n: usize, now: Ticks) -> bool {
        self.inputs[n].at(Some(now))
    }

    /// Latches the strapping pins at a chip reset at `now` (TRM v1.4 §7.1): GPIO_STRAPPING
    /// bit 0 GPIO2, bit 2 GPIO8, bit 3 GPIO9 (GPIO_STRAP_REG, Register 5.8, lists no other bit).
    pub(crate) fn latch_strap(&mut self, now: Ticks) {
        self.strap = [(2, 0), (8, 2), (9, 3)]
            .into_iter()
            .fold(0, |bits, (n, bit)| {
                bits | u32::from(self.pad_level(n, now)) << bit
            });
    }

    /// APB_CLK's new rate, from `now`.
    pub(crate) fn clock_applied(&mut self, now: Ticks, apb: Ticks) {
        if apb != self.apb {
            self.apb = apb;
            self.apb_origin = now;
        }
    }

    pub(crate) fn read(&self, now: Ticks, offset: u32) -> Option<u32> {
        Some(match offset {
            BT_SELECT => self.bt_select,
            OUT | OUT_W1TS | OUT_W1TC => {
                if offset == OUT {
                    self.out
                } else {
                    0
                }
            }
            ENABLE => self.enable,
            ENABLE_W1TS | ENABLE_W1TC | STATUS_W1TS | STATUS_W1TC => 0,
            STRAP => self.strap,
            IN => self.gpio_in(now),
            STATUS => self.status,
            PCPU_INT => self.pcpu_int(),
            STATUS_NEXT => self.status_next(),
            CLOCK_GATE => self.clock_gate,
            DATE => DATE_VALUE,
            o => {
                if let Some(n) = index(o, PIN0, GPIOS) {
                    self.pin[n]
                } else if let Some(y) = index(o, IN_SEL0, SIGNALS) {
                    u32::from(self.in_sel[y])
                } else {
                    u32::from(self.out_sel[index(o, OUT_SEL0, GPIOS)?])
                }
            }
        })
    }

    /// A store at `now`: the warnings it gives (each is given once by the caller).
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Vec<String> {
        let mut touched = 0u32;
        let mut warnings = Vec::new();
        match offset {
            BT_SELECT => self.bt_select = value,
            OUT => {
                self.out = value & PADS;
                touched = value & PADS;
            }
            OUT_W1TS => {
                self.out |= value & PADS;
                touched = value & PADS;
            }
            OUT_W1TC => {
                self.out &= !value;
                touched = value & PADS;
            }
            ENABLE => {
                self.enable = value & PADS;
                touched = value & PADS;
            }
            ENABLE_W1TS => {
                self.enable |= value & PADS;
                touched = value & PADS;
            }
            ENABLE_W1TC => {
                self.enable &= !value;
                touched = value & PADS;
            }
            STATUS => self.status = value & PADS,
            STATUS_W1TS => self.status |= value & PADS,
            STATUS_W1TC => self.status &= !value,
            CLOCK_GATE => self.clock_gate = value & 1,
            o => {
                if let Some(n) = index(o, PIN0, GPIOS) {
                    self.pin[n] = value & PIN_BITS;
                    touched = 1 << n;
                    // A pad given a type is seen from now: what it held before is no
                    // edge.
                    self.seen = self.seen & !(1 << n) | u32::from(self.seen_at(n, now)) << n;
                    if value & INT_NMI != 0 {
                        warnings.push(format!(
                            "the program set GPIO{n}'s INT_ENA bit 14, its non-maskable \
                             interrupt, which no interrupt matrix source carries (Table \
                             8.3-1 has none): it never interrupts"
                        ));
                    }
                    if value & INT_UNDESCRIBED != 0 {
                        warnings.push(format!(
                            "the program set GPIO{n}'s INT_ENA bits 15–17, which the TRM \
                             does not describe: SimF ignores them"
                        ));
                    }
                } else if let Some(y) = index(o, IN_SEL0, SIGNALS) {
                    self.in_sel[y] = (value & 0x7F) as u8;
                } else if let Some(n) = index(o, OUT_SEL0, GPIOS) {
                    self.out_sel[n] = (value & 0x7FF) as u16;
                    touched = 1 << n;
                }
            }
        }
        self.hold_levels();
        warnings.extend(flash_warnings(touched));
        warnings
    }

    /// A store to the IO MUX: the warnings it gives. What the pads read changes with it
    /// at the instruction's end ([`Gpio::apply_mux`]).
    pub(crate) fn write_mux(&mut self, offset: u32, value: u32) -> Vec<String> {
        let Some(n) = self.mux.write(offset, value) else {
            return Vec::new();
        };
        let mut warnings = flash_warnings(1 << n);
        let f = self.mux.function(n);
        if !io_mux::is_gpio(n, f) && !(matches!(n, 20 | 21) && f == 0) {
            warnings.push(match io_mux::function_name(n, f) {
                Some(name) => format!(
                    "the program gave GPIO{n} its IO MUX function {f}, {name}, which SimF \
                     does not model: the pad drives nothing from it"
                ),
                None => format!(
                    "the program gave GPIO{n} the IO MUX function {f}, which Table 5.12-1 \
                     does not list: the pad drives nothing"
                ),
            });
        }
        warnings
    }

    /// The instruction ends at `end`, everything before it fired: the FUN_IE and FILTER_EN
    /// it wrote take effect, and an edge that makes on a pad's signal is there. Whether
    /// any changed.
    pub(crate) fn apply_mux(&mut self, end: Ticks) -> bool {
        let new = (self.mux.inputs(), self.mux.filters());
        if new == (self.input_on, self.filter_on) {
            return false;
        }
        (self.input_on, self.filter_on) = new;
        self.cursor = self.cursor.max(end);
        true
    }

    fn filtered(&self, n: usize) -> bool {
        self.filter_on >> n & 1 != 0
    }

    /// What GPIO_IN reads at `now`.
    fn gpio_in(&self, now: Ticks) -> u32 {
        (0..GPIOS).fold(0, |bits, n| bits | u32::from(self.seen_at(n, now)) << n)
    }

    /// The level pad `n`'s input signal has at `t`: through FUN_IE, the filter and the
    /// SYNC stages.
    fn seen_at(&self, n: usize, t: Ticks) -> bool {
        if self.input_on >> n & 1 == 0 {
            return false;
        }
        let (sync1, sync2) = (self.pin[n] >> 3 & 3, self.pin[n] & 3);
        let mut at = Some(t);
        if sync2 != 0 {
            at = self.latch(sync2, at);
        }
        if sync1 != 0 {
            at = self.latch(sync1, at);
        }
        if self.filtered(n) {
            self.inputs[n].filtered(at, self.filter_width())
        } else {
            self.inputs[n].at(at)
        }
    }

    /// The filter's width: 2 APB_CLK cycles.
    fn filter_width(&self) -> Ticks {
        2 * self.apb
    }

    /// The phase of a SYNC stage's edges: rising ones (codes 2 and 3) at APB_CLK's
    /// origin, falling ones (code 1) half a cycle on.
    fn phase(&self, sync: u32) -> Ticks {
        let half = if sync == 1 { self.apb / 2 } else { 0 };
        (self.apb_origin + half) % self.apb
    }

    /// The tick a stage that latches on `sync`'s edges holds the level of at `t`: a tick
    /// before its last edge. `None`: before every change.
    fn latch(&self, sync: u32, t: Option<Ticks>) -> Option<Ticks> {
        let t = t?;
        let phase = self.phase(sync);
        if t < phase {
            return None;
        }
        let edge = t - (t - phase) % self.apb;
        edge.checked_sub(1)
    }

    /// The first edge of `sync`'s at or after `t`.
    fn next_edge(&self, sync: u32, t: Ticks) -> Ticks {
        let phase = self.phase(sync);
        if t <= phase {
            return phase;
        }
        t + (self.apb - (t - phase) % self.apb) % self.apb
    }

    /// When a change of pad `n`'s level at `c` can change its input signal.
    fn seen_from(&self, n: usize, c: Ticks) -> Ticks {
        let (sync1, sync2) = (self.pin[n] >> 3 & 3, self.pin[n] & 3);
        let mut u = c;
        if self.filtered(n) {
            u = u.saturating_add(self.filter_width());
        }
        if sync1 != 0 {
            u = self.next_edge(sync1, u + 1);
        }
        if sync2 != 0 {
            u = self.next_edge(sync2, u + 1);
        }
        u
    }

    fn int_type(&self, n: usize) -> u32 {
        self.pin[n] >> 7 & 7
    }

    /// The pads with an interrupt type.
    fn typed(&self) -> impl Iterator<Item = usize> + '_ {
        (0..GPIOS).filter(|&n| (RISING..=HIGH).contains(&self.int_type(n)))
    }

    /// GPIO_PCPU_INT: STATUS gated by INT_ENA's CPU bit.
    pub(crate) fn pcpu_int(&self) -> u32 {
        (0..GPIOS)
            .filter(|&n| self.pin[n] & INT_CPU != 0)
            .fold(0, |bits, n| bits | (self.status & 1 << n))
    }

    /// GPIO_STATUS_NEXT: the level types' conditions now (an edge lasts no time).
    fn status_next(&self) -> u32 {
        self.typed()
            .filter(|&n| self.level_holds(n))
            .fold(0, |bits, n| bits | 1 << n)
    }

    /// Whether pad `n` has a level type whose level it is seen at.
    fn level_holds(&self, n: usize) -> bool {
        let high = self.seen >> n & 1 != 0;
        match self.int_type(n) {
            LOW => !high,
            HIGH => high,
            _ => false,
        }
    }

    /// The pads that wake the chip from light sleep now: WAKEUP_ENABLE set and a level
    /// type (4 or 5) whose level the pad's input signal is seen at.
    pub(crate) fn wake_pads(&self) -> u32 {
        (0..GPIOS)
            .filter(|&n| self.pin[n] & WAKEUP_ENABLE != 0 && self.level_holds(n))
            .fold(0, |bits, n| bits | 1 << n)
    }

    /// The pads with WAKEUP_ENABLE set and an edge type (1–3), which SimF does not let
    /// wake the chip.
    pub(crate) fn edge_wake_pads(&self) -> u32 {
        (0..GPIOS)
            .filter(|&n| {
                self.pin[n] & WAKEUP_ENABLE != 0 && (RISING..=ANY).contains(&self.int_type(n))
            })
            .fold(0, |bits, n| bits | 1 << n)
    }

    /// Sets the STATUS bits of the level types whose level holds.
    fn hold_levels(&mut self) {
        let held = self.status_next();
        self.status |= held;
    }

    /// When the input signal of a pad with an interrupt type next changes from what it
    /// was seen at, if it will from what it has been given.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.typed()
            .filter_map(|n| {
                let was = self.seen >> n & 1 != 0;
                if self.seen_at(n, self.cursor) != was {
                    return Some(self.cursor);
                }
                let mut times: Vec<Ticks> = self.inputs[n]
                    .changes
                    .iter()
                    .map(|&(c, _)| self.seen_from(n, c))
                    .filter(|&u| u > self.cursor)
                    .collect();
                times.sort_unstable();
                times.into_iter().find(|&u| self.seen_at(n, u) != was)
            })
            .min()
    }

    /// The pads' input signals at `at`, their edges and levels setting STATUS.
    pub(crate) fn fire(&mut self, at: Ticks) {
        for n in 0..GPIOS {
            let t = self.int_type(n);
            if !(RISING..=HIGH).contains(&t) {
                continue;
            }
            let high = self.seen_at(n, at);
            if high == (self.seen >> n & 1 != 0) {
                continue;
            }
            self.seen ^= 1 << n;
            if t == ANY || (t == RISING && high) || (t == FALLING && !high) {
                self.status |= 1 << n;
            }
        }
        self.hold_levels();
        self.cursor = self.cursor.max(at);
    }

    /// Everything up to `now` has been fired: forgets what nothing reads any more.
    pub(crate) fn settle(&mut self, now: Ticks) {
        self.cursor = self.cursor.max(now);
        // The filter and two stages read back at most 2 + 2 APB_CLK cycles and a tick
        // or two; the filter's runs are kept for 2 more.
        let cut = self.cursor.saturating_sub(6 * self.apb + 4);
        let width = self.filter_width();
        for input in &mut self.inputs {
            input.prune(cut, width);
        }
    }

    /// The matrix's input signal `y` at `now`: from a pad, a constant, or (not through
    /// the matrix) the IO MUX, whose peripherals SimF has none of yet (0).
    fn matrix_input(&self, y: usize, now: Ticks) -> bool {
        let cfg = self.in_sel[y];
        if cfg & IN_MATRIX == 0 {
            return false;
        }
        let level = match cfg & 0x1F {
            IN_HIGH => true,
            IN_LOW => false,
            p if usize::from(p) < GPIOS => self.seen_at(usize::from(p), now),
            _ => false,
        };
        level ^ (cfg & IN_INV != 0)
    }

    /// UART `n`'s RXD input signal: through the matrix as IN_SEL says, or from the IO MUX
    /// (U0RXD is GPIO20's function 0; UART1 has no pad there), else high.
    pub(crate) fn rx_line(&self, n: usize) -> InputLine<'_> {
        let y = super::uart::SIGNAL[n];
        let cfg = self.in_sel[y];
        let inv = cfg & IN_INV != 0;
        let from = if cfg & IN_MATRIX == 0 {
            if n == 0 && self.mux.function(20) == 0 {
                Source::Pad(20, false)
            } else {
                Source::Level(true)
            }
        } else {
            match cfg & 0x1F {
                IN_HIGH => Source::Level(!inv),
                IN_LOW => Source::Level(inv),
                p if usize::from(p) < GPIOS => Source::Pad(usize::from(p), inv),
                _ => Source::Level(inv),
            }
        };
        InputLine { gpio: self, from }
    }

    /// The pad UART `n`'s RXD comes from through the matrix, if one.
    pub(crate) fn rx_pad(&self, n: usize) -> Option<usize> {
        let cfg = self.in_sel[super::uart::SIGNAL[n]];
        let pad = usize::from(cfg & 0x1F);
        (cfg & IN_MATRIX != 0 && pad < GPIOS).then_some(pad)
    }

    /// Input signal `y` through the matrix as IN_SEL says; `default`, its value in
    /// Table 5.11-1, while IN_SEL takes it from the IO MUX, whose direct pins SimF does
    /// not model for it.
    pub(crate) fn signal_line(&self, y: usize, default: bool) -> InputLine<'_> {
        let cfg = self.in_sel[y];
        let inv = cfg & IN_INV != 0;
        let from = if cfg & IN_MATRIX == 0 {
            Source::Level(default)
        } else {
            match cfg & 0x1F {
                IN_HIGH => Source::Level(!inv),
                IN_LOW => Source::Level(inv),
                p if usize::from(p) < GPIOS => Source::Pad(usize::from(p), inv),
                _ => Source::Level(inv),
            }
        };
        InputLine { gpio: self, from }
    }

    /// The CPU's `cpu_gpio_in` CSR at `now`: input signals 28–35.
    pub(crate) fn cpu_gpio_in(&self, now: Ticks) -> u32 {
        (0..8).fold(0, |bits, k| {
            bits | u32::from(self.matrix_input(usize::from(CPU_GPIO) + k, now)) << k
        })
    }

    /// What pad `n` drives, with USB-Serial-JTAG's CONF0 `usb`, the CPU's dedicated GPIO
    /// outputs and enables, and the peripherals' output signals; a warning if it routes a
    /// signal SimF does not drive.
    pub(crate) fn drive(
        &self,
        n: usize,
        usb: u32,
        cpu_out: u32,
        cpu_oen: u32,
        signals: &Signals,
    ) -> (Drive, Option<String>) {
        let pull_up = self.mux.pull_up(n);
        let mut pull_down = self.mux.pull_down(n);
        let (usb_up, usb_down) = match n {
            18 => (DM_PULLUP, DM_PULLDOWN),
            19 => (DP_PULLUP, DP_PULLDOWN),
            _ => (0, 0),
        };
        // The USB pull-up is its own resistor, PULLUP_VALUE's, beside the pad's own; the
        // TRM gives no value for the USB pull-downs: they are taken as the pad's.
        let strong_pull_up = (usb & usb_up != 0).then_some((usb & PULLUP_VALUE != 0) as u8);
        pull_down |= usb & usb_down != 0;
        let usb_pad = usb_up != 0 && usb & USB_PAD_ENABLE != 0;
        let f = self.mux.function(n);
        let mut warning = None;
        let (value, enabled) = if usb_pad {
            (false, false)
        } else if io_mux::is_gpio(n, f) {
            let (value, enabled, w) = self.matrix_output(n, cpu_out, cpu_oen, signals);
            warning = w;
            (value, enabled)
        } else if n == 21 && f == 0 {
            // U0TXD, from the IO MUX.
            (signals.get(super::uart::SIGNAL[0]).unwrap_or(true), true)
        } else {
            (false, false)
        };
        let out = match (enabled, self.pin[n] & PAD_DRIVER != 0) {
            (false, _) => None,
            (true, true) => (!value).then_some(false),
            (true, false) => Some(value),
        };
        let drive = Drive::Pad {
            out,
            strength: self.mux.strength(n),
            pull_up,
            pull_down,
            strong_pull_up,
        };
        (drive, warning)
    }

    /// The matrix's output to pad `n`: its value, its enable, and a warning if its
    /// signal is one SimF does not drive.
    fn matrix_output(
        &self,
        n: usize,
        cpu_out: u32,
        cpu_oen: u32,
        signals: &Signals,
    ) -> (bool, bool, Option<String>) {
        let cfg = self.out_sel[n];
        let sel = cfg & 0xFF;
        let enable_bit = self.enable >> n & 1 != 0;
        let (value, enabled) = match sel {
            SIMPLE => (self.out >> n & 1 != 0, enable_bit),
            s if (CPU_GPIO..CPU_GPIO + 8).contains(&s) => {
                let k = s - CPU_GPIO;
                let enabled = if cfg & OEN_SEL != 0 {
                    enable_bit
                } else {
                    cpu_oen >> k & 1 != 0
                };
                (cpu_out >> k & 1 != 0, enabled)
            }
            s if signals.get(usize::from(s)).is_some() => {
                let level = signals.get(usize::from(s)).unwrap_or(false);
                // The peripheral enables its output, unless OEN_SEL takes GPIO_ENABLE's.
                (level, cfg & OEN_SEL == 0 || enable_bit)
            }
            s => {
                let (name, plan) = output_signal(s);
                let what = if name.is_empty() {
                    format!("output signal {s}, which Table 5.11-1 does not list")
                } else {
                    format!(
                        "output signal {s} ({name}), which SimF does not drive yet{}",
                        comes_in(plan)
                    )
                };
                let w =
                    format!("the program routed {what} to GPIO{n}: the pad drives nothing from it");
                return (false, false, Some(w));
            }
        };
        (
            value ^ (cfg & OUT_INV != 0),
            enabled ^ (cfg & OEN_INV != 0),
            None,
        )
    }
}

/// The register index of offset `o` in an array of `len` words from `first`.
fn index(o: u32, first: u32, len: usize) -> Option<usize> {
    (first..first + 4 * len as u32)
        .contains(&o)
        .then(|| ((o - first) / 4) as usize)
}

/// Warnings for the flash pads among `pads` (Q7).
fn flash_warnings(pads: u32) -> Vec<String> {
    FLASH_PADS
        .filter(|n| pads >> n & 1 != 0)
        .map(|n| {
            format!(
                "the program configured GPIO{n}, which on most ESP32-C3 parts goes to the \
                 SPI flash (inside the package on the ESP32-C3FH4 and FN4): SimF does not \
                 put the flash's traffic on it"
            )
        })
        .collect()
}
