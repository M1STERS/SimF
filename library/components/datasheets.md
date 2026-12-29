# Datasheets of the 74HC parts

The 74HC component files in this folder use typical values (25 °C) from these datasheets,
typed in by hand. The PDFs are not kept in the repository: the links go to the current
revision, and the revision each file was written from is listed, so a later revision can
be compared.

TI's datasheets come first. Where TI's (a CD74HC datasheet from Harris) gives only
maximums at 2, 4.5 and 6 V, the part's values come from Nexperia's datasheet: the
74HC4002, 74HC4075, 74HC73, 74HC107 and 74HC4511. Nexperia's site refuses automated
downloads; those five were saved by hand. One value has no typical in either: the
74HC4511's VOH, taken from its guaranteed minimum.

## How a file uses a datasheet

| Datasheet value | Key in `[logic]` | How SimF uses it |
| --- | --- | --- |
| tpd, input 50 % to output 50 % (into CL = 50 pF) | `tpd` | The output starts its ramp `tpd − ramp/2` after the input crosses its threshold, so it crosses 50 % at `tpd`. |
| tt, output 10 % to 90 % | `tt` | The output ramps over its whole swing in `tt / 0.8`. |
| VOH at IOH, VOL at IOL | `rhigh`, `rlow` | `rhigh = (VCC − VOH) / IOH` and `rlow = VOL / IOL`, with the currents' sizes. |
| VIH min, VIL max | `threshold` | The inputs switch at half the supply, midway between VIL max and VIH min at 2, 4.5 and 6 V. |
| VT+, VT− (Schmitt triggers) | `threshold`, `hysteresis` | `threshold = (VT+ + VT−) / 2 / VCC` and `hysteresis = (VT+ − VT−) / VCC`, at each supply. |
| ten (tPZH, tPZL), into 1 kΩ and 50 pF | `ten` | The output turns on `ten` after the enable crosses its threshold, at the middle of its swing. |
| tdis (tPHZ, tPLZ), to 10 % of the supply, into 1 kΩ and 50 pF | `tdis` | The output lets go `tdis` after the enable crosses its threshold. |

Values at 2, 4.5 and 6 V are interpolated linearly with `table(V(vcc, gnd), ...)`; below
2 V and above 6 V they are those at 2 V and 6 V.

## Shipped parts

### 74HC00: quadruple 2-input NAND gates

[TI SN74HC00](https://www.ti.com/lit/ds/symlink/sn74hc00.pdf), SCLS181H (revised August
2021). File: `74hc00.toml`.

| Value | 2 V | 4.5 V | 6 V | Where |
| --- | --- | --- | --- | --- |
| tpd, typ | 45 ns | 9 ns | 8 ns | §6.7 Switching Characteristics |
| tt, typ | 38 ns | 8 ns | 6 ns | §6.7 |
| VOH, typ | 1.998 V at −20 µA | 4.3 V at −4 mA | 5.8 V at −5.2 mA | §6.5 Electrical Characteristics |
| VOL, typ | 0.002 V at 20 µA | 0.17 V at 4 mA | 0.15 V at 5.2 mA | §6.5 |
| VIH, min | 1.5 V | 3.15 V | 4.2 V | §6.3 Recommended Operating Conditions |
| VIL, max | 0.5 V | 1.35 V | 1.8 V | §6.3 |

What SimF derives from them:

| Derived | 2 V | 4.5 V | 6 V |
| --- | --- | --- | --- |
| `rhigh` | 100 Ω | 50 Ω | 38.5 Ω |
| `rlow` | 100 Ω | 42.5 Ω | 28.8 Ω |
| ramp (`tt / 0.8`) | 47.5 ns | 10 ns | 7.5 ns |
| ramp start (`tpd − ramp/2`) | 21.25 ns | 4 ns | 4.25 ns |
| input threshold | 1 V | 2.25 V | 3 V |

### 74HC74: dual D flip-flops with preset and clear

[TI SN74HC74](https://www.ti.com/lit/ds/symlink/sn74hc74.pdf), SCLS094F (revised June
2021). File: `74hc74.toml`.

| Value | 2 V | 4.5 V | 6 V | Where |
| --- | --- | --- | --- | --- |
| tpd CLK to Q or Q̅, typ | 70 ns | 20 ns | 15 ns | §6.9 Switching Characteristics - 74 |
| tpd PRE̅ or CLR̅ to Q or Q̅, typ | 70 ns | 20 ns | 15 ns | §6.9 |
| tt, typ | 28 ns | 8 ns | 6 ns | §6.9 |
| VOH, VOL, VIH, VIL | as the 74HC00's | | | §6.5, §6.3 |
| Function table | | | | §8.4, Table 8-1 |
| Test load CL | 50 pF | | | §7, Figure 7-1 |

What SimF derives from them: `rhigh` and `rlow` as the 74HC00's; ramp 35, 10 and 7.5 ns;
ramp start 52.5, 15 and 11.25 ns.

Not modeled: setup and hold times (§6.7), minimum pulse widths, fmax, input capacitance,
ICC and Cpd.

### The other gates (TI)

Each file's values, typical at 25 °C, from the table "Switching Characteristics - 74"
(or "- Commercial"). Their VOH and VOL are the 74HC00's (1.998, 4.3 and 5.8 V; 0.002,
0.17 and 0.15 V at 20 µA, 4 mA and 5.2 mA), and so are `rhigh` and `rlow`; their inputs
switch at half the supply.

