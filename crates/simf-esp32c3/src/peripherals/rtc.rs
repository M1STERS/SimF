//! RTC_CNTL's registers that SimF models (TRM v1.4 chapter 9):
//!
//! - RTC_CNTL_OPTIONS0_REG (Register 9.1): SW_SYS_RST (bit 31) starts a software system
//!   reset (cause 0x03, a core reset) and SW_PROCPU_RST (bit 5) a software CPU reset
//!   (0x0C); both write-only, they read 0. The other bits are kept (reset 0x1C00A000,
//!   esp32c3 PAC 0.33).
//! - RTC_CNTL_RESET_STATE_REG (Register 9.12): the cause of the last reset in bits 5:0
//!   (0x01, chip reset, at power-on; Table 6.1-1), with bits 13:12 at their reset 1.
//! - RTC_CNTL_STORE0–7 (scratch registers, reset 0): kept. After the bootloader,
//!   STORE5 holds APB_CLK's frequency.
//! - The RTC interrupts (Registers 9.14–9.17, 9.57, 9.58): INT_ENA_RTC (with its W1TS and
//!   W1TC aliases) is kept; INT_RAW_RTC's bit 3 is the RTC watchdog's, set by an
//!   interrupt stage, and its bit 9 the brown-out's (see BROWN_OUT below); INT_CLR_RTC
//!   clears them; INT_ST_RTC is RAW masked by ENA, and
//!   drives source 27 (RTC_CORE) while it is not 0.
//! - **The RTC watchdog**, RWDT (Registers 9.31–9.37, §12.2): WDTCONFIG0–4 and WDTFEED
//!   take a write only while WDTWPROTECT holds 0x50D83AA1; at reset it holds 0, so they
//!   are protected (§12.2.2.3). It counts RTC_SLOW_CLK, RC_SLOW_CLK at its nominal
//!   136 kHz (§6.2.3, as the calibration's): its k-th cycle ends ⌈k · 60000/17⌉ ticks of
//!   480 MHz from power-on. There is no CONF_UPDATE_EN: a write takes effect at once.
//!   Stage 0's hold is STG0_HOLD << (EFUSE_WDT_DELAY_SEL + 1) (§12.2.2.2; the eFuse
//!   field's own list of 40000–320000 cycles is not used, as ESP-IDF and esp-hal do
//!   not). The actions: 1 an interrupt, 2 a CPU reset (0x0D), 3 a core reset (0x09), 4 a
//!   system reset (0x10). WDT_FEED is bit 31 (esp32c3 PAC 0.33 and the TRM's register
//!   figure; the 10c2 plan's G7 said 30). PAUSE_IN_SLP (bit 9, set at reset) holds the
//!   count while the chip is in light sleep. PROCPU_RESET_EN, the reset lengths and
//!   FLASHBOOT_MOD_EN are stored.
//! - The super watchdog (Registers 9.38–9.39): SWD_CONF is kept while SWD_WPROTECT holds
//!   0x8F1D312A (§12.2.3 gives the key for feeding; that it guards the register's other
//!   writes too is an assumption, as for the other watchdogs). Its write-only and
//!   read-only bits read 0. It is not counted (the TRM gives no clock and no exact
//!   timeout); while AUTO_FEED_EN is set, as the bootloader leaves it, it never fires.
//!
//! - RTC_CNTL_BROWN_OUT_REG (Register 9.48): kept (reset 0x43FF0010: ENA, RST_WAIT
//!   0x3ff, INT_WAIT 1); BROWN_OUT_DET reads the detector's level now, high while VDD
//!   is below 2.7 V (§9.3.4.3); CNT_CLR is write-only and reads 0; bits 3:0, reserved,
//!   read 0; PD_RF_ENA and CLOSE_FLASH_ENA are kept, with no effect. The bootloader sets ANA_RST_EN (ESP-IDF v5.5.1's bootloader on revision 2
//!   and later, brownout_ll_ana_reset_enable). What the detector resets is
//!   [`RtcCntl::brown_out_reset`]'s. Its interrupt (INT_RAW bit 9) is set, whatever
//!   INT_ENA says, where VDD falls below 2.7 V with ENA set, or where ENA is set with VDD
//!   already below: an assumption, the TRM does not say what sets it. INT_CLR clears it
//!   until the next fall. The waits are not counted, as the TRM gives them no clock: the
//!   interrupt and the reset come at once, and a reset RST_WAIT would delay is warned of.
//!
//! - **The RTC main timer** (§9.3.3, Registers 9.2–9.6): a 48-bit count of RTC_SLOW_CLK's
//!   cycles (RC_SLOW_CLK's nominal 136 kHz, as the watchdog's) from the last power-up:
//!   a chip reset (power-on, EN, brown-out) starts it from 0; "any reset / sleep other
//!   than power-up reset will not stop or reset the RTC timer". TIME_UPDATE (bit 31,
//!   write-only) latches the count into TIME_LOW0/TIME_HIGH0 at once (the TRM gives no
//!   delay); TIMER_SYS_STALL/XTL_OFF/SYS_RST (bits 27–29) are stored, the triggers they
//!   select not logged, and TIME_LOW1/HIGH1 are not modeled.
//! - **The alarm**: SLP_TIMER0/1's 48-bit target (SLP_VAL_LO, SLP_VAL_HI). A write to
//!   SLP_TIMER1 arms the alarm with MAIN_TIMER_ALARM_EN (bit 16, write-only: reads 0)
//!   and disarms it without; a write to SLP_TIMER0 changes an armed alarm's target. The
//!   alarm fires once, setting INT_RAW's MAIN_TIMER (bit 10), at the end of the cycle
//!   the count reaches the target, or at once if the count is already there or past it
//!   (the TRM does not give the comparison: greater-or-equal is assumed, as esp-hal's
//!   "a deadline in the past ends a light sleep immediately" needs). It stays set until
//!   INT_CLR clears it.
//! - **Light sleep** (§9.4): STATE0's SLEEP_EN (bit 31) asks for it; WAKEUP_STATE's
//!   WAKEUP_ENA (bits 31:15, reset 0xC: GPIO and the timer, Register 9.13) selects the
//!   wake-up sources by Table 9.4-2's values (field bit k: 2 GPIO, 3 the RTC timer, 6
//!   UART0, 7 UART1); SLP_REJECT_CONF's SLEEP_REJECT_ENA (bits 29:12, the same bits, an
//!   assumption: the TRM gives no table) and LIGHT_SLP_REJECT_EN (bit 30) the rejection.
//!   What the chip does is [`super::Timers`]'s; here the results: a rejection sets
//!   SLP_REJECT_CAUSE and INT_RAW's SLP_REJECT (bit 1), a wake-up SLP_WAKEUP_CAUSE and
//!   SLP_WAKEUP (bit 0), and both clear SLEEP_EN (the TRM does not say: an assumption).
//!   STATE0's SLP_REJECT_CAUSE_CLR (bit 1, write-only) clears SLP_REJECT_CAUSE; its
//!   SLP_WAKEUP, SLP_REJECT and APB2RTC_BRIDGE_SEL bits are stored; SW_CPU_INT (bit 0)
//!   is not modeled. DEEP_SLP_REJECT_EN is stored; deep sleep is not modeled.
//!
//! Every other register is not modeled.

