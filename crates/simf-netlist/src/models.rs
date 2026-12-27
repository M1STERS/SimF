//! `.model` definitions, read into the parameters of each device family.

use std::collections::HashMap;

use simf_core::SimError;
use simf_devices::{
    BjtModel, BjtPolarity, DiodeModel, MosModel, MosPolarity, SmoothSwitchModel, SwitchKind,
    SwitchModel,
};

use crate::ast::ModelDef;
use crate::build::BuildError;
use simf_expr::parse_value;

/// The netlist's `.model`s, by lowercased name.
#[derive(Debug, Default)]
pub(crate) struct Models {
    diodes: HashMap<String, DiodeModel>,
    switches: HashMap<String, SwitchModel>,
    smooth_switches: HashMap<String, SmoothSwitchModel>,
    resistors: HashMap<String, ResistorModel>,
    bjts: HashMap<String, BjtModel>,
    mosfets: HashMap<String, MosModel>,
    /// The type (`d`, `sw`...) of every model, for messages about using the wrong one.
    kinds: HashMap<String, String>,
}

impl Models {
    /// Reads and checks every `.model`. Errors point at the `.model` line.
    pub fn read(defs: &[ModelDef]) -> Result<Self, BuildError> {
        let mut models = Self::default();
        for def in defs {
            let key = def.name.to_ascii_lowercase();
            if models.kinds.insert(key.clone(), def.kind.clone()).is_some() {
                return Err(error(def, "is defined more than once".into()));
            }
            match def.kind.as_str() {
                "d" => {
                    let model = read(def, DiodeModel::default(), DiodeModel::set)?;
                    model.validate().map_err(|r| error(def, r))?;
                    models.diodes.insert(key, model);
                }
                "sw" | "csw" => {
                    let kind = if def.kind == "sw" {
                        SwitchKind::Voltage
                    } else {
                        SwitchKind::Current
                    };
                    let model = read(def, SwitchModel::new(kind), SwitchModel::set)?;
                    model.validate().map_err(|r| error(def, r))?;
                    models.switches.insert(key, model);
                }
                "vswitch" | "iswitch" => {
                    let kind = if def.kind == "vswitch" {
                        SwitchKind::Voltage
                    } else {
                        SwitchKind::Current
                    };
                    let model = read(def, SmoothSwitchModel::new(kind), SmoothSwitchModel::set)?;
                    model.validate().map_err(|r| error(def, r))?;
                    models.smooth_switches.insert(key, model);
                }
                "res" => {
                    let model = read(def, ResistorModel::default(), ResistorModel::set)?;
                    model.validate().map_err(|r| error(def, r))?;
                    models.resistors.insert(key, model);
                }
                "npn" | "pnp" => {
                    let polarity = if def.kind == "npn" {
                        BjtPolarity::Npn
                    } else {
                        BjtPolarity::Pnp
                    };
                    let model = read(def, BjtModel::new(polarity), BjtModel::set)?;
                    model.validate().map_err(|r| error(def, r))?;
                    models.bjts.insert(key, model);
                }
                "nmos" | "pmos" => {
                    let polarity = if def.kind == "nmos" {
                        MosPolarity::Nmos
                    } else {
                        MosPolarity::Pmos
                    };
                    let model = read(def, MosModel::new(polarity), MosModel::set)?;
                    model.validate().map_err(|r| error(def, r))?;
                    models.mosfets.insert(key, model);
                }
                // The parser only lets through the types above.
                other => {
                    return Err(error(def, format!("`{other}` models are not supported")));
                }
            }
        }
        Ok(models)
    }

    /// The diode model `name` used by `device`. A model named `D` without a `.model`
    /// line has every SPICE3 default, as LTspice's built-in `D` is used in its
    /// schematics.
    pub fn diode(&self, device: &str, name: &str) -> Result<DiodeModel, SimError> {
        match self.diodes.get(&name.to_ascii_lowercase()) {
            Some(model) => Ok(model.clone()),
            None if name.eq_ignore_ascii_case("d") && !self.has(name) => Ok(DiodeModel::default()),
            None => Err(self.missing(device, name, "D")),
        }
    }

    /// The switch model `name` used by `device`: `SW` for an `S` switch, `CSW` for `W`.
    pub fn switch(
        &self,
        device: &str,
        name: &str,
        kind: SwitchKind,
    ) -> Result<SwitchModel, SimError> {
        let wanted = match kind {
            SwitchKind::Voltage => "SW or VSWITCH",
            SwitchKind::Current => "CSW or ISWITCH",
        };
        self.switches
            .get(&name.to_ascii_lowercase())
            .filter(|m| m.kind == kind)
            .cloned()
            .ok_or_else(|| self.missing(device, name, wanted))
    }

