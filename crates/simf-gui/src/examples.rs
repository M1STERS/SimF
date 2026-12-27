//! The examples the start page offers, built into the program: each is opened as a copy
//! saved in a folder the user chooses, with the files it needs (a sketch, a Cargo
//! project) beside it.

use std::path::{Path, PathBuf};

use simf_schematic::Schematic;

/// An example circuit.
#[derive(Debug)]
pub struct Example {
    /// Its name on the start page.
    pub name: &'static str,
    /// What it shows, in one line.
    pub description: &'static str,
    /// Its files, relative to the folder it is copied to, and their text: the schematic
    /// first.
    pub files: &'static [(&'static str, &'static str)],
}

/// The sketch the microcontroller examples run.
const POT_LED_SKETCH: (&str, &str) = (
    "pot_led/pot_led.ino",
    include_str!("../../../examples/schematics/pot_led/pot_led.ino"),
);

/// The examples, simplest first.
pub const EXAMPLES: &[Example] = &[
    Example {
        name: "RC filter",
        description: "A resistor charges a capacitor: probe the capacitor and watch its voltage \
                      rise.",
        files: &[(
            "rc_filter.simf",
            include_str!("../../../examples/schematics/rc_filter.simf"),
        )],
    },
    Example {
        name: "Voltage divider",
        description: "A resistor above a potentiometer: turn the knob while it plays.",
        files: &[(
            "divider_pot.simf",
            include_str!("../../../examples/schematics/divider_pot.simf"),
        )],
    },
    Example {
        name: "Arduino Uno: knob and LED",
        description: "A sketch reads a knob on A0 and sets an LED's brightness on D9 \
                      (arduino-cli builds it).",
        files: &[
            (
                "uno_pot_led.simf",
                include_str!("../../../examples/schematics/uno_pot_led.simf"),
            ),
            POT_LED_SKETCH,
        ],
    },
    Example {
        name: "Arduino Uno: keypad and display",
        description: "Press a key on the keypad: its digit comes in on a 4-digit \
                      7-segment display.",
        files: &[
            (
                "keypad_display.simf",
                include_str!("../../../examples/schematics/keypad_display.simf"),
            ),
            (
                "keypad_display/keypad_display.ino",
                include_str!("../../../examples/schematics/keypad_display/keypad_display.ino"),
            ),
        ],
    },
    Example {
        name: "Arduino Uno: motor and servo",
        description: "A knob sets a motor's speed and direction, through an L298N module, and \
                      points an SG90 servo.",
        files: &[
            (
                "motor_servo.simf",
                include_str!("../../../examples/schematics/motor_servo.simf"),
            ),
            (
                "motor_servo/motor_servo.ino",
                include_str!("../../../examples/schematics/motor_servo/motor_servo.ino"),
            ),
        ],
    },
    Example {
        name: "ATmega328P: knob and LED",
        description: "The same sketch on a bare ATmega328P chip.",
        files: &[
            (
                "pot_led.simf",
                include_str!("../../../examples/schematics/pot_led.simf"),
            ),
            POT_LED_SKETCH,
        ],
    },
    Example {
        name: "Arduino Nano: knob and LED",
        description: "A knob on A7, one of the two inputs an Uno has not, sets an LED's \
                      brightness on D3.",
        files: &[
            (
                "nano_knob.simf",
                include_str!("../../../examples/schematics/nano_knob.simf"),
            ),
            (
                "nano_knob/nano_knob.ino",
                include_str!("../../../examples/schematics/nano_knob/nano_knob.ino"),
            ),
        ],
    },
    Example {
        name: "Arduino Mega: two boards on a serial line",
        description: "A knob on the Mega's A15 dims an LED on an Uno, over Serial1.",
        files: &[
            (
                "mega_uno.simf",
                include_str!("../../../examples/schematics/mega_uno.simf"),
            ),
            (
                "mega_knob/mega_knob.ino",
                include_str!("../../../examples/schematics/mega_knob/mega_knob.ino"),
            ),
            (
                "uno_lamp/uno_lamp.ino",
                include_str!("../../../examples/schematics/uno_lamp/uno_lamp.ino"),
            ),
        ],
    },
    Example {
        name: "ESP32 DevKit: knob and LED",
        description: "An Arduino sketch reads a knob on D34, dims an LED on D26 and prints \
                      the voltage; BOOT holds the board's blue LED on.",
        files: &[
            (
                "esp32_knob.simf",
                include_str!("../../../examples/schematics/esp32_knob.simf"),
            ),
            (
                "esp32_knob/esp32_knob.ino",
                include_str!("../../../examples/schematics/esp32_knob/esp32_knob.ino"),
            ),
        ],
    },
    Example {
        name: "ESP32-C3 DevKit: blink, button and Serial",
        description: "A Rust program blinks an LED on IO4, counts on UART0 and prints \
                      \"button\" when BOOT is pressed (cargo builds it).",
        files: &[
            (
                "c3_devkit_blink.simf",
                include_str!("../../../examples/schematics/c3_devkit_blink.simf"),
            ),
            (
                "c3_blink/Cargo.toml",
                include_str!("../../../examples/schematics/c3_blink/Cargo.toml"),
            ),
            (
                "c3_blink/Cargo.lock",
                include_str!("../../../examples/schematics/c3_blink/Cargo.lock"),
            ),
            (
                "c3_blink/.cargo/config.toml",
                include_str!("../../../examples/schematics/c3_blink/.cargo/config.toml"),
            ),
            (
                "c3_blink/rust-toolchain.toml",
                include_str!("../../../examples/schematics/c3_blink/rust-toolchain.toml"),
            ),
            (
                "c3_blink/.gitignore",
                include_str!("../../../examples/schematics/c3_blink/.gitignore"),
            ),
            (
                "c3_blink/src/main.rs",
                include_str!("../../../examples/schematics/c3_blink/src/main.rs"),
            ),
        ],
    },
    Example {
        name: "ESP32-C3 DevKit: a web page over Wi-Fi",
        description: "A Rust program makes a Wi-Fi network and serves a page with a button for \
                      the LED and the knob's reading: open it in your browser (cargo builds \
                      it).",
        files: &[
            (
                "c3_web.simf",
                include_str!("../../../examples/schematics/c3_web.simf"),
            ),
            (
                "c3_web/Cargo.toml",
                include_str!("../../../examples/schematics/c3_web/Cargo.toml"),
            ),
            (
                "c3_web/Cargo.lock",
                include_str!("../../../examples/schematics/c3_web/Cargo.lock"),
            ),
            (
                "c3_web/.cargo/config.toml",
                include_str!("../../../examples/schematics/c3_web/.cargo/config.toml"),
            ),
            (
                "c3_web/rust-toolchain.toml",
                include_str!("../../../examples/schematics/c3_web/rust-toolchain.toml"),
            ),
            (
                "c3_web/.gitignore",
                include_str!("../../../examples/schematics/c3_web/.gitignore"),
            ),
            (
                "c3_web/src/main.rs",
                include_str!("../../../examples/schematics/c3_web/src/main.rs"),
            ),
            (
                "c3_web/src/dhcp.rs",
                include_str!("../../../examples/schematics/c3_web/src/dhcp.rs"),
            ),
            (
                "c3_web/src/index.html",
                include_str!("../../../examples/schematics/c3_web/src/index.html"),
            ),
        ],
    },
    Example {
        name: "Every symbol",
        description: "Every element's symbol and a sample of the components', side by side.",
        files: &[(
            "symbols.simf",
            include_str!("../../../examples/schematics/symbols.simf"),
        )],
    },
];