use simf_mcu::Ticks;

use super::reset::{Level, Reset};
use super::timg::WDT_KEY;
use super::wdt::{Action, Stages};

pub(crate) const BASE: u32 = 0x6000_8000;
const OPTIONS0: u32 = 0x00;
const SLP_TIMER0: u32 = 0x04;
const SLP_TIMER1: u32 = 0x08;
const TIME_UPDATE: u32 = 0x0C;
const TIME_LOW0: u32 = 0x10;
const TIME_HIGH0: u32 = 0x14;
const STATE0: u32 = 0x18;
const WAKEUP_STATE: u32 = 0x3C;
const SLP_REJECT_CONF: u32 = 0x68;
const SLP_REJECT_CAUSE: u32 = 0xF0;
const SLP_WAKEUP_CAUSE: u32 = 0xF8;
const RESET_STATE: u32 = 0x38;
const INT_ENA: u32 = 0x40;
const INT_RAW: u32 = 0x44;
const INT_ST: u32 = 0x48;
const INT_CLR: u32 = 0x4C;
const INT_ENA_W1TS: u32 = 0x100;
const INT_ENA_W1TC: u32 = 0x104;
const STORES: [u32; 8] = [0x50, 0x54, 0x58, 0x5C, 0xB8, 0xBC, 0xC0, 0xC4];
const WDTCONFIG: u32 = 0x90;
const WDTFEED: u32 = 0xA4;
const WDTWPROTECT: u32 = 0xA8;
const SWD_CONF: u32 = 0xAC;
const SWD_WPROTECT: u32 = 0xB0;
pub(crate) const BROWN_OUT: u32 = 0xD8;