    /// The PSpice switch model `name` (`VSWITCH` for `S`, `ISWITCH` for `W`), if there
    /// is one of that kind.
    pub fn smooth_switch(&self, name: &str, kind: SwitchKind) -> Option<SmoothSwitchModel> {
        self.smooth_switches
            .get(&name.to_ascii_lowercase())
            .filter(|m| m.kind == kind)
            .cloned()
    }

    /// The resistor model `name` used by `device`.
    pub fn resistor(&self, device: &str, name: &str) -> Result<ResistorModel, SimError> {
        self.resistors
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| self.missing(device, name, "RES"))
    }

    /// Whether `name` is an NPN or PNP model.
    pub fn is_bjt(&self, name: &str) -> bool {
        self.bjts.contains_key(&name.to_ascii_lowercase())
    }

    /// The bipolar transistor model `name` used by `device`.
    pub fn bjt(&self, device: &str, name: &str) -> Result<BjtModel, SimError> {
        self.bjts
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| self.missing(device, name, "NPN or PNP"))
    }

    /// The MOSFET model `name` used by `device`.
    pub fn mosfet(&self, device: &str, name: &str) -> Result<MosModel, SimError> {
        self.mosfets
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| self.missing(device, name, "NMOS or PMOS"))
    }

    fn has(&self, name: &str) -> bool {
        self.kinds.contains_key(&name.to_ascii_lowercase())
    }

    /// The error for a device whose model does not exist or has the wrong type.
    fn missing(&self, device: &str, name: &str, wanted: &str) -> SimError {
        let reason = match self.kinds.get(&name.to_ascii_lowercase()) {
            Some(kind) => format!(
                "`.model {name}` is a {} model, but {device} needs a {wanted} model",
                kind.to_ascii_uppercase()
            ),
            None => format!("there is no {wanted} `.model {name}` in the netlist"),
        };
        SimError::InvalidParameter {
            device: device.to_string(),
            reason,
        }
    }
}

/// SimF simulates at 27 °C, which is also the default nominal temperature `TNOM`.
const TEMPERATURE: f64 = 27.0;

/// A PSpice resistor model (`.model name RES(...)`). A resistor that names it has its
/// value multiplied by `R` and by a temperature factor:
///
/// - `1 + TC1·ΔT + TC2·ΔT²`, or `1.01^(TCE·ΔT)` when `TCE` is given, with
/// - `ΔT = T − T_MEASURED` (default 27 °C), and the resistor's temperature `T` is
///   `T_ABS` if given, else SimF's 27 °C plus `T_REL_GLOBAL`.
///
/// Without a temperature parameter the factor is 1, as at the nominal temperature.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResistorModel {
    r: f64,
    tc1: f64,
    tc2: f64,
    tce: Option<f64>,
    t_abs: Option<f64>,
    t_measured: f64,
    t_rel_global: f64,
}

impl Default for ResistorModel {
    fn default() -> Self {
        Self {
            r: 1.0,
            tc1: 0.0,
            tc2: 0.0,
            tce: None,
            t_abs: None,
            t_measured: TEMPERATURE,
            t_rel_global: 0.0,
        }
    }
}