| File | Datasheet | Revision | tpd at 2, 4.5, 6 V | tt at 2, 4.5, 6 V |
| --- | --- | --- | --- | --- |
| `74hc02.toml` | [SN74HC02](https://www.ti.com/lit/ds/symlink/sn74hc02.pdf) | SCLS076G (December 2020) | 45, 9, 8 ns | 38, 8, 6 ns |
| `74hc04.toml` | [SN74HC04](https://www.ti.com/lit/ds/symlink/sn74hc04.pdf) | SCLS078H (April 2021) | 45, 9, 8 ns | 38, 8, 6 ns |
| `74hc08.toml` | [SN74HC08](https://www.ti.com/lit/ds/symlink/sn74hc08.pdf) | SCLS081J (February 2025) | 50, 10, 8 ns | 38, 8, 6 ns |
| `74hc10.toml` | [SN74HC10](https://www.ti.com/lit/ds/symlink/sn74hc10.pdf) | SCLS083E (April 2021) | 35, 10, 9 ns | 23, 6, 5 ns |
| `74hc11.toml` | [SN74HC11](https://www.ti.com/lit/ds/symlink/sn74hc11.pdf) | SCLS084E (April 2021) | 35, 10, 8 ns | 25, 7, 5 ns |
| `74hc20.toml` | [SN74HC20](https://www.ti.com/lit/ds/symlink/sn74hc20.pdf) | SCLS086G (April 2021) | 45, 14, 11 ns | 27, 9, 7 ns |
| `74hc21.toml` | [SN74HC21](https://www.ti.com/lit/ds/symlink/sn74hc21.pdf) | SCLS087F (June 2021) | 44, 14, 11 ns | 29, 10, 8 ns |
| `74hc27.toml` | [SN74HC27](https://www.ti.com/lit/ds/symlink/sn74hc27.pdf) | SCLS088E (June 2021) | 35, 10, 9 ns | 27, 7, 6 ns |
| `74hc30.toml` | [CD74HC30](https://www.ti.com/lit/ds/symlink/cd74hc30.pdf) | SCHS121E (April 2021) | 45, 9, 8 ns | 38, 8, 6 ns |
| `74hc32.toml` | [SN74HC32](https://www.ti.com/lit/ds/symlink/sn74hc32.pdf) | SCLS200F (April 2021) | 50, 10, 8 ns | 38, 8, 6 ns |
| `74hc86.toml` | [SN74HC86](https://www.ti.com/lit/ds/symlink/sn74hc86.pdf) | SCLS100F (April 2021) | 40, 12, 10 ns | 28, 8, 6 ns |

Two datasheets disagree with themselves; the files take the commercial (74) table:

- SN74HC20: tpd 45, 14 and 11 ns in "Switching Characteristics - 74", 45, 9 and 8 ns in
  "- 54".
- SN74HC86: tt 28 ns at 2 V in "- 74", 38 ns in "- 54".

The CD74HC30, though from Harris, was reformatted by TI with typical values at 2, 4.5
and 6 V.

### 74HC14 and 74HC132: Schmitt triggers (TI)

| Value | 2 V | 4.5 V | 6 V | Where |
| --- | --- | --- | --- | --- |
| 74HC14 tpd, typ | 55 ns | 12 ns | 11 ns | Switching Characteristics - 74 |
| 74HC132 tpd, typ | 60 ns | 18 ns | 14 ns | Switching Characteristics - Commercial |
| 74HC14 tt, typ | 38 ns | 8 ns | 6 ns | |
| 74HC132 tt, typ | 28 ns | 8 ns | 6 ns | |
| VT+, typ | 1.2 V | 2.5 V | 3.3 V | Electrical Characteristics |
| VT−, typ | 0.6 V | 1.6 V | 2.0 V | |
| ΔVT (hysteresis), typ | 0.6 V | 0.9 V | 1.3 V | |
| VOH, VOL | as the 74HC00's | | | |

[SN74HC14](https://www.ti.com/lit/ds/symlink/sn74hc14.pdf), SCLS085L (February 2025);
[SN74HC132](https://www.ti.com/lit/ds/symlink/sn74hc132.pdf), SCLS034H (January 2021).
The SN74HC132 prints VT+ at 4.5 V as ".5"; its ΔVT (0.9 V) and VT− (1.6 V) give 2.5 V,
the SN74HC14's value.

What SimF derives from them:

| Derived | 2 V | 4.5 V | 6 V |
| --- | --- | --- | --- |
| `threshold` | 0.45 | 0.4556 | 0.4417 |
| `hysteresis` | 0.3 | 0.2 | 0.2167 |

### 74HC125, 74HC126 and 74HC244: tri-state buffers (TI)

[SN74HC125](https://www.ti.com/lit/ds/symlink/sn74hc125.pdf), SCLS104F (April 2021);
[SN74HC126](https://www.ti.com/lit/ds/symlink/sn74hc126.pdf), SCLS103F (April 2021);
[SN74HC244](https://www.ti.com/lit/ds/symlink/sn74hc244.pdf), SCLS130I (February 2026).
Into CL = 50 pF, and RL = 1 kΩ for ten and tdis (the SN74HC244's Table 6-1; the
SN74HC125 and SN74HC126 show the same circuit).

| Value | 2 V | 4.5 V | 6 V |
| --- | --- | --- | --- |
| 125, 126: tpd, typ | 47 ns | 14 ns | 11 ns |
| 125, 126: ten, typ | 57 ns | 16 ns | 12 ns |
| 125, 126: tdis, typ | 35 ns | 17 ns | 15 ns |
| 244: tpd, typ | 40 ns | 13 ns | 11 ns |
| 244: ten, typ | 75 ns | 15 ns | 13 ns |
| 244: tdis, typ | 75 ns | 15 ns | 13 ns |
| tt, typ | 28 ns | 8 ns | 6 ns |
| VOH, typ | 1.998 V at −20 µA | 4.3 V at −6 mA | 5.8 V at −7.8 mA |
| VOL, typ | 0.002 V at 20 µA | 0.17 V at 6 mA | 0.15 V at 7.8 mA |

What SimF derives: `rhigh` 100, 33.3 and 25.6 Ω; `rlow` 100, 28.3 and 19.2 Ω.

### 74HC4002 and 74HC4075 (Nexperia)

[74HC4002](https://www.nexperia.com/product/74HC4002D), Rev. 8 (19 March 2024);
[74HC4075; 74HCT4075](https://www.nexperia.com/product/74HC4075D), Rev. 6 (21 March
2024). TI's [CD74HC4002](https://www.ti.com/lit/ds/symlink/cd74hc4002.pdf) (SCHS197F)
and [CD74HC4075](https://www.ti.com/lit/ds/symlink/cd74hc4075.pdf) (SCHS210H) give only
maximums.

| Value | 2 V | 4.5 V | 6 V | Where |
| --- | --- | --- | --- | --- |
| 4002 tpd, typ | 30 ns | 11 ns | 9 ns | Table 7, Dynamic characteristics |
| 4075 tpd, typ | 28 ns | 10 ns | 8 ns | |
| tt, typ | 19 ns | 7 ns | 6 ns | |
| VOH, typ | 2.0 V at −20 µA | 4.32 V at −4 mA | 5.81 V at −5.2 mA | Table 6, Static characteristics |
| VOL, typ | 0 V at 20 µA | 0.15 V at 4 mA | 0.16 V at 5.2 mA | |

Nexperia rounds VOH and VOL at 2 V and 20 µA to 2.0 V and 0 V, which give no output
resistance; the files take TI's 1.998 V and 0.002 V there (100 Ω). What SimF derives:
`rhigh` 100, 45 and 36.5 Ω; `rlow` 100, 37.5 and 30.8 Ω.

### 74HC73, 74HC107 and 74HC112: JK flip-flops

[74HC73](https://www.nexperia.com/product/74HC73D) (Nexperia), Rev. 8 (26 March 2024);
[74HC107; 74HCT107](https://www.nexperia.com/product/74HC107D) (Nexperia), Rev. 7
(20 February 2024); [SN74HC112](https://www.ti.com/lit/ds/symlink/sn74hc112.pdf) (TI),
SCLS099I (September 2024). TI's
[CD74HC73](https://www.ti.com/lit/ds/symlink/cd74hc73.pdf) (SCHS134G) and
[CD74HC107](https://www.ti.com/lit/ds/symlink/cd74hc107.pdf) (SCHS139D) give only
maximums.

| Value | 2 V | 4.5 V | 6 V |
| --- | --- | --- | --- |
| 73: CP̅ to Q or Q̅, typ | 52 ns | 19 ns | 15 ns |
| 73: R̅ to Q or Q̅, typ | 50 ns | 18 ns | 14 ns |
| 107: CP̅ or R̅ to Q or Q̅, typ | 52 ns | 19 ns | 15 ns |
| 73, 107: tt, typ | 19 ns | 7 ns | 6 ns |
| 112: CLK to Q or Q̅, typ | 56 ns | 16 ns | 13 ns |
| 112: PRE̅ or CLR̅ to Q or Q̅, typ | 54 ns | 16 ns | 13 ns |
| 112: tt, typ | 29 ns | 9 ns | 8 ns |

VOH and VOL: the 73's and 107's as the 74HC4002's (Nexperia's, TI's at 2 V); the 112's
as the 74HC00's. The outputs carry the delay from R̅, PRE̅ or CLR̅; the clock's inverter
adds the difference: 2, 1 and 1 ns on the 74HC73, 2, 0 and 0 ns on the 74HC112, none on
the 74HC107.

The SN74HC112's function table (Table 7-1) prints Q̅ = H with PRE̅ low and CLR̅ high;
its logic diagram and description give Q̅ low, which the file follows.

### 74HC164, 74HC165 and 74HC595: shift registers

[SN74HC164](https://www.ti.com/lit/ds/symlink/sn74hc164.pdf), SCLS115G (September
2015); [SN74HC165](https://www.ti.com/lit/ds/symlink/sn74hc165.pdf), SCLS116H (December
2015); [SN74HC595](https://www.ti.com/lit/ds/symlink/sn74hc595.pdf), SCLS041J (October
2021). Into CL = 50 pF:

| Value | 2 V | 4.5 V | 6 V | Where |
| --- | --- | --- | --- | --- |
| 164: CLK to any Q, typ | 115 ns | 23 ns | 20 ns | 7.11 Switching Characteristics, TA = 25°C |
| 164: CLR̅ to any Q (tPHL), typ | 140 ns | 28 ns | 24 ns | |
| 165: SH/LD̅ to QH or Q̅H, typ | 80 ns | 20 ns | 16 ns | 6.8 Switching Characteristics, TA = 25°C |
| 165: CLK, or H, to QH or Q̅H, typ | 75 ns | 15 ns | 13 ns | |
| 164, 165: tt, typ | 38 ns | 8 ns | 6 ns | |
| 595: SRCLK to QH′, RCLK to QA–QH, typ | 50 ns | 17 ns | 14 ns | 6.7 Switching Characteristics (50 pF rows) |
| 595: SRCLR̅ to QH′ (tPHL), typ | 51 ns | 18 ns | 15 ns | |
| 595: ten, OE̅ to QA–QH, typ | 40 ns | 15 ns | 13 ns | |
| 595: tdis, OE̅ to QA–QH, typ | 42 ns | 23 ns | 20 ns | |
| 595: tt, QA–QH and QH′, typ | 28 ns | 8 ns | 6 ns | |

VOH and VOL: the 164's, the 165's and the 595's QH′ as the 74HC00's (4 mA and 5.2 mA);
the 595's QA–QH as the bus buffers' (6 mA and 7.8 mA). The SN74HC595 also gives tpd, ten
and tt into 150 pF, which the file does not use.

Each register is made of D flip-flops with no delay, as the logic diagrams show, and the
outputs carry the clock's delay. The input whose delay is longer adds the difference
through its inverter: CLR̅ 25, 5 and 4 ns on the 74HC164, SH/LD̅ 5, 5 and 3 ns on the
74HC165, SRCLR̅ 1 ns on the 74HC595.

### 74HC4511: BCD to 7-segment latch, decoder and driver (Nexperia)

[74HC4511; 74HCT4511](https://www.nexperia.com/product/74HC4511D), Rev. 4 (28 March
2024). TI's [CD74HC4511](https://www.ti.com/lit/ds/symlink/cd74hc4511.pdf) (SCHS279E)
gives only maximums at 2, 4.5 and 6 V, and typical values only at 5 V into 15 pF.

| Value | 2 V | 4.5 V | 6 V | Where |
| --- | --- | --- | --- | --- |
| A–D to a–g, typ | 77 ns | 28 ns | 22 ns | Table 7, Dynamic characteristics |
| LE̅ to a–g, typ | 74 ns | 27 ns | 22 ns | |
| BI̅ to a–g, typ | 61 ns | 22 ns | 18 ns | |
| LT̅ to a–g, typ | 41 ns | 15 ns | 12 ns | |
| tt, typ | 19 ns | 7 ns | 6 ns | |
| VOH, **minimum** | — | 3.98 V at −7.5 mA | 5.6 V at −7.5 mA | Table 6, Static characteristics |
| VOL, typ | 0 V at 20 µA | 0.15 V at 4 mA | 0.16 V at 5.2 mA | |

Neither Nexperia nor TI gives a typical VOH for the 4511, whose outputs drive LEDs: the
file's `rhigh` comes from the guaranteed minimum at −7.5 mA (69.3 Ω at 4.5 V, 53.3 Ω at
6 V), so a typical part sources somewhat more current. At 2 V, where Nexperia gives VOL
as 0 V and no VOH, the file takes TI's 1.998 V and 0.002 V at 20 µA (100 Ω), as for the
other Nexperia parts. `rlow`: 100, 37.5 and 30.8 Ω.

The segments carry LT̅'s delay; the data, LE̅ and BI̅ reach them through buffers that add
the difference: 36, 13 and 10 ns; 33, 12 and 10 ns; 20, 7 and 6 ns. The pins are named as
in TI's datasheet (`d0` to `d3` for Nexperia's A to D, which would clash with the
segments `a` to `d`), with Nexperia's BI̅ (`bi_n`, TI's BL̅).

## The ATmega328P

Microchip's datasheet DS40002061B, *ATmega48A/PA/88A/PA/168A/PA/328/P* (09/2020), on
microchip.com under that number, and the *AVR Instruction Set Manual* DS40002198C
(11/2024). File: `atmega328p.toml`, which is SimF's model `atmega328p`: its values (the
pins' drive, pull-ups and thresholds over the supply, the reset levels and times, the
start-up times) are in `crates/simf-avr/src/electrical.rs`, each with its figure and
page, and `fuses.rs`, each with its table.

The Arduino Nano's schematic is Arduino's *NanoV3.3* (2019-01-23), on docs.arduino.cc: the
32-pin package's ADC6 and ADC7 on A6 and A7, RESET's 1 kΩ to 5V, the L LED and its 1 kΩ on
D13. File: `arduino_nano.toml`.

## The ATmega2560

Microchip's datasheet DS40002211A, *ATmega640/V-1280/V-1281/V-2560/V-2561/V* (2020), on
microchip.com under that number, and the *AVR Instruction Set Manual* DS40002198C (its
AVRe+ column with a 22-bit program counter). File: `atmega2560.toml`, which is SimF's model
`atmega2560`: its registers, vectors and pins are in `crates/simf-avr/src/model.rs`, and
its pins' typical values, from §32's plots at 25 °C, in `electrical.rs`.

The Arduino Mega's schematic is Arduino's *MEGA2560_Rev3e* (2019-01-23), on
docs.arduino.cc: the header's pins, and the 10 kΩ pull-ups on RESET, SDA and SCL. File:
`arduino_mega.toml`.

## The ESP32

Espressif's *ESP32 Technical Reference Manual* v5.9 and *ESP32 Series Datasheet* v5.3, both on
espressif.com, read 2026-12-26. File: `esp32.toml`, which is SimF's model `esp32`: the registers come from the
manual, each with its chapter, in `crates/simf-esp32/src/peripherals`, and the pins' values from the
datasheet, in `crates/simf-esp32/src/electrical.rs`.

| Value | Where | How SimF uses it |
| --- | --- | --- |
| VIH ≥ 0.75·VDD, VIL ≤ 0.25·VDD, no typical, no hysteresis | Datasheet, DC characteristics | Both thresholds at 0.5·VDD, an assumption |
| IOH 40 mA at VOH 2.64 V, IOL 28 mA at VOL 0.495 V, VDD 3.3 V | Datasheet, DC characteristics | 16.5 Ω to the supply and 17.7 Ω to ground at the strongest drive; 2, 4 and 8 times those at 20, 10 and 5 mA, an assumption |
| RPU = RPD = 45 kΩ | Datasheet, DC characteristics | The pads' pulls |
| VIL_nRST 0.6 V, 0.75·VDD to start | Datasheet, the power-up timing's table | EN's thresholds |
| The pulls "At Reset" | Datasheet, the IO_MUX table | The pads while EN is low; GPIO0's is what lets the program start |
| Brown-out at 2.43 V | Manual, RTC_CNTL_BROWN_OUT_REG's lowest level, which Arduino's core uses | A supply under it resets the chip |

### The ESP32 DevKit V1

The board sold as "DOIT ESP32 DEVKIT V1", 30 pins. Its pins' order is from the seller's pinout drawing and
from a board. There is no schematic by a manufacturer: EN's 10 kΩ and 1 µF, and the USB chip's 100 Ω into
RX0, are taken from Espressif's *ESP32-C3-DevKitM-1*, an assumption. File: `esp32_devkit_v1.toml`.

## The ESP32-C3

Espressif's *ESP32-C3 Technical Reference Manual* v1.4 (2026-03-26) and *ESP32-C3 Series
Datasheet* v2.5 (2026-11-11), both on espressif.com. File: `esp32c3.toml`, which is
SimF's model `esp32c3`: the registers come from the manual, each with its chapter and
register number in `crates/simf-esp32c3`, and the pins' values from the datasheet's DC
characteristics and its power-up and reset timing, in
`crates/simf-esp32c3/src/electrical.rs`.

| Value | Where | How SimF uses it |
| --- | --- | --- |
| VIH ≥ 0.75·VDD, VIL ≤ 0.25·VDD, no typical, no hysteresis | Datasheet, DC characteristics (3.3 V, 25 °C) | Both thresholds at 0.5·VDD, an assumption |
| IOH 40 mA at VOH 2.64 V, IOL 28 mA at VOL 0.495 V, VDD 3.3 V | Datasheet, DC characteristics | 16.5 Ω to the supply and 17.7 Ω to ground at the strongest drive (FUN_DRV's 40 mA); 2, 4 and 8 times those at 20, 10 and 5 mA, an assumption |
| RPU = RPD = 45 kΩ | Datasheet, DC characteristics | The pads' pull-up and pull-down |
| USB pull-up 2.2 kΩ, 1.1 kΩ with PULLUP_VALUE | Manual, Register 30.2 (USB_SERIAL_JTAG_CONF0) | GPIO19's (D+) pull-up while DP_PULLUP is set |
| VIH_nRST 0.75·VDD, VIL_nRST 0.25·VDD; tRST ≥ 50 µs | Datasheet, CHIP_EN, power-up and reset timing | EN releases the chip rising through 0.75·VDD, holds it falling through 0.25·VDD; low for 50 µs resets it |
| VDD 3.0 to 3.6 V | Datasheet, Table 5-2 (recommended operating conditions) | Outside them a running chip is warned of, once a run |
| Brown-out detector at 2.7 V | Manual, §9.3.4.3 | The chip starts with VDD above 2.7 V; a drop below resets it as RTC_CNTL_BROWN_OUT_REG says |

The values are given at 3.3 V only (VDD 3.0–3.6 V): SimF uses them at every supply, the
thresholds as fractions of it. CIN (2 pF) is not modeled.

### The ESP32-C3 DevKit

Espressif's *ESP32-C3-DevKitM-1* user guide (esp-dev-kits documentation, "latest",
read 2026-12-21) and its schematic *SCH_ESP32-C3-DEVKITM-1_V1_20200915A* (Rev. V1.0),
both on espressif.com; Silicon Labs' *CP2102N Data Sheet* Rev. 1.5 (the USB-to-UART
bridge); Shenzhen Normand Electronic's *SK68XXMINI-HS* datasheet, SPC/SK68XX MINI-HS
Rev. 04 (the board's RGB LED). File: `esp32c3_devkit.toml`.

| Value | Where | How SimF uses it |
| --- | --- | --- |
| J1 and J3: 3V3, IO0–IO10, IO18–IO19, TX (GPIO21), RX (GPIO20), 5V, GND | User guide, header block | The board's pins and their order on the symbol |
| EN: R5 10 kΩ to 3V3, C6 1 µF to GND; RST (SW2) shorts EN to GND | Schematic | The same parts, and a switch |
| BOOT (SW1) shorts GPIO9 to GND; no pull-up on the board | Schematic | A switch; the pad's own pull-up |
| GPIO8: R20 10 kΩ to 3V3, and the RGB LED's data input | Schematic | The resistor; the RGB lamp |
| Power LED D5 (red) on 5 V | Schematic | The power lamp, lit above 4 V |
| TXD drives VOH ≥ VIO − 0.7 V at −7 mA, VOL ≤ 0.6 V at 13.5 mA (High Drive) | CP2102N, Table 3.7 | `[serial]` types into RX through 100 Ω, about what those give |
| T0H 0.2 to 0.4 µs, T1H 0.62 to 1.0 µs, 1.20 µs a bit or more, reset > 80 µs, GRB, MSB first | SK68XXMINI-HS, p. 6, §12 | The RGB lamp's decoder (`crates/simf-gui/src/run/lamp.rs`) |

## The LEDs

Vishay's datasheet *TLHR540., TLHY540. - High Efficiency LED, 5 mm Tinted Diffused
Package*, document 83012, rev. 2.7 (25-Jan-2024), at
[vishay.com](https://www.vishay.com/docs/83012/tlhr540x_tlhy540x.pdf). File: `led.toml`,
fitted to the red TLHR5400. The other colours follow it below.

| Value | Where |
| --- | --- |
| VF typ 2 V, max 3 V, at IF = 20 mA, 25 °C | p. 2, Optical and Electrical Characteristics, TLHR540. |
| Cj typ 50 pF at VR = 0 V, 1 MHz | p. 2 |
| VR ≥ 6 V at IR = 10 µA; IF max 30 mA (DC) | p. 2, Absolute Maximum Ratings and the red table |
| The IF–VF curve, pulsed (10 µs, duty 0.001) | p. 4, Fig. 5 |

SimF's model is a diode whose IS, N and RS are a least-squares fit of
V = N·Vt·ln(I/IS) + I·RS to eight points read by eye from Fig. 5, from 0.1 to 50 mA
(±40 mV up to 10 mA, ±100 mV above): IS = 6.66e-19 A, N = 1.747, RS = 9.06 Ω, with Vt at
27 °C, the temperature SimF's devices run at, so that a simulation gives the plotted
curve. Every point is within the tolerance fixed before the fit, 2 % of the reading (at
least 20 mV); the largest difference is 28.5 mV at 2 mA. The table's typical VF at
20 mA, 2.0 V, is 0.08 V above the plot's 1.92 V (the model gives 1.90 V). CJO is the
table's 50 pF. No breakdown is modeled: the datasheet gives no reverse curve.

The other colours are fitted to Kingbright's 5 mm LEDs, saved by hand from
[kingbrightusa.com](https://www.kingbrightusa.com). The curve is "Forward Current vs.
Forward Voltage" on page 3 of each (25 °C; pulsed or not is not said), read from the
drawing's own coordinates (±10 mV from 5 mA up in the green and yellow, ±15 mV in the blue
and white; up to ±50 mV at 0.5 mA). The rest is from the tables of page 2.

| | Green | Yellow | Blue | White |
| --- | --- | --- | --- | --- |
| Part | WP7113GD | WP7113YD | WP7113QBC/D | WP7113QWC/D |
| Document | DSAE9335 | DSAF2448 | DSAG3481 | DSAI6407 |
| Revision | V.12B, 04/02/2019 | V.11B, 01/08/2026 | V.18B, 03/26/2025 | V.6B, 10/09/2023 |
| VF typ (±0.1 V), at | 2.0 V, 10 mA | 1.95 V, 10 mA | 3.3 V, 20 mA | 3.3 V, 20 mA |
| Capacitance typ, no condition given | 15 pF | not given | not given | 100 pF |
| Dominant wavelength typ | 568 nm | 588 nm | 465 nm | x = y = 0.31 |
| IS | 1.345e-34 A | 6.38e-34 A | 3.894e-14 A | the blue one's |
| N | 1 | 1 | 4.118 | the blue one's |
| RS | 13.912 Ω | 10.526 Ω | 20.247 Ω | the blue one's |

| IF (mA) | 0.5 | 1 | 2 | 5 | 10 | 15 | 20 | 25 | 30 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Green, VF read (V) | 1.831 | 1.858 | 1.884 | 1.943 | 2.032 | 2.115 | 2.200 | | |
| Yellow | 1.798 | 1.821 | 1.835 | 1.874 | 1.950 | 2.022 | 2.100 | | |
| Blue and white | 2.499 | 2.573 | 2.659 | 2.805 | 3.001 | 3.162 | 3.297 | 3.404 | 3.503 |

The largest difference of the fits is 7 mV for the green, 19 mV for the yellow and 21 mV
for the blue and white. N was not let below 1, where the green and yellow stop. The
capacitance of the yellow and the blue is taken from the LED of the same family (the green
and the white): an assumption.

## The 7-segment displays

Kingbright's 0.56" High Efficiency Red displays, saved by hand from the same site. Files:
`seven_segment.toml`, `seven_segment_4.toml`.

| Part | What it is | Document, revision |
| --- | --- | --- |
| SC56-11EWA | One digit, common cathode | DSAP6671, V.1A, 03/04/2019 |
| SA56-11EWA | One digit, common anode | DSAP8372, V.1A, 03/09/2020 |
| CC56-12EWA | Four digits, common cathode | DSAP8261, V.1A, 02/26/2020 |
| CA56-12EWA | Four digits, common anode | DSAP8253, V.1A, 02/26/2020 |

| Value | Where |
| --- | --- |
| The pins, which segment is on which | p. 1, the internal circuit diagram |
| VF typ 1.9 V, max 2.3 V, at 10 mA; C typ 15 pF; brightness given at 10 mA | p. 2 and p. 1 |
| The IF–VF curve, the same in all four: 1 mA 1.65 V, 2 mA 1.70 V, 5 mA 1.80 V, 10 mA 1.905 V, 12 mA 1.93 V, 15 mA 1.95 V, 20 mA 2.00 V (±10 mV of reading) | p. 3 |
| Brightness in proportion to the current, from 0 to 20 mA | p. 3 |

The fit: IS = 1.867e-11 A, N = 3.557, RS = 4.57 Ω, within 11 mV of every point. The four
digits' drawing shows two dots between digits 2 and 3 that no pin and no diagram mentions:
left out. The symbols are SimF's own drawing.

## The 2N2222

onsemi, *P2N2222A, Amplifier Transistors, NPN Silicon*, P2N2222A/D, Rev. 7 (January 2013),
at [onsemi.com](https://www.onsemi.com/pdf/datasheet/p2n2222a-d.pdf), saved by hand. File:
`2n2222.toml`. Its tables give limits and no typical value, so the model is a fit to the
typical curves (25 °C), read from the drawings' own coordinates (gain, capacitance, fT and
times ±3 %, voltages ±5 mV).

| Value | Where |
| --- | --- |
| hFE at VCE = 10 V: 105, 154, 213, 260, 256, 243, 205, 163 at 0.1, 1, 10, 50, 100, 150, 300, 500 mA | p. 3, Fig. 3 |
| hFE at VCE = 1 V: 93, 140, 200, 223, 214, 180, 97, 51 at the same currents | Fig. 3 |
| Emitter and collector capacitances: 17.6 pF and 7.1 pF at 1 V | p. 5, Fig. 9 |
| fT at VCE = 20 V: 89, 226, 289, 320, 297, 204 MHz at 1, 5, 10, 20, 50, 100 mA | p. 5, Fig. 10 |
| VBE(on), VBE(sat) and VCE(sat) (the file has the points) | p. 5, Fig. 11 |
| Storage and fall times at 150 mA, IB1 = IB2 = 15 mA: t's 134 ns (ts − tf/8), tf 11 ns | p. 4, Fig. 6 |
| Pins 1 collector, 2 base, 3 emitter; limits VCEO 40 V, IC 600 mA | p. 1 |

## The LM35

TI, *LM35 Precision Centigrade Temperature Sensors*, SNIS159H (revised December 2017), at
[ti.com](https://www.ti.com/lit/ds/symlink/lm35.pdf). File: `lm35.toml`, which lists each
value with its section. The document contradicts itself on the output resistance (0.1 Ω on
p. 1, 0.5 Ω in §7.1): SimF takes the typical load regulation of the tables, 0.4 mV/mA.

## The LDR and the infrared distance sensors

- Shenzhen Senba Optical & Electronic, *CdS Photoresistor Manual* (GL55 series), without a date or
  a revision; a [shop's copy](https://cdn.shopify.com/s/files/1/0699/1344/4452/files/GL55_Series_Photoresistor.pdf).
  File: `ldr.toml`.
- Sharp, *GP2D120*, SMA06008 (2006); a
  [shop's copy](https://www.pololu.com/file/0J157/GP2D120-DATA-SHEETS.pdf). File: `sharp_ir.toml`.
- Sharp, *GP2Y0A41SK0F*, OP13008EN, at
  [global.sharp](https://global.sharp/products/device/lineup/data/pdf/datasheet/gp2y0a41sk_e.pdf).
  File: `sharp_ir.toml`.
- Sharp, *GP2Y0A21YK0F*, E4-A00201EN, at
  [global.sharp](https://global.sharp/products/device/lineup/data/pdf/datasheet/gp2y0a21yk_e.pdf).
  File: `sharp_ir.toml`.

## The ADC0808

TI, *ADC0808/ADC0809 8-Bit µP Compatible A/D Converters with 8-Channel Multiplexer*, SNAS535H
(revised March 2013), at [ti.com](https://www.ti.com/lit/ds/symlink/adc0808-n.pdf). File:
`adc0808.toml`, which lists each value with its page.

## The simplified op amps

- TI, *Industry-Standard Dual Operational Amplifiers* (LM358), SLOS068AB (revised October 2024),
  at [ti.com](https://www.ti.com/lit/ds/symlink/lm358.pdf). File: `lm358_simple.toml`.
- TI, *LM741 Operational Amplifier*, SNOSC25D (revised October 2015), at
  [ti.com](https://www.ti.com/lit/ds/symlink/lm741.pdf). File: `lm741_simple.toml`.

## The motors, their drivers and the modules

Each file lists its values with their tables, and says what is an estimate because the document
does not give it.

| File | Document |
| --- | --- |
| `dc_motor.toml` | Adafruit, product 3777, *DC Gearbox Motor - "TT Motor" - 200RPM - 3 to 6VDC* (4-30-18), at [static.chipdip.ru](https://static.chipdip.ru/lib/350/DOC011350884.pdf) (a reseller's copy) |
| `l298n.toml` | ST, *L298, Dual full-bridge driver*, DS0218 Rev 5 (October 2023), at [st.com](https://www.st.com/resource/en/datasheet/l298.pdf): Table 4 and Fig. 3 |
| `l298n_module.toml` | Handson Technology, *L298N Dual H-Bridge Motor Driver*, MDU-1049 (no date): the schematic of p. 2, the terminals of p. 3 |
| `sg90.toml` | *SG90 9 g Micro Servo* (no date), a file of several sellers' sheets, at [friendlywire.com](https://www.friendlywire.com/projects/ne555-servo-safe/SG90-datasheet.pdf) |
| `stepper_bipolar.toml` | StepperOnline, drawing 17HS19-2004S1 (10.30.2020), at [omc-stepperonline.com](https://www.omc-stepperonline.com/download/17HS19-2004S1.pdf) |
| `stepper_28byj48.toml`, `stepper_unipolar.toml` | Kiatronics, *28BYJ-48 - 5V Stepper Motor* (no date), at [cern.ch](https://microcontroller-course.web.cern.ch/Project_Material/resources/stepd-01-data-sheet-1143075.pdf) (a copy on a course's site) |
| `uln2003a.toml`, and in `uln2003_module.toml` | TI, *ULN200x, ULQ200x High-Voltage, High-Current Darlington Transistor Arrays*, SLRS027T (revised March 2025), at [ti.com](https://www.ti.com/lit/ds/symlink/uln2003a.pdf) |
| `hc_sr04.toml` | Elecfreaks, *Ultrasonic Ranging Module HC - SR04* (no date), at [sparkfun.com](https://cdn.sparkfun.com/datasheets/Sensors/Proximity/HCSR04.pdf) |
| `lcd_16x2.toml`, `lcd_20x4.toml`, and in their `_i2c` versions | Hitachi, *HD44780U (LCD-II)*, ADE-207-272(Z), '99.9, at [sparkfun.com](https://www.sparkfun.com/datasheets/LCD/HD44780.pdf): the controller; the displays themselves have no document |
| `pcf8574.toml`, and in the `_i2c` displays | TI, *PCF8574 Remote 8-Bit I/O Expander for I2C Bus*, SCPS068K (revised September 2024), at [ti.com](https://www.ti.com/lit/ds/symlink/pcf8574.pdf) |
| `oled_128x64.toml` | Solomon Systech, *SSD1306*, Rev 1.1 (April 2008), and the *Application Note* Rev 0.4 (January 2009) bound with it, at [adafruit.com](https://cdn-shop.adafruit.com/datasheets/SSD1306.pdf); the module itself has no document |
| `ws2812.toml`, `ws2812_strip_8.toml`, `ws2812_ring_16.toml`, `ws2812_matrix_8x8.toml` | Worldsemi, *WS2812B Intelligent control LED integrated light source* (no number or date), at [adafruit.com](https://cdn-shop.adafruit.com/datasheets/WS2812B.pdf) |
| `dht11.toml` | Aosong, *Temperature and humidity module DHT11*, V1.3 (2017-03-31), at [akizukidenshi.com](https://akizukidenshi.com/goodsaffix/DHT11_20180119.pdf), and the older sheet in Chinese (no date), at [adafruit.com](https://cdn-shop.adafruit.com/datasheets/DHT11-chinese.pdf) |
| `dht22.toml` | Aosong, *Digital relative humidity & temperature sensor AM2302/DHT22* (no number or date), at [adafruit.com](https://cdn-shop.adafruit.com/datasheets/Digital+humidity+and+temperature+sensor+AM2302.pdf) |
| `ds18b20.toml` | Maxim, *DS18B20 Programmable Resolution 1-Wire Digital Thermometer*, REV 042208, at [adafruit.com](https://cdn-shop.adafruit.com/datasheets/DS18B20.pdf) |
| `ds1307.toml` | Dallas Semiconductor, *DS1307 64 x 8 Serial Real-Time Clock* (footer 100101), at [sparkfun.com](https://www.sparkfun.com/datasheets/Components/DS1307.pdf); the module itself has no document |
| `ds3231.toml` | Maxim, *DS3231 Extremely Accurate I2C-Integrated RTC/TCXO/Crystal*, 19-5170 Rev 10 (3/15), at [adafruit.com](https://cdn-shop.adafruit.com/product-files/3013/DS3231.pdf); the module itself has no document |
| `bmp280.toml` | Bosch Sensortec, *BMP280 Data sheet*, BST-BMP280-DS001-26, revision 1.26, at [bosch-sensortec.com](https://www.bosch-sensortec.com/media/boschsensortec/downloads/datasheets/bst-bmp280-ds001.pdf); the module itself has no document |
| `bme280.toml` | Bosch Sensortec, *BME280 Data sheet*, revision 1.24, at [bosch-sensortec.com](https://www.bosch-sensortec.com/media/boschsensortec/downloads/datasheets/bst-bme280-ds002.pdf); the module itself has no document |
| `mpu6050.toml` | InvenSense, *MPU-6000 and MPU-6050 Register Map and Descriptions*, RM-MPU-6000A-00 Rev 4.0, at [sparkfun.com](https://cdn.sparkfun.com/datasheets/Sensors/Accelerometers/RM-MPU-6000A.pdf), and *Product Specification*, PS-MPU-6000A-00 Rev 3.3, at [haoyuelectronics.com](https://www.haoyuelectronics.com/Attachment/GY-521/mpu6050.pdf) (a reseller's copy); the module itself has no document |
| `hx711.toml` | AVIA Semiconductor, *HX711 24-Bit Analog-to-Digital Converter for Weigh Scales* (no number or date), at [sparkfun.com](https://cdn.sparkfun.com/datasheets/Sensors/ForceFlex/hx711_english.pdf); the module itself has no document |
| `load_cell.toml` | no document: the equation of a bridge of four gauges, with assumed defaults |
| `ina219.toml` | TI, *INA219 Zero-Drift, Bidirectional Current/Power Monitor With I2C Interface*, SBOS448G (revised December 2015), at [ti.com](https://www.ti.com/lit/ds/symlink/ina219.pdf); the module itself has no document |
| `level_converter.toml` | onsemi, *BSS138*, BSS138/D Rev. 7 (April 2024), at [onsemi.com](https://www.onsemi.com/pdf/datasheet/bss138-d.pdf); the board itself has no document |
| `max7219_matrix.toml` | Maxim, *MAX7219/MAX7221 Serially Interfaced, 8-Digit LED Display Drivers*, 19-4452 Rev 4 (7/03), at [sparkfun.com](https://cdn.sparkfun.com/assets/0/1/7/c/a/MAX7219.pdf); the module itself has no document |
| `tm1637_display.toml` | Titan Micro Electronics, *LED Drive Control Special Circuit TM1637*, V2.4, at [akizukidenshi.com](https://akizukidenshi.com/goodsaffix/TM1637_V2.4_EN.PDF); the module itself has no document |
| `ir_receiver.toml` | Vishay, *TSOP382.., TSOP384..*, document 82491, Rev. 2.1 (27-May-2025), at [vishay.com](https://www.vishay.com/docs/82491/tsop382.pdf), and *Data Formats for IR Remote Control*, document 80071, Rev. 2.3 (26-Jun-2024), at [vishay.com](https://www.vishay.com/docs/80071/dataform.pdf); the remote's keys and the repeat's pause from the Arduino library [IRremote](https://github.com/Arduino-IRremote/Arduino-IRremote) |
| `pir_sensor.toml` | *HC-SR501 Passive Infrared (PIR) Motion Sensor* (no maker, number or date), a seller's sheet at [cdn.shopify.com](https://cdn.shopify.com/s/files/1/0015/7571/4865/files/datasheet.pdf) |
| `flame_sensor.toml`, `sound_sensor.toml`, `obstacle_sensor.toml`, `line_sensor.toml`, `soil_sensor.toml` | TI, *LM393B, LM2903B, LM193, LM293, LM393 and LM2903 Dual Comparators*, SLCS005AH (revised April 2025), at [ti.com](https://www.ti.com/lit/ds/symlink/lm393.pdf), for the comparator; the board itself has no document |
| `joystick.toml` | Joy-IT, *KY-023 Joystick module* (no number or date), at [joy-it.net](https://joy-it.net/files/files/Produkte/COM-KY023JM/COM-KY023JM_Anleitung_2024-05-07.pdf), for its pins |
| `rotary_encoder.toml` | Bourns, *PEC11 Series 12 mm Incremental Encoder*, at [adafruit.com](https://cdn-shop.adafruit.com/datasheets/pec11.pdf), and Joy-IT, *KY-040* (no number or date), at [joy-it.net](https://joy-it.net/files/files/Produkte/COM-KY040RE/COM-KY040RE_Anleitung_2024-05-07.pdf) |
| `rgb_led.toml` | a seller's sheet for LEDs of 5 mm (no number or date), its page of the RGB one with a common anode, at [farnell.com](https://www.farnell.com/datasheets/3182756.pdf) |
| `led_bar_10.toml` | Kingbright, *DC-10SEKWA*, DSAK2950 V.5A (July 2016), at [farnell.com](https://www.farnell.com/datasheets/2307804.pdf) |
| `dip_switch_8.toml` | no document: a contact, as `toggle_switch` |
| `buzzer_active.toml` | *TMB12A05* (no maker's number or date), at [electrokit.com](https://www.electrokit.com/upload/quick/0a/0c/a15b_41037353-tds.pdf) |
| `buzzer_passive.toml` | Same Sky (CUI Devices), *CEM-1203(42)* (01/29/2025), at [cuidevices.com](https://www.cuidevices.com/product/resource/cem-1203-42-.pdf) |
| `relay_module.toml` | Handson Technology, *1-Channel 5V Optical Isolated Relay Module*, MDU1150 (no date), at [handsontec.com](https://handsontec.com/dataspecs/module/Relay%20Module/1Ch-relay%20Opto.pdf), and Songle, *SRD series* (no date), at [circuitbasics.com](https://www.circuitbasics.com/wp-content/uploads/2015/11/SRD-05VDC-SL-C-Datasheet.pdf) |
| `a4988.toml` | Allegro, *A4988 DMOS Microstepping Driver with Translator and Overcurrent Protection*, 4988-DS Rev. 8, at [allegromicro.com](https://www.allegromicro.com/-/media/files/datasheets/a4988-datasheet.pdf); the board itself has no document |
| `l293d.toml` | TI, *L293x Quadruple Half-H Drivers*, SLRS008D (revised January 2016), at [ti.com](https://www.ti.com/lit/ds/symlink/l293d.pdf) |

The SG90's sheets disagree: 0.10 or 0.12 s for 60 degrees, 1.8 or 1.2 kgf·cm, and pulses of 500
to 2400 µs or of 1 to 2 ms. SimF takes the first times of each, those of the TowerPro SG90's own
sheets; it does not model the torque.

## Diodes, transistors, regulators and comparators

Each file's header has the figures, their pages, what the model gives and what is an assumption. The
curves of the diodes and the bipolar transistors were read from the drawings' own coordinates, the
others by eye.

| File | Source |
| --- | --- |
| `1n4007.toml` | Vishay, *1N4001 thru 1N4007*, 88503 (29-Apr-2020), at [vishay.com](https://www.vishay.com/docs/88503/1n4001.pdf) |
| `1n4148.toml` | Vishay, *Small Signal Fast Switching Diodes*, 81857, Rev. 1.6 (07-Nov-2024), at [vishay.com](https://www.vishay.com/docs/81857/1n4148.pdf) |
| `1n5819.toml` | Vishay, *1N5817 thru 1N5819*, 88525 (01-Jul-2020), at [vishay.com](https://www.vishay.com/docs/88525/1n5817.pdf) |
| `zener.toml` | Vishay, *1N4728A to 1N4761A*, 85816, Rev. 2.7 (07-Nov-2024), at [vishay.com](https://www.vishay.com/docs/85816/1n4728a.pdf) |
| `bc547.toml` | onsemi, *BC546 / BC547 / BC548 / BC549 / BC550*, BC550/D, Rev. 6 (February 2026), at [onsemi.com](https://www.onsemi.com/pdf/datasheet/bc550-d.pdf) |
| `bc557.toml` | onsemi, *BC556B, BC557A, B, C, BC558B*, BC556B/D, Rev. 3 (March 2007), at [onsemi.com](https://www.onsemi.com/pdf/datasheet/bc556b-d.pdf) |
| `2n3904.toml` | onsemi, *2N3903, 2N3904*, 2N3903/D, Rev. 9 (August 2021), at [onsemi.com](https://www.onsemi.com/pdf/datasheet/2n3903-d.pdf) |
| `2n3906.toml` | onsemi, *2N3906*, 2N3906/D, Rev. 4 (February 2010), at [onsemi.com](https://www.onsemi.com/pdf/datasheet/2n3906-d.pdf) |
| `tip120.toml` | onsemi, *TIP120, TIP121, TIP122, TIP125, TIP126, TIP127*, TIP120/D, Rev. 10 (June 2024), at [onsemi.com](https://www.onsemi.com/pdf/datasheet/tip120-d.pdf) |
| `2n7000.toml` | onsemi, *2N7000, 2N7002, NDS7002A*, NDS7002A/D, Rev. 11 (March 2025), at [onsemi.com](https://www.onsemi.com/pdf/datasheet/nds7002a-d.pdf) |
| `irlz44n.toml` | Infineon, *IRLZ44NPbF*, Rev. 2.1 (2026-08-12), at [infineon.com](https://www.infineon.com/dgdl/irlz44npbf.pdf?fileId=5546d462533600a40153567217c32725) |
| `irf540n.toml` | Infineon, *IRF540NPbF*, Rev. 2.1 (2026-07-24), at [infineon.com](https://www.infineon.com/dgdl/irf540npbf.pdf?fileId=5546d462533600a4015355e396cb199f) |
| `pc817.toml` | Sharp, *PC817X Series*, D2-A03101EN (30 September 2003), at [farnell.com](https://www.farnell.com/datasheets/73758.pdf) |
| `lm7805.toml` | TI, *LM340, LM340A and LM7805 Family*, SNOSBT0L (revised September 2016), at [ti.com](https://www.ti.com/lit/ds/symlink/lm340.pdf) |
| `ams1117_33.toml` | Advanced Monolithic Systems, *AMS1117* (no revision or date), at [advanced-monolithic.com](http://www.advanced-monolithic.com/pdf/ds1117.pdf) |
| `lm317.toml` | TI, *LM317 3-Pin Adjustable Regulator*, SLVS044Z (revised April 2025), at [ti.com](https://www.ti.com/lit/ds/symlink/lm317.pdf) |
| `lm393.toml` | TI, *LM393B, LM2903B, LM193, LM293, LM393 and LM2903 Dual Comparators*, SLCS005AH (revised April 2025), at [ti.com](https://www.ti.com/lit/ds/symlink/lm393.pdf) |
| `lm339.toml` | TI, *LM339B, LM2901B, LM339, LM239, LM139, LM2901 Quad Differential Comparators*, SLCS006Z (revised May 2025), at [ti.com](https://www.ti.com/lit/ds/symlink/lm339.pdf) |

Where a sheet disagrees with itself: the PC817's Figs. 6 and 8 give ratios four times apart (SimF
takes the table's ranks); the BC547's table and curves give 3.5 and 2.1 pF for the collector at 10 V
(the curve is taken), and so do the BC557's (3.0 and 2.4 pF); the 2N7000's Figs. 1 and 5 differ by up to 25 % (Fig. 5
is taken).

## Not shipped yet

[CD74HC7266](https://www.ti.com/lit/ds/symlink/cd74hc7266.pdf) (quadruple 2-input XNOR,
SCHS219E) gives only maximums at 2, 4.5 and 6 V (and a maximum at 6 V, 30 ns, above the
one at 4.5 V, 23 ns). Nexperia now makes the 74HCS7266, a different part (Schmitt-trigger
inputs, faster). The 74HC7266 waits for a datasheet with typical values.