const OPTIONS0_RESET: u32 = 0x1C00_A000;
const SW_SYS_RST: u32 = 1 << 31;
const SW_PROCPU_RST: u32 = 1 << 5;
/// RESET_STATE's bits 13:12, at their reset.
const RESET_STATE_BITS: u32 = 0x3 << 12;
/// Chip reset (power-on), Table 6.1-1.
const POWER_ON: u8 = 0x01;
/// INT_*_RTC's RTC watchdog bit.
const WDT_INT: u32 = 1 << 3;
/// INT_*_RTC's brown-out bit.
const BROWN_OUT_INT: u32 = 1 << 9;
/// INT_*_RTC's sleep bits and the main timer's.
const SLP_WAKEUP_INT: u32 = 1 << 0;
const SLP_REJECT_INT: u32 = 1 << 1;
const MAIN_TIMER_INT: u32 = 1 << 10;

/// SLP_TIMER1's MAIN_TIMER_ALARM_EN.
const ALARM_EN: u32 = 1 << 16;
/// TIME_UPDATE's write-only TIME_UPDATE, and its stored trigger bits.
const TIME_UPDATE_BIT: u32 = 1 << 31;
const TIME_UPDATE_BITS: u32 = 7 << 27;
/// STATE0's SLEEP_EN, SLP_REJECT_CAUSE_CLR, and its stored bits (SLP_REJECT,
/// SLP_WAKEUP, APB2RTC_BRIDGE_SEL).
const SLEEP_EN: u32 = 1 << 31;
const SLP_REJECT_CAUSE_CLR: u32 = 1 << 1;
const STATE0_BITS: u32 = 3 << 29 | 1 << 22;
/// WAKEUP_STATE's reset (WAKEUP_ENA 0xC) and WAKEUP_ENA's bits.
const WAKEUP_STATE_RESET: u32 = 0xC << 15;
const WAKEUP_ENA_BITS: u32 = 0x1_FFFF << 15;
/// SLP_REJECT_CONF's R/W bits and LIGHT_SLP_REJECT_EN.
const REJECT_CONF_BITS: u32 = 0xFFFF_F000;
const LIGHT_SLP_REJECT_EN: u32 = 1 << 30;
/// The RTC timer's 48 bits.
const TIMER_MASK: u64 = (1 << 48) - 1;

/// RTC_CNTL_BROWN_OUT_REG's reset, its R/W bits, and its fields (Register 9.48).
const BROWN_OUT_RESET: u32 = 0x43FF_0010;
const BROWN_OUT_BITS: u32 = 0x5FFF_FFF0;
const BROWN_OUT_ENA: u32 = 1 << 30;
const BROWN_OUT_ANA_RST_EN: u32 = 1 << 28;
const BROWN_OUT_RST_SEL: u32 = 1 << 27;
const BROWN_OUT_RST_ENA: u32 = 1 << 26;
/// BROWN_OUT_DET, read-only.
pub(crate) const BROWN_OUT_DET: u32 = 1 << 31;

