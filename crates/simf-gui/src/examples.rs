//! The examples of the start page and of the File menu, built into the program: each is opened as a copy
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

/// The files of an example, from `examples/schematics`.
macro_rules! files {
    ($($file:literal),+ $(,)?) => {
        &[$((
            $file,
            include_str!(concat!("../../../examples/schematics/", $file)),
        )),+]
    };
}

/// How many of [`EXAMPLES`] the start page shows: the first ones.
pub const ON_START_PAGE: usize = 12;

/// The examples: those of the start page, then those only in File › Examples › More.
pub const EXAMPLES: &[Example] = &[
    Example {
        name: "Night light",
        description: "A photoresistor, a comparator and a MOSFET: turn the light down and the \
                      LED goes on.",
        files: files!["night_light.simf",],
    },
    Example {
        name: "Level meter",
        description: "Turn the knob: four comparators light four lamps, one after the other.",
        files: files!["level_meter.simf",],
    },
    Example {
        name: "Arduino Uno: traffic lights",
        description: "Press the button to cross: the cars stop, and a buzzer beeps while you may walk.",
        files: files!["traffic_lights.simf", "traffic_lights/traffic_lights.ino",],
    },
    Example {
        name: "Arduino Uno: weather display",
        description: "A DHT22 sensor and a 16x2 display: warm the sensor and read it.",
        files: files![
            "weather_display.simf",
            "weather_display/weather_display.ino",
        ],
    },
    Example {
        name: "Arduino Uno: parking sensor",
        description: "Bring the wall nearer to the ultrasonic sensor: it beeps faster and shows the distance.",
        files: files!["parking_sensor.simf", "parking_sensor/parking_sensor.ino",],
    },
    Example {
        name: "ESP32: spirit level",
        description: "Tilt the motion sensor: the bubble moves on an 8x8 matrix of lights.",
        files: files!["bubble_level.simf", "bubble_level/bubble_level.ino",],
    },
    Example {
        name: "ESP32-C3 DevKit: blink, button and Serial",
        description: "A Rust program blinks an LED on IO4, counts on UART0 and prints \
                      \"button\" when BOOT is pressed (cargo builds it).",
        files: files![
            "c3_devkit_blink.simf",
            "c3_blink/Cargo.toml",
            "c3_blink/Cargo.lock",
            "c3_blink/.cargo/config.toml",
            "c3_blink/rust-toolchain.toml",
            "c3_blink/.gitignore",
            "c3_blink/src/main.rs",
        ],
    },
    Example {
        name: "ESP32: a smart room on a web page",
        description: "The board serves a page with styles, scripts and a graph: colour the lights, move the blind, or let it follow the light and the heat.",
        files: files![
            "smart_room.simf",
            "smart_room/smart_room.ino",
            "smart_room/page.h",
            "smart_room/style.h",
            "smart_room/script.h",
        ],
    },
    Example {
        name: "ESP32-C3 DevKit: thermostat",
        description: "Set the temperature with the buttons or on its web page: a relay switches the heater, a display shows it, and the flash remembers it.",
        files: files![
            "thermostat.simf",
            "thermostat/thermostat.ino",
            "thermostat/page.h",
            "thermostat/style.h",
            "thermostat/script.h",
            "thermostat/screen.h",
        ],
    },
    Example {
        name: "ESP32: a car driven by Bluetooth",
        description: "Drive two motors from the Phone tab, with lights and a horn: it stops by itself before a wall.",
        files: files!["robot_car.simf", "robot_car/robot_car.ino",],
    },
    Example {
        name: "ESP32: a console by Bluetooth",
        description: "Write help in the Phone tab: commands for a colour lamp, tunes, a timer and the knob.",
        files: files!["console.simf", "console/console.ino",],
    },
    Example {
        name: "Two ESP32: a camera head and its remote",
        description: "A joystick on one board points the two servos of the other, with no wire between them: the distance comes back to its display.",
        files: files![
            "camera.simf",
            "camera_remote/camera_remote.ino",
            "camera_remote/messages.h",
            "camera_remote/screen.h",
            "camera_head/camera_head.ino",
            "camera_head/messages.h",
        ],
    },
    Example {
        name: "Arduino Uno: ring of lights",
        description: "16 lights of any colour: turn the encoder for the speed, press it for the next show.",
        files: files!["light_ring.simf", "light_ring/light_ring.ino",],
    },
    Example {
        name: "Arduino Uno: lamp with a remote control",
        description: "Press the remote's keys: an infrared receiver changes the lamp's colour.",
        files: files!["remote_lamp.simf", "remote_lamp/remote_lamp.ino",],
    },
    Example {
        name: "Arduino Uno: motor and servo",
        description: "A knob sets a motor's speed and direction, through an L298N module, and \
                      points an SG90 servo.",
        files: files!["motor_servo.simf", "motor_servo/motor_servo.ino",],
    },
    Example {
        name: "Arduino Uno: joystick and stepper",
        description: "A joystick turns a stepper motor through an A4988 driver, and its button \
                      takes it back.",
        files: files![
            "joystick_stepper.simf",
            "joystick_stepper/joystick_stepper.ino",
        ],
    },
    Example {
        name: "ESP32-C3 DevKit: a web page over Wi-Fi",
        description: "A Rust program makes a Wi-Fi network and serves a page with a button for \
                      the LED and the knob's reading: open it in your browser (cargo builds \
                      it).",
        files: files![
            "c3_web.simf",
            "c3_web/Cargo.toml",
            "c3_web/Cargo.lock",
            "c3_web/.cargo/config.toml",
            "c3_web/rust-toolchain.toml",
            "c3_web/.gitignore",
            "c3_web/src/main.rs",
            "c3_web/src/dhcp.rs",
            "c3_web/src/index.html",
        ],
    },
    Example {
        name: "ESP32-C3 DevKit: battery monitor by Bluetooth",
        description: "A Rust program measures a lithium cell, tells the phone its voltage and level, and warns when it is low (cargo builds it).",
        files: files![
            "battery_monitor.simf",
            "battery_monitor/Cargo.toml",
            "battery_monitor/Cargo.lock",
            "battery_monitor/.cargo/config.toml",
            "battery_monitor/rust-toolchain.toml",
            "battery_monitor/.gitignore",
            "battery_monitor/src/main.rs",
        ],
    },
    Example {
        name: "RC filter",
        description: "A resistor charges a capacitor: probe the capacitor and watch its voltage \
                      rise.",
        files: files!["rc_filter.simf",],
    },
    Example {
        name: "Voltage divider",
        description: "A resistor above a potentiometer: turn the knob while it plays.",
        files: files!["divider_pot.simf",],
    },
    Example {
        name: "Arduino Uno: knob and LED",
        description: "A sketch reads a knob on A0 and sets an LED's brightness on D9 \
                      (arduino-cli builds it).",
        files: files!["uno_pot_led.simf", "pot_led/pot_led.ino",],
    },
    Example {
        name: "Arduino Uno: keypad and display",
        description: "Press a key on the keypad: its digit comes in on a 4-digit \
                      7-segment display.",
        files: files!["keypad_display.simf", "keypad_display/keypad_display.ino",],
    },
    Example {
        name: "ATmega328P: knob and LED",
        description: "The same sketch on a bare ATmega328P chip.",
        files: files!["pot_led.simf", "pot_led/pot_led.ino",],
    },
    Example {
        name: "Arduino Nano: knob and LED",
        description: "A knob on A7, one of the two inputs an Uno has not, sets an LED's \
                      brightness on D3.",
        files: files!["nano_knob.simf", "nano_knob/nano_knob.ino",],
    },
    Example {
        name: "Arduino Mega: two boards on a serial line",
        description: "A knob on the Mega's A15 dims an LED on an Uno, over Serial1.",
        files: files![
            "mega_uno.simf",
            "mega_knob/mega_knob.ino",
            "uno_lamp/uno_lamp.ino",
        ],
    },
    Example {
        name: "ESP32 DevKit: knob and LED",
        description: "An Arduino sketch reads a knob on D34, dims an LED on D26 and prints \
                      the voltage; BOOT holds the board's blue LED on.",
        files: files!["esp32_knob.simf", "esp32_knob/esp32_knob.ino",],
    },
    Example {
        name: "Every symbol",
        description: "Every element's symbol and a sample of the components', side by side.",
        files: files!["symbols.simf",],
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

    /// Whether `folder` has its schematic already.
    pub fn is_in(&self, folder: &Path) -> bool {
        folder.join(self.file()).is_file()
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
/// home folder, if it has one; `examples` in a portable SimF's own.
pub fn suggested_folder() -> Option<PathBuf> {
    if let Some(folder) = simf_mcu::host::portable_folder() {
        return Some(folder.join("examples"));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join("Documents/SimF/examples"))
}