impl ResistorModel {
    fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        match name.to_ascii_lowercase().as_str() {
            "r" => self.r = value,
            "tc1" => self.tc1 = value,
            "tc2" => self.tc2 = value,
            "tce" => self.tce = Some(value),
            "t_abs" => self.t_abs = Some(value),
            "t_measured" => self.t_measured = value,
            "t_rel_global" => self.t_rel_global = value,
            "t_rel_local" => {
                return Err(
                    "`T_REL_LOCAL` is not supported (it is relative to an AKO model)".into(),
                );
            }
            _ => {
                return Err(format!(
                    "`{}` is not a resistor model parameter (R, TC1, TC2, TCE, T_ABS, T_MEASURED, T_REL_GLOBAL)",
                    name.to_ascii_uppercase()
                ));
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), String> {
        if !(self.r.is_finite() && self.r > 0.0) {
            return Err(format!("R must be positive, got {}", self.r));
        }
        let factor = self.factor();
        if !(factor.is_finite() && factor > 0.0) {
            return Err(format!(
                "the temperature coefficients make the resistance factor {factor}, which is not positive"
            ));
        }
        Ok(())
    }

    /// The temperature factor at the resistor's temperature.
    fn factor(&self) -> f64 {
        let t = self.t_abs.unwrap_or(TEMPERATURE + self.t_rel_global);
        let dt = t - self.t_measured;
        match self.tce {
            Some(tce) => 1.01f64.powf(tce * dt),
            None => 1.0 + self.tc1 * dt + self.tc2 * dt * dt,
        }
    }

    /// The resistance of a resistor of value `value` with this model.
    pub(crate) fn resistance(&self, value: f64) -> f64 {
        value * self.r * self.factor()
    }
}

/// A `.model` error, reported at the model's line.
fn error(def: &ModelDef, reason: String) -> BuildError {
    BuildError {
        line: def.line,
        error: SimError::InvalidParameter {
            device: format!(".model {}", def.name),
            reason,
        },
    }
}

/// Applies every parameter of `def` to `model` with `set`.
fn read<M>(
    def: &ModelDef,
    mut model: M,
    set: impl Fn(&mut M, &str, f64) -> Result<(), String>,
) -> Result<M, BuildError> {
    for (key, value) in &def.parameters {
        if is_part_information(key) {
            continue;
        }
        let number = parse_value(value)
            .ok_or_else(|| error(def, format!("`{key}` needs a number, found `{value}`")))?;
        set(&mut model, key, number).map_err(|r| error(def, r))?;
    }
    Ok(model)
}

/// Checks the model `def` as [`Models::read`] does, for one whose mistakes are to be told
/// somewhere else than at a `.model` line of the netlist: the inline model of a component
/// file, or a model of a vendor's file. The error says which of its parameters is wrong (by index), or
/// `None` when the model as a whole is (a value out of range).
pub(crate) fn check(def: &ModelDef) -> Result<(), (Option<usize>, String)> {
    fn check_with<M>(
        def: &ModelDef,
        mut model: M,
        set: impl Fn(&mut M, &str, f64) -> Result<(), String>,
        validate: impl Fn(&M) -> Result<(), String>,
    ) -> Result<(), (Option<usize>, String)> {
        for (k, (key, value)) in def.parameters.iter().enumerate() {
            if is_part_information(key) {
                continue;
            }
            let number = parse_value(value)
                .ok_or_else(|| (Some(k), format!("`{key}` needs a number, found `{value}`")))?;
            set(&mut model, key, number).map_err(|r| (Some(k), r))?;
        }
        validate(&model).map_err(|r| (None, r))
    }
    match def.kind.as_str() {
        "sw" | "csw" => {
            let kind = if def.kind == "sw" {
                SwitchKind::Voltage
            } else {
                SwitchKind::Current
            };
            check_with(
                def,
                SwitchModel::new(kind),
                SwitchModel::set,
                SwitchModel::validate,
            )
        }
        "vswitch" | "iswitch" => {
            let kind = if def.kind == "vswitch" {
                SwitchKind::Voltage
            } else {
                SwitchKind::Current
            };
            check_with(
                def,
                SmoothSwitchModel::new(kind),
                SmoothSwitchModel::set,
                SmoothSwitchModel::validate,
            )
        }
        "res" => check_with(
            def,
            ResistorModel::default(),
            ResistorModel::set,
            ResistorModel::validate,
        ),
        "d" => check_with(
            def,
            DiodeModel::default(),
            DiodeModel::set,
            DiodeModel::validate,
        ),
        "npn" | "pnp" => {
            let polarity = if def.kind == "npn" {
                BjtPolarity::Npn
            } else {
                BjtPolarity::Pnp
            };
            check_with(
                def,
                BjtModel::new(polarity),
                BjtModel::set,
                BjtModel::validate,
            )
        }
        "nmos" | "pmos" => {
            let polarity = if def.kind == "nmos" {
                MosPolarity::Nmos
            } else {
                MosPolarity::Pmos
            };
            check_with(
                def,
                MosModel::new(polarity),
                MosModel::set,
                MosModel::validate,
            )
        }
        other => Err((None, format!("`{other}` models are not supported here"))),
    }
}

/// `.model` parameters that only describe the part (ratings, manufacturer) and do not
/// affect the simulation, as found in vendor and LTspice libraries.
fn is_part_information(key: &str) -> bool {
    matches!(
        key,
        "iave" | "vpk" | "ipk" | "irms" | "mfg" | "type" | "pn" | "vceo" | "icrating"
    )
}