/// WDTCONFIG0–4's resets and writable bits (WDTCONFIG0's bits 10 and 8:0 are reserved).
const WDT_RESET: [u32; 5] = [0x0001_3200, 0x0003_0D40, 0x0001_3880, 0xFFF, 0xFFF];
const WDT_BITS: [u32; 5] = [0xFFFF_FA00, !0, !0, !0, !0];
const WDT_EN: u32 = 1 << 31;
/// WDTCONFIG0's PAUSE_IN_SLP: the watchdog holds its count in light sleep.
const WDT_PAUSE_IN_SLP: u32 = 1 << 9;
const WDT_FEED: u32 = 1 << 31;
/// SWD_CONF's reset (SWD_SIGNAL_WIDTH 300) and its R/W bits: AUTO_FEED_EN, DISABLE,
/// SIGNAL_WIDTH, BYPASS_RST.
const SWD_RESET: u32 = 0x04B0_0000;
const SWD_BITS: u32 = 0xCFFE_0000;
const SWD_AUTO_FEED_EN: u32 = 1 << 31;
const SWD_DISABLE: u32 = 1 << 30;
const SWD_KEY: u32 = 0x8F1D_312A;

/// What the bootloader leaves in WDTCONFIG0 (bootloader_config_wdt: wdt_hal_init, then
/// stage 0 an RTC reset, enabled): EN; STG0 4; both reset lengths 7 (3.2 µs);
/// PROCPU_RESET_EN; PAUSE_IN_SLP. FLASHBOOT_MOD_EN cleared; the other stages off.
const BOOT_CONFIG0: u32 = WDT_EN | 4 << 28 | 7 << 16 | 7 << 13 | 1 << 11 | 1 << 9;
/// CONFIG_BOOTLOADER_WDT_TIME_MS, 9000 ms, of RC_SLOW_CLK's 136 kHz: 1 224 000 cycles,
/// written shifted right by EFUSE_WDT_DELAY_SEL + 1.
const BOOT_CYCLES: u32 = 1_224_000;

/// RTC_SLOW_CLK's cycles ended by `t`.
fn slow_edges(t: Ticks) -> u64 {
    (u128::from(t) * 17 / 60_000) as u64
}

/// The tick RTC_SLOW_CLK's cycle `k` ends at.
fn slow_time(k: u64) -> Option<Ticks> {
    Ticks::try_from((u128::from(k) * 60_000).div_ceil(17)).ok()
}

/// The stages' actions in a WDTCONFIG0 value.
fn actions(config0: u32) -> [Action; 4] {
    [28, 25, 22, 19].map(|shift| (config0 >> shift & 7) as Action)
}

/// What a write to RTC_CNTL did that the chip must act on or tell of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    /// A software reset.
    Reset(Reset),
    /// The super watchdog left to count: AUTO_FEED_EN cleared, DISABLE not set.
    SuperWatchdog,
    /// BROWN_OUT written: `waits`, the cycles RST_WAIT would hold back the reset it
    /// enables, 0 if it enables none that waits.
    BrownOut { waits: u32 },
    /// SLEEP_EN set: the chip goes into light sleep, or is refused it.
    Sleep,
}

#[derive(Debug, Clone)]
pub(crate) struct RtcCntl {
    options0: u32,
    cause: u8,
    int_ena: u32,
    int_raw: u32,
    stores: [u32; 8],
    wdt: [u32; 5],
    stages: Stages,
    /// EFUSE_WDT_DELAY_SEL.
    delay_sel: u32,
    key: u32,
    swd: u32,
    swd_key: u32,
    brown_out: u32,
    /// RTC_SLOW_CLK's cycles at the last power-up: the RTC timer counts from there.
    origin: u64,
    /// SLP_VAL_LO and SLP_VAL_HI.
    slp_timer: [u32; 2],
    /// The alarm's target while it is armed and has not fired.
    alarm: Option<u64>,
    /// TIME_LOW0 and TIME_HIGH0, as TIME_UPDATE last latched them.
    time: [u32; 2],
    time_update: u32,
    state0: u32,
    sleep_en: bool,
    wakeup_state: u32,
    reject_conf: u32,
    wakeup_cause: u32,
    reject_cause: u32,
}

