//! Finding component files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ComponentError;
use crate::def::{ComponentDef, Origin, ParameterKind, PartKind};
use crate::read::is_component;

/// How deep components may nest. Deeper than this is almost certainly a component that
/// contains itself through a chain the cycle check does not see.
const MAX_DEPTH: usize = 50;

/// The file `library/components/<file>`, built in.
macro_rules! shipped {
    ($file:literal) => {
        Shipped {
            file: $file,
            text: include_str!(concat!("../../../library/components/", $file)),
        }
    };
}

/// A component file built into SimF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shipped {
    /// The file's name, such as `ntc.toml`.
    pub file: &'static str,
    /// Its text.
    pub text: &'static str,
}

/// The components shipped with SimF, built into the program so that they work from
/// any folder: the files of `library/components`.
pub static SHIPPED: &[Shipped] = &[
    shipped!("arduino_uno.toml"),
    shipped!("arduino_nano.toml"),
    shipped!("arduino_mega.toml"),
    shipped!("atmega328p.toml"),
    shipped!("atmega2560.toml"),
    shipped!("esp32.toml"),
    shipped!("esp32_devkit_v1.toml"),
    shipped!("esp32c3.toml"),
    shipped!("esp32c3_devkit.toml"),
    shipped!("74hc00.toml"),
    shipped!("74hc02.toml"),
    shipped!("74hc04.toml"),
    shipped!("74hc08.toml"),
    shipped!("74hc10.toml"),
    shipped!("74hc107.toml"),
    shipped!("74hc11.toml"),
    shipped!("74hc112.toml"),
    shipped!("74hc125.toml"),
    shipped!("74hc126.toml"),
    shipped!("74hc132.toml"),
    shipped!("74hc14.toml"),
    shipped!("74hc164.toml"),
    shipped!("74hc165.toml"),
    shipped!("74hc20.toml"),
    shipped!("74hc21.toml"),
    shipped!("74hc244.toml"),
    shipped!("74hc27.toml"),
    shipped!("74hc30.toml"),
    shipped!("74hc32.toml"),
    shipped!("74hc4002.toml"),
    shipped!("74hc4075.toml"),
    shipped!("74hc4511.toml"),
    shipped!("74hc595.toml"),
    shipped!("74hc73.toml"),
    shipped!("74hc74.toml"),
    shipped!("74hc86.toml"),
    shipped!("ac_ammeter.toml"),
    shipped!("ac_voltmeter.toml"),
    shipped!("dc_ammeter.toml"),
    shipped!("dc_voltmeter.toml"),
    shipped!("led.toml"),
    shipped!("lm358.toml"),
    shipped!("opamp.toml"),
    shipped!("lm358_simple.toml"),
    shipped!("lm741_simple.toml"),
    shipped!("ntc.toml"),
    shipped!("oscilloscope.toml"),
    shipped!("potentiometer.toml"),
    shipped!("push_button.toml"),
    shipped!("relay.toml"),
    shipped!("signal_generator.toml"),
    shipped!("timer555.toml"),
    shipped!("toggle_switch.toml"),
    shipped!("slide_switch.toml"),
    shipped!("keypad_4x4.toml"),
    shipped!("keypad_4x3.toml"),
    shipped!("2n2222.toml"),
    shipped!("lm35.toml"),
    shipped!("ldr.toml"),
    shipped!("sharp_ir.toml"),
    shipped!("adc0808.toml"),
    shipped!("dht11.toml"),
    shipped!("dht22.toml"),
    shipped!("ds18b20.toml"),
    shipped!("bmp280.toml"),
    shipped!("bme280.toml"),
    shipped!("mpu6050.toml"),
    shipped!("load_cell.toml"),
    shipped!("hx711.toml"),
    shipped!("ina219.toml"),
    shipped!("ds1307.toml"),
    shipped!("ds3231.toml"),
    shipped!("seven_segment.toml"),
    shipped!("seven_segment_4.toml"),
    shipped!("dc_motor.toml"),
    shipped!("l298n.toml"),
    shipped!("l298n_module.toml"),
    shipped!("servo.toml"),
    shipped!("sg90.toml"),
    shipped!("stepper_bipolar.toml"),
    shipped!("stepper_unipolar.toml"),
    shipped!("stepper_28byj48.toml"),
    shipped!("uln2003a.toml"),
    shipped!("uln2003_module.toml"),
    shipped!("hc_sr04.toml"),
    shipped!("level_converter.toml"),
    shipped!("lcd_16x2.toml"),
    shipped!("lcd_16x2_i2c.toml"),
    shipped!("lcd_20x4.toml"),
    shipped!("lcd_20x4_i2c.toml"),
    shipped!("oled_128x64.toml"),
    shipped!("ws2812.toml"),
    shipped!("ws2812_strip_8.toml"),
    shipped!("ws2812_ring_16.toml"),
    shipped!("ws2812_matrix_8x8.toml"),
    shipped!("pcf8574.toml"),
    shipped!("ua741.toml"),
    shipped!("max7219_matrix.toml"),
    shipped!("tm1637_display.toml"),
    shipped!("ir_receiver.toml"),
    shipped!("pir_sensor.toml"),
    shipped!("flame_sensor.toml"),
    shipped!("sound_sensor.toml"),
    shipped!("obstacle_sensor.toml"),
    shipped!("line_sensor.toml"),
    shipped!("soil_sensor.toml"),
    shipped!("joystick.toml"),
    shipped!("rotary_encoder.toml"),
    shipped!("dip_switch_8.toml"),
    shipped!("rgb_led.toml"),
    shipped!("led_bar_10.toml"),
    shipped!("buzzer_active.toml"),
    shipped!("buzzer_passive.toml"),
    shipped!("relay_module.toml"),
    shipped!("a4988.toml"),
    shipped!("l293d.toml"),
    shipped!("1n4007.toml"),
    shipped!("1n4148.toml"),
    shipped!("1n5819.toml"),
    shipped!("zener.toml"),
    shipped!("bc547.toml"),
    shipped!("bc557.toml"),
    shipped!("2n3904.toml"),
    shipped!("2n3906.toml"),
    shipped!("tip120.toml"),
    shipped!("2n7000.toml"),
    shipped!("irlz44n.toml"),
    shipped!("irf540n.toml"),
    shipped!("pc817.toml"),
    shipped!("lm7805.toml"),
    shipped!("ams1117_33.toml"),
    shipped!("lm317.toml"),
    shipped!("lm393.toml"),
    shipped!("lm339.toml"),
];

