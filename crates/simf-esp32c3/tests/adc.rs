//! SAR ADC1's one-time sampling by APB_SARADC (TRM v1.4 chapter 34): the code of a
//! GPIO0–4 voltage at each attenuation, Vdata = 1100 mV / k · code / 4095 with k
//! exactly 100, 75, 50 and 25 % (Q2), rounded and clipped to 12 bits; ADC1_DONE 25
//! SAR_CLK cycles after ONETIME_START, the input sampled then (an assumption); the
//! calibration switches ENCAL_GND (0 V, Q3) and ENCAL_REF (1100 mV) of the analog
//! register esp-hal reaches through `rom_i2c_writeReg`; ADC2 and the unmodeled modes
//! warned of; source 43; and in a circuit the sample's instant asked of the scheduler.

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

/// The attenuations' k (Q2).
const K: [f64; 4] = [1.0, 0.75, 0.5, 0.25];

fn code(volts: f64, atten: usize) -> u32 {
    (volts * K[atten] * 4095.0 / 1.1).round().clamp(0.0, 4095.0) as u32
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

/// [`run`] alone, GPIO0–4 at `volts` throughout.
fn alone(parts: &[Part], volts: [f64; 5]) -> Run {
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
    let r = alone(&parts, [0.0; 5]);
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
fn a_conversion_gives_the_trm_formulas_code_at_each_attenuation() {
    for atten in 0..4 {
        for v in [0.0, 0.05, 0.5, 0.9, 1.05, 2.0, 3.3] {
            let r = alone(&convert(2, atten), [0.0, 0.0, v, 0.0, 0.0]);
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
        let mut volts = [-0.2; 5];
        volts[ch as usize] = 0.3 + 0.1 * f64::from(ch);
        let r = alone(&convert(ch, 0), volts);
        assert_eq!(r.reads[1].1, code(volts[ch as usize], 0), "channel {ch}");
    }
    let r = alone(&convert(1, 0), [0.0, -0.2, 0.0, 0.0, 0.0]);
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
    let r = alone(&parts, [0.4; 5]);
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
    let r = alone(&parts, [0.4; 5]);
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
                [v; 5]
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
    let r = alone(&parts, [0.4; 5]);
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
            let mut r = alone(&parts, [1.0; 5]);
            assert_eq!(r.reads[1].1, code(volts, atten as usize), "bit {bit:#x}");
            assert!(warnings(&mut r.chip).is_empty());
        }
    }
    // Cleared again, a GPIO reads its voltage.
    let mut parts = vec![Part::Analog(0x69, 0, 7, 0x20), Part::Analog(0x69, 0, 7, 0)];
    parts.extend(convert(1, 0));
    let r = alone(&parts, [0.7; 5]);
    assert_eq!(r.reads[1].1, code(0.7, 0));
}

#[test]
fn a_channel_with_no_pad_reads_0_v_and_is_warned_of() {
    let mut r = alone(&convert(9, 0), [1.0; 5]);
    assert_eq!(r.reads[1].1, 0);
    let w = warnings(&mut r.chip);
    assert!(w.iter().any(|w| w.contains("channel 9")), "{w:?}");
}

#[test]
fn adc2_is_warned_of_and_never_done() {
    let parts = [
        Part::Write(ONETIME, onetime(ADC2, 0, 0)),
        Part::Write(ONETIME, onetime(ADC2, 0, 0) | START),
        Part::Nop(450),
        Part::Read(INT_RAW),
    ];
    let mut r = alone(&parts, [1.0; 5]);
    assert_eq!(r.reads[0].1, 0);
    let w = warnings(&mut r.chip);
    assert!(
        w.iter()
            .any(|w| w.contains("ADC2") && w.contains("does not work")),
        "{w:?}"
    );
}

#[test]
fn the_modes_simf_does_not_model_are_warned_of() {
    let parts = [
        Part::Write(CTRL2, 0xa1fe | 1 << 24),
        Part::Write(FILTER_CTRL0, 0x0374_0000 | 1 << 31),
        Part::Write(ADC + 0x3C, 1 << 31),
        Part::Write(DMA_CONF, 0xff | 1 << 31),
    ];
    let mut r = alone(&parts, [0.0; 5]);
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
            // GPIO0–4, then the chip's ground, which the voltages are taken from.
            c.set_sample(s, &[0.0, 0.0, 1.3, 0.0, 0.0, 0.1]);
        },
    );
    let start = r.stores[1];
    assert_eq!(asked, [start + CONVERSION]);
    assert_eq!(r.reads[1].1, code(1.2, 1));
}
