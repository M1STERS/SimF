//! The two SAR ADCs' one-time sampling by APB_SARADC (TRM v1.4 chapter 34, `0x6004_0000`).
//!
//! - **A conversion** starts when ONETIME_START rises with SARADC1_ONETIME_SAMPLE or
//!   SARADC2_ONETIME_SAMPLE set (§34.2.3.3; whether START acts on its edge the TRM does
//!   not say: an assumption), on ONETIME_CHANNEL (Table 34.2-1: ADC1's 0–4 are GPIO0–4,
//!   ADC2's 0 is GPIO5) at ONETIME_ATTEN. It takes 25 SAR_CLK cycles
//!   (§34.2.3.4); SAR_CLK is ADC_CTRL_CLK (APB_CLK, or with CLK_SEL 1
//!   the PLL's 240 MHz) divided by CLKM_DIV_NUM + CLKM_DIV_B/CLKM_DIV_A, then by
//!   SAR_CLK_DIV. The input is sampled at the conversion's end, when ADCx_DONE comes
//!   (the TRM gives no sampling instant: an assumption). A new START restarts it.
//! - **The code** for a voltage is the nearest that Espressif's calibration gives that
//!   voltage for, clipped to 0–4095: the inverse of ESP-IDF v5.5.5's curve fitting
//!   (`components/esp_adc/adc_cali_curve_fitting.c` and its `esp32c3/`), for the chip that
//!   SimF's eFuse describes ([`super::efuse`]). So the codes end at 0.81, 1.11, 1.52 and
//!   2.73 V for ATTEN 0–3, as in the real converters; the TRM's ideal formula
//!   (§34.2.3.2) would have them go to 4.4 V. In 1_DATA_STATUS or 2_DATA_STATUS[11:0]
//!   (the field is [16:0]; esp-hal reads 12 bits: E1). No noise and no error left after
//!   the calibration. The voltage is the pad's against the chip's GND.
//! - **Calibration**: the analog register esp-hal reaches through the ROM's
//!   `rom_i2c_writeReg` (block 0x69, I2C_SAR_REG7) connects the ADC to ground with
//!   ENCAL_GND (bit 5; ADC2's is 7): a conversion then reads 0 V (decision Q3); with
//!   ENCAL_REF (bit 4; ADC2's is 6), the 1100 mV reference "by design" (used for a chip
//!   with no calibration in its eFuse only). Their
//!   names come from esp-hal and ESP-IDF, not from the TRM. The other analog writes (DREF, INITIAL_CODE) have no
//!   effect: SimF's ADC has no offset to correct.
//! - **ADC2** converts as ADC1 does (the same code and length: an assumption), warned of
//!   once a run: the TRM says its controller "does not work properly" (§34.2), and gives
//!   no numbers to model. Its arbiter with the RF's power detector is stored only.
//! - **Both selected:** each converts, on the same channel number. The TRM gives each
//!   select bit on its own and nothing about the two together: an assumption, warned of.
//!   esp-hal comes to it whenever a program reads both ADCs, as it only sets the bits.
//! - SYSTEM's APB_SARADC_RST resets the registers and drops a conversion.
//! - A channel with no pad reads 0 V, warned of. The scanning modes (the timer trigger,
//!   DMA), the filters and the thresholds are not modeled: enabling one is warned of. The power and clock-gate bits are stored only.

use std::fmt;
use std::sync::Arc;

use simf_mcu::Ticks;

pub(crate) const BASE: u32 = 0x6004_0000;
/// The interrupt matrix's source (APB_ADC_INTR).
pub(crate) const SOURCE: u32 = 43;
/// The analog nodes a circuit gives: GPIO0–5, then the chip's GND.
pub(crate) const ANALOG: usize = 7;

const CTRL: u32 = 0x00;
const CTRL2: u32 = 0x04;
const SAR1_STATUS: u32 = 0x10;
const SAR2_STATUS: u32 = 0x14;
const ONETIME: u32 = 0x20;
const FILTER_CTRL0: u32 = 0x28;
const DATA1: u32 = 0x2C;
const DATA2: u32 = 0x30;
const THRES_CTRL: u32 = 0x3C;
const INT_ENA: u32 = 0x40;
const INT_RAW: u32 = 0x44;
const INT_ST: u32 = 0x48;
const INT_CLR: u32 = 0x4C;
const DMA_CONF: u32 = 0x50;
const CLKM_CONF: u32 = 0x54;
const LAST: u32 = 0x60;
const DATE: u32 = 0x3FC;
const WORDS: usize = (LAST / 4 + 1) as usize;

