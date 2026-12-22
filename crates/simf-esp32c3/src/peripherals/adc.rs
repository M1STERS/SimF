//! SAR ADC1's one-time sampling by APB_SARADC (TRM v1.4 chapter 34, `0x6004_0000`).
//!
//! - **A conversion** starts when ONETIME_START rises with SARADC1_ONETIME_SAMPLE set
//!   (§34.2.3.3; whether START acts on its edge the TRM does not say: an assumption),
//!   on ONETIME_CHANNEL (0–4: GPIO0–4, Table 34.2-1) at ONETIME_ATTEN. It takes 25
//!   SAR_CLK cycles (§34.2.3.4); SAR_CLK is ADC_CTRL_CLK (APB_CLK, or with CLK_SEL 1
//!   the PLL's 240 MHz) divided by CLKM_DIV_NUM + CLKM_DIV_B/CLKM_DIV_A, then by
//!   SAR_CLK_DIV. The input is sampled at the conversion's end, when ADC1_DONE comes
//!   (the TRM gives no sampling instant: an assumption). A new START restarts it.
//! - **The code** is Vdata · k · 4095 / 1100 mV rounded, clipped to 0–4095 (§34.2.3.2,
//!   with k exactly 100, 75, 50 and 25 % for ATTEN 0–3: decision Q2 of 10e), in
//!   1_DATA_STATUS[11:0] (the field is [16:0]; esp-hal reads 12 bits: E1). No noise,
//!   DNL or INL. The voltage is the pad's against the chip's GND.
//! - **Calibration**: the analog register esp-hal reaches through the ROM's
//!   `rom_i2c_writeReg` (block 0x69, I2C_SAR_REG7) connects the ADC to ground with
//!   ENCAL_GND (bit 5): a conversion then reads 0 V (decision Q3); with ENCAL_REF
//!   (bit 4), the 1100 mV reference "by design". Their names come from esp-hal and
//!   ESP-IDF, not from the TRM. The other analog writes (DREF, INITIAL_CODE) have no
//!   effect: SimF's ADC has no offset to correct.
//! - A channel with no pad (5–15) reads 0 V, warned of. ADC2 is warned of and converts
//!   nothing: the TRM says its controller "does not work properly". The scanning
//!   modes (the timer trigger, DMA), the filters and the thresholds are not modeled:
//!   enabling one is warned of. The power and clock-gate bits are stored only.

use std::fmt;
use std::sync::Arc;

use simf_mcu::Ticks;

pub(crate) const BASE: u32 = 0x6004_0000;
/// The interrupt matrix's source (APB_ADC_INTR).
pub(crate) const SOURCE: u32 = 43;
/// The analog nodes a circuit gives: GPIO0–4, then the chip's GND.
pub(crate) const ANALOG: usize = 6;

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

const ADC1_DONE: u32 = 1 << 31;
const ADC1: u32 = 1 << 31;
const ADC2: u32 = 1 << 30;
const START: u32 = 1 << 29;
/// I2C_SAR_REG7's calibration switches (esp-hal's `regi2c` for the C3).
pub(crate) const CAL_REGISTER: (u8, u8, u8) = (0x69, 0, 7);
const ENCAL_GND: u8 = 1 << 5;
const ENCAL_REF: u8 = 1 << 4;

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
    /// Alone: GPIO0–4's voltages at a tick.
    Source(Arc<dyn Fn(Ticks) -> [f64; 5] + Send + Sync>),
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

#[derive(Debug, Clone, Copy, PartialEq)]
struct Conversion {
    done: Ticks,
    channel: usize,
    atten: usize,
    /// The input's voltage, once known.
    volts: Option<f64>,
}

#[derive(Debug, Clone)]
pub(crate) struct Adc {
    regs: [u32; WORDS],
    date: u32,
    raw: u32,
    data1: u32,
    conversion: Option<Conversion>,
    pub(crate) inputs: Inputs,
    apb: Ticks,
}