/// The file `library/symbols/<file>`, built in.
macro_rules! shipped_symbol {
    ($file:literal) => {
        Shipped {
            file: $file,
            text: include_str!(concat!("../../../library/symbols/", $file)),
        }
    };
}

/// The symbols of the built-in elements (and of ground), shipped with SimF: the files
/// of `library/symbols`, read with [`SymbolDef::parse`](crate::SymbolDef::parse).
pub static SHIPPED_SYMBOLS: &[Shipped] = &[
    shipped_symbol!("behavioral.toml"),
    shipped_symbol!("capacitor.toml"),
    shipped_symbol!("cccs.toml"),
    shipped_symbol!("ccvs.toml"),
    shipped_symbol!("current_source.toml"),
    shipped_symbol!("current_switch.toml"),
    shipped_symbol!("diode.toml"),
    shipped_symbol!("ground.toml"),
    shipped_symbol!("inductor.toml"),
    shipped_symbol!("nmos.toml"),
    shipped_symbol!("npn.toml"),
    shipped_symbol!("pmos.toml"),
    shipped_symbol!("pnp.toml"),
    shipped_symbol!("resistor.toml"),
    shipped_symbol!("vccs.toml"),
    shipped_symbol!("vcvs.toml"),
    shipped_symbol!("voltage_source.toml"),
    shipped_symbol!("voltage_switch.toml"),
];

