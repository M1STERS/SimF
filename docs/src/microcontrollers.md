# Microcontrollers

SimF runs a microcontroller's program inside the circuit: the ATmega328P, the chip of
the Arduino Uno and Nano, the ATmega2560, the Arduino Mega's (see
[The ATmega2560](#the-atmega2560)), and Espressif's ESP32 (see [The ESP32](#the-esp32)) and
ESP32-C3 (see [The ESP32-C3](#the-esp32-c3)). Its pins are nodes of the circuit. The program drives them and reads
their voltages through the chip's input logic, cycle by cycle, while the solver
simulates everything around it.

## Placing an ATmega328P

The chip is the shipped component `atmega328p`. Its pins are in the order of the 28-pin
DIP:

```text
* Blink: an LED on PB5 (the Uno's pin 13)
VCC vcc 0 5
X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc 0 pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 vcc aref 0
+ pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware="blink/blink.ino" lfuse=0xDF
R1 pb5 anode 220
D1 anode 0 red
.model red D(Is=1e-20 N=1.8 Rs=5 Cjo=20p)
.tran 0 10m
```

With the sketch in `blink/blink.ino`:

```cpp
// Blinks the LED on pin 13 (PB5) every millisecond: delay() counts Timer0's
// overflow interrupts, as on the board.
void setup() {
  pinMode(13, OUTPUT);
}

void loop() {
  digitalWrite(13, HIGH);
  delay(1);
  digitalWrite(13, LOW);
  delay(1);
}
```

`simf run blink.cir` compiles the sketch (see [The firmware](#the-firmware)) and gives
the LED's current as `I(D1)` and each pin's voltage as `V(pb5)` and so on: the pins are
the nodes named on the `X` line. Here VCC and AVCC share a supply and both grounds are
node 0, as on a board.

| DIP | Pin | Also | Uno | DIP | Pin | Also | Uno |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | `pc6` | RESET | | 15 | `pb1` | | 9 |
| 2 | `pd0` | RXD | 0 | 16 | `pb2` | | 10 |
| 3 | `pd1` | TXD | 1 | 17 | `pb3` | | 11 |
| 4 | `pd2` | INT0 | 2 | 18 | `pb4` | | 12 |
| 5 | `pd3` | INT1 | 3 | 19 | `pb5` | | 13 |
| 6 | `pd4` | | 4 | 20 | `avcc` | supply of PC0–PC3 | |
| 7 | `vcc` | supply | | 21 | `aref` | the ADC's external reference (read only; optional) | |
| 8 | `gnd` | ground | | 22 | `gnd2` | not connected yet | |
| 9 | `pb6` | XTAL1 | | 23 | `pc0` | | A0 |
| 10 | `pb7` | XTAL2 | | 24 | `pc1` | | A1 |
| 11 | `pd5` | | 5 | 25 | `pc2` | | A2 |
| 12 | `pd6` | | 6 | 26 | `pc3` | | A3 |
| 13 | `pd7` | | 7 | 27 | `pc4` | | A4 |
| 14 | `pb0` | | 8 | 28 | `pc5` | | A5 |

Several chips in one netlist are several `X` lines, each running its own program. A
chip's pin can drive another chip's input, or a 74HC part's.

## The firmware

`firmware` names the program, relative to the file whose `X` line names it: the
netlist, or the file it includes that has the line. Unlike `.include`, SimF does not
look for it in the library folders. Write it in quotes if its name has spaces or an
`=`. It is either:

- **source code**, which SimF compiles with arduino-cli when it reads the netlist, as
  the Arduino IDE does:
  - a sketch folder, `blink`, or its main file, `blink/blink.ino`: the sketch with its
    tabs (the other `.ino`, `.cpp`, `.c` and `.h` files in the folder);
  - any other `.ino` (one whose folder has another name, say beside the netlist), a
    `.cpp` or a `.c`: that file alone, as a sketch of its own. The headers beside it are
    found. A `.cpp` or `.c` that uses the Arduino functions includes `<Arduino.h>`, as a
    sketch's tab does; one that defines its own `main()` replaces the core's, for a
    program that does not use the Arduino core at all;
- or **an Intel HEX file** (`.hex`), loaded as it is: a program from another toolchain
  (`avr-objcopy -O ihex -R .eeprom program.elf program.hex`; the EEPROM's section, past
  the flash, has no place in it: give it to the `eeprom` parameter), or one that `simf
  build` wrote.

A file that is not valid Intel HEX is an error at its line.

### Installing arduino-cli

SimF ships no compiler: it uses arduino-cli, which you install once with the core of
your board. The window does it for you: **Help → Set up Arduino boards…**, which also opens when
Play finds that something is missing (see [The window](gui.md#setting-up-arduino-boards)). Or
install either of:

- **the Arduino IDE 2**, which has arduino-cli inside; install the board's core in its
  Boards Manager ("Arduino AVR Boards" for the Uno). SimF finds the IDE's copy and has
  it read the IDE's settings (`~/.arduinoIDE/arduino-cli.yaml`), so it finds the IDE's
  sketchbook and libraries;
- **arduino-cli** itself ([its installation
  page](https://arduino.github.io/arduino-cli/latest/installation/)), then
  `arduino-cli core update-index` and `arduino-cli core install arduino:avr`.

SimF looks for it in this order: `--arduino-cli <path>` (on `simf run` and `simf
build`), the variable `SIMF_ARDUINO_CLI`, the folders of `PATH`, the Arduino IDE 2's
install folders (on Windows and macOS), and the copy that SimF's window downloaded (on Windows). The libraries you install (in the IDE's
Library Manager, with `arduino-cli lib install`, or in the window's [Libraries
tab](gui-code.md#libraries)) are available to your sketches, as in the IDE.

### Writing the program in any editor

The window has [an editor of its own](gui-code.md). The sources are plain files, so any
other will do (VS Code, say, with its C++
extension): save, and `simf run` compiles what changed. arduino-cli builds in a folder
of SimF's cache (`SIMF_CACHE_DIR`, or by default `SimF-data\cache` beside a portable SimF, `%LOCALAPPDATA%\SimF\cache` on Windows,
`~/Library/Caches/SimF` on macOS, `~/.cache/simf` elsewhere), one per source and board,
so an unchanged program compiles again in a second or two. A `.step` compiles once for
all its runs. SimF compiles one program at a time, but does not keep two SimF runs
started together from compiling the same source into the same folder; and arduino-cli
1.5.1 on Windows has been seen failing now and then ("exit status 1", with no message)
when several compiles run at once. Start them one after the other.

`simf run` prints what compiled each program, on stderr:

```text
note: X1: compiled `blink/blink.ino` for arduino:avr:uno (Arduino UNO, atmega328p at 16 MHz) with arduino-cli 1.5.1, arduino:avr 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7: 864 bytes of flash, 9 of SRAM
```

A compile error stops the run with the compiler's messages, each at its file and line,
under the line of the netlist that names the firmware.

### The board

`board` is the board the source is compiled for, by its FQBN (fully qualified board
name), as arduino-cli names it: `arduino:avr:uno` by default, or `arduino:avr:nano`,
`arduino:avr:pro`, and so on (for an ATmega2560, `arduino:avr:mega`, its default). Write it in quotes when it has options, which have an
`=`: `board="arduino:avr:pro:cpu=8MHzatmega328"`. It must have the chip
of the part, and the clock its program is compiled for (its F_CPU) must be the chip's: `clock`, divided by 8
when CKDIV8 is programmed. Otherwise the program's delays would be wrong, and SimF says
so:

```text
line 3: `blink/blink.ino` is compiled for F_CPU = 16 MHz (the board arduino:avr:uno), but the chip runs at 8 MHz (clock=8 MHz): ...
```

`board` is used only for source code: a `.hex` is already compiled.

### `simf build`: the same program elsewhere

`simf build circuit.cir` compiles the firmware of each chip of the netlist, as `simf
run` does, and writes its `.hex` beside its source: `blink/blink.ino` (or the folder
`blink`) gives `blink/blink.hex`, `motor.cpp` gives `motor.hex`. Load that file on
a board, and it runs the very program SimF runs. `simf build blink/blink.ino` (or `simf build .` in
the sketch's folder) compiles a source directly, for `--board` (an Uno by default).
`-o file.hex` writes the one firmware there instead. Chips that run the same source
for the same board share one `.hex`; a source compiled for two boards would give two
programs for one file, which is an error: build each board's from a netlist of its
own.

### What a program can use

The program can use only what SimF models so far: the core, the I/O ports, the external
and pin change interrupts, the three timer/counters with their prescalers (Timer2 also
from its watch crystal), USART0, SPI and TWI, the ADC and the analog comparator, the
EEPROM, the watchdog, PRR's bits for all of these, and the six sleep modes (see [What
is modeled](#what-is-modeled)). So `delay()`, `millis()`, `micros()`, `analogWrite()`
on pins 3, 5, 6, 9, 10 and 11, `analogRead()` and `analogReference()`, `Serial`, `SPI`,
`Wire`, `EEPROM`, `<avr/wdt.h>` and `<avr/sleep.h>` (with `sleep_bod_disable()`) work
as on the board. Writing to the registers of a
peripheral not modeled yet does nothing, and the first write that sets a bit of each
such peripheral gives a warning, such as this one of a sketch whose `setup()` writes
`OSCCAL = 0x80` (with `lfuse=0xDF`):

```text
warning: X1:chip: at t = 1.0338125e-3 s, the program set bits of OSCCAL (the oscillator's calibration), which SimF does not model yet: the register keeps them and nothing else happens
```

A sketch that uses only what SimF models, as the datasheet says to, gives no warning.
What a loop does wrong again and again gives one warning a run, at its first time: a
sketch that prints without `Serial.begin`, for example.

## Parameters

| Parameter | Default | What it is |
| --- | --- | --- |
| `firmware` | none: it must be given | The program: source code (a sketch folder, a `.ino`, `.cpp` or `.c`) or a `.hex` file (see [The firmware](#the-firmware)). |
| `board` | `arduino:avr:uno` | The board source code is compiled for, by its FQBN (see [The board](#the-board)). |
| `clock` | `16Meg` | The clock source's frequency in hertz: the crystal's or the external clock's. The internal oscillators run at 8 MHz or 128 kHz, which `clock` must then be. |
| `tosc` | `32.768k` | The timer crystal's frequency in hertz, on TOSC1 and TOSC2 (PB6, PB7): Timer2's asynchronous clock, which the chip has only with the calibrated RC oscillator (see [Timer2 from its crystal](#timer2-from-its-crystal)). |
| `lfuse` | `0xFF` | The low fuse byte: CKDIV8, CKOUT, SUT1:0, CKSEL3:0. |
| `hfuse` | `0xDF` | The high fuse byte: RSTDISBL, DWEN, SPIEN, WDTON, EESAVE, BOOTSZ1:0, BOOTRST. |
| `efuse` | `0xFD` | The extended fuse byte: BODLEVEL2:0. |
| `eeprom` | empty: erased | The EEPROM's contents: an Intel HEX file (the `.eep` an Arduino build writes beside its `.hex`), relative to the file of the `X` line; the bytes it does not write are 0xFF (see [EEPROM](#eeprom)). |

The fuses are written in hexadecimal (`0xFF`) or decimal (`255`), and as in the
datasheet a bit is *programmed* when it is 0. The defaults are an Arduino Uno's without
its boot loader: a 16 MHz crystal, the brown-out detector at 2.7 V, and the program at
address 0. The clock is ideal: SimF has no analog crystal, and the clock source's pins
(PB6 and PB7 for a crystal, PB6 for an external clock) are the oscillator's, not I/O
pins.

**The start-up after power-up** is what the fuses select (datasheet §9). With the
defaults it is the slowest one: 65 ms, then 16K + 14 clock cycles, so the program starts
66.0 ms after the supply is up, and a shorter transient shows nothing happening.

| `lfuse` | Clock source | Start-up from power-up |
| --- | --- | --- |
| `0xFF` (default) | crystal | 65 ms + 16K CK + 14 CK |
| `0xDF` | crystal | 16K CK + 14 CK (1.02 ms at 16 MHz) |
| `0xC0` | external clock on PB6 | 6 CK + 14 CK (1.25 µs at 16 MHz) |
| `0x62` (the factory's) | internal 8 MHz RC, divided by 8 | 6 CK + 14 CK + 65 ms; needs `clock=8Meg` |

What SimF reads from each byte:

- **lfuse**: CKSEL3:0 selects the clock source (crystal 0110–1111, 32 kHz crystal
  0100–0101, 128 kHz oscillator 0011, 8 MHz RC 0010, external clock 0000; 0001 is
  reserved); SUT1:0 with CKSEL0 the start-up; CKDIV8 divides the clock by 8 from reset
  (the program can change the prescaler with CLKPR). CKOUT, which would put the clock
  on PB0, is not modeled: programming it is an error.
- **hfuse**: RSTDISBL makes PC6 an I/O pin instead of RESET; BOOTRST starts the
  program at the boot section that BOOTSZ1:0 sizes; WDTON keeps the watchdog on in
  system reset mode (see [Watchdog](#watchdog)). EESAVE matters only to a chip erase,
  which SimF does not do. DWEN (debugWIRE) is not modeled: programming it is an error.
- **efuse**: BODLEVEL2:0 is the brown-out detector: 111 off, 110 at 1.8 V, 101 at
  2.7 V, 100 at 4.3 V; the others are reserved.

## What is modeled

- **The core**: every instruction of the ATmega328P with its cycle count. An
  instruction the chip does not have, or one whose result the datasheet leaves
  undefined, stops the simulation with an error naming its address.
- **The I/O ports** B, C and D: direction, output, pull-ups (and PUD), toggling
  through PINx. The program reads each pin's node through the chip's synchronizer, ½ to
  1½ cycles after it crosses its threshold; an output reads its node too, so a pin held
  the other way by its load reads that.
- **Interrupts**: INT0 and INT1 (a level, any change, or an edge) and the pin change
  interrupts of the three ports, with the datasheet's timing.
- **The three timer/counters**: every mode, their compare outputs on their pins (OC0A
  on PD6, OC0B on PD5, OC1A on PB1, OC1B on PB2, OC2A on PB3, OC2B on PD3), their flags
  and interrupts, Timer1's 16-bit access and input capture (ICP1 on PB0), the T0 (PD4)
  and T1 (PD5) pins as clocks, the prescalers and GTCCR, Timer2 clocked asynchronously
  by its 32.768 kHz crystal or by an external clock on TOSC1, and PRR's bits that stop
  each timer (see [Timers](#timers)).
- **USART0** (TXD on PD1, RXD on PD0, XCK on PD4): asynchronous at any rate, with
  U2X0, every frame format, parity, the receiver's majority vote and two-frame FIFO,
  frame, parity and overrun errors, MPCM0; synchronous as master or slave; and its
  Master SPI mode (see [USART0](#usart0)).
- **SPI** (SS on PB2, MOSI on PB3, MISO on PB4, SCK on PB5): master and slave, the four
  modes, both bit orders, the seven clock rates, WCOL, and a master losing its role to
  SS (see [SPI](#spi)).
- **TWI** (SDA on PC4, SCL on PC5): master and slave on an open-drain bus, START,
  repeated START and STOP, every status code, clock stretching, arbitration between
  masters, general calls and TWAMR (see [TWI](#twi)).
- **The ADC** (ADC0 to ADC5 on PC0 to PC5, AREF on pin 21): ideal conversions of the
  pin's voltage at the instant of its sample, against AREF, AVCC or the 1.1 V bandgap;
  the bandgap, GND and the temperature sensor as channels; its prescaler, single
  conversions, free running and the seven auto-trigger sources, with Table 24-1's
  timing (see [ADC](#adc)).
- **The analog comparator** (AIN0 on PD6, AIN1 on PD7): AIN0 or the bandgap against
  AIN1 or an ADC input, with its typical propagation delay and its synchronizer, ACO,
  its interrupt and edge selection, and as Timer1's capture input (see
  [Analog comparator](#analog-comparator)).
- **The digital input disables** DIDR0 and DIDR1: a disabled pin reads 0, and the
  interrupt logic sees it fall to 0 (and come back).
- **The EEPROM** (1 KB): reads, the timed write sequence, the three write modes with
  Table 8-1's times, the CPU's halts, and its ready interrupt; erased or loaded from a
  file (see [EEPROM](#eeprom)).
- **The watchdog**: its 128 kHz oscillator and prescaler, the interrupt, system reset
  and interrupt-then-reset modes, WDR, the timed sequence, WDRF and the WDTON fuse (see
  [Watchdog](#watchdog)).
- **Sleep**: the six sleep modes (Idle, ADC Noise Reduction, Power-down, Power-save,
  Standby and Extended Standby), with time passing until something wakes the chip; the
  clocks each stops and the units that stand still with them; the wake-up's start-up
  time; the inputs' clamp; and BODS, which turns the brown-out detector off while the
  chip sleeps (see [Sleep modes](#sleep-modes)).
- **Reset**: the power-on reset (VCC rising through 1.4 V), the brown-out detector,
  the RESET pin (a low of 2.5 µs or more resets the chip), the watchdog, MCUSR's flags,
  and the start-up the fuses select after each. During a reset every I/O pin floats;
  PC6, as RESET, keeps its pull-up.
- **The clock**: the source the fuses select, CKDIV8, and the prescaler (CLKPR) with
  its timed sequence.

**Not modeled yet:** the oscillator's calibration (OSCCAL) and self-programming
(SPMCSR). Their registers keep what the program writes to them, as the chip's would:
with their reset values, their
read-only bits unchanged, and their interrupt flags, which writing cannot set; nothing
else happens. The first write that sets a bit of each such peripheral's registers gives
a warning, at its time (see [What a program can use](#what-a-program-can-use)); so does
a write to an address where the chip has no register, which the datasheet says must
never be written.

AREF (pin 21) is only read, as the ADC's external reference: an internal reference
does not drive it, and it has a floating pin's 1 TΩ to ground, so a capacitor alone on
it, as on an Uno, still has a DC path. The second GND (pin 22) connects to nothing
inside the chip: SimF takes its ground at pin 8.

## The ATmega2560

The chip of the [Arduino Mega 2560](components.md#arduino_mega-arduino-mega-2560-board),
placed alone as the component [`atmega2560`](components.md#atmega2560-microcontroller).
It runs on the same emulator as the ATmega328P, so what this page says of that chip holds
for it, with the register addresses, vectors and pins of its own datasheet (DS40002211A).
What it has more of:

| | ATmega328P | ATmega2560 |
| --- | --- | --- |
| Flash, SRAM, EEPROM | 32 KB, 2 KB, 1 KB | 256 KB, 8 KB, 4 KB |
| I/O pins | 23 | 86 |
| 8-bit timers | Timer0, Timer2 | the same |
| 16-bit timers | Timer1, two outputs | Timer1, 3, 4 and 5, three outputs each |
| USARTs | 1 | 4 |
| ADC inputs | 6 (8 on the Nano's 32-pin chip) | 16, with a 2.56 V reference too |
| External interrupts | INT0, INT1 | INT0 to INT7 |
| Timer2's crystal | on the main crystal's pins | on pins of its own (PG4, PG3) |

- **Calls and returns take a cycle more** than on the ATmega328P, and an interrupt five
  cycles to enter: its program counter has three bytes. A program may be longer than
  128 KB.
- **PB7 (D13)** is the output of two timers, OC0A and OC1C. With both connected, the pin
  is their AND while PORTB7 is 0 and their OR while it is 1.
- **INT4 to INT7** need the chip's clock to see an edge: in Power-down only their low level
  wakes it. INT0 to INT3 wake it with an edge too.
- The voltage on **AVCC** supplies port F's pins; the others are on VCC.

**Measured on a board.** The datasheet gives no figure for two things, so SimF has what an
Arduino Mega 2560 did:

- an edge reaches INT4 and INT5 two cycles sooner than a pin change interrupt, and INT0 one
  cycle sooner (SimF takes INT1 to INT3 as INT0, and INT6 and INT7 as INT4);
- a byte written to an idle USART starts within one tick of its baud rate counter (UBRRn + 1
  cycles), not at a bit's boundary. At two of the
  three rates tried, a quarter to a third of the bytes were seen one step (3 cycles) of the
  measuring loop later than in SimF, as if they started a cycle later. The ATmega328P's USART, which could not be measured,
  waits for that boundary: up to a bit.

**Not modeled:** the ADC's differential inputs with their amplifier, on which the program
stops with an error; the external memory interface; JTAG and the on-chip debugger (a fuse
byte that turns them on is refused); the TWI waking the chip on its address match; and what the ATmega328P's
list says above.

## Timers

Timer/Counter0, Timer/Counter1 and Timer/Counter2 (datasheet §15 to §18) count as the
datasheet describes, cycle by cycle:

- **Every mode** of Tables 15-8, 16-4 and 18-8: normal, CTC, fast PWM, phase-correct
  PWM and Timer1's phase and frequency correct PWM, with TOP at MAX, at Timer1's fixed
  0x00FF, 0x01FF or 0x03FF, at OCRnA or at ICR1. The reserved modes (4 and 6, Timer1's
  13) are an error, as is COMnB = 01 in a PWM mode on Timer0 and Timer2 (reserved; on
  Timer1 it is normal port operation).
- **The compare outputs**, which take over their pin from PORTx while COMnx is not 0 (or
  01 where the tables say "normal port operation"). DDRx still decides whether the pin
  is an output; as an input it keeps PORTx's pull-up.
- **Double buffering** of OCRnx in the PWM modes (taken at BOTTOM in fast PWM and in
  phase and frequency correct, at TOP in phase correct); "immediate" in normal and CTC
  modes, so a new OCR0A below TCNT0 in CTC is missed until the count wraps at MAX. With
  a fixed TOP, Timer1 masks the unused bits of an OCR1x write (§16.9.3, §16.9.4).
- **TCNTn writes**, which win over a count at the same edge and block the next timer
  clock's compare matches, even with the timer stopped; **FOCnx**, which forces an
  output outside the PWM modes and sets no flag.
- **Timer1's 16-bit registers**, through its one TEMP register (§16.3): writing a high
  byte stores TEMP, writing the low byte takes TEMP with it; reading TCNT1L or ICR1L puts
  the high byte in TEMP, which TCNT1H and ICR1H then read. OCR1A and OCR1B are read
  directly. So a program writes the high byte first and reads the low byte first, as
  the datasheet asks, and an interrupt that uses TEMP between the two can corrupt the
  access, as the datasheet warns.
- **Input capture** (§16.6): a change of ICP1 (PB0), of the edge ICES1 selects, copies
  TCNT1 into ICR1 and sets ICF1, with or without the noise canceler (ICNC1); not while
  ICR1 is TOP. PB0 written as an output captures too ("by software").
- **T0 and T1 as clocks** (CS = 6 or 7, §17.3): Timer0 counts the falling or rising edges
  of PD4, Timer1 those of PD5, from the circuit or from what the pin drives as an output
  (OC0B is on PD5, so Timer0 can clock Timer1).
- **The flags and interrupts**: TOVn, OCFnA, OCFnB and Timer1's ICF1, cleared by their
  vector or by writing 1 (SBI and CBI change only their bit); the vectors at
  0x000E–0x0012 (Timer2), 0x0014–0x001A (Timer1) and 0x001C–0x0020 (Timer0) of Table
  12-6.
- **The prescalers**: the one Timer0 shares with Timer1 (N = 8, 64, 256, 1024) and
  Timer2's (N = 8, 32, 64, 128, 256, 1024), free running from the program's start;
  GTCCR's PSRSYNC and PSRASY reset them; with TSM set they keep what is written, so
  the resets they write hold until TSM is written 0.
- **CLKPR**: the timers count the I/O clock, so dividing it stretches every period.

So the datasheet's formulas hold to the cycle: in CTC a toggling output has f = f_clk /
(2·N·(1 + TOP)); fast PWM has f = f_clk / (N·(1 + TOP)) and a duty of (OCRnx + 1)/(TOP +
1) (non-inverting); phase correct and phase and frequency correct have f = f_clk /
(2·N·TOP) and a duty of OCRnx/TOP, which is f_clk / (N·510) with TOP = 0xFF. An Uno's
`analogWrite(6, 64)` gives 976.5625 Hz, high for 260 µs; `analogWrite(3, 64)` and
`analogWrite(9, 64)` 490.196 Hz, high for 512 µs; `analogWrite(10, 191)` 490.196 Hz,
high for 1528 µs.

**The timing rule** (from the datasheet's timing figures, Figures 15-8 to 15-11, 16-10
to 16-13 and 18-8 to 18-11): a timer clock ends a *slot*, the time TCNTn holds one
value, and what that value decides happens at that clock: a compare match sets OCFnx
and acts on OCnx at the clock after TCNTn = OCRnx, TOVn is set as TCNTn goes from MAX
to BOTTOM (in the dual-slope modes, as the BOTTOM slot ends), ICF1 as the TOP slot ends
when ICR1 is TOP, and the double buffer is taken as the slot of its TOP or BOTTOM ends
(see the list above). A write to a timer's
register takes effect at the clock edge that ends the instruction that writes it.

**The pins' timing**: T0, T1 and ICP1 each pass through a synchronizer and an edge
detector of their own (Figure 17-1; ICP1 "is sampled using the same technique as for
the T1 pin", §16.6.1). A change is latched at the first falling edge of the clock at or
after it, and acts at the third rising edge after that: 2.5 to 3.5 cycles after the pin
changed, the datasheet's delay for T0 and T1 and the instant INT0's flag comes. There a
T0 or T1 edge is a timer clock, and an ICP1 edge a capture of the value TCNT1 held
until then. With ICNC1 the level must be latched at four falling edges in a row, and
the capture comes four cycles later. A pulse that no falling edge latches is not seen
(§17.3: each half period must be longer than a cycle).

Where the datasheet is silent or contradicts itself, SimF rules as follows (the
datasheet's sections are DS40002061B's):

| Question | SimF's ruling |
| --- | --- |
| When a flag can be seen | From the edge that sets it: an instruction or an interrupt starting there sees it. |
| Where the prescaler stands | It counts from the program's start (after each reset): tap N fires every N cycles from there. PSRSYNC and PSRASY reset it at the end of the writing instruction; a timer started by a write counts first at the next tap. N = 1 is the I/O clock itself (Figures 17-2 and 18-12): neither a reset nor TSM delays it, although §17.4.1 says TSM halts "the corresponding Timer/Counters". |
| A TCNTn write as the timer counts | The written value wins; what the ending slot decided still happens; the next timer clock's compare matches are blocked, a TOP given by a register too (OCRnA in CTC and in modes 5 and 7, OCR1A or ICR1 in Timer1's modes 4, 8–12, 14 and 15, which then count on to MAX), but not a fixed TOP or MAX. |
| A flag set at the edge where a write clears it | It stays set. |
| Phase correct with OCRnx at TOP or BOTTOM (Tables 15-4 and 15-7 against the text of §15.7.4; Table 16-3's note gives no behaviour) | At the clock that ends the TOP slot, the output takes what the down-counting match gives when OCRnx is TOP, else what the up-counting one gives: continuously high at TOP, low at BOTTOM (non-inverted), and both "transitions without compare match" of §15.7.4. The BOTTOM slot counts as counting up. The same for all three timers. |
| Phase and frequency correct at BOTTOM (§16.9.5 says only that the output is "symmetrical in all periods"; at TOP it is "set to high", where §16.9.4 says "continuously high") | The rule above at TOP too, and its mirror at BOTTOM, where the double buffer is taken: the output then takes what the up-counting match gives when the new OCR1x is BOTTOM, else what the down-counting one gives. A change of OCR1x to or from BOTTOM is then symmetric from its first period, and OCR1x = TOP is continuously high. |
| Fast PWM with OCRnx at TOP (Table 15-6's note says TOP, Tables 15-3, 16-2, 18-3 and 18-6 say BOTTOM) | The set or clear at BOTTOM wins over the match: a constant output. |
| TCNTn above TOP | Counting up, it counts to MAX (0xFF, Timer1's 0xFFFF) and wraps to BOTTOM, in every mode, with TOVn there only where the mode sets it at MAX; the wrap is not the BOTTOM of fast PWM (the double buffer and the set or clear at BOTTOM wait for TOP). Counting down, a dual-slope count goes on down. |
| The direction of a dual-slope count | Up after reset; a TCNTn write and a clock select change keep it; a mode other than the dual-slope ones counts up from where TCNTn is. |
| A stopped timer (CS = 0) | No timer clocks, so no matches and no flags; a TCNTn write still blocks the first match once it runs. An input capture still happens: it copies the stopped TCNT1. |
| FOCnx in a PWM mode | Ignored. |
| A PWM mode left with a value in the double buffer | The comparator takes it. |
| OCR2A as TOP (Fig 18-10's caption leaves it out) | Timer2's modes 5 and 7 count as Timer0's. |
| TEMP after a reset, and a high-byte read with no low-byte read before it (§16.3 says neither) | TEMP is 0 after a reset; TCNT1H and ICR1H read whatever TEMP holds, the high byte of the last 16-bit write or read. |
| An ICR1 write in a mode where ICR1 is not TOP (§16.6: it "can only be written" where it is) | Lost: ICR1 keeps its value. |
| An OCR1x value written before a fixed-TOP mode is entered | Kept as written; above TOP it never matches. Only a write in such a mode is masked. |
| When the T0 or T1 count comes ("2.5 to 3.5 system clock cycles", §17.3) | At the third rising edge after the falling edge that latches the change, as above: the delay depends on where the edge falls in the cycle. |
| What a clock select write does to the T0/T1 edge detector (§17.3 warns only of a "false Timer/Counter clock pulse" if the pin is not stable) | Nothing: an edge counts if the clock select in effect where the counter takes it selects that edge's sense; a write makes no count. |
| T0/T1 or ICP1 as an output (§16.11.2: T1 "will clock the counter even if the pin is configured as an output") | The pin's own level counts, as the port reads it: on its own, what it drives; in a circuit, its node. |
| When an input capture comes (§16.6.1 gives no delay without the noise canceler) | As a T1 edge would count: the third rising edge after the latching falling edge; ICR1 takes TCNT1's value before that edge, so a count at the same edge is not in it, nor a TCNT1 write ending there. |
| The noise canceler's delay ("four system clock cycles", §16.6.2; "four Oscillator cycles", TCCR1B) | Four cycles of the I/O clock (the system clock, as CLKPR divides it): the level must be latched at four falling edges in a row, and the capture comes four cycles after it would without the canceler. ICNC1 is read when the change is sampled; the canceler watches the pin whatever ICNC1 says. |
| ICES1, and ICR1 as TOP, as a capture comes | Read at the capture's edge. A change of ICES1 or ICNC1 captures nothing by itself (§16.6.3 asks to clear ICF1 after changing the edge: only a change of the pin captures). |
| The comparator as the capture input (ACIC) | One synchronizer: the capture's front end samples the comparator's output as it samples ICP1; ACSR's "1 - 2 clock cycles" delay only reads of the ACO bit (and ACI). Setting or clearing ACIC while the comparator's output and ICP1 differ is an edge for the front end. |

SimF's tests check the modes against the datasheet's formulas and figures.

**Inside an instruction.** A T0 or T1 count that falls inside an instruction of three
cycles or more (a CALL, a RET, an interrupt's entry) depends on the pin's level after
the instruction started. While a timer counts its T0 or T1 pin, the chip reads that
pin ahead, inside the instruction, and tells the scheduler so: run ahead (the default),
an input that comes later from the circuit, behind what was read, sends it back to a
snapshot, and the count is exact. In lockstep (`RunSettings::mcu_lockstep` in SimF's
API, which its tests use) an input that crosses in those cycles, on any pin, is read
late, by at most 5.5 cycles, while a timer counts its T0 or T1 pin. Input capture
alone needs no reading ahead: a capture found after its instruction takes TCNT1 as it
was at its edge, so with Timer1 on the prescaler it is exact in lockstep too. (With T1
as Timer1's clock, ICP1 is read ahead with it.)

### Timer2 from its crystal

With ASSR's AS2 set, Timer2 and its prescaler count the rising edges of the timer
oscillator instead of the I/O clock (§18.9). Every mode and rule above holds with the
I/O clock replaced by the oscillator's, as the datasheet's figures say.

- **The crystal** is ideal: `tosc` hertz (32.768 kHz by default) from power-up, its
  k-th rising edge at k/`tosc` seconds. The chip has it only when the calibrated RC
  oscillator clocks the CPU (`lfuse` with CKSEL3:0 = 0010, such as `0xE2`; §9.10), since
  a crystal clock source takes the same pins. Otherwise setting AS2 is an error. With
  ASSR's EXCLK set too, Timer2 counts the rising edges of the circuit's signal on TOSC1
  (PB6) instead.
- **PB6 and PB7** leave the port while AS2 is set, with or without EXCLK (Table 14-4):
  - their DDRB, PORTB and PINB bits read 0 and ignore writes;
  - the pins float, without pull-up;
  - their pin change interrupts see only the fall to 0 as AS2 takes them.

  When AS2 is cleared, they come back as inputs without pull-up.
- **Writes** to TCNT2, OCR2A, OCR2B, TCCR2A and TCCR2B go through a latch (§18.11.8).
  - The register takes the value at the second rising TOSC1 edge after the writing
    instruction.
  - Its busy flag in ASSR (TCN2UB, OCR2AUB, OCR2BUB, TCR2AUB or TCR2BUB) is set until
    then. A second write while it is set is an error, since the datasheet says the value
    may be corrupted.
  - Reading OCR2x or TCCR2x gives the value written, at once. Reading TCNT2 gives the
    count.
- **The flags** TOV2, OCF2A and OCF2B are synchronized to the CPU clock. The program
  sees each one at the third rising CPU clock edge after the TOSC1 edge that sets it.
  OC2A and OC2B change at that TOSC1 edge itself.
- **The CPU clock** must be more than four times the crystal's (§18.9). Each of these
  is an error:
  - a CPU clock that is not, while AS2 is set (from the fuses or from a CLKPR change);
  - EXCLK edges four CPU cycles apart or closer (strictly more than four, as for the
    crystal).
- **Changing AS2** keeps the registers and the count, and the count goes on with the new
  clock. The datasheet warns that, at a change of AS2, they "might be corrupted".
  SimF gives a warning when Timer2 was running (CS22:0 ≠ 0) or a write was pending (its
  ruling).
  The datasheet's procedure gives none:
  1. stop Timer2 and its interrupts;
  2. set AS2;
  3. write TCNT2, OCR2x and TCCR2x;
  4. wait for the busy flags to clear;
  5. clear the flags;
  6. enable the interrupts.

  Timer2 is what Power-save keeps running: its interrupts wake the chip from it (see
  [Sleep modes](#sleep-modes)), and the busy flags must be clear before the SLEEP.

| Question | SimF's ruling |
| --- | --- |
| When a latched write arrives ("after two positive edges on TOSC1", §18.11.8) | At the second rising TOSC1 edge strictly after the end of the writing instruction; an edge at that very instant does not count. It acts there as a write at that timer edge would, after that edge's count: a TCNT2 write overrides the count and blocks the next timer clock's compare match. FOC2x travels with TCCR2B. The busy flag is set from the write's end to that edge. |
| A write while its busy flag is set (§18.11.8: the value "might get corrupted") | An error. |
| Reading TCNT2 | The count after the latest rising TOSC1 edge at or before the read. A TCNT2 write still on its way is not seen. |
| When the CPU sees an asynchronous flag ("three processor cycles plus one timer cycle", §18.9) | The timer cycle is the slot rule above. The flag is seen from the third rising CPU clock edge after the TOSC1 edge that sets it; a CPU edge at that very instant is not one of the three. Clearing a flag (writing 1, or its vector) acts at once. A flag still on its way arrives after an earlier clear. One the CPU sees inside the instruction that writes TIFR2 is cleared by it, as a synchronous timer's flag set inside the instruction; one seen at the instruction's last edge stays. |
| Changing AS2 (§18.9: the registers "might be corrupted") | The registers and the count are kept, and the count goes on with the new clock. Timer2's prescaler restarts at the change, and a pending write completes there. A warning is given when CS22:0 ≠ 0 or a write was pending. |
| Changing EXCLK while AS2 is set (§18.11.8: "should be done before asynchronous operation is selected") | An error when AS2 stays set. Setting both in one write is allowed, and so is clearing both in one write (ASSR = 0 from AS2 and EXCLK), its mirror. |
| PSRASY in asynchronous mode (§18.11.9: it "will remain one until the prescaler has been reset") | It reads 1 until the next rising TOSC1 edge after the write, where the prescaler restarts. TSM holds it as in synchronous mode; a PSRASY still on its way when TSM is set stays set with it, as the bit "will not be cleared by hardware if the TSM bit is set". |
| TIFR2 and TIMSK2 with AS2 set (ASSR has no busy flag for them) | Not latched: they act at the end of the writing instruction, as before. |
| An EXCLK edge | A rising crossing of PB6's input threshold, counted at the crossing with no synchronizer. Two rising edges must be more than four CPU cycles apart, with the CPU clock at the later edge. |
| PB6 and PB7 with AS2 set but no EXCLK (Table 14-4) | Both leave the port, as above. |

### Power reduction

PRR's bits PRTIM0, PRTIM1 and PRTIM2 (§10.11.3) stop their timer. A stopped timer:

- **counts nothing**. Its clocks, T0 or T1 edges and ICP1 captures in that time are
  lost, while the prescalers run on. When the bit is cleared, the timer goes on from
  where it stopped, first counting at the prescaler's next tap.
- **has registers that read 0 and ignore writes**: TCCRnx, TCNTn, OCRnx, ICR1, TIMSKn
  and TIFRn ("the I/O registers can not be read or written", §10.9). The first access
  while it is stopped gives a warning, once per timer.
- **keeps its OCnx pins** at their level and in control of their port bits.
- **keeps a flag set before**: if its interrupt is enabled, the flag is served and its
  vector clears it.

GTCCR belongs to the prescalers and keeps working.

PRTIM2 does nothing while AS2 is set, because the asynchronous timer runs on. If AS2 is
cleared while PRTIM2 is set, Timer2 stops from then, and setting AS2 again starts it.

| Question | SimF's ruling |
| --- | --- |
| A stopped timer's count direction and blocked match | Kept: it resumes as it stopped. |
| An ICP1 change through the noise canceler while Timer1 is stopped | The canceler runs on, and its capture is lost. |

PRUSART0, PRSPI and PRTWI stop USART0, SPI and TWI the same way (the datasheet only
says to initialize them again after): a stopped interface stands still, a frame or a
transfer on its way included, and what its pins do meanwhile is lost; its registers
read 0 and ignore writes, with a warning at the first access; its pins keep their
levels; a flag set before stays and is served. Let go, it goes on from where it stopped,
as late as it was stopped; a TWI master that was waiting for SCL to rise and finds it
high takes the rise as seen then.

PRADC stops the ADC the same way: a conversion on its way stands still and goes on as
late as it was stopped (its sample too); ADMUX, ADCSRA, ADCL and ADCH read 0 and ignore
writes, with a warning at the first access; ADCSRB and DIDR0 keep working. Setting
PRADC while ADEN is set gives a warning, as the datasheet says to disable the ADC first.
While PRADC is set, the comparator cannot use the ADC's multiplexer: its negative input
is AIN1.

## USART0

USART0 (datasheet §20, and §21 for its Master SPI mode) runs from the CPU clock: its
baud rate counter ticks every UBRR0 + 1 cycles, and a bit lasts 16 ticks (8 with U2X0)
asynchronously, or 2 as a synchronous master or in Master SPI mode. TXEN0 makes TXD
(PD1) an output, RXEN0 makes RXD (PD0) an input whose pull-up is still PORTD0's, and
XCK (PD4) is the clock in the synchronous modes, an output when DDRD4 is 1 (a master)
or an input (a slave).

The datasheet leaves the cycle-by-cycle behavior open in many places. SimF's rulings:

| Question | SimF's ruling |
| --- | --- |
| The counter's phase | It runs from reset and restarts at the end of a UBRR0L write; the first tick comes UBRR0 + 1 cycles after. UBRR0H is read when the counter next reloads: a UBRR0H write alone does not restart it. |
| When a frame starts | At the first transmitter clock (every 16th or 8th tick, counted from the counter's restart) after the end of the UDR0 write: 0 to 1 bit later. UDRE0 clears at the write's end and sets when the byte moves into the shift register, at the frame's start. TXB80 is taken then. |
| When it ends | TXC0 sets at the end of the last stop bit; a byte waiting in UDR0 follows with no gap. |
| TXD | High from the TXEN0 write; given back to PORTD1 once the transmitter is empty after TXEN0 is cleared. |
| How RXD is read | At each tick of the counter, the level latched at the falling edge before it, as PINx reads it. Sample 1 is the first sample that reads low after one that read high. Every bit is the majority of samples 8, 9 and 10 (4, 5, 6 with U2X0); a start bit whose majority is high is noise. |
| After a bit is decided | The line counts as the bit's majority: a start bit may follow at the next sample (point A of Figure 20-7), and a line still low after a frame error (a break) waits for a high sample first, so a break gives one frame. After a start rejected as noise, the line counts as its last sample (10, or 6) read it: low, it waits for a high sample ("the next high to low-transition", §20.8.1). RXEN0 takes the line's level from just before its write: a line already low is not a start. |
| When a frame is received | At its first stop bit's majority sample: it moves to the two-frame FIFO with its own FE0, UPE0 and RXB80, and RXC0 sets. A third frame waits in the shift register. When a fourth start bit's majority is low, the waiting frame is lost, and the next frame moved to the FIFO carries DOR0. |
| UDR0 read while the FIFO is empty | It gives the last byte read again and changes nothing; FE0, DOR0, UPE0 and RXB80 read 0. |
| RXEN0 = 0 | At once: the frame on its way is lost and the FIFO is flushed. |
| MPCM0 | A frame whose frame-type bit (the ninth bit, or the first stop bit with 5 to 8 bits) is 0 touches nothing: no FIFO, no flags. |
| A synchronous master's XCK | Runs only while a frame is sent, idle at UCPOL0's level: it leaves it on each bit's change edge and comes back one counter tick later, where RXD is sampled (Table 20-12). |
| A synchronous slave's XCK | Each edge acts one cycle after the first sample that sees it, 1.5 to 2.5 cycles after it crosses the threshold ("a two CPU clock period delay", §20.3.3). |
| Master SPI mode | A byte written while the shift register is empty moves into it at once (UDRE0 stays set; with UCPHA0 = 0 its first bit is on TXD then), and its 16 XCK edges follow at the counter's ticks from the next one (Table 21-2). RXC0 sets at the last sampling edge and TXC0 at the 16th edge, where a waiting byte follows with no gap or TXD goes back high. A byte arriving while the FIFO is full and one waits loses the waiting one, with no flag (DOR0 is not used, §21.6.1). |
| A change of rate, U2X0, format or mode during a frame | A warning; the new setting acts at once (the datasheet says the frame is corrupted). A frame being received keeps its place in its bit. |
| UDR0 written while UDRE0 is 0, or while TXEN0 is 0 | Ignored, with a warning. |
| Master SPI mode with DDRD4 = 0 | A warning ("must be set to one … to operate correctly", §21.3); the transfer runs, with no clock on PD4. |

The reserved settings (UMSEL0 = 10, UPM0 = 01, a frame size of 100, 101 or 110) are an
error, and so is a synchronous slave's XCK period of four CPU cycles or less ("fXCK <
fOSC/4").

## SPI

SPI (§19) is a master when SPE and MSTR are set: SCK (PB5) and MOSI (PB3) take its
levels, their direction still DDRB's, and MISO (PB4) is an input. As a slave, SS (PB2),
SCK and MOSI are inputs, and MISO drives while SS is low (if DDRB4 is 1) and floats
while it is high.

| Question | SimF's ruling |
| --- | --- |
| A master's clock | The divider (Table 19-5) restarts at the end of the SPDR write. SCK's 16 edges come every half period from then, the first half a period after the write; with CPHA = 0 the first bit is on MOSI at the write's end. SPIF sets at the 16th edge, the end of the 8th period, and the clock stops. |
| The shift register | One register, a ring (Figure 19-2): a bit shifts in at each sampling edge, and its outgoing bit shows on MOSI (MISO for a slave) from each setup edge (Table 19-2). So after a transfer with CPHA = 0, MOSI shows the first bit of the byte received, and a slave not given a new byte sends back the byte it last received. |
| The receive buffer | Loaded at SPIF; a byte not read before the next SPIF is overwritten, with no flag. |
| A slave's SCK and SS | Followed through the synchronizer: an edge acts at the first cycle that sees it, and MOSI is read there. SPIF sets at the 8th sampling edge. SCK high or low for under two CPU cycles is an error (Table 29-13's 2·tck). |
| SS rising in the middle of a byte | The partial byte is dropped, with no SPIF; the byte to send comes back. |
| SPDR written during a transfer | WCOL sets and the byte is discarded; the transfer goes on. For a slave, a transfer begins at its byte's first SCK edge. |
| Clearing SPIF and WCOL | Reading SPSR with them set, then reading or writing SPDR, clears the flags read set (WCOL with SPIF); running the vector clears SPIF. |
| A master whose SS is an input | SS seen low (as a level) clears MSTR, sets SPIF and stops the transfer: it is then a selected slave. |
| SPE cleared during a transfer | The transfer stops, with no SPIF, and the pins are the port's again. Another change of SPCR or SPI2X during a transfer gives a warning and acts at once. |

## TWI

TWI (§22) drives SDA (PC4) and SCL (PC5) open drain: pulling a line low makes the pin an
output of 0, and releasing it makes it an input whose pull-up is PORTCx's, whatever
DDRCx says (Table 14-7). The bus needs pull-ups, on the board or the chip's own. SimF
follows both lines through the synchronizer: START is SDA falling while SCL is high,
STOP SDA rising, and the bus is busy from a START to a STOP.

| Question | SimF's ruling |
| --- | --- |
| A master's SCL | Each half lasts half of 16 + 2·TWBR·4^TWPS cycles, counted from the cycle whose latch sees the SCL edge: on an ideal bus the period is the datasheet's, and a slow rise, a slave holding SCL low, or another master lengthens it (the wired-AND clock, §22.4). SDA changes in the middle of a low half and is read, with the arbitration check, in the middle of a high half. |
| START, repeated START, STOP | A START on a free bus: SDA falls at the end of the TWCR write, SCL half a period later with TWINT and 0x08; on a busy bus it waits for the STOP and half a period more. A repeated START releases SDA in the middle of the low half and pulls it low in the middle of the high half (0x10). A STOP pulls SDA low in the middle of the low half and releases it in the middle of the high half; TWSTO then clears and TWINT stays 0. |
| TWINT | Sets at the 9th SCL falling edge of a byte; while it is set, the chip holds SCL low. A slave's 0xA0 comes with SCL high, which a slave leaves alone (§22.3.5): SCL is held from its next falling edge seen, if TWINT is still set then. So a master can send a repeated START. (The datasheet says both "held low", §22.5.5, and that the "low period is stretched", §22.9.2.) After a bus error (0x00) SCL is not held. |
| A slave | The address matches TWAR's under TWAMR's mask; a general call (with TWGCE) is not masked. SDA is read at each SCL rising edge seen; the ACK is decided (TWEA read) and driven at the 8th falling edge seen and released at the 9th, where TWINT sets. A slave transmitter puts each bit on SDA as TWINT is cleared and after each falling edge seen. An SCL period under 16 CPU cycles seen by a slave is an error (Table 29-14: fCK > 16·fSCL). |
| Arbitration lost | The master releases both lines and follows the rest of the byte as a slave: 0x38 at its 9th falling edge, or 0x68, 0x78 or 0xB0 if the address it received is its own or a general call, which it acknowledges. |
| TWCR | TWEA and TWIE act at once; TWSTA and TWSTO when TWINT is cleared, or at once when the TWI is idle with no TWINT pending. TWEN = 0 stops everything and releases the pins. After 0x48 or 0x58 with neither TWSTA nor TWSTO (Table 22-3 has no row), the bus is released. |
| TWDR written while TWINT is 0 | Discarded, and TWWC sets (also right after reset). |
| A START or STOP inside a byte | A bus error: 0x00 at once, the lines released. One in a byte's first SCL high is where a STOP or repeated START belongs; while addressed as a slave receiver it gives 0xA0. |
| When the bus is busy | Free when TWEN is set; from then on, from the STARTs and STOPs seen. |
| The spike filter and slew-rate limiter | Not modeled: the synchronizer stands in. |
| Waking on an address match | Not modeled: a SLEEP into a mode that stops clkIO (any but Idle) with TWEN and TWEA set is an error. |

## ADC

The ADC (datasheet §24) converts the voltage of ADC0 to ADC5 (PC0 to PC5), the 1.1 V
bandgap, GND or the temperature sensor, against AREF (REFS 00), AVCC (01) or the
internal 1.1 V (11). The conversion is **ideal**: the result is V·1024/VREF rounded to
the nearest code, as the datasheet's ideal transitions at k + 0.5 LSB give (§24.6.3:
the first "at 0.5 LSB", the last "at 1.5 LSB below maximum"), 1023 from 1022.5 LSB up
(also when VREF is 0 V or less) and 0 below 0.5 LSB, with no offset, gain or
linearity error, and the pin carries no sample-and-hold load: the datasheet gives the
capacitor's resistor as "1–100 kΩ" and the errors only as typical figures. V is the
pin's voltage at the **instant of the sample**, where SimF puts a time point of the
solver, so a fast signal is read where it is then.

Its prescaler counts the CPU clock from the write that sets ADEN; ADPS2:0 divides by 2
to 128. `analogRead()` uses 128: 125 kHz at 16 MHz. The timing is Table 24-1's, counted
in ADC clocks:

| Conversion | Starts | Sample | Result, ADIF (ADSC cleared) |
| --- | --- | --- | --- |
| The first after ADEN (25 clocks) | at the ADC clock's rising edge after the write of ADSC | start + 13.5 | start + 25 |
| Any other (13) | likewise | start + 1.5 | start + 13 |
| Free running (ADATE, ADTS 000) | at the edge where the last one ended | start + 1.5 | start + 13 |
| Auto-triggered | at the trigger: the prescaler restarts there | + 2 (a first one: + 14) | + 13.5 (a first one: + 25.5) |

MUX and REFS are read where a conversion starts, so a change written during a free
running conversion takes effect with the next one but one, as §24.5 says. The auto
trigger is a rising edge of the selected flag: the comparator's ACI, INTF0, OCF0A, TOV0,
OCF1B, TOV1 or ICF1, at the edge the flag rises, whether its interrupt is enabled or
not; the flag must be cleared before it can rise again.

| Question | SimF's ruling |
| --- | --- |
| Where a conversion asked for by ADSC starts | At the first rising edge of the ADC clock strictly after the write's end. |
| ADSC written while a conversion runs; ADSC written 0 | Nothing. |
| ADSC written while ADEN stays 0 | Nothing: ADSC reads 0. |
| ADEN cleared during a conversion | It is dropped: ADSC clears, no ADIF, no result; the next one is a first one (25 clocks). |
| A conversion ending after ADCL was read and before ADCH (§24.2) | Its result is lost; ADIF is set all the same. |
| ADLAR changed | The data registers show the result the other way at once. |
| A trigger while a conversion runs, up to its end | Ignored. |
| Setting ADATE while the selected flag is set | Nothing: the trigger is the flag's rise (ADATE lets a rise start a conversion). |
| ADTS changed to a source whose flag is set | A trigger, if the old source's flag (ADIF for free running) was clear; changing to free running is none (§24.9.4). |
| ADPS changed during a conversion | The conversion keeps the timing it started with. |
| Entering Idle or ADC Noise Reduction | A conversion starts as ADSC would there, when ADEN is set, ADATE clear and none runs (§24.6). |
| The four deeper sleep modes | clkADC stops: a conversion under way stands still until the wake, and goes on from there, with a warning (see [Sleep modes](#sleep-modes)). |
| The bandgap's start-up (tBG) and the first conversion after changing the reference | Not modeled: the reference is right at once. |
| The temperature sensor | Table 24-2 between its points at SimF's simulation temperature, 27 °C: 316.2 mV. |
| ADC6, ADC7 (MUX 0110, 0111) | The Nano's 32-pin chip converts them. In the Uno's 28-pin DIP package, which does not have these inputs, an error. |
| Reserved MUX (1001 to 1101) and REFS 10 | An error at the write. |
| The ADC clock outside 50 to 1000 kHz (Table 29-15) | A warning, once; the conversion is as ideal. |

Joined to a circuit, the chip asks the scheduler for the voltages at each sample's
instant, which it knows when the conversion starts, so the solver puts a time point
there. If the solver has already passed it (in lockstep after an input read late, or
after a rollback past it), the voltages are read off the straight line
between the time points around it; the scheduler counts these as `late_samples` (none
in SimF's tests).

## Analog comparator

The comparator (§23) compares AIN0 (PD6), or the 1.1 V bandgap with ACBG, against AIN1
(PD7), or against ADC0 to ADC5 with ACME set while the ADC is off (ADEN clear, PRADC
clear: Table 23-1). It is **ideal**: high while the positive input is above the
negative one, with no offset or hysteresis but a numerical band of ±1 µV (two floating
pins differ by the solver's rounding only). Its output changes the typical propagation
delay of Table 30-1 after the crossing: 750 ns at VCC = 2.7 V, 500 ns at 4.0 V,
straight between them, and those values outside.

| Question | SimF's ruling |
| --- | --- |
| ACO's synchronizer ("1 - 2 clock cycles") | The output is latched at the CPU clock's falling edge at or after it changes, and ACO and the edge detector see it from the second rising edge after: 1.5 to 2.5 cycles. |
| ACI | Set as ACO changes, for the edges ACIS selects (both, falling or rising); cleared by its vector or by writing 1. |
| ACD set | The output is 0: if it was 1, that is a falling edge for ACI. |
| ACD or ACIS changed while ACIE is set | A warning (§23.3.2 says to clear ACIE first). A change of ACIS makes no edge by itself. |
| A change of the selected input (ACBG, ACME, ADEN, PRADC, MUX2:0) | The output follows from the write's end, without the propagation delay. |
| ACME selecting ADC6 or ADC7 | An error in the 28-pin DIP package, which does not have them. |
| ACIS 01 | An error at the write: reserved. |
| As Timer1's capture input (ACIC) | See [Timers](#timers): through ICP1's synchronizer and noise canceler. |
| As the ADC's trigger (ADTS 001) | The rise of ACI. |

DIDR1's AIN0D and AIN1D disable the digital inputs of PD6 and PD7, as DIDR0's bits do
for PC0 to PC5: a disabled pin reads 0 in PINx, and its pin change interrupt sees it go
to 0 when its bit is set (and back when cleared) if the pin was high.

## EEPROM

The EEPROM (§8.4, §8.6) holds 1 KB, written a byte at a time through EEAR, EEDR and
EECR. It starts erased (every byte 0xFF), or with the bytes of the `eeprom` file (an
Intel HEX file, such as the `.eep` an Arduino build writes, with `avr-objcopy -O ihex
-j .eeprom --set-section-flags=.eeprom=alloc,load --change-section-lma .eeprom=0`;
data past 1 KB is an error at its line). What the program writes is lost after the run: SimF
writes nothing back to the file. A write takes the time of Table 8-1 for its mode, in
seconds whatever the CPU's clock (the calibrated RC oscillator times it):

| EEPM1:0 | Mode | Time |
| --- | --- | --- |
| 00 | Erase and write (atomic) | 3.4 ms |
| 01 | Erase only (the byte becomes 0xFF) | 1.8 ms |
| 10 | Write only | 1.8 ms |
| 11 | Reserved: an error | |

| Question | SimF's ruling |
| --- | --- |
| The write sequence ("within four clock cycles", §8.6.3) | A store that sets EEMPE opens the window; a store that sets EEPE starts the write if it ends at most four cycles after the first ended (as CLKPR's sequence). A store setting both opens the window when none is open, and starts the write inside one (a read-modify-write of EECR there writes EEMPE back as 1). EEPE outside the window does nothing. |
| What the write takes | EEAR, EEDR and EEPM as they are at the end of the store that sets EEPE. |
| The CPU's halt (§8.4.1) | Two cycles after the store that starts a write, four after the one that sets EERE; the timers and the other peripherals keep running. |
| A read (EERE) | EEDR has the byte at the end of the store. |
| EEPE set during a write | Ignored. |
| EERE, EEAR or EEPM written during a write | Ignored ("neither possible to read the EEPROM, nor to change the EEAR"; "any write to EEPMn will be ignored"); EERE and EEAR give a warning. |
| EEDR written during a write | An error: the datasheet does not say whether the write takes the new byte. |
| Write only onto a byte with a 0 where EEDR has a 1 | An error: write only cannot erase a bit, and the datasheet does not say what the byte becomes. |
| EE_READY (Table 12-6's No. 23) | Requested while EERIE is set and no write runs: a level, which entering the vector does not clear; it wakes the chip from Idle and ADC Noise Reduction. A SLEEP into the four deeper modes while a write runs is an error. |
| A reset during a write | External, brown-out and watchdog resets let it complete (§8.4.2); EEPE reads 1 and EEPM keeps its value until it ends. A power-on reset during a write stops the run with an error (§8.4.2 completes it only "provided that the power supply voltage is sufficient"). |
| The registers after a reset | EEDR, EERIE and EEMPE 0; EEPM 00 unless a write runs ("reset to 0b00 unless the EEPROM is busy programming", §8.6.3, where the register diagram prints X). EEAR's initial value is undefined (§8.6.1): SimF sets it to 0, as the other I/O registers. |
| The contents | Kept through every reset, the power-on reset included. |

## Watchdog

The watchdog (§11.8, §11.9.2) counts the cycles of its own 128 kHz oscillator, whatever
CLKPR or CKDIV8 do to the CPU's clock, and reaches its time-out after the number that
WDP3:0 selects (Table 11-2): 2K cycles (16 ms) to 1024K (8 s); WDP3:0 from 1010 up is
reserved, an error. WDE and WDIE select its mode (Table 11-1):

| WDE, WDIE | Mode | At the time-out |
| --- | --- | --- |
| 0, 0 | Stopped | |
| 0, 1 | Interrupt | WDIF set; the count starts again, so the interrupts are periodic. |
| 1, 0 | System reset | The chip resets. |
| 1, 1 | Interrupt, then system reset | WDIF set; the vector clears WDIE and WDIF, and the next time-out resets. |

With the WDTON fuse programmed (`hfuse` bit 4 at 0), the watchdog is in system reset
mode from the start, WDE reading 1 and WDIE 0, both locked (§11.8.2).

| Question | SimF's ruling |
| --- | --- |
| The oscillator | 128 kHz exactly (Table 11-2's cycles over 128 kHz: 2K is 16 ms). Table 9-2's reset time-outs (4.1 ms, 65 ms) use the printed times, not these cycles: the datasheet's two tables do not quite agree. |
| When a time-out comes | Exactly N oscillator cycles after the count started, with no oscillator phase; the CPU sees it at its next rising clock edge. |
| When the count starts | At the end of WDR, at a store that turns a stopped watchdog on, at the program's start after any reset, and at each time-out in interrupt mode. A change of WDP3:0 keeps the count, so a shorter period can time out at once (§11.8's note). |
| The timed sequence (§11.8.2) | A store of WDCE and WDE together opens a window of four cycles (as CLKPR's sequence); a store in it, with WDCE 0, writes WDE and WDP3:0. Outside it, a store can set WDE but not clear it, and cannot change WDP3:0; WDIE and WDIF need no sequence. WDCE reads 1 while the window is open. |
| WDRF | While MCUSR's WDRF is set, WDE reads 1 and cannot be cleared (§11.9.2): after a watchdog reset it runs again in system reset mode, at the period WDP3:0 have after the reset (16 ms), until the program clears WDRF and then WDE. A program that does not gets the "eternal loop of time-out resets" that p. 61 warns of. |
| Interrupt then reset, with WDIF still set at the time-out | The chip resets: the interrupt was not taken. |
| WDR | One cycle; it restarts the count and leaves WDIF as it is. |
| The watchdog's reset | Like the RESET pin's (§11.6, Figure 11-6): a pulse of one clock cycle, MCUSR's WDRF set (unless the power-on reset is active), every pin floating, the registers reset and SRAM kept, then the start-up the fuses select. |
| The watchdog's interrupt (Table 12-6's No. 7) | It wakes the chip from every sleep mode. In those that stop the CPU clock (the four deeper ones) its time-out, and a watchdog reset, come at the time-out's own instant, not at a clock edge. |
| While held in reset and during the start-up | The watchdog does not count. |

## Sleep modes

SLEEP, with SMCR's SE set, enters the mode SM2:0 selects (§10, Table 10-2); 100 and
101 are reserved, and writing them is an error. Each mode stops clocks (Table 10-1),
and the units on them stand still where they are, as PRR's bits stop them, until the
CPU clock runs again:

| Mode | SM2:0 | Stops | What wakes it | The CPU clock runs again |
| --- | --- | --- | --- | --- |
| Idle | 000 | the CPU's clock | every interrupt | at its next edge |
| ADC Noise Reduction | 001 | clkIO too: Timer0, Timer1, Timer2 unless asynchronous, USART0, SPI, TWI, the comparator | INT0, INT1, pin changes, Timer2 asynchronous, the ADC, EE_READY, the watchdog | at its next edge |
| Power-down | 010 | every clock: the oscillator and clkADC too; the watchdog runs | INT0, INT1, pin changes, the watchdog | after the oscillator's start-up from Power-down |
| Power-save | 011 | as Power-down, Timer2 asynchronous running | as Power-down, and Timer2 | after the oscillator's start-up from Power-down |
| Standby | 110 | as Power-down, the crystal running | as Power-down | 6 clock cycles later |
| Extended Standby | 111 | as Power-save, the crystal running | as Power-save | 6 clock cycles later |

Then the CPU is halted 4 cycles and enters the interrupt (4 more), and after it runs on
from the instruction after SLEEP (§10.1). An interrupt wakes the chip only while I is
set, as from Idle. The start-up from Power-down is the fuses' (Tables 9-4 to 9-16, the
column "Start-up Time from Power-down and Power-save"): 258 CK, 1K CK or 16K CK for a
crystal (16K with the defaults: 1.02 ms at 16 MHz), 1K CK or 32K CK for the 32 kHz
crystal, 6 CK for the internal oscillators and an external clock.

**The pins wake it at once.** In every mode but Idle, INT0, INT1 and the pin change
interrupts see a pin's change at its own instant, with no clock to latch it (§13:
"detected asynchronously"): a low level, any change, a falling or a rising edge each
wake the chip as EICRA selects. A low level gone before the CPU clock runs again still
wakes it, but no interrupt is taken ("the MCU will still wake up, but no interrupt will
be generated"): the program runs on after SLEEP.

**The clamp.** In Power-down, Power-save, Standby and Extended Standby the inputs are
clamped (§10.10.6), but for INT0 and INT1 enabled in EIMSK and the pins whose pin change
interrupt is enabled (PCICR and PCMSKn): the interrupt logic sees the others at 0. When
the CPU clock runs again it sees their levels, and a pin that is high there gives the
flag of a rising edge or of any change, as the datasheet says the clamp's release does
(§14.2.5).

**BODS.** `sleep_bod_disable()`'s timed sequence turns the brown-out detector off for
the next sleep (§10.11.2): a store of BODS and BODSE to MCUCR, then within four cycles
a store of BODS alone; BODS then reads 1 for three cycles. A SLEEP into one of the four
deeper modes started while it does turns the BOD off until the CPU clock runs again: a
brown-out meanwhile is not seen, and the wake-up takes 60 µs at least (§10.2), after
which a supply still below the BOD's level resets the chip. With the BOD off by its
fuse, BODS does nothing.

**Timer2 in Power-save.** Its interrupts wake the chip from Power-save "on the following
cycle of the timer clock" (§18.9), and TCNT2 reads its value from before the SLEEP until
the next rising TOSC1 edge. The timer crystal uses the main crystal's pins, so on the
ATmega328P Extended Standby, which needs the main crystal, cannot have Timer2
asynchronous.

| Question | SimF's ruling |
| --- | --- |
| A wake from a mode that stops the clocks: where it starts | A pin's change: at its instant. The watchdog: at its time-out's instant (a watchdog reset too). Timer2: at the timer clock's next edge after its flag. A level already low, or a flag already set, as SLEEP ends: there. |
| The oscillator's start-up | Counted from the clock source's first edge at or after the wake's start; the CPU clock then runs from there, with CLKPR's division, its edges counted from there. In Standby and Extended Standby the clock's first edge 6 source cycles later. |
| The timers' prescaler | It stands still with clkIO, so its taps come later by the cycles it stood still. |
| A unit stopped with work under way (a USART0 frame, an SPI or TWI transfer, an ADC conversion in the four deeper modes) | It stands still and goes on after the wake, and the run gives a warning, once a unit (timers stop without one: Arduino's `millis()` runs on Timer0). |
| The comparator | Stopped in every mode but Idle (ADC Noise Reduction stops "other I/O"): it sees a change made while it slept after the wake. |
| BODS's window | Four cycles, counted as CLKPR's; BODS reads 1 for the three cycles after the second store's end. |
| A reset during the start-up | A watchdog reset or the RESET pin acts at once, as during the reset's start-up; so does a brown-out, unless BODS turned the BOD off, which is on again only when the CPU clock runs. A reset ends the sleep: the BOD is on from there. |
| A pin's change as the SLEEP instruction runs | Latched by the synchronizer while the clock still runs, its flag comes three CPU edges after, as if the clock ran on (with the clock stopped, the wake starts there). From the SLEEP's end on, a change is seen asynchronously. |
| A pin change in ADC Noise Reduction | Seen at its instant (clkIO is stopped); the CPU clock, which runs on, takes it at its next rising edge. |

A SLEEP is an error, as the datasheet does not say what the chip does, when it would:
enter Standby or Extended Standby with a clock source other than a crystal or
resonator (§10.7, §10.8); stop the clocks (the four deeper modes) while an EEPROM write
runs (§8.4); enter Power-down or Standby with Timer2 asynchronous (its registers "must
be considered lost", §18.9); enter Power-save or Extended Standby while a write to
Timer2 is still busy in ASSR (§18.9). A SLEEP into a mode other than Idle with the TWI's
TWEN and TWEA set is an error too: SimF does not model the TWI's address watch that
would wake the chip.

## Talking to the chip

What the serial interfaces do is a simulation event, listed with `simf run --events`
in time order: each byte USART0 sends (at the end of its last stop bit) or receives
(when it moves to the FIFO, with `(frame error)`, `(parity error)` or `(data overrun
before it)`), each byte SPI shifts, and each status code TWI enters, in the datasheet's
words. In the window, the [Serial monitor](gui-live.md#serial-monitor) has a pane for
each chip on the schematic: what its USART0 sends, and a line to type into it as it runs.
A board types through its USB chip's line; a bare chip through an adapter on PD0, only
while nothing else is wired to PD0. Several chips wired to each other (one's TX to
another's RX) each show what they send, side by side or in one log in time order; a
chip whose RX another drives only listens.

A voltage source can type into the chip with the `uart()` waveform, a SimF extension:

```text
uart("text" baud=9600 [v=5] [low=0] [bits=8] [parity=none|even|odd] [stop=1] [delay=0] [gap=0] [tr=10n])
```

The line idles at `v` from time 0. Each byte of the text is a frame: a start bit at
`low`, `bits` data bits (5 to 9) LSB first, the parity bit, and `stop` stop bits (1 or
2). With `bits=9` the ninth bit is always 0: the text is bytes, so a multi-processor
address frame (ninth bit 1) cannot be typed. The first frame starts at `delay`, and
each next one `gap` seconds after the one before ends. Each change of level begins at
its bit's start and takes `tr`. The text takes the escapes `\n`, `\r`, `\t`, `\\`, `\"`
and `\xHH`; only `uart()`'s text does (other quoted values, such as a folder
`firmware="sketches\blink\"`, are read as written). SimF turns it into a PWL.

A sketch that sends back what it receives, at 9600 Bd:

```cpp
void setup() {
  Serial.begin(9600);
}

void loop() {
  if (Serial.available()) {
    Serial.write(Serial.read());
  }
}
```

```spice
Serial echo
VCC vcc 0 5
X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc 0 pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 vcc aref 0 pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware=echo lfuse=0xDF
VRX pd0 0 uart("hi\n" baud=9600 delay=2m)
RTX pd1 0 100k
.tran 0 7m
```

```text
$ simf run echo.cir --events
...
Events
  3.009 ms  X1:chip USART0 received 0x68 'h'
  4.049 ms  X1:chip USART0 received 0x69 'i'
  4.127 ms  X1:chip USART0 sends at 9615 baud, 8N1
  4.127 ms  X1:chip USART0 sent 0x68 'h'
  5.089 ms  X1:chip USART0 received 0x0a '\n'
  5.167 ms  X1:chip USART0 sent 0x69 'i'
  6.207 ms  X1:chip USART0 sent 0x0a '\n'
```

Before the first byte, and again whenever it changes, an event says how the line sends:
the baud its clock and UBRR0 really make (9615 for `Serial.begin(9600)`), the data bits,
the parity (`N`, `E` or `O`) and the stop bits.

Two chips in one netlist talk over wires between their pins: TXD to RXD, SPI's four
lines, or TWI's two with pull-ups. Running ahead of the solver (the default), each
chip takes an input that one of its serial interfaces reacts to at its own time,
rolling back if it had passed it. In lockstep (`RunSettings::mcu_lockstep`), which
never rolls back, such an input is read at the end of the instruction running when it
comes, as Timer0's T0 pin is: up to an instruction late each time, which adds up over a
TWI byte.

## The pins in the circuit

Each pin is a CMOS stage supplied by VCC (PC0–PC3 by AVCC): high through a resistance
to the supply, low through one to ground, its pull-up through a resistor, or an input
(1 TΩ). The values are the datasheet's typical ones at 25 °C, read off its plots, and
they follow the supply:

| At VCC | 3 V | 5 V |
| --- | --- | --- |
| Output high, resistance | 40.0 Ω | 25.9 Ω |
| Output low, resistance | 33.6 Ω | 23.4 Ω |
| Pull-up | 35.9 kΩ | 36.6 kΩ |
| Input reads high from (VIH) | 1.57 V | 2.64 V |
| Input reads low from (VIL) | 1.22 V | 2.09 V |

PC6 as RESET has its own pull-up (46.1 kΩ at 5 V) and thresholds. Between and beyond
these supplies the values change as [Architecture](architecture.md#the-chip) describes,
which gives every figure the values come from.

A pin changes at the end of the instruction that writes it, as a step behind its
resistance; the circuit's capacitances shape the edge. The chip draws no supply current
of its own: what its pins source comes from VCC (or AVCC), and what they sink goes to
GND.

## DC, AC and the transient

At `.op`, `.dc` and `.ac` the chip is held in reset: every pin floats, and PC6 pulls up
through its RESET pull-up. A transient powers it up at time 0: from the supply at the
operating point it counts its start-up, and a supply that ramps up (or `uic`, or a start
from power-on, from 0 V)
holds it in reset until the power-on reset and the brown-out detector let go.

## Errors

| Error | What to do |
| --- | --- |
| `` `X1` needs `firmware=` `` | Give the program: its source code or its `.hex` file. |
| `` cannot read the firmware `blink.hex` ``, `` cannot find the firmware `blink.ino` `` | The file is looked for next to the netlist (or the included file) that has the `X` line; the message gives the path. |
| `` arduino-cli was not found, and SimF compiles source code with it `` | In the window, **Help → Set up Arduino boards…**; or install arduino-cli or the Arduino IDE 2 (see [Installing arduino-cli](#installing-arduino-cli)), or give its path with `--arduino-cli` or `SIMF_ARDUINO_CLI`. |
| `` `--arduino-cli` names `…`, which does not exist `` (or `SIMF_ARDUINO_CLI`) | Fix the path: SimF does not look elsewhere when given one. |
| `` arduino-cli could not compile `blink/blink.ino` for arduino:avr:uno (…): `` and the compiler's messages | Fix the program at the files and lines the messages give. |
| `` `blink/blink.ino` is for the board arduino:avr:uno, whose platform `arduino:avr` is not installed `` | In the window, **Help → Set up Arduino boards…**; or the two commands the message gives. |
| `` the folder `notes` is not an Arduino sketch: it has no `notes.ino` `` | A sketch folder holds a `.ino` of its own name; or name the file itself. |
| `` … is compiled for F_CPU = 16 MHz (the board arduino:avr:uno), but the chip runs at 8 MHz `` | Give the chip the board's clock (`clock`, and CKDIV8 in `lfuse`), or a `board` compiled for the chip's. |
| `` the board arduino:avr:mega has the atmega2560, but this chip is an ATmega328P `` | Give an ATmega328P board, such as `arduino:avr:uno`. |
| `` cannot read the EEPROM's file `data.eep` `` | The file is looked for next to the netlist (or the included file) that has the `X` line, as the firmware is. |
| `the EEPROM: data at 0x0400, past the end of the EEPROM (0x03ff, 1 KB)` (at the file's line) | The file holds more than the chip's 1 KB, or is not an EEPROM image (a firmware's `.hex`, say). An image made with `avr-objcopy -j .eeprom` but without `--change-section-lma .eeprom=0` puts the EEPROM at its ELF address, 0x810000: make it as in [EEPROM](#eeprom). |
| `` `lfuse=0xZZ`: a fuse byte is written in hexadecimal (0xFF) or decimal (255) `` | Fix the byte. |
| `CKSEL3:0 = 0001 is reserved in the datasheet`, `... which SimF does not model` | The fuses select something the chip does not have, or SimF does not model yet. |
| `the fuses select the InternalRc oscillator, which runs at 8000000 Hz, but the clock is 16000000 Hz` | Set `clock` to the internal oscillator's frequency. |
| `the timer crystal (tosc) must be a positive frequency, got 0 Hz` | Give `tosc` the crystal's frequency, or leave it out for 32.768 kHz. |
| `the instruction at 0x0040: ...` | The program did something the chip does not define, or SimF does not model; the address is in bytes, as a disassembler shows it. |
| `at the instruction at 0x0040: a write to TCNT2 while its busy flag TCN2UB in ASSR is set: ..., which the datasheet does not allow` | The program did something the datasheet forbids. Here, with Timer2 asynchronous, it must wait for the busy flag to clear between two writes to the register (see [Timer2 from its crystal](#timer2-from-its-crystal)). |
| `the instruction at 0x0040 writes the reserved UMSEL0 value 10 in UCSR0C (Table 20-8), which the datasheet reserves` (also UPM0 = 01, a reserved UCSZ0) | Choose one of USART0's modes, parities and frame sizes. |
| `the instruction at 0x0040 writes the reserved MUX3:0 value 1001 in ADMUX (Table 24-4), which the datasheet reserves` (also REFS1:0 = 10, ACIS1:0 = 01 in ACSR) | Choose one of the ADC's channels and references, and one of the comparator's interrupt modes. |
| `the instruction at 0x0040 writes the reserved EEPM1:0 value 11 in EECR (Table 8-1), which the datasheet reserves` (also WDP3:0 from 1010 in WDTCSR, SM2:0 = 100 or 101 in SMCR) | Choose one of the EEPROM's write modes, one of the watchdog's periods, one of the sleep modes. |
| `at 0x0040: SLEEP into Standby with the clock from InternalRc: the chip enters it only "when ... an external crystal/resonator clock option is selected" …` (also: into a deeper mode while an EEPROM write runs; into Power-down or Standby with Timer2 asynchronous; into Power-save or Extended Standby while a write to Timer2 is busy) | The datasheet does not say what the chip does: use Power-down instead of Standby without a crystal, wait for the EEPROM write (`eeprom_busy_wait()`) and for ASSR's busy flags before sleeping, and keep Timer2 asynchronous for Power-save (see [Sleep modes](#sleep-modes)). |
| `at 0x0040: it wrote EEDR while an EEPROM write ran: the datasheet does not say …` (also a write only onto a bit that is not erased, a power-on reset during a write) | The datasheet does not say what happens: wait for EEPE to clear before writing EEDR (avr-libc's `eeprom_busy_wait()`), use the atomic mode or erase first, and keep the supply up until a write ends (see [EEPROM](#eeprom)). |
| `at the instruction at 0x0040: the ADC converts ADC6, an input the 28-pin DIP package does not have (only the TQFP and VQFN packages do, §1), which the datasheet does not allow` (or the comparator compares with it) | The Uno's chip has the DIP package, whose ADC inputs are ADC0 to ADC5. The Nano's has ADC6 and ADC7 too. |
| `at the instruction at 0x0040: XCK's rising edges seen at CPU cycles … and …, a period of not more than four CPU cycles: …, which the datasheet does not allow` (likewise SCK's edges, SCL's rising edges) | The clock from outside is too fast for the chip as a slave: XCK at fOSC/4 or faster, SCK high or low under two cycles, SCL faster than fCK/16 (see [USART0](#usart0), [SPI](#spi), [TWI](#twi)). |

## The ESP32

The classic ESP32, with its two Xtensa LX6 cores, runs Arduino sketches on the board
[`esp32_devkit_v1`](components.md#esp32_devkit_v1-esp32-devkit-v1-board), the 30-pin DevKit with an
ESP32-WROOM-32 module. The chip alone is the component
[`esp32`](components.md#esp32-microcontroller).

```spice
* A knob on D34 and an LED on D26
X1 en vp vn d34 d35 d32 d33 d25 d26 d27 d14 d12 d13 0 vin d23 d22 tx0 rx0 d21 d19 d18 d5 tx2 rx2
+ d4 d2 d15 v33 esp32_devkit_v1 firmware="knob/knob.ino"
R1 v33 d34 10k
R2 d34 0 10k
R3 d26 anode 220
X2 anode 0 led
.tran 0 100m
```

`firmware` is a sketch, compiled as an [Arduino's](#installing-arduino-cli) is, with Espressif's core:
`arduino-cli core install esp32:esp32` installs it (SimF is tested with version 3.3.12, which is on
ESP-IDF 5.5.5). The first build of a sketch takes a minute or two, the next ones seconds.
`board` is the board to compile for, `esp32:esp32:esp32doit-devkit-v1` at first. A program built
elsewhere runs too: the `.merged.bin` the core leaves in its build folder, with the `.elf` of the
same name beside it.

### What works

- **Both cores**, with every instruction the compiler makes, the floating-point unit, register windows,
  loops and interrupts. FreeRTOS is the real one, from your program: tasks, queues, `delay()`,
  `loop()` on core 1. Each instruction takes one cycle, and the caches' misses take none. A real chip
  is slower: it takes longer over the first run of a piece of code, reaches `setup()` about 20 ms
  later, and loses cycles at each jump and while a result is waited for. A short loop of whole
  numbers took a real board 1.5 times SimF's cycles, one of `float` 1.9 times. What waits by the
  clock (`delay()`, `delayMicroseconds()`, the PWM, the serial lines) is not affected.
- **The ROM's functions** that Arduino programs call, run by SimF itself: the ROM's code is
  Espressif's and is not in SimF. A program that calls another stops the run, with the function's name.
- **Pins**: outputs with their four strengths, open drain, the pull-ups and pull-downs, interrupts on
  edges and levels, the matrix that takes a peripheral to any pin.
- **`analogRead`** on both converters, through the inverse of Espressif's own calibration formula, so
  that `analogReadMilliVolts` gives the pin's voltage back. It has no noise, and the attenuation sets
  its range as in the core (11 dB at first).
- **`analogWrite`, `ledc...` and `tone`**, from the LED PWM.
- **`Serial`, `Serial1` and `Serial2`**. This core puts `Serial2` on GPIO4 (receiving) and GPIO25 when
  no pins are given: for the board's RX2 and TX2, write `Serial2.begin(9600, SERIAL_8N1, 16, 17)`.
- **`Wire`** (I2C) as a master and **`SPI`** as a master, without DMA. Their timing was compared
  edge by edge with a real board's.
- **The RMT**: `rgbLedWrite` for addressable LEDs, `rmtWrite` with its carrier for infrared, and
  `rmtRead`.
- **Timers, `millis()`, `micros()`, `esp_random()`**, and `ESP.restart()`.
  A restart by the program, or by a crash, keeps `RTC_NOINIT_ATTR` and `__NOINIT_ATTR` variables and
  gives the reason a real chip gives.
- **The flash**: `Preferences` keep what they are given over a restart. Every run starts from the
  program's own flash, so nothing is kept from one run to the next.
- **EN and BOOT**: EN low restarts the chip; if GPIO0 is then low, BOOT held, it waits for an upload
  as the real one does, and a warning says so. (`ESP.restart()` does not look at GPIO0.) A supply under 2.43 V restarts it, if the program has
  the brown-out detector on, as Arduino's does.

### What does not

A program that uses one of these goes on where it can. It gets a warning in Messages, once, except
for those the last three points name:

- **Wi-Fi and Bluetooth.** The run stops where the program first uses the radio. The ESP32-C3 has a
  simulated Wi-Fi ([below](#the-esp32-c3)).
- **The two analog outputs** (`dacWrite`): the pin drives nothing.
- **Touch pads**: `touchRead` always gives 2000, a pad that nobody touches.
- **The pulse counter, I2S, the motor PWM (MCPWM), CAN (TWAI), the SD host, Ethernet**, I2C as a
  slave, SPI as a slave or with DMA, two or four data lines.
- **Sleep.** A program that asks for it stays awake.
- **The watchdogs**: a program that hangs is not restarted.
- **SPI RAM and the small extra processor (ULP).**
- **What the ROM and the bootloader print** at the start (`ets Jul 29 2019...`), and the time they take.

The pins' values are from Espressif's datasheet v5.3 (see `library/components/datasheets.md`), at
3.3 V: 16.5 Ω to the supply and 17.7 Ω to ground at the strongest drive, twice those at the default,
and pulls of 45 kΩ. GPIO34, 35, 36 and 39 are inputs only and have no pulls. GPIO6 to GPIO11 go to the
module's flash and are not on the board's header.

A sketch that waits with `delay()`, or whose `loop()` only asks again and again whether something came,
runs many times faster than real time. One that calculates without a pause keeps a core busy at 240 million
instructions a second. On a laptop the chip alone then runs at about 1.8 times real time, which leaves
little for the circuit around it: a `delay(1)` in `loop()` gives it room.

## The ESP32-C3

The ESP32-C3, Espressif's RISC-V chip, was added in Phase 10. It is the shipped
component `esp32c3`, with its pins by name (not in the package's order) and one supply
pin, `vdd`:

```spice
* GPIO4 driving 1 kOhm, from the program blinky of the Cargo project in firmware/
V1 3v3 0 3.3
X1 g0 g1 g2 g3 out g5 g6 g7 g8 g9 g10 g11 g12 g13 g14 g15 g16 g17 g18 g19 g20 g21
+ 3v3 3v3 0 esp32c3 firmware="firmware" bin="blinky"
R1 out 0 1k
.tran 0 10m
```

`X1 gpio0 gpio1 ... gpio21 en vdd gnd esp32c3 firmware=... [bin=...] [usb=1]
[mac=02:00:00:00:00:01]` ([the component](components.md#esp32c3-microcontroller)).
Give each unused pin a node of its own: a pin that is not driven is left floating, as on
a board, and the strapping pins read their own pulls (GPIO9 tied low would start the
download mode). `en` tied to `vdd` starts the chip at power-up. esp-hal's own
examples run on it as they are written: fourteen of them, built from esp-hal's release
tag with the published crates, work in circuits. What works:

- **Its firmware is Rust**, built with esp-hal 1.2 and cargo, as for a board:
  `tests/firmware/esp32c3/` is such a project (`rust-toolchain.toml`, the target
  `riscv32imc-unknown-none-elf`, a `.cargo/config.toml` with esp-hal's linker scripts).
  `firmware` is the project's folder, relative to the netlist's file, and `bin` the
  program to run (its `[[bin]]` target; it may be left out when the project has one).
  SimF finds cargo by `--cargo`, then `SIMF_CARGO`, then `PATH`, then `~/.cargo/bin`,
  and runs `cargo build --release` in the project's folder, with a note naming the
  program; a missing target is named, with the command that adds it (`rustup target add
  riscv32imc-unknown-none-elf`). `firmware` may instead be an ELF file built elsewhere,
  with ESP-IDF's app descriptor (esp-hal's `esp_app_desc!()`); `bin` is then an error.
  `simf build circuit.cir` builds each chip's project and tells which program each chip
  runs; `simf build <project>` builds a project's programs and prints where cargo wrote
  each (`--board` and `-o` are for arduino-cli's sketches and are refused).
- **The program boots and prints.** The chip starts as ESP-IDF's bootloader leaves it
  for a program, with the CPU at 80 MHz, and esp-hal's `init` and esp-println run as on
  a board; the ROM's and the bootloader's time is not counted. What it prints goes to the
  USB-Serial-JTAG port when a USB host is connected (`usb=1`, the default, as for a
  DevKit plugged into a PC), and to UART0 without one (`usb=0`): esp-println chooses, as
  on the chip. Each byte is an event: on UART0 at its start bit on GPIO21 (115 200 baud,
  as the bootloader leaves it), on the USB port when the program sends the buffer (or
  fills its 64 bytes). `mac` is the MAC address in its eFuse.
- **The USB port receives** what a computer types (the window's
  [Serial monitor](gui-live.md#serial-monitor), or `Simulator::send_bytes` from Rust), in
  packets of up to 64 bytes. The TRM does not say when a packet comes: SimF gives one at
  the next USB frame (1 ms) once the program has read the last one whole, so a slow
  program loses nothing. Programs may poll or use the port's interrupt, as esp-hal's async
  driver does. Each byte is an event (`USB Serial/JTAG received 0x68 'h'`). The host keeps
  what it has not sent through a reset and a light sleep. A batch run types nothing.
- **The two UARTs** (TRM chapter 26) send and receive frames on the pins: UART0 on
  GPIO21 (TX) and GPIO20 (RX) through the IO MUX, either UART through the GPIO matrix
  on any pin. The baud rate comes from the clock source (APB, RC_FAST or XTAL), its
  divider with its A/B fraction, and CLKDIV with its 1/16 fraction, as the TRM's §26.4.3
  gives it; 5 to 8 data bits, parity, 1, 1.5 or 2 stop bits, inverted lines, breaks and
  the idle gap after a transfer (TX_IDLE_NUM) are modeled, with the 128-byte FIFOs. The
  receiver samples each bit at its middle (an assumption) and raises the parity, frame,
  break, glitch, overflow and timeout (RX_TOUT_THRHD bit times) interrupts, and
  RXFIFO_FULL and TXFIFO_EMPTY at their thresholds, so esp-hal's blocking and async
  UART work. RXFIFO_FULL is set while the RX FIFO holds at least RXFIFO_FULL_THRHD
  bytes: the TRM says "more than", but esp-hal's driver and its tests on the chip have it
  at the threshold (a threshold of 1 interrupts at each byte), and SimF follows them.
  AT_CMD detection (§26.4.5) is modeled: AT_CMD_CHAR_DET comes POST_IDLE_NUM bit times
  after the last of at least CHAR_NUM AT_CMD_CHARs in a row, the first PRE_IDLE_NUM bit
  times or more after the last other character, each next less than RX_GAP_TOUT bit
  times after the one before, if no character comes in those POST_IDLE_NUM bit times;
  the characters stay in the FIFO (the rulings where the TRM says nothing are in
  `crates/simf-esp32c3/src/peripherals/uart.rs`). Each byte sent or received is an event ("UART1 sent 0x48
  'H'", at its start bit; "UART1 received 0x68 'h'", at its stop bit's middle), and so
  is how a UART sends, before its first byte and at each change ("UART1 sends at 115200
  baud, 8N1"). Flow
  control, IrDA, RS485, the loopback mode, autobaud and the RX glitch filter are not
  modeled: a program that enables them is warned.
- **The LED PWM** (TRM chapter 32): the four timers and six channels, on any pin through
  the GPIO matrix, so esp-hal's `Ledc` works. A timer counts its clock (APB, RC_FAST or
  XTAL, LEDC_CONF's APB_CLK_SEL) through its divider, whose 8-bit fraction SimF spreads
  evenly (count k at ⌊k·(256A+B)/256⌋ clock cycles: the TRM does not say how), with 1 to
  14 bits of resolution. A channel's output rises at HPOINT and falls at
  HPOINT + DUTY[18:4], high all period when that reaches the period and low when it is
  0; DUTY[3:0] spreads one more count over 16 periods. New duties, resolutions and
  dividers wait for PARA_UP and the next overflow, as the TRM says; a channel whose timer
  is not counting takes them at once. The fades (DUTY_INC, DUTY_NUM, DUTY_CYCLE,
  DUTY_SCALE), the overflow counter, IDLE_LV, the timers' VALUE, pause and reset, and
  the interrupts (overflow, DUTY_CHNG_END, OVF_CNT) are modeled. A timer starts from its
  value at the write that releases it; the output is low until its first edge. With no
  clock source (APB_CLK_SEL 0), a divider of 0, or more than 14 bits the program is
  warned; SYSTEM's LEDC clock gate is not modeled.
- **The remote control peripheral, RMT** (TRM chapter 33): two transmitters and two
  receivers on any pin through the GPIO matrix, so esp-hal's `Rmt` and
  `esp-hal-smartled` work. The clock is the APB's, RC_FAST or XTAL through SYS_CONF's
  divider (its fraction spread evenly, as the LED PWM's) and each channel's own. A
  transmitter sends its block's codes from the write that sets TX_START to the end
  marker, with wrap mode and its threshold interrupt, continuous mode and its loop
  count, TX_STOP, the idle level, the carrier and TX_SIM. A receiver counts from the
  first edge, stores each level's time, and ends when the line has been still for more
  than IDLE_THRES cycles; wrap mode, the threshold, the filter, and the errors of a full
  block and of a block the APB owns are modeled. The configuration waits for
  CONF_UPDATE, and SYSTEM's RMT_RST resets it. Where the TRM gives no figure SimF
  assumes: no delay from TX_START to the first code, no time for the end marker in
  continuous mode, each code read from the RAM as it begins (the chip may read ahead),
  and a carrier that starts high with its level. Carrier removal is not modeled (a
  program that enables it is warned), nor is SYSTEM's RMT clock gate.
- **The ADCs** (TRM chapter 34): one-shot conversions of ADC1 on GPIO0 to GPIO4 (channels
  0–4) and of ADC2 on GPIO5 (its channel 0), so esp-hal's `read_oneshot` and its basic and line calibrations work. A
  conversion starts on ONETIME_START and lasts 25 cycles of its SAR clock (the APB or
  the 240 MHz source, divided by APB_SARADC_CLKM's integer and fraction and by
  SAR_CLK_DIV: an assumption, as the TRM gives no figure); the voltage is taken against
  GND at its end, and the code is round(V·k·4095 / 1.1 V), clipped to 0–4095, with k = 1,
  0.75, 0.5 and 0.25 at 0, 2.5, 6 and 11 dB: an ideal converter on the TRM's 0–1.1 V,
  0–1.5 V, 0–2.2 V and 0–4.4 V ranges, with no offset or noise. Its DONE interrupt and
  source work. The calibration switches read 0 V (ENCAL_GND) and 1.1 V (ENCAL_REF), so a
  blank eFuse's calibrations come out exact: the basic offset is 0 and the line's
  reference 1100 mV; each ADC has its own switches. The timer-driven DMA mode, the
  filters, the thresholds and the temperature sensor are not modeled, and a channel with
  no pad reads 0 V: a program that uses them is warned (channel 15, which esp-hal reads
  under ENCAL_GND, is not). SYSTEM's reset bit resets it.
- **On a board, use ADC1.** Espressif says that ADC2 "does not work properly" in this
  chip (TRM §34.2) and gives no figures. SimF converts GPIO5 as ADC1 would, and warns once
  a run. **A program that reads both ADCs with esp-hal gets wrong values in SimF from
  the second round on, with a warning:** esp-hal selects an ADC and never deselects the
  other, so both are then selected, and SimF converts the same channel number on both
  (an assumption: the TRM says nothing of the two together). Each conversion so leaves the other ADC's DONE
  flag set, and the next read takes the value it left. What the chip does then SimF
  cannot tell; read ADC1 alone, or clear both select bits between the reads.
- **The I2C controller** (TRM chapter 28) as a master, on any two pins through the GPIO
  matrix (open drain, with the circuit's pull-ups), so esp-hal's `I2c` works: its
  command list (RSTART, WRITE, READ, STOP, END), the 32-byte FIFOs, the ACK check, and
  the timing registers in I2C_SCLK cycles (the crystal or RC_FAST through its divider)
  as the TRM's formulas give them: SCL low LOW_PERIOD + 1 cycles, then high
  WAIT_HIGH_PERIOD + 1 + HIGH_PERIOD + 1, SDA changing SDA_HOLD + 1 after SCL falls and
  sampled SDA_SAMPLE + 1 after it rises (esp-hal's 100 kHz is 10.05 µs a period). A
  slave holding SCL low stretches the clock: the master waits for SCL to rise and
  counts its high period from there. A NACK it did not expect raises NACK and sends a
  STOP; SDA read low while it sends a 1 loses arbitration; the SCL timeouts, the bus
  clear and the interrupts are modeled. RESP_REC reads 1 after an ACK, the opposite of
  the TRM's register description, because esp-hal (tested on boards) reads it so. Each
  byte is an event ("I2C master wrote 0x84, got ACK"). The non-FIFO mode
  and the forced-low pads are warned of; the glitch filters are not modeled.
- **As an I2C slave**, so esp-hal's `I2cSlave` works, blocking and async: its 7-bit
  address (or the general call, with its interrupt), bytes received into and sent from the FIFOs with their
  ACKs, repeated STARTs, and the clock stretching: SCL held low, with SLAVE_STRETCH and
  its cause, when it is addressed to read, when the TX FIFO is empty or the RX FIFO
  full, and before each ACK if the program asks for it. A master must accept a clock
  held for as long as the slave's program takes (esp-hal's master: `with_timeout`). The
  events tell of each ("I2C slave 0x55 addressed to read", "I2C slave sent 0x48, got
  ACK"). The TRM leaves open where each stretch falls in the byte, when
  TRANS_COMPLETE and the timeout count, and what is sent with nothing to send: SimF's
  choices follow esp-hal's driver and are listed in
  `crates/simf-esp32c3/src/peripherals/i2c/slave.rs`. Ten-bit addresses, double
  addressing, the non-FIFO mode and sampling on SCL's low level are warned of. In light
  sleep the slave's clock stops: it answers nobody until the chip wakes. SYSTEM's reset
  bit resets the controller and lets the lines go.
- **SPI2** (TRM chapter 27) as a master, by the CPU or by DMA, on any pins through
  the GPIO matrix, so esp-hal's `Spi` works in its four modes: SPI_CLK from the 80 MHz
  PLL or the crystal and CLOCK's dividers (its high half CLKCNT_H + 1 counts, an
  assumption), the CMD, ADDR, DUMMY and data phases, full and half duplex, up to 64
  bytes in W0–W15 or 32 KB by DMA, MSB or LSB first, CS's setup and hold (0.5, or CS_SETUP_TIME + 1.5,
  SPI_CLK cycles) and polarity, and TRANS_DONE with its interrupt. MISO is read at the
  latch edge. Each transfer is an event ("SPI2 sent 11 22, received a5 11"). Slave
  mode, the segmented DMA transfers, the dual, quad and QPI modes, the 3-line mode and the
  input delays are warned of; SPI2's direct IO MUX pins are not modeled (esp-hal uses the
  matrix).
- **The DMA controller, GDMA** (TRM chapter 2): three channels, each sending and
  receiving, for SPI2 and from memory to memory, so esp-hal's `with_dma`, its async SPI
  and `Mem2Mem` work: linked descriptors with their owner bits, checks and write-back,
  the end-of-frame rules, restart, the priorities, and the interrupts. A transfer takes
  time, up to four bytes an APB cycle, shared by the channels (the TRM gives no figure:
  the assumptions are listed in `crates/simf-esp32c3/src/peripherals/gdma.rs`), and the
  bytes are read from and written to the RAM as they pass, so a program that touches a
  buffer too early sees what a chip would. A program that connects a channel to a
  peripheral SimF does not give DMA (UHCI0, I2S, AES, SHA, the ADC) is warned.
- **Light sleep** (TRM chapter 9), as esp-hal's `LowPower::sleep_light` uses it. The
  RTC timer counts RC_SLOW_CLK's cycles (136 kHz) from power-up and goes on through
  every sleep and every reset but a chip reset; its alarm (SLP_TIMER0/1) fires at the
  end of the cycle its target is reached in, or at once if the target has passed.
  SLEEP_EN stops the core, and with it the clocks from the crystal and the PLL:
  SYSTIMER, the timer groups, the LED PWM and the RMT hold their counts while the chip sleeps
  (esp-hal then corrects SYSTIMER from the RTC timer, as the TRM's §10.5.4 says), and
  the core counts no cycles. The RTC watchdog holds its count too while its
  PAUSE_IN_SLP is set (it is from reset, after the bootloader and with esp-hal's
  `Rwdt`), and counts on without it. A UART's RX timeout holds what it has left. The RTC
  timer and the pads go on. A pending LED PWM timer update (PARA_UP) takes effect at the
  wake-up. Three wake-up sources are modeled: the RTC timer's alarm, a pad with WAKEUP_ENABLE at its
  level (interrupt type 4 or 5), and a UART's RX line, whose rising edges are counted
  until ACTIVE_THRESHOLD + 3 (TRM §26.4.8). The bytes that arrive during the sleep are
  lost, and the receiver starts again at the wake-up, mid-frame if one is under way. A
  source already asserted rejects the sleep (SLP_REJECT_CONF; a UART cannot) or ends
  it at once. The timer's source is INT_RAW's MAIN_TIMER bit, so a bit left set by an
  earlier alarm rejects or ends the next sleep (esp-hal clears it before arming). A
  reset of any kind ends the sleep (the TRM does not say what a CPU reset does: an
  assumption). The core runs again at its first cycle after the wake-up: the TRM gives
  no latency, so none is modeled. SimF warns of five things: a pad with an edge type
  and WAKEUP_ENABLE, which SimF does not let wake the chip (ESP-IDF allows only
  levels); a sleep with no modeled source; wake-up sources enabled that SimF does not
  model, which never wake it; a UART, I2C, SPI2 or ADC transfer under way, which runs
  on (not a UART's idle gap after its last frame); and an LED PWM timer on
  RC_FAST_CLK, which SimF stops too. Deep sleep
  is not modeled.
- **What is modeled**: the CPU's clock settings, SYSTIMER's counters and alarms
  (esp-hal's `Instant`, delays and alarms), the timer groups' timer 0, the RTC slow
  clock's calibration, the eFuse (its MAC address, chip revision v0.4), the random
  number generator (deterministic, from a seed), and the interrupts: the interrupt
  matrix and the CPU's interrupt controller with its priorities and threshold, so
  esp-hal's `#[handler]`s, software interrupts and Embassy run.
- **Watchdogs and resets**: the two timer groups' watchdogs and the RTC watchdog count
  and interrupt or reset the chip, as do the ROM's `software_reset` and
  `software_reset_cpu`. As on a board, the bootloader leaves the RTC watchdog set to
  reset the chip after 9 s: esp-hal's `init` turns it off, a program without it must
  feed it. After a reset the program starts again with RAM kept, and esp-hal's
  `reset_reason()` gives the cause; each reset is an event ("reset: MWDT0 core reset
  (cause 0x07)"). The super watchdog is not run: a program that stops its auto feed is
  warned. A CPU reset keeps the interrupt settings, so a source the program left
  enabled interrupts before the program has set its trap vector again; on a board the
  ROM's vector would take it, and SimF, which does not have it, stops the run with an
  error naming the interrupt and its source: disable the source before the reset.
- **The pins** (TRM chapter 5): GPIO0 to GPIO21 through the IO MUX and the GPIO
  matrix, so esp-hal's `Output`, `Input`, open drain, pulls, the four drive strengths
  and pin interrupts work, as do the CPU's dedicated GPIO CSRs. Each pad starts as
  Table 5.12-1 gives (GPIO6, 9, 12–17 and 20 with the pull-up, GPIO18/19 as USB pads,
  GPIO21 driving U0TXD's idle high with its pull-up). An output changes at the end of the store that
  sets it; GPIO_IN reads the pad's level at the start of the load, through the
  synchronization stages and the filter when they are set. A pin interrupt reaches the
  core 4 cycles after its edge, and wakes it from WFI. Configuring GPIO12–17, which go
  to the SPI flash on most parts, is warned of, as is routing to a pin a peripheral
  signal SimF does not drive yet.
- **The pins' electrical values** come from the datasheet v2.5, which gives them at
  3.3 V only: SimF uses them at every supply. The inputs switch at half the supply (the
  datasheet gives only VIH ≥ 0.75·VDD and VIL ≤ 0.25·VDD: an assumption). An output is
  16.5 Ω to the supply and 17.7 Ω to ground at the strongest drive (IOH 40 mA at
  2.64 V, IOL 28 mA at 0.495 V), and 2, 4 and 8 times those at the drives the TRM names
  20, 10 and 5 mA (an assumption: the datasheet gives only the strongest). The pull-ups
  and pull-downs are 45 kΩ. GPIO19 (USB D+) has the USB pull-up while the USB-Serial-JTAG
  sets it, 2.2 kΩ, or 1.1 kΩ with PULLUP_VALUE (TRM Register 30.2), as at the reset;
  the USB pads' pull-downs are the pad's 45 kΩ.
- **The strapping pins**: GPIO2, GPIO8 and GPIO9 are latched at the chip's reset and
  read in GPIO_STRAPPING. As on a board, GPIO9 low at the reset (a BOOT button held)
  starts the ROM's download mode: the program does not run, and the run tells of it
  ("boot: joint download mode, GPIO9 low at reset") with a warning. So do the SPI
  download mode (GPIO9, GPIO8 and GPIO3 low, GPIO2 high) and the invalid combination
  (GPIO9, GPIO8 and GPIO2 low), from the TRM's Table 7.2-1, and the one pattern
  the table does not list (GPIO9 and GPIO8 low, GPIO3 and GPIO2 high). GPIO9 reads its own pull-up
  unless the circuit pulls it down. A pad the circuit gives no level reads what it
  drives itself after the reset: its output, else high with only a pull-up on (its
  own, or GPIO19's USB pull-up), else low.
- **EN and VDD.** The chip starts only when EN is up and VDD above 2.7 V, the brown-out
  detector's level (TRM §9.3.4.3); until then, and from each reset by EN or VDD until
  both are up again, it is held with its pads as at the reset. EN switches rising
  through 0.75·VDD and falling through 0.25·VDD (the
  datasheet's VIH_nRST and VIL_nRST). EN has no pull inside the chip: tie it to `vdd`,
  or give it a board's RC (10 kΩ and 1 µF start the chip 13.9 ms after the supply). EN
  low for 50 µs (tRST) resets it: a chip reset (cause 0x01), which loses RAM and latches
  the strapping pins again, so it also leaves a download mode; a shorter pulse does
  nothing. Each reset is an event ("reset: chip reset, EN low (cause 0x01)"). A reset
  due while the ROM's `ets_delay_us` runs, by EN, VDD or a watchdog, ends the delay
  there.
- **The supply's range.** The datasheet gives 3.0 to 3.6 V (v2.5, Table 5-2). While the
  chip runs, a VDD outside them is warned of once a run, with the time and the voltage;
  the simulation goes on, with the pins' values of 3.3 V. Held in reset by EN, the chip
  is not checked, so a supply that rises before EN does gives no warning. With EN tied to
  VDD the chip starts at 2.7 V, so on a slow supply ramp it does run below 3.0 V for a
  while, and is warned of: an RC on EN, as on Espressif's boards, avoids it. So is a
  supply that falls away with the chip running, on its way from 3.0 to 2.7 V.
- **The brown-out detector.** VDD falling below 2.7 V resets the chip as
  RTC_CNTL_BROWN_OUT_REG says: the bootloader sets it for a chip reset, so a program
  that leaves it resets as with EN; with the reset turned off, the register's
  BROWN_OUT_DET reads the low supply, the run warns, and the chip runs on as above
  2.7 V. A brown-out reset acts at once: the TRM names no clock for RST_WAIT, so SimF
  does not count it, and warns a program whose reset would wait (RST_ENA set,
  ANA_RST_EN clear). The TRM contradicts itself on RST_SEL: SimF follows §9.3.4.3 and
  ESP-IDF, 0 for a chip reset (cause 0x01) and 1 for a system reset (cause 0x0F, RAM
  kept), against Register 9.48. The brown-out interrupt (source 27) comes where VDD
  falls below 2.7 V with the detector on, or where it is turned on with VDD already
  below, and once cleared not again until the next fall: an assumption, as the TRM does
  not say what sets it.
- Every other register reads back what was written, with one warning naming the
  register and its peripheral (the window's Messages gathers a chip's into one line:
  `X1:chip: the program used N registers SimF does not model, the first at t = …`, then
  how many of each peripheral).
  A ROM function SimF does not have stops the run, naming it.
- **Speed**: at 80 MHz, esp-hal's default, a program that never sleeps, such as a blinky
  that waits with the busy `Delay`, plays at real time (1.00×) on a laptop on its adaptor;
  at 160 MHz it runs at about 0.65×. A program that waits in embassy's timers and
  interrupts sleeps (WFI) between them, which costs nearly nothing
  ([Performance](performance.md#microcontrollers-at-real-time-phase-13)).
- **In the window** ([Live runs](gui-live.md)): the chip has a symbol (a labeled box,
  each pin with its main role), and the `esp32c3_devkit` is a
  [DevKit board](components.md#esp32c3_devkit-esp32-c3-devkit-board) with its RST and
  BOOT buttons, clicked on its symbol, and its power and RGB LEDs as lamps. Play builds
  a Cargo project with cargo first, and builds and restarts the run when one of its
  files is saved; cargo's errors are listed at the part. The
  [Serial monitor](gui-live.md#serial-monitor) has a tab for each of the chip's lines
  (USB Serial/JTAG, UART0, UART1) and types into each: UART0 (the DevKit's through its
  bridge's 100 Ω, a bare chip's through 1 kΩ on a free GPIO20), a bare chip's USB port,
  and UART1 on the pin its program receives on. The start page's
  example, **ESP32-C3 DevKit: blink, button and Serial**, runs an embassy program that
  blinks an LED on IO4, counts on UART0 and prints `button` when BOOT is pressed.

- **Wi-Fi programs run**, built with esp-radio 1.0.0-beta.1 (`tests/firmware/esp32c3-wifi/`
  has four, and the start page's example **a web page over Wi-Fi** is one). SimF does not model the radio's hardware, which Espressif does not
  document: when the program calls one of the driver's functions (`esp_wifi_start`…),
  SimF does what its documentation says instead of running Espressif's code. The program
  can be an access point, a station, or both; its own network stack runs as on a board.
  - **In a live run** SimF gives each chip a network of its own
    ([A chip's page](gui-live.md#a-chips-page)). SimF joins the chip's access point as one
    device, and is the router of a network the chip joins. It lends addresses by DHCP. Two
    chips of a circuit do not reach each other.
  - **There is no internet**: a name is not found, an address outside is answered "network
    unreachable" (ICMP), and Messages says so once for each (the first 20). Nor does the chip reach
    this computer or its network.
  - **In a batch run** (`simf run`, Run for…) nothing joins the chip and nothing answers it.
    A Rust program can (`Simulator::send_network` and `TransientRun::take_network`).
  - **A station** finds one network: with the name the program looks for, taking any
    password, unless the Network tab names one. Its signal is always −50 dBm.
  - **Times are assumed**, as the documentation gives none: 200 µs for each frame
    whatever its length, 50 ms to join a network, 100 ms for a scan.
  - **It was not compared with a board.** What it does comes from ESP-IDF v5.5.1's Wi-Fi
    guide and Espressif's header. That a program works here does not prove that it works
    on a board, where the radio has range, noise and its own faults.
  - A driver's function SimF does not answer (ESP-NOW, the sniffer, enterprise networks,
    a scan that blocks…) stops the run, naming it. So does another version of the driver,
    and Bluetooth.
  - SimF finds the driver by its functions' names: do not `strip` the program.

Not modeled yet: Bluetooth LE, deep sleep, the flash's traffic on GPIO12–17 and the crystal (the clocks are ideal).
Outside a netlist it runs from Rust (`simf_esp32c3::Esp32c3`), or with the
example `cargo run --release -p simf-esp32c3 --example run -- <program.elf> [ms]
[nousb]`, which prints what the program sent on each port and the warnings.