fn wdt_register(offset: u32) -> Option<usize> {
    (WDTCONFIG..WDTFEED)
        .contains(&offset)
        .then(|| ((offset - WDTCONFIG) / 4) as usize)
}

impl RtcCntl {
    /// From power-on, EFUSE_WDT_DELAY_SEL `delay_sel`.
    pub(crate) fn reset(delay_sel: u32) -> Self {
        let mut rtc = RtcCntl {
            options0: OPTIONS0_RESET,
            cause: POWER_ON,
            int_ena: 0,
            int_raw: 0,
            stores: [0; 8],
            wdt: WDT_RESET,
            stages: Stages::new([0; 4], [0; 4], 1),
            delay_sel,
            key: 0,
            swd: SWD_RESET,
            swd_key: 0,
            brown_out: BROWN_OUT_RESET,
            origin: 0,
            slp_timer: [0; 2],
            alarm: None,
            time: [0; 2],
            time_update: 0,
            state0: 0,
            sleep_en: false,
            wakeup_state: WAKEUP_STATE_RESET,
            reject_conf: 0,
            wakeup_cause: 0,
            reject_cause: 0,
        };
        rtc.take_config();
        rtc
    }

    /// As ESP-IDF's bootloader leaves it, started at `now`.
    pub(crate) fn bootloader(delay_sel: u32, now: Ticks) -> Self {
        let mut rtc = RtcCntl::reset(delay_sel);
        rtc.boot(now);
        rtc
    }

    /// What ESP-IDF's bootloader does to it, at `now` (its time is not modeled): STORE5
    /// holds APB_CLK's frequency (80 MHz shifted right by 12, in both halves); the RTC watchdog armed for 9 s, a system reset
    /// (bootloader_config_wdt, CONFIG_BOOTLOADER_WDT_ENABLE's default), its interrupt
    /// disabled and cleared; the super watchdog feeding itself (AUTO_FEED_EN,
    /// bootloader_super_wdt_auto_feed); both locked again.
    pub(crate) fn boot(&mut self, now: Ticks) {
        self.stores[5] = 0x4C4B_4C4B;
        self.stages.rebase(slow_edges(now));
        self.wdt[0] = BOOT_CONFIG0;
        self.wdt[1] = BOOT_CYCLES >> (self.delay_sel + 1);
        self.take_config();
        self.stages.feed();
        self.int_ena &= !WDT_INT;
        self.int_raw &= !WDT_INT;
        self.key = 0;
        self.swd |= SWD_AUTO_FEED_EN;
        self.swd_key = 0;
        self.brown_out |= BROWN_OUT_ANA_RST_EN;
    }

    /// The reset a brown-out gives, as BROWN_OUT says: with detection on (ENA), a chip
    /// reset with ANA_RST_EN, else with RST_ENA a chip reset if RST_SEL is 0 and a
    /// system reset if 1; none otherwise. The TRM contradicts itself on RST_SEL: §9.3.4.3
    /// says this, Register 9.48 the opposite; ESP-IDF v5.5.1 has it as here
    /// (`psdet_types.h`: BROWNOUT_RESET_LEVEL_CHIP 0, BROWNOUT_RESET_LEVEL_SYSTEM 1).
    pub(crate) fn brown_out_reset(&self) -> Option<Reset> {
        let on = |bit: u32| self.brown_out & bit != 0;
        if !on(BROWN_OUT_ENA) {
            return None;
        }
        if on(BROWN_OUT_ANA_RST_EN) || on(BROWN_OUT_RST_ENA) && !on(BROWN_OUT_RST_SEL) {
            Some(Reset::CHIP)
        } else if on(BROWN_OUT_RST_ENA) {
            debug_assert_eq!(Reset::BROWN_OUT_SYSTEM.level(), Level::System);
            Some(Reset::BROWN_OUT_SYSTEM)
        } else {
            None
        }
    }

    /// Whether the brown-out detector is on.
    pub(crate) fn brown_out_enabled(&self) -> bool {
        self.brown_out & BROWN_OUT_ENA != 0
    }

