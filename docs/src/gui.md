# The window

`simf-gui` is SimF's window: a schematic editor, a waveform viewer, and simulations run
from it, batch or live with parts worked by the pointer. It builds each circuit as the
`simf` command does, by writing the schematic's netlist and reading that, so the two
give the same results.

```sh
cargo run --release -p simf-gui                          # an empty sheet
cargo run --release -p simf-gui -- examples/schematics/uno_pot_led.simf
simf-gui results.raw                                     # a waveform file on its own
```

It needs Rust 1.95 (the engine alone needs 1.88), and draws with the GPU through wgpu
(egui and eframe 0.37).

| Page | What it covers |
| --- | --- |
| [Schematics](schematics.md) | the window's layout, placing and wiring parts, the property pane, symbols, the `.simf` file, how wires become nets, exporting the netlist |
| [Waveforms](waveforms.md) | the viewer: panes, traces, zoom and pan, cursors, AC plots, `.step` families, files of millions of points |
| [Running simulations](gui-running.md) | Run and Stop, the simulation command, problems shown at their parts, `.op` values on the schematic, probes, netlists opened as text |
| [Live runs](gui-live.md) | open-ended runs paced to real time: knobs, buttons and switches worked by the pointer, glowing LEDs, the serial terminal, firmware rebuilt when its file is saved |

## A first circuit: Arduino, potentiometer and LED

The circuit of Phase 8's exit check is in
[`examples/schematics/uno_pot_led.simf`](../../examples/schematics/uno_pot_led.simf):
an Arduino Uno whose sketch reads a potentiometer on A0 and dims an LED on D9 with
PWM. Open it, press **Live** (Shift+F5), and turn the knob with the wheel or by dragging
it: the LED glows brighter or dimmer, and its average current shows when the pointer
is over it. The sketch is compiled with arduino-cli first (see
[Microcontrollers](microcontrollers.md)).

## Tests without a screen

The window's tests drive it headless with `egui_kittest`: pointer and key events in,
the accessibility tree read back (labels, fields, values), no GPU. They cover editing,
the viewer, batch and live runs, firmware builds and the exit check, and run in CI with
the rest. What the GPU draws is checked by eye, on screenshots.
