# Changelog

What changed in each release of SimF, the newest first. A release's section is also its notes on
GitHub, and what **Help → Check for updates…** shows.

## 0.1.2

Wi-Fi and Bluetooth on the ESP32 boards, inside the simulation.

### Boards

- The ESP32's Wi-Fi works with Arduino sketches: access points, stations, web servers, WiFiManager. Its
  web page opens in your browser, as the ESP32-C3's did already.
- Bluetooth Low Energy on the ESP32 and the ESP32-C3, and a Bluetooth serial line on the ESP32.
- Two boards of a circuit hear each other: by ESP-NOW, Wi-Fi or Bluetooth.
- The ESP32-C3 runs Arduino sketches too, beside Rust programs. **New…** asks which you want.
- Each ESP32 of a circuit has an address of its own.
- The HC-SR04 also answers an ESP32's `delayMicroseconds(10)`, which may last a little less than 10 µs.
- The ESP32-C3's `analogRead` follows Espressif's calibration, as a real chip does: it reaches 4095 at 2.73 V,
  where it used to go on to 4.4 V. `analogReadMilliVolts` gives the pin's voltage.

### The window

- A Phone tab, once a program uses Bluetooth: SimF's own phone looks for devices, reads and writes
  their values, pairs, and has a terminal for a serial line.
- Help → Set up Rust for the ESP32-C3… installs what the ESP32-C3's Rust programs need, without
  Microsoft's build tools.
- Help → Report a bug… opens a report on GitHub with SimF's version filled in.
- While a program is built, a bar shows how far it is, in percent.
- A long run no longer holds the window up for a moment when it forgets its oldest points.
- Six new examples: a smart room and a thermostat, each with its web page, a car and a console by Bluetooth, a
  camera head with its remote control, and a battery monitor. The start page shows twelve; all of them are in
  File → Examples.

### Known limits

- The radio is a model: a program that works in SimF may still fail on a real board. There is no range or
  noise. The ESP32-C3's Bluetooth was not compared with a real one.
- The chips have no Internet: SimF keeps them in a network of its own.
- The Windows files are not signed yet, so Windows may warn before it opens them.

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