    /// The detector, on, saw VDD fall below its level.
    pub(crate) fn brown_out(&mut self) {
        self.int_raw |= BROWN_OUT_INT;
    }

    /// The RST_WAIT cycles the brown-out's reset would wait (ANA_RST_EN's does not).
    fn reset_wait(&self) -> u32 {
        let config = self.brown_out;
        if self.brown_out_reset().is_none() || config & BROWN_OUT_ANA_RST_EN != 0 {
            return 0;
        }
        config >> 16 & 0x3FF
    }

    /// A power-up at `now` (a chip reset): the RTC timer counts from 0 there.
    pub(crate) fn power_up(&mut self, now: Ticks) {
        self.origin = slow_edges(now);
    }

    /// The RTC timer goes on from `old`'s: a reset that is not a power-up.
    pub(crate) fn keep_timer(&mut self, old: &RtcCntl) {
        self.origin = old.origin;
    }

    /// The RTC timer's count at `t`.
    fn timer(&self, t: Ticks) -> u64 {
        slow_edges(t).wrapping_sub(self.origin) & TIMER_MASK
    }

    /// The alarm's target, from SLP_TIMER0/1.
    fn target(&self) -> u64 {
        u64::from(self.slp_timer[1]) << 32 | u64::from(self.slp_timer[0])
    }

    /// Arms the alarm at `now`: it fires at once if the count is at its target or past.
    fn arm(&mut self, now: Ticks) {
        let target = self.target();
        if target <= self.timer(now) {
            self.int_raw |= MAIN_TIMER_INT;
            self.alarm = None;
        } else {
            self.alarm = Some(target);
        }
    }

    /// The tick the armed alarm fires at.
    fn alarm_time(&self) -> Option<Ticks> {
        slow_time(self.origin.checked_add(self.alarm?)?)
    }

    /// WAKEUP_ENA: the wake-up sources selected.
    pub(crate) fn wake_sources(&self) -> u32 {
        self.wakeup_state >> 15
    }

    /// The sources that reject a light sleep: SLEEP_REJECT_ENA's, with
    /// LIGHT_SLP_REJECT_EN set; none without.
    pub(crate) fn light_reject_sources(&self) -> u32 {
        if self.reject_conf & LIGHT_SLP_REJECT_EN == 0 {
            return 0;
        }
        self.reject_conf >> 12 & 0x3_FFFF
    }

    /// Whether the alarm has fired and INT_RAW's MAIN_TIMER still says so: the timer
    /// source asserted.
    pub(crate) fn alarm_fired(&self) -> bool {
        self.int_raw & MAIN_TIMER_INT != 0
    }

    /// The light sleep asked for was rejected by the sources `cause`.
    pub(crate) fn reject(&mut self, cause: u32) {
        self.sleep_en = false;
        self.reject_cause = cause;
        self.int_raw |= SLP_REJECT_INT;
    }

    /// The chip went into light sleep at `now`: the watchdog holds its count if
    /// PAUSE_IN_SLP is set (it is from reset and after the bootloader).
    pub(crate) fn sleep(&mut self, now: Ticks) {
        if self.wdt[0] & WDT_PAUSE_IN_SLP != 0 {
            self.stages.rebase(slow_edges(now));
            self.stages.set_clocked(false);
        }
    }

    /// The light sleep ended at `now`, woken by the sources `cause`.
    pub(crate) fn woke(&mut self, now: Ticks, cause: u32) {
        self.wakeup_cause = cause;
        self.int_raw |= SLP_WAKEUP_INT;
        self.cancel_sleep(now);
    }

    /// A sleep ended at `now`, or a reset there ends any: SLEEP_EN no longer asks for
    /// one, and the watchdog counts again.
    pub(crate) fn cancel_sleep(&mut self, now: Ticks) {
        self.sleep_en = false;
        self.stages.rebase(slow_edges(now));
        self.stages.set_clocked(true);
    }

    /// The cause of the last reset, as RESET_STATE and the ROM give it.
    pub(crate) fn cause(&self) -> u8 {
        self.cause
    }

    pub(crate) fn set_cause(&mut self, reset: Reset) {
        self.cause = reset.cause();
    }