/// The shipped symbol `name` (the file `<name>.toml`, in any case).
pub fn shipped_symbol(name: &str) -> Option<&'static Shipped> {
    SHIPPED_SYMBOLS.iter().find(|s| {
        s.file
            .strip_suffix(".toml")
            .is_some_and(|f| f.eq_ignore_ascii_case(name))
    })
}

/// Where component files are looked for: folders in order, then the components shipped
/// with SimF.
///
/// The component `name` is the file `<name>.toml`; names are not case-sensitive, as in
/// netlists. A component that uses another as a subcomponent looks for it next to its
/// own file first (in the shipped library, for a shipped one), then as usual.
#[derive(Debug, Clone, PartialEq)]
pub struct Library {
    folders: Vec<PathBuf>,
    shipped: &'static [Shipped],
}

/// Where a component was found.
enum Found {
    File(PathBuf),
    Shipped(&'static Shipped),
}

impl Library {
    /// Looks in `folders`, in order, then in the components shipped with SimF.
    pub fn new(folders: Vec<PathBuf>) -> Self {
        Self::with_shipped(folders, SHIPPED)
    }

    /// Looks in `folders`, then in `shipped` instead of SimF's own components.
    pub fn with_shipped(folders: Vec<PathBuf>, shipped: &'static [Shipped]) -> Self {
        Self { folders, shipped }
    }

    /// The folders looked in, in order.
    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// The component `name`, read and checked, with every subcomponent found: `None` if
    /// there is no such file.
    pub fn load(&self, name: &str) -> Option<Result<Arc<ComponentDef>, ComponentError>> {
        let found = self.find(name, &Origin::Text)?;
        Some(self.load_found(found, &mut Vec::new()))
    }

    /// Where the component `name` was looked for, for messages: "`a/ntc.toml`,
    /// `b/ntc.toml` and the components shipped with SimF".
    pub fn places(&self, name: &str) -> String {
        self.places_near(name, &Origin::Text)
    }

    fn places_near(&self, name: &str, near: &Origin) -> String {
        let file = format!("{name}.toml");
        let mut places: Vec<String> = Vec::new();
        if let Origin::File(path) = near
            && let Some(dir) = path.parent()
        {
            places.push(format!("`{}`", dir.join(&file).display()));
        }
        for folder in &self.folders {
            places.push(format!("`{}`", folder.join(&file).display()));
        }
        places.push("the components shipped with SimF".into());
        match places.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
            None => String::new(),
        }
    }

    /// Every component the library has, one per name (the first found, as
    /// [`Library::load`] would), sorted by name; and the errors of the files that are
    /// meant as components but cannot be read. TOML files without a `[component]` table
    /// are not components and are left out.
    pub fn list(&self) -> (Vec<Arc<ComponentDef>>, Vec<ComponentError>) {
        let mut errors = Vec::new();
        // Every file meant as a component, in lookup order.
        let mut candidates: Vec<(String, Found)> = Vec::new();
        for folder in &self.folders {
            for path in toml_files(folder) {
                match std::fs::read_to_string(&path) {
                    Ok(text) if is_component(&text) => {
                        candidates.push((stem(&path).to_string(), Found::File(path)));
                    }
                    Ok(_) => {}
                    Err(e) => errors.push(ComponentError {
                        file: path.display().to_string(),
                        line: 0,
                        message: format!("cannot read it: {e}"),
                    }),
                }
            }
        }
        for shipped in self.shipped.iter().filter(|s| is_component(s.text)) {
            candidates.push((
                stem(Path::new(shipped.file)).to_string(),
                Found::Shipped(shipped),
            ));
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut components = Vec::new();
        for (stem, found) in candidates {
            if !seen.insert(stem.to_ascii_lowercase()) {
                continue;
            }
            match self.load_found(found, &mut Vec::new()) {
                Ok(def) => components.push(def),
                Err(e) => errors.push(e),
            }
        }
        components.sort_by_key(|c| c.name.to_ascii_lowercase());
        (components, errors)
    }

    /// Where the component `name` is, looking next to `near` first.
    fn find(&self, name: &str, near: &Origin) -> Option<Found> {
        match near {
            Origin::File(path) => {
                if let Some(path) = path.parent().and_then(|dir| file_in(dir, name)) {
                    return Some(Found::File(path));
                }
            }
            Origin::Shipped => {
                if let Some(shipped) = self.shipped_named(name) {
                    return Some(Found::Shipped(shipped));
                }
            }
            Origin::Text => {}
        }
        if let Some(path) = self.folders.iter().find_map(|f| file_in(f, name)) {
            return Some(Found::File(path));
        }
        self.shipped_named(name).map(Found::Shipped)
    }

    fn shipped_named(&self, name: &str) -> Option<&'static Shipped> {
        self.shipped
            .iter()
            .find(|s| stem(Path::new(s.file)).eq_ignore_ascii_case(name))
    }