/// The code of `volts` at attenuation `atten`.
fn code(volts: f64, atten: usize) -> u32 {
    const K: [f64; 4] = [1.0, 0.75, 0.5, 0.25];
    (volts * K[atten] * 4095.0 / 1.1).round().clamp(0.0, 4095.0) as u32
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
            data1: 0,
            conversion: None,
            inputs,
            apb,
        }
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
            INT_CLR | SAR1_STATUS | SAR2_STATUS | DATA2 => 0,
            DATA1 => self.data1,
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
            ONETIME if rose(START) => {
                if value & ADC1 != 0 {
                    if value & ADC2 != 0 {
                        warnings.push(
                            "the program started a one-time conversion with both \
                             SARADC1_ONETIME_SAMPLE and SARADC2_ONETIME_SAMPLE set: SimF \
                             converts on ADC1 only"
                                .to_string(),
                        );
                    }
                    let channel = (value >> 25 & 0xF) as usize;
                    let atten = (value >> 23 & 3) as usize;
                    let done = now + self.length();
                    let volts = if cal & ENCAL_GND != 0 {
                        Some(0.0)
                    } else if cal & ENCAL_REF != 0 {
                        Some(1.1)
                    } else if channel > 4 {
                        warnings.push(format!(
                            "the program converted ADC1 channel {channel}, which has no pad \
                             (Table 34.2-1: channels 0-4 are GPIO0-4): SimF reads 0 V"
                        ));
                        Some(0.0)
                    } else {
                        match &self.inputs {
                            Inputs::Zero => Some(0.0),
                            Inputs::Source(f) => Some(f(done)[channel]),
                            Inputs::Circuit => None,
                        }
                    };
                    self.conversion = Some(Conversion {
                        done,
                        channel,
                        atten,
                        volts,
                    });
                } else if value & ADC2 != 0 {
                    warnings.push(
                        "the program started a one-time conversion on ADC2, whose \
                         controller the TRM says does not work properly (§34.2): SimF \
                         converts nothing and ADC2_DONE never comes"
                            .to_string(),
                    );
                }
            }
            CTRL2 if rose(1 << 24) => warnings.push(unmodeled("the timer-triggered scan")),
            CTRL2 if rose(1 << 9) => warnings.push(unmodeled("SAR1_INV, the data inversion")),
            FILTER_CTRL0 if rose(1 << 31) => warnings.push(unmodeled("the ADC1 filter")),
            THRES_CTRL if rose(1 << 31) || rose(1 << 30) => {
                warnings.push(unmodeled("the threshold monitors"));
            }
            DMA_CONF if rose(1 << 31) => warnings.push(unmodeled("the DMA scan")),
            _ => {}
        }
        warnings
    }

    /// The instant whose voltages a conversion needs from the circuit, if any.
    pub(crate) fn sample_needed(&self) -> Option<Ticks> {
        self.conversion
            .filter(|c| c.volts.is_none())
            .map(|c| c.done)
    }

    /// The circuit's voltages at `at` ([`ANALOG`] nodes), for the sample asked for.
    pub(crate) fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        if let Some(c) = &mut self.conversion
            && c.volts.is_none()
            && c.done == at
            && volts.len() >= ANALOG
        {
            c.volts = Some(volts[c.channel] - volts[ANALOG - 1]);
        }
    }

    /// The conversion's end, once its voltage is known.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.conversion
            .filter(|c| c.volts.is_some())
            .map(|c| c.done)
    }

    pub(crate) fn fire(&mut self, at: Ticks) {
        if let Some(c) = self.conversion
            && c.done == at
            && let Some(volts) = c.volts
        {
            self.raw |= ADC1_DONE;
            self.data1 = code(volts, c.atten);
            self.conversion = None;
        }
    }
}

fn unmodeled(what: &str) -> String {
    format!(
        "the program enabled the SAR ADC's {what}, which SimF does not model: only \
         one-time conversions on ADC1 are"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_and_clip() {
        assert_eq!(code(0.0, 0), 0);
        assert_eq!(code(1.1, 0), 4095);
        assert_eq!(code(2.0, 0), 4095);
        assert_eq!(code(-0.5, 3), 0);
        assert_eq!(code(4.4, 3), 4095);
        assert_eq!(code(1.1, 3), 1024);
        assert_eq!(code(0.5, 0), 1861);
    }
}
