//! SAR ADC1's one-time sampling by APB_SARADC (TRM v1.4 chapter 34): the code of a
//! GPIO0–4 voltage at each attenuation, the one Espressif's calibration (ESP-IDF v5.5.5,
//! `components/esp_adc/adc_cali_curve_fitting.c`) gives the voltage back for; ADC1_DONE 25
//! SAR_CLK cycles after ONETIME_START, the input sampled then (an assumption); the
//! calibration switches ENCAL_GND (0 V, Q3) and ENCAL_REF (1100 mV) of the analog
//! register esp-hal reaches through `rom_i2c_writeReg`; ADC2 the same on GPIO5, warned
//! of once; both selected; SYSTEM's reset bit; the unmodeled modes warned of; source 43;
//! and in a circuit the sample's instant asked of the scheduler.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, rom_functions};
use simf_mcu::{Mcu, Ticks};

const ADC: u32 = 0x6004_0000;
const CTRL: u32 = ADC;
const CTRL2: u32 = ADC + 0x04;
const FSM_WAIT: u32 = ADC + 0x0C;
const ONETIME: u32 = ADC + 0x20;
const ARB_CTRL: u32 = ADC + 0x24;
const FILTER_CTRL0: u32 = ADC + 0x28;
const DATA1: u32 = ADC + 0x2C;
const DATA2: u32 = ADC + 0x30;
const THRES0: u32 = ADC + 0x34;
const INT_ENA: u32 = ADC + 0x40;
const INT_RAW: u32 = ADC + 0x44;
const INT_ST: u32 = ADC + 0x48;
const INT_CLR: u32 = ADC + 0x4C;
const DMA_CONF: u32 = ADC + 0x50;
const CLKM_CONF: u32 = ADC + 0x54;
const TSENS_CTRL: u32 = ADC + 0x58;
const TSENS_CTRL2: u32 = ADC + 0x5C;
const CALI: u32 = ADC + 0x60;
const DATE: u32 = ADC + 0x3FC;

const ADC1_DONE: u32 = 1 << 31;
const ADC2_DONE: u32 = 1 << 30;
const ADC1: u32 = 1 << 31;
const ADC2: u32 = 1 << 30;
const START: u32 = 1 << 29;
const fn onetime(adc: u32, channel: u32, atten: u32) -> u32 {
    adc | channel << 25 | atten << 23
}

const INTR_STATUS_1: u32 = 0x600C_20FC;
const ADC_SOURCE: u32 = 43;

/// From reset (Bare): APB at 20 MHz, 24 ticks; ADC_CTRL_CLK = APB / CLKM_DIV_NUM (4),
/// SAR_CLK = that / SAR_CLK_DIV (4): 384 ticks; a conversion of 25 is 9600 ticks.
const CONVERSION: Ticks = 25 * 4 * 4 * 24;

/// `curve_fitting_coefficients.c`: the coefficients, what each is divided by, and the signs.
type Fitting = &'static [(u64, u64, i64)];
const E16: u64 = 10_000_000_000_000_000;
const FITTING: [Fitting; 4] = [
    &[
        (225_966_470_500_043, E16 / 10, -1),
        (7_265_418_501_948, E16, -1),
        (109_410_402_681, E16, 1),
    ],
    &[
        (4_229_623_392_600_516, E16, 1),
        (731_527_490_903, E16, -1),
        (88_166_562_521, E16, 1),
    ],
    &[
        (1_017_859_239_236_435, E16 / 10, -1),
        (97_159_265_299_153, E16, -1),
        (149_794_028_038, E16, 1),
    ],
    &[
        (14_912_262_772_850_453, E16, -1),
        (228_549_975_564_099, E16, -1),
        (356_391_935_717, E16, 1),
        (179_964_582, E16, -1),
        (42_046, E16, 1),
    ],
];