    /// Reads the component at `found` and the components it uses. `stack` holds the
    /// components being read, outermost first, to find one that contains itself.
    fn load_found(
        &self,
        found: Found,
        stack: &mut Vec<String>,
    ) -> Result<Arc<ComponentDef>, ComponentError> {
        let mut def = read(found)?;
        stack.push(def.name.clone());
        let resolved = self.resolve(&mut def, stack);
        stack.pop();
        resolved.map(|()| Arc::new(def))
    }

    /// Finds the definition of every subcomponent of `def` and checks how it is used.
    fn resolve(
        &self,
        def: &mut ComponentDef,
        stack: &mut Vec<String>,
    ) -> Result<(), ComponentError> {
        let origin = def.origin.clone();
        let file = def.file.clone();
        let own = def.name.clone();
        let texts: Vec<String> = def
            .parameters
            .iter()
            .filter(|p| p.kind == ParameterKind::Text)
            .map(|p| p.name.clone())
            .collect();
        for part in &mut def.parts {
            let lines = part.lines.clone();
            let label = format!("[[subcomponent]] `{}`", part.name);
            let PartKind::Subcomponent {
                component,
                connect,
                parameters,
                definition,
            } = &mut part.kind
            else {
                continue;
            };
            let error = |line: usize, message: String| ComponentError {
                file: file.clone(),
                line,
                message,
            };
            if stack.iter().any(|s| s.eq_ignore_ascii_case(component)) {
                let chain: Vec<&str> = stack
                    .iter()
                    .map(String::as_str)
                    .chain([component.as_str()])
                    .collect();
                return Err(error(
                    lines.component,
                    format!("`{component}` contains itself ({})", chain.join(", ")),
                ));
            }
            if stack.len() >= MAX_DEPTH {
                return Err(error(
                    lines.component,
                    format!("components are nested more than {MAX_DEPTH} deep"),
                ));
            }
            let Some(found) = self.find(component, &origin) else {
                return Err(error(
                    lines.component,
                    format!(
                        "there is no component `{component}` (looked for {})",
                        self.places_near(component, &origin)
                    ),
                ));
            };
            let nested = self.load_found(found, stack)?;
            for (pin, _) in connect.iter() {
                if !nested.pins.iter().any(|p| p.eq_ignore_ascii_case(pin)) {
                    return Err(error(
                        lines.connect,
                        format!(
                            "the `connect` of {label}: `{pin}` is not a pin of `{}` ({})",
                            nested.name,
                            nested.pins.join(", ")
                        ),
                    ));
                }
            }
            if let Some(pin) = nested
                .pins
                .iter()
                .find(|pin| !connect.iter().any(|(p, _)| p.eq_ignore_ascii_case(pin)))
            {
                return Err(error(
                    lines.connect,
                    format!(
                        "{label} leaves the pin `{pin}` of `{}` unconnected; connect every pin in `connect`",
                        nested.name
                    ),
                ));
            }
            for (k, (name, _)) in parameters.iter().enumerate() {
                if nested.parameter(name).is_none() {
                    let known: Vec<&str> =
                        nested.parameters.iter().map(|p| p.name.as_str()).collect();
                    let known = if known.is_empty() {
                        "it has no parameters".to_string()
                    } else {
                        format!("its parameters are {}", known.join(", "))
                    };
                    return Err(error(
                        lines.parameters.get(k).copied().unwrap_or(part.line),
                        format!(
                            "the `parameters` of {label}: `{}` has no parameter `{name}`; {known}",
                            nested.name
                        ),
                    ));
                }
            }
            // A text goes to a text parameter, named; a formula to a number.
            for (k, (name, value)) in parameters.iter().enumerate() {
                let line = lines.parameters.get(k).copied().unwrap_or(part.line);
                let target = nested.parameter(name).map(|p| p.kind);
                let passed = texts
                    .iter()
                    .find(|t| t.eq_ignore_ascii_case(value.text.trim()));
                match (target, passed) {
                    (Some(ParameterKind::Text), None) => {
                        return Err(error(
                            line,
                            format!(
                                "the parameter `{name}` of {label} is text: give it the name of a text parameter of `{own}`"
                            ),
                        ));
                    }
                    (Some(ParameterKind::Number), Some(text)) => {
                        return Err(error(
                            line,
                            format!(
                                "the parameter `{name}` of {label} is a number, but `{text}` is a text parameter"
                            ),
                        ));
                    }
                    _ => {}
                }
            }
            if let Some(missing) = nested.parameters.iter().find(|p| {
                p.kind == ParameterKind::Text
                    && p.default.is_none()
                    && !parameters
                        .iter()
                        .any(|(n, _)| n.eq_ignore_ascii_case(&p.name))
            }) {
                return Err(error(
                    part.line,
                    format!(
                        "{label} gives no value to the text parameter `{}` of `{}`, which has no default; give it in `parameters`",
                        missing.name, nested.name
                    ),
                ));
            }
            *definition = Some(nested);
        }
        Ok(())
    }
}