/// ADC1_DONE and ADC2_DONE, in the interrupt registers.
const DONE: [u32; 2] = [1 << 31, 1 << 30];
const ADC1: u32 = 1 << 31;
const ADC2: u32 = 1 << 30;
const START: u32 = 1 << 29;
/// I2C_SAR_REG7's calibration switches (esp-hal's `regi2c` for the C3).
pub(crate) const CAL_REGISTER: (u8, u8, u8) = (0x69, 0, 7);
/// Each ADC's ENCAL_GND and ENCAL_REF.
const ENCAL: [(u8, u8); 2] = [(1 << 5, 1 << 4), (1 << 7, 1 << 6)];

/// The reset values, by word (Registers 34.1–34.22).
fn reset_values() -> [u32; WORDS] {
    let mut r = [0; WORDS];
    r[(CTRL / 4) as usize] = 0x4003_8240;
    r[(CTRL2 / 4) as usize] = 0xa1fe;
    r[0x0C / 4] = 0x00ff_0808; // FSM_WAIT
    r[(ONETIME / 4) as usize] = 0x1a00_0000;
    r[0x24 / 4] = 0x900; // ARB_CTRL
    r[(FILTER_CTRL0 / 4) as usize] = 0x0374_0000;
    r[0x34 / 4] = 0x0003_ffed; // THRES0_CTRL
    r[0x38 / 4] = 0x0003_ffed; // THRES1_CTRL
    r[(DMA_CONF / 4) as usize] = 0xff;
    r[(CLKM_CONF / 4) as usize] = 4;
    r[0x58 / 4] = 0x0001_8000; // TSENS_CTRL
    r[0x5C / 4] = 0x4002; // TSENS_CTRL2
    r[(LAST / 4) as usize] = 0x8000; // CALI
    r
}

/// Where the voltages a conversion reads come from.
#[derive(Clone, Default)]
pub(crate) enum Inputs {
    /// Alone, with nothing given: 0 V.
    #[default]
    Zero,
    /// Alone: GPIO0–5's voltages at a tick.
    Source(Arc<dyn Fn(Ticks) -> [f64; 6] + Send + Sync>),
    /// In a circuit: the scheduler gives each sample ([`Adc::sample_needed`]).
    Circuit,
}

impl fmt::Debug for Inputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Inputs::Zero => "Zero",
            Inputs::Source(_) => "Source",
            Inputs::Circuit => "Circuit",
        })
    }
}