/// The straight line of a chip whose calibration fields are 0: code 2000 at 400, 550, 750
/// and 1370 mV (`esp_efuse_rtc_calib.c`), in millivolts.
fn line(code: u32, atten: usize) -> f64 {
    f64::from(code) * [400.0, 550.0, 750.0, 1370.0][atten] / 2000.0
}

/// What `adc_cali_raw_to_voltage` gives for `code`, with its integers: millivolts.
fn idf_millivolts(code: u32, atten: usize) -> i64 {
    let gain = 65536 * [400, 550, 750, 1370][atten] / 2000;
    let v = u64::from(code) * gain / 65536;
    if v == 0 {
        return 0;
    }
    let mut power = 1;
    let mut error = 0;
    for &(coefficient, scale, sign) in FITTING[atten] {
        error += (power * coefficient / scale) as i64 * sign;
        power *= v;
    }
    v as i64 - error
}

/// The code whose voltage, by the same polynomial without its rounding, is nearest.
fn code(volts: f64, atten: usize) -> u32 {
    let away = |c: u32| {
        let v = line(c, atten);
        let error: f64 = FITTING[atten]
            .iter()
            .enumerate()
            .map(|(n, &(k, scale, sign))| k as f64 / scale as f64 * sign as f64 * v.powi(n as i32))
            .sum();
        // (Espressif corrects nothing under 1 mV.)
        let given = if v < 1.0 {
            v * (1.0 - error)
        } else {
            v - error
        };
        (given - volts * 1000.0).abs()
    };
    (0..4096)
        .min_by(|&a, &b| away(a).total_cmp(&away(b)))
        .unwrap()
}

/// A part of a program of [`run`].
#[derive(Debug, Clone, Copy)]
enum Part {
    Write(u32, u32),
    Read(u32),
    Nop(u32),
    /// `rom_i2c_writeReg(block, host, register, value)`.
    Analog(u32, u32, u32, u32),
}

struct Run {
    chip: Esp32c3,
    reads: Vec<(Ticks, u32)>,
    stores: Vec<Ticks>,
}

/// Runs `parts` on a bare chip prepared by `setup`, through [`Mcu::run`] (which stops
/// at a sample a circuit must give, and then `feed` gives it), then spins.
fn run(
    parts: &[Part],
    setup: impl FnOnce(&mut Esp32c3),
    mut feed: impl FnMut(&mut Esp32c3, Ticks),
) -> Run {
    let write_reg = rom_functions()
        .iter()
        .find(|(n, _)| *n == "rom_i2c_writeReg")
        .unwrap()
        .1;
    let mut code = Vec::new();
    let mut loads = Vec::new();
    let mut stores = Vec::new();
    for &part in parts {
        match part {
            Part::Write(a, v) => {
                code.extend(li(5, a));
                code.extend(li(6, v));
                stores.push(CODE + 4 * code.len() as u32);
                code.push(asm::sw(6, 5, 0));
            }
            Part::Read(a) => {
                code.extend(li(5, a));
                loads.push(CODE + 4 * code.len() as u32);
                code.push(asm::lw(7, 5, 0));
            }
            Part::Nop(n) => code.extend((0..n).map(|_| asm::addi(0, 0, 0))),
            Part::Analog(block, host, reg, value) => {
                code.extend(li(10, block));
                code.extend(li(11, host));
                code.extend(li(12, reg));
                code.extend(li(13, value));
                code.extend(li(5, write_reg));
                code.push(asm::jalr(1, 5, 0));
            }
        }
    }
    let end = CODE + 4 * code.len() as u32;
    code.push(asm::jal(0, 0));
    let mut chip = chip(&code, Boot::Bare);
    setup(&mut chip);
    let (mut reads, mut times) = (Vec::new(), Vec::new());
    while chip.hart().pc() != end {
        if let Some(s) = chip.sample_needed()
            && chip.now() >= s
        {
            feed(&mut chip, s);
            assert_ne!(chip.sample_needed(), Some(s), "the sample was not taken");
        }
        let pc = chip.hart().pc();
        let t = chip.now();
        step(&mut chip);
        if loads.contains(&pc) {
            reads.push((t, chip.hart().x(7)));
        }
        if stores.contains(&pc) {
            times.push(t);
        }
    }
    Run {
        chip,
        reads,
        stores: times,
    }
}