/// Reads one component file and checks that it defines the component it is named
/// after.
fn read(found: Found) -> Result<ComponentDef, ComponentError> {
    let (text, file, origin, stem) = match found {
        Found::File(path) => {
            let file = path.display().to_string();
            let bytes = std::fs::read(&path).map_err(|e| ComponentError {
                file: file.clone(),
                line: 0,
                message: format!("cannot read it: {e}"),
            })?;
            let text = String::from_utf8(bytes).map_err(|_| ComponentError {
                file: file.clone(),
                line: 0,
                message: "it is not UTF-8 text, which TOML files must be".into(),
            })?;
            let stem = stem(&path).to_string();
            (text, file, Origin::File(path), stem)
        }
        Found::Shipped(shipped) => (
            shipped.text.to_string(),
            format!("{} (shipped with SimF)", shipped.file),
            Origin::Shipped,
            stem(Path::new(shipped.file)).to_string(),
        ),
    };
    let mut def = ComponentDef::parse(&text, &file)?;
    def.origin = origin;
    if !def.name.eq_ignore_ascii_case(&stem) {
        return Err(ComponentError {
            file,
            line: def.name_line,
            message: format!(
                "the file defines the component `{}`; name the file `{}.toml` or the component `{stem}`",
                def.name, def.name
            ),
        });
    }
    Ok(def)
}

/// The name of a file without its extension.
fn stem(path: &Path) -> &str {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or("")
}

/// The `.toml` files in `folder`, sorted by name.
fn toml_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
        })
        .collect();
    files.sort();
    files
}

/// The file `<name>.toml` in `folder`, in any case; one whose case matches exactly
/// first.
fn file_in(folder: &Path, name: &str) -> Option<PathBuf> {
    let matching: Vec<PathBuf> = toml_files(folder)
        .into_iter()
        .filter(|p| stem(p).eq_ignore_ascii_case(name))
        .collect();
    matching
        .iter()
        .find(|p| stem(p) == name)
        .or(matching.first())
        .cloned()
}