/// What an ADC converts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Input {
    Volts(f64),
    /// The GPIO's voltage, which the circuit has yet to give.
    Pad(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Conversion {
    done: Ticks,
    atten: usize,
    /// ADC1's and ADC2's, for those selected.
    inputs: [Option<Input>; 2],
}

impl Conversion {
    /// Whether the circuit has yet to give a voltage.
    fn waits(&self) -> bool {
        self.inputs.iter().any(|i| matches!(i, Some(Input::Pad(_))))
    }
}

/// The GPIO of ADC `n`'s `channel` (0 is ADC1; Table 34.2-1).
fn pad(n: usize, channel: usize) -> Option<usize> {
    match (n, channel) {
        (0, 0..=4) => Some(channel),
        (1, 0) => Some(5),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Adc {
    regs: [u32; WORDS],
    date: u32,
    raw: u32,
    data: [u32; 2],
    conversion: Option<Conversion>,
    pub(crate) inputs: Inputs,
    apb: Ticks,
}

/// The voltage of the calibration's point, in millivolts, by attenuation
/// (`esp_efuse_rtc_calib_get_cal_voltage`).
const POINT: [f64; 4] = [400.0, 550.0, 750.0, 1370.0];
/// The code there of a chip whose eFuse holds 0 for it.
const POINT_CODE: f64 = 2000.0;
/// What the straight line through the point gives too much, as a polynomial of it: the
/// coefficients of 1, v, v² ... by attenuation (`curve_fitting_coefficients.c`).
const EXCESS: [[f64; 5]; 4] = [
    [
        -0.225966470500043,
        -0.0007265418501948,
        0.0000109410402681,
        0.0,
        0.0,
    ],
    [
        0.4229623392600516,
        -0.0000731527490903,
        0.0000088166562521,
        0.0,
        0.0,
    ],
    [
        -1.017859239236435,
        -0.0097159265299153,
        0.0000149794028038,
        0.0,
        0.0,
    ],
    [
        -1.4912262772850453,
        -0.0228549975564099,
        0.0000356391935717,
        -0.0000000179964582,
        0.0000000000042046,
    ],
];

/// The voltage, in millivolts, that the calibration gives for `code` at `atten`; between
/// codes too.
fn millivolts(code: f64, atten: usize) -> f64 {
    let line = code * POINT[atten] / POINT_CODE;
    let excess = EXCESS[atten]
        .iter()
        .rev()
        .fold(0.0, |sum, k| sum * line + k);
    // Under 1 mV Espressif's code takes no excess off: it comes in evenly up to there.
    line - excess * line.min(1.0)
}

/// The code of `volts` at attenuation `atten`: the nearest.
fn code(volts: f64, atten: usize) -> u32 {
    let (mut low, mut high) = (0, 4096);
    // The last code that the voltage reaches from half a code below it on.
    while high - low > 1 {
        let middle = (low + high) / 2;
        if millivolts(f64::from(middle) - 0.5, atten) <= volts * 1000.0 {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

impl Adc {
    /// Whether a conversion is under way.
    pub(crate) fn busy(&self) -> bool {
        self.conversion.is_some()
    }

    /// After reset, with APB cycles of `apb` ticks, reading from `inputs`.
    pub(crate) fn reset(apb: Ticks, inputs: Inputs) -> Self {
        Adc {
            regs: reset_values(),
            date: 0x0200_7171,
            raw: 0,
            data: [0; 2],
            conversion: None,
            inputs,
            apb,
        }
    }

    /// SYSTEM's reset bit: as after reset, reading from the same inputs.
    pub(crate) fn system_reset(&mut self) {
        *self = Adc::reset(self.apb, std::mem::take(&mut self.inputs));
    }

    pub(crate) fn clock_applied(&mut self, apb: Ticks) {
        self.apb = apb;
    }

    fn reg(&self, offset: u32) -> u32 {
        self.regs[(offset / 4) as usize]
    }

    pub(crate) fn int_st(&self) -> u32 {
        self.raw & self.reg(INT_ENA)
    }

    /// A conversion's length in ticks, from the clock registers now.
    fn length(&self) -> Ticks {
        let clkm = self.reg(CLKM_CONF);
        let source = if clkm >> 21 & 3 == 1 { 2 } else { self.apb };
        let num = u64::from(clkm & 0xFF).max(1);
        let b = u64::from(clkm >> 8 & 0x3F);
        let a = u64::from(clkm >> 14 & 0x3F);
        let sar = u64::from(self.reg(CTRL) >> 7 & 0xFF).max(1);
        let cycles = 25 * sar * source;
        if a == 0 || b == 0 {
            cycles * num
        } else {
            cycles * (num * a + b) / a
        }
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            INT_RAW => self.raw,
            INT_ST => self.int_st(),
            INT_CLR | SAR1_STATUS | SAR2_STATUS => 0,
            DATA1 => self.data[0],
            DATA2 => self.data[1],
            o if o <= LAST => self.reg(o),
            DATE => self.date,
            _ => return None,
        })
    }

    /// A store at `now`; `cal` is I2C_SAR_REG7's value. Gives warnings.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32, cal: u8) -> Vec<String> {
        let mut warnings = Vec::new();
        let old = self.read(offset).unwrap_or(0);
        match offset {
            INT_CLR => self.raw &= !value,
            INT_RAW | INT_ST | SAR1_STATUS | SAR2_STATUS | DATA1 | DATA2 => {}
            o if o <= LAST => self.regs[(o / 4) as usize] = value,
            DATE => self.date = value,
            _ => {}
        }
        let rose = |bit: u32| old & bit == 0 && value & bit != 0;
        match offset {
            ONETIME if rose(START) => self.start(now, value, cal, &mut warnings),
            CTRL2 if rose(1 << 24) => warnings.push(unmodeled("the timer-triggered scan")),
            CTRL2 if rose(1 << 9) => warnings.push(unmodeled("SAR1_INV, the data inversion")),
            FILTER_CTRL0 if rose(1 << 31) => warnings.push(unmodeled("the filter")),
            THRES_CTRL if rose(1 << 31) || rose(1 << 30) => {
                warnings.push(unmodeled("the threshold monitors"));
            }
            DMA_CONF if rose(1 << 31) => warnings.push(unmodeled("the DMA scan")),
            _ => {}
        }
        warnings
    }

    /// ONETIME_START rose, with ONETIME at `value`.
    fn start(&mut self, now: Ticks, value: u32, cal: u8, warnings: &mut Vec<String>) {
        let selected = [value & ADC1 != 0, value & ADC2 != 0];
        if selected == [false; 2] {
            return;
        }
        let both = selected == [true; 2];
        // (ESP-IDF's start-up calibrates ADC2 on the chip's own voltages, not on the pad.)
        if selected[1] && cal & (ENCAL[1].0 | ENCAL[1].1) == 0 {
            warnings.push(
                "the program converts with ADC2, whose controller does not work properly \
                 in the real chip (TRM §34.2 and Espressif's errata): SimF reads GPIO5 as \
                 ADC1 would, but on a board use ADC1 (GPIO0-4)"
                    .to_string(),
            );
        }
        if both {
            warnings.push(
                "the program started a one-time conversion with both ADCs selected \
                 (SARADC1_ONETIME_SAMPLE and SARADC2_ONETIME_SAMPLE, which esp-hal never \
                 clears): SimF converts the same channel number on both, and both DONE \
                 flags come, so the next read of the other ADC may take this \
                 conversion's value"
                    .to_string(),
            );
        }
        let channel = (value >> 25 & 0xF) as usize;
        let done = now + self.length();
        let mut inputs = [None; 2];
        for (n, input) in inputs.iter_mut().enumerate().filter(|(n, _)| selected[*n]) {
            let (to_ground, to_reference) = ENCAL[n];
            *input = Some(if cal & to_ground != 0 {
                Input::Volts(0.0)
            } else if cal & to_reference != 0 {
                Input::Volts(1.1)
            } else if let Some(gpio) = pad(n, channel) {
                match &self.inputs {
                    Inputs::Zero => Input::Volts(0.0),
                    Inputs::Source(f) => Input::Volts(f(done)[gpio]),
                    Inputs::Circuit => Input::Pad(gpio),
                }
            } else {
                // With both selected, one of them often has no such channel: said above.
                if !both {
                    warnings.push(format!(
                        "the program converted ADC{} channel {channel}, which has no pad \
                         (Table 34.2-1: ADC1's channels 0-4 are GPIO0-4, ADC2's channel 0 \
                         is GPIO5): SimF reads 0 V",
                        n + 1
                    ));
                }
                Input::Volts(0.0)
            });
        }
        self.conversion = Some(Conversion {
            done,
            atten: (value >> 23 & 3) as usize,
            inputs,
        });
    }

    /// The instant whose voltages a conversion needs from the circuit, if any.
    pub(crate) fn sample_needed(&self) -> Option<Ticks> {
        self.conversion.filter(Conversion::waits).map(|c| c.done)
    }

    /// The circuit's voltages at `at` ([`ANALOG`] nodes), for the sample asked for.
    pub(crate) fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        if let Some(c) = &mut self.conversion
            && c.done == at
            && volts.len() >= ANALOG
        {
            for input in c.inputs.iter_mut().flatten() {
                if let Input::Pad(gpio) = *input {
                    *input = Input::Volts(volts[gpio] - volts[ANALOG - 1]);
                }
            }
        }
    }

    /// The conversion's end, once its voltages are known.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.conversion.filter(|c| !c.waits()).map(|c| c.done)
    }

    pub(crate) fn fire(&mut self, at: Ticks) {
        if let Some(c) = self.conversion
            && c.done == at
            && !c.waits()
        {
            for (n, input) in c.inputs.iter().enumerate() {
                if let Some(Input::Volts(volts)) = *input {
                    self.raw |= DONE[n];
                    self.data[n] = code(volts, c.atten);
                }
            }
            self.conversion = None;
        }
    }
}

fn unmodeled(what: &str) -> String {
    format!(
        "the program enabled the SAR ADC's {what}, which SimF does not model: only \
         one-time conversions are"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_and_clip() {
        // Espressif's formula for code 4094.5, by hand: 812.38, 1114.47, 1516.06 and 2726.84 mV.
        for (atten, end) in [0.8125, 1.1146, 1.5162, 2.727].into_iter().enumerate() {
            assert_eq!(code(0.0, atten), 0);
            assert_eq!(code(-0.5, atten), 0);
            assert_eq!(code(end, atten), 4095);
            assert_eq!(code(4.4, atten), 4095);
            assert_eq!(code(end - 3e-4, atten), 4094);
            // Each code has its voltages: none is missed, and none comes twice.
            for c in 0..4096 {
                let volts = millivolts(f64::from(c), atten) / 1000.0;
                assert_eq!(code(volts, atten), c, "at {volts} V, attenuation {atten}");
            }
        }
    }
}