/// [`run`] alone, GPIO0–5 at `volts` throughout.
fn alone(parts: &[Part], volts: [f64; 6]) -> Run {
    run(
        parts,
        |c| c.set_analog_source(move |_| volts),
        |_, _| panic!("alone, no sample is asked for"),
    )
}

/// A one-time conversion of ADC1's `channel` at `atten`, waited for long enough, then
/// INT_RAW and the data read.
fn convert(channel: u32, atten: u32) -> Vec<Part> {
    vec![
        Part::Write(ONETIME, onetime(ADC1, channel, atten)),
        Part::Write(ONETIME, onetime(ADC1, channel, atten) | START),
        Part::Nop(450),
        Part::Read(INT_RAW),
        Part::Read(DATA1),
    ]
}

#[test]
fn the_registers_reset_as_the_trm_says() {
    let regs = [
        CTRL,
        CTRL2,
        FSM_WAIT,
        ONETIME,
        ARB_CTRL,
        FILTER_CTRL0,
        DATA1,
        DATA2,
        THRES0,
        INT_ENA,
        INT_RAW,
        INT_ST,
        DMA_CONF,
        CLKM_CONF,
        TSENS_CTRL,
        TSENS_CTRL2,
        CALI,
        DATE,
    ];
    let parts: Vec<Part> = regs.iter().map(|&r| Part::Read(r)).collect();
    let r = alone(&parts, [0.0; 6]);
    let values: Vec<u32> = r.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        values,
        [
            0x4003_8240,
            0xa1fe,
            0x00ff_0808,
            0x1a00_0000,
            0x900,
            0x0374_0000,
            0,
            0,
            0x0003_ffed,
            0,
            0,
            0,
            0xff,
            4,
            0x0001_8000,
            0x4002,
            0x8000,
            0x0200_7171
        ]
    );
}

#[test]
fn espressifs_calibration_gives_the_voltage_back() {
    // The datasheet's effective ranges (v2.5, Table 5-6); its integers lose up to 1 mV a
    // term, and a code is up to 0.7 mV wide.
    for (atten, end) in [(0, 0.75), (1, 1.05), (2, 1.3), (3, 2.5)] {
        for k in 0..=5 {
            let v = end * f64::from(k) / 5.0;
            let r = alone(&convert(2, atten), [0.0, 0.0, v, 0.0, 0.0, 0.0]);
            let given = idf_millivolts(r.reads[1].1, atten as usize) as f64;
            let most = [2.0, 2.0, 2.0, 4.0][atten as usize];
            assert!(
                (given - v * 1000.0).abs() <= most,
                "{v} V at {atten}: {given} mV"
            );
        }
    }
}

#[test]
fn the_chips_fuses_say_it_was_calibrated() {
    // RD_SYS_PART1_DATA4, whose bits 1:0 are BLK_VERSION_MAJOR (block 2's bits 128-129).
    let r = alone(&[Part::Read(0x6000_886C)], [0.0; 6]);
    assert_eq!(r.reads[0].1, 1);
}

