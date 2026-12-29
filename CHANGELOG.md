# Changelog

What changed in each release of SimF, the newest first. A release's section is also its notes on
GitHub, and what **Help → Check for updates…** shows.

## 0.1.1

The first public release: a free electronics simulator that runs real microcontroller firmware
inside the circuit.

### The window

- Draw a circuit, press Play, and work its knobs, buttons and switches while it runs. Push
  buttons and switches move when you press them.
- Voltmeters, ammeters, an oscilloscope, a signal generator, a waveform viewer and a Serial monitor.
- 12 examples on the start page, and more in File → Examples: traffic lights, a weather display, a
  parking sensor, a web page over Wi-Fi.
- A Code tab for the boards' programs, with completion and errors at their lines.
- Five themes, and an editor for your own.
- Help → Check for updates… shows what is new; you update or keep your version.

### Boards

- Arduino Uno, Nano and Mega 2560, the ESP32 DevKit V1 and the ESP32-C3 DevKit.
- Arduino sketches are compiled with arduino-cli, and the ESP32-C3's Rust programs with cargo. Both
  are installed apart: SimF offers to download arduino-cli and the boards' platforms when they are
  missing, also in Help → Set up Arduino boards…
- The ESP32-C3's Wi-Fi works in a simulated network, and its web page opens in your browser.

### Parts

- More than 130 components: 74HC logic, transistors, regulators, comparators, LEDs, displays,
  motors with their drivers, sensors, modules, a keypad and a joystick.
- Models that vendors publish can be added as parts, and KiCad schematics imported.
- New parts can be described in a text file, without programming.

### The engine

- Operating point, DC, transient, AC, noise, Fourier and Monte Carlo analyses, on SimF's own engine.
- Reads LTspice-flavored netlists, also from the command line.

### Known limits

- Bluetooth is not simulated on any board, nor Wi-Fi on the ESP32 (it is on the ESP32-C3).
- Some circuits play slower than real time, such as those with a graphic display on I2C or with
  motors driven by fast pulses.
- The Windows files are not signed yet, so Windows may warn before it opens them.