    /// INT_ST_RTC: what drives source 27.
    pub(crate) fn int_st(&self) -> u32 {
        self.int_raw & self.int_ena
    }

    /// When the RTC watchdog's stage ends or the alarm fires, if either will.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        let wdt = self.stages.end_edge().and_then(slow_time);
        match (wdt, self.alarm_time()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Ends the RTC watchdog's stage if due at `at`; the reset it starts, if it does.
    pub(crate) fn fire(&mut self, at: Ticks) -> Option<Reset> {
        if self.alarm_time() == Some(at) {
            self.int_raw |= MAIN_TIMER_INT;
            self.alarm = None;
        }
        if self.stages.end_edge().and_then(slow_time) != Some(at) {
            return None;
        }
        match self.stages.end(slow_edges(at)) {
            1 => self.int_raw |= WDT_INT,
            2 => return Some(Reset::RWDT_CPU),
            3 => return Some(Reset::RWDT_CORE),
            4 => return Some(Reset::RWDT_SYSTEM),
            _ => {}
        }
        None
    }

    /// The configuration written, in effect.
    fn take_config(&mut self) {
        self.stages.actions = actions(self.wdt[0]);
        self.stages.holds = [
            u64::from(self.wdt[1]) << (self.delay_sel + 1),
            u64::from(self.wdt[2]),
            u64::from(self.wdt[3]),
            u64::from(self.wdt[4]),
        ];
        self.stages.set_enabled(self.wdt[0] & WDT_EN != 0);
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        if let Some(n) = STORES.iter().position(|o| *o == offset) {
            return Some(self.stores[n]);
        }
        if let Some(n) = wdt_register(offset) {
            return Some(self.wdt[n]);
        }
        match offset {
            OPTIONS0 => Some(self.options0),
            SLP_TIMER0 => Some(self.slp_timer[0]),
            SLP_TIMER1 => Some(self.slp_timer[1]),
            TIME_UPDATE => Some(self.time_update),
            TIME_LOW0 => Some(self.time[0]),
            TIME_HIGH0 => Some(self.time[1]),
            STATE0 => Some(self.state0 | if self.sleep_en { SLEEP_EN } else { 0 }),
            WAKEUP_STATE => Some(self.wakeup_state),
            SLP_REJECT_CONF => Some(self.reject_conf),
            SLP_REJECT_CAUSE => Some(self.reject_cause),
            SLP_WAKEUP_CAUSE => Some(self.wakeup_cause),
            RESET_STATE => Some(RESET_STATE_BITS | u32::from(self.cause)),
            INT_ENA | INT_ENA_W1TS | INT_ENA_W1TC => Some(self.int_ena),
            INT_RAW => Some(self.int_raw),
            INT_ST => Some(self.int_st()),
            INT_CLR | WDTFEED => Some(0),
            WDTWPROTECT => Some(self.key),
            SWD_CONF => Some(self.swd),
            SWD_WPROTECT => Some(self.swd_key),
            BROWN_OUT => Some(self.brown_out),
            _ => None,
        }
    }

    /// A write at `now`, and what it did that the chip must act on or tell of.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Option<Notice> {
        if let Some(n) = STORES.iter().position(|o| *o == offset) {
            self.stores[n] = value;
            return None;
        }
        if let Some(n) = wdt_register(offset) {
            if self.key == WDT_KEY {
                self.stages.rebase(slow_edges(now));
                self.wdt[n] = value & WDT_BITS[n];
                self.take_config();
            }
            return None;
        }
        match offset {
            OPTIONS0 => {
                self.options0 = value & !(SW_SYS_RST | SW_PROCPU_RST);
                if value & SW_SYS_RST != 0 {
                    return Some(Notice::Reset(Reset::SOFTWARE_SYSTEM));
                }
                if value & SW_PROCPU_RST != 0 {
                    return Some(Notice::Reset(Reset::SOFTWARE_CPU));
                }
            }
            INT_ENA | INT_ENA_W1TS => {
                self.int_ena = if offset == INT_ENA {
                    value
                } else {
                    self.int_ena | value
                };
            }
            INT_ENA_W1TC => self.int_ena &= !value,
            SLP_TIMER0 => {
                self.slp_timer[0] = value;
                if self.alarm.is_some() {
                    self.arm(now);
                }
            }
            SLP_TIMER1 => {
                self.slp_timer[1] = value & 0xFFFF;
                if value & ALARM_EN != 0 {
                    self.arm(now);
                } else {
                    self.alarm = None;
                }
            }
            TIME_UPDATE => {
                self.time_update = value & TIME_UPDATE_BITS;
                if value & TIME_UPDATE_BIT != 0 {
                    let count = self.timer(now);
                    self.time = [count as u32, (count >> 32) as u32];
                }
            }
            STATE0 => {
                self.state0 = value & STATE0_BITS;
                if value & SLP_REJECT_CAUSE_CLR != 0 {
                    self.reject_cause = 0;
                }
                if value & SLEEP_EN != 0 && !self.sleep_en {
                    self.sleep_en = true;
                    return Some(Notice::Sleep);
                }
            }
            WAKEUP_STATE => self.wakeup_state = value & WAKEUP_ENA_BITS,
            SLP_REJECT_CONF => self.reject_conf = value & REJECT_CONF_BITS,
            INT_CLR => self.int_raw &= !value,
            WDTFEED if self.key == WDT_KEY && value & WDT_FEED != 0 => {
                self.stages.rebase(slow_edges(now));
                self.stages.feed();
            }
            WDTWPROTECT => self.key = value,
            SWD_CONF if self.swd_key == SWD_KEY => {
                self.swd = value & SWD_BITS;
                if self.swd & (SWD_AUTO_FEED_EN | SWD_DISABLE) == 0 {
                    return Some(Notice::SuperWatchdog);
                }
            }
            SWD_WPROTECT => self.swd_key = value,
            BROWN_OUT => {
                self.brown_out = value & BROWN_OUT_BITS;
                return Some(Notice::BrownOut {
                    waits: self.reset_wait(),
                });
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc_slow_clks_cycles_end_at_their_ticks() {
        assert_eq!(slow_time(17), Some(60_000));
        assert_eq!(slow_edges(60_000), 17);
        assert_eq!(slow_edges(59_999), 16);
        for k in [1, 2, 3, 1000, 1_224_000] {
            let t = slow_time(k).unwrap();
            assert_eq!(slow_edges(t), k);
            assert_eq!(slow_edges(t - 1), k - 1);
        }
        assert_eq!(slow_time(1_224_000), Some(4_320_000_000));
    }

    #[test]
    fn an_alarm_armed_for_the_count_now_fires_at_once() {
        // At the end of cycle 50 the count is 50: a target of 50 is already reached.
        let mut rtc = RtcCntl::reset(0);
        rtc.power_up(0);
        let now = slow_time(50).unwrap();
        rtc.write(now, SLP_TIMER0, 50);
        rtc.write(now, SLP_TIMER1, ALARM_EN);
        assert_eq!(rtc.read(INT_RAW), Some(MAIN_TIMER_INT));
        assert_eq!(rtc.next_event(), None);
    }

    #[test]
    fn a_set_wdt_delay_sel_shifts_stage_0_further() {
        // EFUSE_WDT_DELAY_SEL 2: stage 0's hold shifted left 3 times (§12.2.2.2); the
        // bootloader's 9 s are then 1 224 000 >> 3 in HOLD0, the same 9 s counted.
        let mut rtc = RtcCntl::reset(2);
        rtc.write(0, WDTWPROTECT, WDT_KEY);
        rtc.write(0, WDTCONFIG + 4, 10);
        rtc.write(0, WDTCONFIG, WDT_EN | 3 << 28);
        assert_eq!(rtc.next_event(), slow_time(80));
        let boot = RtcCntl::bootloader(2, 0);
        assert_eq!(boot.read(WDTCONFIG + 4), Some(1_224_000 >> 3));
        assert_eq!(boot.next_event(), Some(4_320_000_000));
    }
}