impl Example {
    /// The schematic's file name.
    pub fn file(&self) -> &'static str {
        self.files[0].0
    }

    /// The schematic.
    pub fn schematic(&self) -> Schematic {
        Schematic::parse(self.files[0].1).expect("the examples are read in the tests")
    }

    /// Writes its files into `folder` (made if missing) and returns the schematic's path.
    /// A file already there with the same text is kept as it is; one with other text is
    /// never written over: then nothing is written, and the error says so.
    pub fn copy_to(&self, folder: &Path) -> Result<PathBuf, String> {
        for (name, text) in self.files {
            let path = folder.join(name);
            if let Ok(there) = std::fs::read(&path)
                && there != text.as_bytes()
            {
                return Err(format!(
                    "{name} is already in {} and has been changed: pick another folder, or \
                     open the schematic there with Open…",
                    folder.display()
                ));
            }
        }
        for (name, text) in self.files {
            let path = folder.join(name);
            if path.exists() {
                continue;
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Cannot make {}: {e}", parent.display()))?;
            }
            std::fs::write(&path, text)
                .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        }
        Ok(folder.join(self.file()))
    }
}

/// Where a copy of an example is suggested: `Documents\SimF\examples` in the user's
/// home folder, if it has one.
pub fn suggested_folder() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join("Documents/SimF/examples"))
}