#[test]
fn a_conversion_gives_the_calibrations_code_at_each_attenuation() {
    for atten in 0..4 {
        for v in [0.0, 0.05, 0.5, 0.9, 1.05, 2.0, 3.3] {
            let r = alone(&convert(2, atten), [0.0, 0.0, v, 0.0, 0.0, 0.0]);
            assert_eq!(r.reads[0].1 & ADC1_DONE, ADC1_DONE);
            assert_eq!(
                r.reads[1].1,
                code(v, atten as usize),
                "{v} V at attenuation {atten}"
            );
        }
    }
    // Each channel is its own GPIO; below 0 V reads 0.
    for ch in 0..5u32 {
        let mut volts = [-0.2; 6];
        volts[ch as usize] = 0.3 + 0.1 * f64::from(ch);
        let r = alone(&convert(ch, 0), volts);
        assert_eq!(r.reads[1].1, code(volts[ch as usize], 0), "channel {ch}");
    }
    let r = alone(&convert(1, 0), [0.0, -0.2, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(r.reads[1].1, 0);
}

#[test]
fn adc1_done_comes_25_sar_clk_cycles_after_start() {
    let mut parts = vec![
        Part::Write(ONETIME, onetime(ADC1, 0, 0)),
        Part::Write(ONETIME, onetime(ADC1, 0, 0) | START),
    ];
    for _ in 0..12 {
        parts.push(Part::Read(INT_RAW));
        parts.push(Part::Nop(40));
    }
    let r = alone(&parts, [0.4; 6]);
    let start = r.stores[1];
    for &(t, v) in &r.reads {
        assert_eq!(
            v & ADC1_DONE != 0,
            t >= start + CONVERSION,
            "read at {}",
            t - start
        );
    }
    assert!(r.reads.iter().any(|&(t, _)| t < start + CONVERSION));
    assert!(r.reads.iter().any(|&(t, _)| t >= start + CONVERSION));

    // CLKM_DIV_NUM 2 + B/A = 1/2, SAR_CLK_DIV 2: 24 · 2.5 · 2 = 120 ticks a SAR_CLK.
    let clkm = 2 | 1 << 8 | 2 << 14;
    let ctrl = 0x4003_8240 & !(0xFF << 7) | 2 << 7;
    let mut parts = vec![
        Part::Write(CLKM_CONF, clkm),
        Part::Write(CTRL, ctrl),
        Part::Write(ONETIME, onetime(ADC1, 0, 0)),
        Part::Write(ONETIME, onetime(ADC1, 0, 0) | START),
    ];
    for _ in 0..8 {
        parts.push(Part::Read(INT_RAW));
        parts.push(Part::Nop(5));
    }
    let r = alone(&parts, [0.4; 6]);
    let start = r.stores[3];
    for &(t, v) in &r.reads {
        assert_eq!(
            v & ADC1_DONE != 0,
            t >= start + 3000,
            "read at {}",
            t - start
        );
    }
}

#[test]
fn the_input_is_sampled_when_the_conversion_ends() {
    // The source steps from 0.2 V to 0.6 V halfway through the conversion.
    let parts = convert(3, 0);
    let r = run(
        &parts,
        |c| {
            c.set_analog_source(|t| {
                let v = if t < 7_000 { 0.2 } else { 0.6 };
                [v; 6]
            })
        },
        |_, _| panic!("alone"),
    );
    let start = r.stores[1];
    assert!(start < 7_000 && start + CONVERSION > 7_000, "start {start}");
    assert_eq!(r.reads[1].1, code(0.6, 0));
}

#[test]
fn done_clears_with_int_clr_and_drives_source_43_when_enabled() {
    let mut parts = vec![Part::Write(INT_ENA, ADC1_DONE)];
    parts.extend(convert(0, 0));
    parts.extend([
        Part::Read(INT_ST),
        Part::Read(INTR_STATUS_1),
        Part::Write(INT_CLR, ADC1_DONE),
        Part::Read(INT_RAW),
        Part::Read(INTR_STATUS_1),
    ]);
    let r = alone(&parts, [0.4; 6]);
    let v: Vec<u32> = r.reads.iter().map(|r| r.1).collect();
    assert_eq!(v[2], ADC1_DONE);
    assert_eq!(v[3] >> (ADC_SOURCE - 32) & 1, 1);
    assert_eq!(v[4], 0);
    assert_eq!(v[5] >> (ADC_SOURCE - 32) & 1, 0);
}

#[test]
fn encal_gnd_reads_0_v_and_encal_ref_1100_mv() {
    // esp-hal's calibration: channel 15 with I2C_SAR_REG7's ENCAL_GND (bit 5) or
    // ENCAL_REF (bit 4), block 0x69, host 0.
    for (bit, volts) in [(0x20, 0.0), (0x10, 1.1)] {
        for atten in 0..4 {
            let mut parts = vec![Part::Analog(0x69, 0, 7, bit)];
            parts.extend(convert(15, atten));
            let mut r = alone(&parts, [1.0; 6]);
            assert_eq!(r.reads[1].1, code(volts, atten as usize), "bit {bit:#x}");
            assert!(warnings(&mut r.chip).is_empty());
        }
    }
    // Cleared again, a GPIO reads its voltage.
    let mut parts = vec![Part::Analog(0x69, 0, 7, 0x20), Part::Analog(0x69, 0, 7, 0)];
    parts.extend(convert(1, 0));
    let r = alone(&parts, [0.7; 6]);
    assert_eq!(r.reads[1].1, code(0.7, 0));
}

#[test]
fn a_channel_with_no_pad_reads_0_v_and_is_warned_of() {
    let mut r = alone(&convert(9, 0), [1.0; 6]);
    assert_eq!(r.reads[1].1, 0);
    let w = warnings(&mut r.chip);
    assert!(w.iter().any(|w| w.contains("channel 9")), "{w:?}");
}

/// The same as [`convert`], on ADC2, whose data are read last.
fn convert2(channel: u32, atten: u32) -> Vec<Part> {
    vec![
        Part::Write(ONETIME, onetime(ADC2, channel, atten)),
        Part::Write(ONETIME, onetime(ADC2, channel, atten) | START),
        Part::Nop(450),
        Part::Read(INT_RAW),
        Part::Read(DATA2),
    ]
}

#[test]
fn adc2_converts_gpio5_at_each_attenuation() {
    for atten in 0..4 {
        for v in [0.05, 0.9, 2.0, 3.3] {
            let mut parts = convert2(0, atten);
            parts.push(Part::Read(DATA1));
            let r = alone(&parts, [1.0, 1.0, 1.0, 1.0, 1.0, v]);
            assert_eq!(r.reads[0].1, ADC2_DONE, "its own flag alone");
            assert_eq!(r.reads[1].1, code(v, atten as usize), "{v} V at {atten}");
            assert_eq!(r.reads[2].1, 0, "ADC1's data are its own");
        }
    }
}

#[test]
fn adc2_takes_25_sar_clk_cycles_too() {
    let mut parts = vec![
        Part::Write(ONETIME, onetime(ADC2, 0, 0)),
        Part::Write(ONETIME, onetime(ADC2, 0, 0) | START),
    ];
    for _ in 0..12 {
        parts.push(Part::Read(INT_RAW));
        parts.push(Part::Nop(40));
    }
    let r = alone(&parts, [0.4; 6]);
    let start = r.stores[1];
    for &(t, v) in &r.reads {
        assert_eq!(v == ADC2_DONE, t >= start + CONVERSION, "at {}", t - start);
    }
    assert!(r.reads.iter().any(|&(t, _)| t < start + CONVERSION));
    assert!(r.reads.iter().any(|&(t, _)| t >= start + CONVERSION));
}

#[test]
fn adc2s_use_is_warned_of_once() {
    let mut parts = convert2(0, 0);
    parts.extend(convert2(0, 1));
    parts.extend(convert2(0, 0));
    let mut r = alone(&parts, [1.0; 6]);
    let w = warnings(&mut r.chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("ADC2") && w[0].contains("does not work properly"));
    // ADC1 alone is not.
    let mut r = alone(&convert(0, 0), [1.0; 6]);
    assert!(warnings(&mut r.chip).is_empty());
}

#[test]
fn adc2_has_one_channel() {
    let mut r = alone(&convert2(1, 0), [1.0; 6]);
    assert_eq!(r.reads[0].1, ADC2_DONE);
    assert_eq!(r.reads[1].1, 0);
    let w = warnings(&mut r.chip);
    assert!(w.iter().any(|w| w.contains("ADC2 channel 1")), "{w:?}");
}

#[test]
fn the_two_adcs_in_turn_share_the_interrupt_and_keep_their_own_flags() {
    let volts = [0.0, 0.0, 0.0, 0.0, 0.3, 0.8];
    let mut parts = vec![Part::Write(INT_ENA, ADC2_DONE)];
    parts.extend(convert(4, 0)); // 0, 1
    parts.push(Part::Read(INTR_STATUS_1)); // 2: ADC1's is not enabled
    parts.push(Part::Write(INT_CLR, ADC1_DONE));
    parts.extend(convert2(0, 0)); // 3, 4
    parts.push(Part::Read(INT_ST)); // 5
    parts.push(Part::Read(INTR_STATUS_1)); // 6
    parts.push(Part::Read(DATA1)); // 7: kept
    parts.push(Part::Write(INT_CLR, ADC1_DONE));
    parts.push(Part::Read(INT_RAW)); // 8: the other's clear leaves it
    parts.push(Part::Write(INT_CLR, ADC2_DONE));
    parts.push(Part::Read(INTR_STATUS_1)); // 9
    let r = alone(&parts, volts);
    let v: Vec<u32> = r.reads.iter().map(|r| r.1).collect();
    let source = |v: u32| v >> (ADC_SOURCE - 32) & 1;
    assert_eq!((v[0], v[1], source(v[2])), (ADC1_DONE, code(0.3, 0), 0));
    assert_eq!((v[3], v[4]), (ADC2_DONE, code(0.8, 0)));
    assert_eq!((v[5], source(v[6])), (ADC2_DONE, 1));
    assert_eq!(v[7], code(0.3, 0));
    assert_eq!((v[8], source(v[9])), (ADC2_DONE, 0));
}

/// esp-hal sets an ADC's select bit and never clears the other's: a program that reads
/// both ADCs in turn has both set from ADC2's first reading.
#[test]
fn with_both_selected_both_convert_the_same_channel_number() {
    let parts = [
        Part::Write(ONETIME, onetime(ADC1 | ADC2, 0, 1)),
        Part::Write(ONETIME, onetime(ADC1 | ADC2, 0, 1) | START),
        Part::Nop(450),
        Part::Read(INT_RAW),
        Part::Read(DATA1),
        Part::Read(DATA2),
    ];
    let mut r = alone(&parts, [0.5, 0.0, 0.0, 0.0, 0.0, 0.9]);
    let v: Vec<u32> = r.reads.iter().map(|r| r.1).collect();
    assert_eq!(v, [ADC1_DONE | ADC2_DONE, code(0.5, 1), code(0.9, 1)]);
    let w = warnings(&mut r.chip);
    assert!(w.iter().any(|w| w.contains("both ADCs")), "{w:?}");
    // Channel 4 is GPIO4 on ADC1 and no pad on ADC2, which the same warning covers.
    let mut parts = parts;
    parts[0] = Part::Write(ONETIME, onetime(ADC1 | ADC2, 4, 1));
    parts[1] = Part::Write(ONETIME, onetime(ADC1 | ADC2, 4, 1) | START);
    let mut r = alone(&parts, [0.5, 0.0, 0.0, 0.0, 0.7, 0.9]);
    let v: Vec<u32> = r.reads.iter().map(|r| r.1).collect();
    assert_eq!(v, [ADC1_DONE | ADC2_DONE, code(0.7, 1), 0]);
    let w = warnings(&mut r.chip);
    assert!(!w.iter().any(|w| w.contains("no pad")), "{w:?}");
}

#[test]
fn each_adc_has_its_own_calibration_switches() {
    // Bits 7 and 6: ADC2 to ground and to the reference. ADC1's (5 and 4) leave it.
    for (bits, volts) in [(0x80, 0.0), (0x40, 1.1), (0x20, 0.7), (0x10, 0.7)] {
        let mut parts = vec![Part::Analog(0x69, 0, 7, bits)];
        parts.extend(convert2(0, 1));
        let r = alone(&parts, [0.3, 0.3, 0.3, 0.3, 0.3, 0.7]);
        assert_eq!(r.reads[1].1, code(volts, 1), "bits {bits:#x} on ADC2");
    }
    for bits in [0x80, 0x40] {
        let mut parts = vec![Part::Analog(0x69, 0, 7, bits)];
        parts.extend(convert(1, 1));
        let r = alone(&parts, [0.3; 6]);
        assert_eq!(r.reads[1].1, code(0.3, 1), "bits {bits:#x} on ADC1");
    }
}

#[test]
fn systems_reset_bit_resets_it_and_holds_it() {
    const PERIP_RST_EN0: u32 = 0x600C_0018;
    const SARADC_RST: u32 = 1 << 28;
    let mut parts = convert(0, 0); // 0, 1
    parts.extend([
        Part::Write(ONETIME, onetime(ADC1, 0, 0)),
        Part::Write(ONETIME, onetime(ADC1, 0, 0) | START),
        Part::Write(PERIP_RST_EN0, SARADC_RST), // a conversion under way
        Part::Write(INT_ENA, ADC1_DONE),        // held: not written
        Part::Read(INT_ENA),                    // 2
        Part::Read(DATA1),                      // 3
        Part::Write(PERIP_RST_EN0, 0),
        Part::Read(ONETIME), // 4
        Part::Nop(450),
        Part::Read(INT_RAW), // 5: the conversion was dropped
    ]);
    parts.extend(convert(0, 0)); // 6, 7: and the pads are still read
    let r = alone(&parts, [0.4; 6]);
    let v: Vec<u32> = r.reads.iter().map(|r| r.1).collect();
    assert_eq!(v[1], code(0.4, 0));
    assert_eq!(v[2..6], [0, 0, 0x1a00_0000, 0]);
    assert_eq!(v[6..], [ADC1_DONE, code(0.4, 0)]);
}

#[test]
fn the_modes_simf_does_not_model_are_warned_of() {
    let parts = [
        Part::Write(CTRL2, 0xa1fe | 1 << 24),
        Part::Write(FILTER_CTRL0, 0x0374_0000 | 1 << 31),
        Part::Write(ADC + 0x3C, 1 << 31),
        Part::Write(DMA_CONF, 0xff | 1 << 31),
    ];
    let mut r = alone(&parts, [0.0; 6]);
    let w = warnings(&mut r.chip).join("\n");
    for what in ["timer", "filter", "threshold", "DMA"] {
        assert!(w.contains(what), "{what}: {w}");
    }
}

#[test]
fn in_a_circuit_the_chip_waits_at_the_sample_for_its_voltages() {
    let parts = convert(2, 1);
    let mut asked = Vec::new();
    let r = run(
        &parts,
        |c| c.sample_from_circuit(),
        |c, s| {
            asked.push(s);
            assert_eq!(c.next_step(), Some(s), "its next step is the sample");
            let before = c.now();
            c.run(s + 1_000_000).unwrap();
            assert_eq!(c.now(), before, "it runs nothing before the sample");
            // GPIO0–5, then the chip's ground, which the voltages are taken from.
            c.set_sample(s, &[0.0, 0.0, 1.3, 0.0, 0.0, 0.0, 0.1]);
        },
    );
    let start = r.stores[1];
    assert_eq!(asked, [start + CONVERSION]);
    assert_eq!(r.reads[1].1, code(1.2, 1));

    // ADC2's is GPIO5, the sixth, asked for in the same way.
    let r = run(
        &convert2(0, 1),
        |c| c.sample_from_circuit(),
        |c, s| c.set_sample(s, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.8, 0.1]),
    );
    assert_eq!(r.reads[1].1, code(0.7, 1));
}
