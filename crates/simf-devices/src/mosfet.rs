//! The SPICE3 level-1 MOSFET (Shichman-Hodges), with Meyer's gate capacitance.

use simf_core::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, Iteration, LoadContext, Mode,
    NodeId, NoiseSources, SetupContext, SimError, Slot, Solution, Stamper, StateHistory,
};

use crate::branch::{Branch, Port, admittance, close, predict};
use crate::constants::{CHARGE, TEMPERATURE, THERMAL_VOLTAGE};
use crate::diode::shot_and_flicker;
use crate::flicker_parameters;
use crate::limit::{critical_voltage, fetlim, limvds, pnjlim};

/// Permittivity of free space, F/m, as SPICE3 writes it.
const EPSILON_0: f64 = 8.854214871e-12;
/// Relative permittivity of silicon dioxide.
const EPSILON_OX: f64 = 3.9;
/// SPICE's default oxide thickness in meters, for the flicker noise of a model without
/// `TOX`.
const NOISE_TOX: f64 = 1e-7;
/// Relative permittivity of silicon.
const EPSILON_SI: f64 = 11.7;
/// Intrinsic carrier density of silicon at 300 K, per cm³.
const INTRINSIC_DENSITY: f64 = 1.45e10;
/// SPICE3's default channel length and width (`DEFL`, `DEFW`), in meters.
pub const DEFAULT_LENGTH: f64 = 100e-6;
/// See [`DEFAULT_LENGTH`].
pub const DEFAULT_WIDTH: f64 = 100e-6;

/// N-channel or P-channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MosPolarity {
    /// `.model name NMOS(...)`
    Nmos,
    /// `.model name PMOS(...)`
    Pmos,
}

/// Parameters of a SPICE3 level-1 MOSFET model (`.model name NMOS(LEVEL=1 ...)`). The
/// defaults are SPICE3's. `KP`, `GAMMA`, `PHI` and `VTO` can instead be derived from
/// the process parameters `TOX`, `UO`, `NSUB`, `NSS` and `TPG`, as in SPICE3.
#[derive(Debug, Clone, PartialEq)]
pub struct MosModel {
    /// N- or P-channel.
    pub polarity: MosPolarity,
    /// Zero-bias threshold voltage `VTO`, in volts (negative for a usual PMOS).
    pub vto: Option<f64>,
    /// Transconductance parameter `KP`, in A/V².
    pub kp: Option<f64>,
    /// Bulk threshold parameter `GAMMA`, in √V.
    pub gamma: Option<f64>,
    /// Surface potential `PHI`, in volts.
    pub phi: Option<f64>,
    /// Channel-length modulation `LAMBDA`, in 1/V.
    pub lambda: f64,
    /// Drain ohmic resistance `RD`, in ohms. `None`: `RSH·NRD`.
    pub rd: Option<f64>,
    /// Source ohmic resistance `RS`, in ohms. `None`: `RSH·NRS`.
    pub rs: Option<f64>,
    /// Zero-bias bulk-drain junction capacitance `CBD`, in farads. `None`: `CJ·AD`.
    pub cbd: Option<f64>,
    /// Zero-bias bulk-source junction capacitance `CBS`, in farads. `None`: `CJ·AS`.
    pub cbs: Option<f64>,
    /// Bulk junction saturation current `IS`, in amperes.
    pub is: f64,
    /// Bulk junction potential `PB`, in volts.
    pub pb: f64,
    /// Gate-source overlap capacitance per meter of channel width `CGSO`, F/m.
    pub cgso: f64,
    /// Gate-drain overlap capacitance per meter of channel width `CGDO`, F/m.
    pub cgdo: f64,
    /// Gate-bulk overlap capacitance per meter of channel length `CGBO`, F/m.
    pub cgbo: f64,
    /// Drain and source diffusion sheet resistance `RSH`, in ohms per square.
    pub rsh: f64,
    /// Zero-bias bulk junction bottom capacitance per m² of junction area `CJ`, F/m².
    pub cj: f64,
    /// Bulk junction bottom grading coefficient `MJ`.
    pub mj: f64,
    /// Zero-bias bulk junction sidewall capacitance per meter of junction perimeter
    /// `CJSW`, F/m.
    pub cjsw: f64,
    /// Bulk junction sidewall grading coefficient `MJSW`.
    pub mjsw: f64,
    /// Bulk junction saturation current per m² of junction area `JS`, A/m².
    pub js: f64,
    /// Oxide thickness `TOX`, in meters. Without it there is no gate-channel
    /// capacitance.
    pub tox: Option<f64>,
    /// Substrate doping `NSUB`, per cm³.
    pub nsub: Option<f64>,
    /// Surface state density `NSS`, per cm².
    pub nss: f64,
    /// Type of gate material `TPG`: +1 opposite to the substrate, -1 the same as the
    /// substrate, 0 aluminum.
    pub tpg: f64,
    /// Lateral diffusion `LD`, in meters.
    pub ld: f64,
    /// Surface mobility `UO`, in cm²/(V·s).
    pub uo: f64,
    /// Coefficient for forward-bias depletion capacitance `FC`.
    pub fc: f64,
    /// Flicker noise coefficient `KF`.
    pub kf: f64,
    /// Flicker noise exponent `AF`.
    pub af: f64,
}

impl MosModel {
    /// A model with every SPICE3 default.
    pub fn new(polarity: MosPolarity) -> Self {
        Self {
            polarity,
            vto: None,
            kp: None,
            gamma: None,
            phi: None,
            lambda: 0.0,
            rd: None,
            rs: None,
            cbd: None,
            cbs: None,
            is: 1e-14,
            pb: 0.8,
            cgso: 0.0,
            cgdo: 0.0,
            cgbo: 0.0,
            rsh: 0.0,
            cj: 0.0,
            mj: 0.5,
            cjsw: 0.0,
            mjsw: 0.5,
            js: 0.0,
            tox: None,
            nsub: None,
            nss: 0.0,
            tpg: 1.0,
            ld: 0.0,
            uo: 600.0,
            fc: 0.5,
            kf: 0.0,
            af: 1.0,
        }
    }

    /// Sets a parameter by its SPICE name (any case). `LEVEL` must be 1.
    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        match name.to_ascii_lowercase().as_str() {
            "level" if value == 1.0 => {}
            "level" => {
                return Err(format!(
                    "only LEVEL=1 MOSFETs are supported yet, got LEVEL={value}"
                ));
            }
            "vto" | "vt0" => self.vto = Some(value),
            "kp" => self.kp = Some(value),
            "gamma" => self.gamma = Some(value),
            "phi" => self.phi = Some(value),
            "lambda" => self.lambda = value,
            "rd" => self.rd = Some(value),
            "rs" => self.rs = Some(value),
            "cbd" => self.cbd = Some(value),
            "cbs" => self.cbs = Some(value),
            "is" => self.is = value,
            "pb" => self.pb = value,
            "cgso" => self.cgso = value,
            "cgdo" => self.cgdo = value,
            "cgbo" => self.cgbo = value,
            "rsh" => self.rsh = value,
            "cj" => self.cj = value,
            "mj" => self.mj = value,
            "cjsw" => self.cjsw = value,
            "mjsw" => self.mjsw = value,
            "js" => self.js = value,
            "tox" => self.tox = Some(value),
            "nsub" => self.nsub = Some(value),
            "nss" => self.nss = value,
            "tpg" => self.tpg = value,
            "ld" => self.ld = value,
            "uo" | "u0" => self.uo = value,
            "fc" => self.fc = value,
            "kf" => self.kf = value,
            "af" => self.af = value,
            "tnom" if value == 27.0 => {}
            "tnom" => {
                return Err(
                    "a TNOM other than 27 °C is not supported yet (devices run at 27 °C)".into(),
                );
            }
            _ => {
                return Err(format!(
                    "`{name}` is not a SPICE3 level-1 MOSFET parameter (LEVEL, VTO, KP, GAMMA, PHI, LAMBDA, RD, RS, CBD, CBS, IS, PB, CGSO, CGDO, CGBO, RSH, CJ, MJ, CJSW, MJSW, JS, TOX, NSUB, NSS, TPG, LD, UO, FC, KF, AF, TNOM)"
                ));
            }
        }
        Ok(())
    }

    /// Checks that every parameter is in range.
    pub fn validate(&self) -> Result<(), String> {
        flicker_parameters(self.kf, self.af)?;
        let finite = [
            ("VTO", self.vto.unwrap_or(0.0)),
            ("LAMBDA", self.lambda),
            ("NSS", self.nss),
        ];
        for (name, value) in finite {
            if !value.is_finite() {
                return Err(format!("{name} must be a finite number, got {value}"));
            }
        }
        let positive = [
            ("PB", Some(self.pb)),
            ("PHI", self.phi),
            ("TOX", self.tox),
            ("NSUB", self.nsub),
            ("UO", Some(self.uo)),
        ];
        for (name, value) in positive {
            if let Some(value) = value
                && !(value.is_finite() && value > 0.0)
            {
                return Err(format!("{name} must be positive, got {value}"));
            }
        }
        let non_negative = [
            ("KP", self.kp.unwrap_or(0.0)),
            ("GAMMA", self.gamma.unwrap_or(0.0)),
            ("RD", self.rd.unwrap_or(0.0)),
            ("RS", self.rs.unwrap_or(0.0)),
            ("CBD", self.cbd.unwrap_or(0.0)),
            ("CBS", self.cbs.unwrap_or(0.0)),
            ("IS", self.is),
            ("CGSO", self.cgso),
            ("CGDO", self.cgdo),
            ("CGBO", self.cgbo),
            ("RSH", self.rsh),
            ("CJ", self.cj),
            ("CJSW", self.cjsw),
            ("JS", self.js),
            ("LD", self.ld),
        ];
        for (name, value) in non_negative {
            if !(value.is_finite() && value >= 0.0) {
                return Err(format!("{name} must not be negative, got {value}"));
            }
        }
        for (name, value) in [("MJ", self.mj), ("MJSW", self.mjsw), ("FC", self.fc)] {
            if !(value.is_finite() && (0.0..1.0).contains(&value)) {
                return Err(format!(
                    "{name} must be at least 0 and below 1, got {value}"
                ));
            }
        }
        if ![-1.0, 0.0, 1.0].contains(&self.tpg) {
            return Err(format!("TPG must be -1, 0 or 1, got {}", self.tpg));
        }
        if let Some(nsub) = self.nsub
            && self.tox.is_some()
            && nsub <= INTRINSIC_DENSITY
        {
            return Err(format!(
                "NSUB must be above the intrinsic density {INTRINSIC_DENSITY:e} cm^-3, got {nsub}"
            ));
        }
        Ok(())
    }

    /// `KP`, `GAMMA`, `PHI`, `VTO` and the oxide capacitance per m², derived as SPICE3
    /// does: `KP = UO·Cox` and, with `NSUB`, `PHI`, `GAMMA` and `VTO` from the doping
    /// (each only when not given). Without `TOX` there is no gate-channel capacitance.
    fn process(&self) -> Process {
        let sign = self.sign();
        let vt = THERMAL_VOLTAGE;
        let mut p = Process {
            kp: self.kp.unwrap_or(2e-5),
            gamma: self.gamma.unwrap_or(0.0),
            phi: self.phi.unwrap_or(0.6),
            vto: self.vto.unwrap_or(0.0),
            cox: 0.0,
        };
        let Some(tox) = self.tox else {
            return p;
        };
        p.cox = EPSILON_OX * EPSILON_0 / tox;
        if self.kp.is_none() {
            // UO is in cm²/(V·s).
            p.kp = self.uo * p.cox * 1e-4;
        }
        let Some(nsub) = self.nsub else {
            return p;
        };
        let t = TEMPERATURE;
        let egfet = 1.16 - (7.02e-4 * t * t) / (t + 1108.0);
        if self.phi.is_none() {
            p.phi = (2.0 * vt * (nsub / INTRINSIC_DENSITY).ln()).max(0.1);
        }
        let fermis = sign * 0.5 * p.phi;
        let mut wkfng = 3.2;
        if self.tpg != 0.0 {
            let fermig = sign * self.tpg * 0.5 * egfet;
            wkfng = 3.25 + 0.5 * egfet - fermig;
        }
        let wkfngs = wkfng - (3.25 + 0.5 * egfet + fermis);
        if self.gamma.is_none() {
            // NSUB is per cm³.
            p.gamma = (2.0 * EPSILON_SI * EPSILON_0 * CHARGE * nsub * 1e6).sqrt() / p.cox;
        }
        if self.vto.is_none() {
            // NSS is per cm².
            let vfb = wkfngs - self.nss * 1e4 * CHARGE / p.cox;
            p.vto = vfb + sign * (p.gamma * p.phi.sqrt() + p.phi);
        }
        p
    }

    fn sign(&self) -> f64 {
        match self.polarity {
            MosPolarity::Nmos => 1.0,
            MosPolarity::Pmos => -1.0,
        }
    }
}

/// Model parameters after deriving them from the process parameters.
#[derive(Debug, Clone, Copy)]
struct Process {
    kp: f64,
    gamma: f64,
    phi: f64,
    vto: f64,
    /// Oxide capacitance per m² (0 without `TOX`).
    cox: f64,
}

/// The geometry of one transistor (`L=`, `W=`, `AD=`... on its line).
#[derive(Debug, Clone, PartialEq)]
pub struct MosGeometry {
    /// Channel length `L`, in meters.
    pub l: f64,
    /// Channel width `W`, in meters.
    pub w: f64,
    /// Drain diffusion area `AD`, in m².
    pub ad: f64,
    /// Source diffusion area `AS`, in m².
    pub r#as: f64,
    /// Drain junction perimeter `PD`, in meters.
    pub pd: f64,
    /// Source junction perimeter `PS`, in meters.
    pub ps: f64,
    /// Squares of drain diffusion `NRD`.
    pub nrd: f64,
    /// Squares of source diffusion `NRS`.
    pub nrs: f64,
}

impl Default for MosGeometry {
    /// SPICE3's defaults: L = W = 100 µm, no diffusion areas or perimeters, one square.
    fn default() -> Self {
        Self {
            l: DEFAULT_LENGTH,
            w: DEFAULT_WIDTH,
            ad: 0.0,
            r#as: 0.0,
            pd: 0.0,
            ps: 0.0,
            nrd: 1.0,
            nrs: 1.0,
        }
    }
}

/// A bulk junction's depletion charge with bottom and sidewall parts, as SPICE3's
/// level-1 MOSFET computes it (with the same linear extrapolation above `FC·PB`).
#[derive(Debug, Clone, Copy, Default)]
struct BulkJunction {
    /// Saturation current.
    is: f64,
    /// Critical voltage for limiting.
    vcrit: f64,
    /// Bottom and sidewall zero-bias capacitances.
    bottom: f64,
    side: f64,
    mj: f64,
    mjsw: f64,
    pb: f64,
    /// `FC·PB`, and SPICE3's constants `F2`, `F3`, `F4` for above it.
    limit: f64,
    f2: f64,
    f3: f64,
    f4: f64,
}

impl BulkJunction {
    fn new(is: f64, bottom: f64, side: f64, m: &MosModel) -> Self {
        let (fc, pb, mj, mjsw) = (m.fc, m.pb, m.mj, m.mjsw);
        let arg = 1.0 - fc;
        let sarg = (-mj * arg.ln()).exp();
        let sargsw = (-mjsw * arg.ln()).exp();
        let f2 = bottom * (1.0 - fc * (1.0 + mj)) * sarg / arg
            + side * (1.0 - fc * (1.0 + mjsw)) * sargsw / arg;
        let f3 = bottom * mj * sarg / arg / pb + side * mjsw * sargsw / arg / pb;
        let limit = fc * pb;
        let f4 = pb * bottom * (1.0 - arg * sarg) / (1.0 - mj)
            + pb * side * (1.0 - arg * sargsw) / (1.0 - mjsw)
            - f3 / 2.0 * limit * limit
            - limit * f2;
        Self {
            is,
            vcrit: critical_voltage(is, THERMAL_VOLTAGE),
            bottom,
            side,
            mj,
            mjsw,
            pb,
            limit,
            f2,
            f3,
            f4,
        }
    }

    fn has_charge(&self) -> bool {
        self.bottom > 0.0 || self.side > 0.0
    }

    /// The junction current `IS·(e^(v/Vt) - 1)` and its slope, with `gmin` in parallel.
    /// (SPICE3f5 used `IS·v/Vt` in reverse bias, a SPICE2 shortcut that grows without
    /// bound with the reverse voltage.)
    fn current(&self, v: f64, gmin: f64) -> (f64, f64) {
        let vt = THERMAL_VOLTAGE;
        let ev = (v / vt).min(709.0).exp();
        (self.is * (ev - 1.0) + gmin * v, self.is * ev / vt + gmin)
    }

    /// The depletion charge and capacitance.
    fn charge(&self, v: f64) -> (f64, f64) {
        if !self.has_charge() {
            (0.0, 0.0)
        } else if v < self.limit {
            let arg = 1.0 - v / self.pb;
            let sarg = (-self.mj * arg.ln()).exp();
            let sargsw = (-self.mjsw * arg.ln()).exp();
            (
                self.pb
                    * (self.bottom * (1.0 - arg * sarg) / (1.0 - self.mj)
                        + self.side * (1.0 - arg * sargsw) / (1.0 - self.mjsw)),
                self.bottom * sarg + self.side * sargsw,
            )
        } else {
            (
                self.f4 + v * (self.f2 + v * self.f3 / 2.0),
                self.f2 + self.f3 * v,
            )
        }
    }
}

/// Half of Meyer's gate capacitances `(Cgs, Cgd, Cgb)` without the overlaps, as
/// SPICE3's `DEVqmeyer` returns them: the gate charge is integrated with the average of
/// the capacitances at the old and the new time point.
fn meyer_halves(vgs: f64, vgd: f64, von: f64, vdsat: f64, phi: f64, cox: f64) -> [f64; 3] {
    let vgst = vgs - von;
    if vgst <= -phi {
        [0.0, 0.0, cox / 2.0]
    } else if vgst <= -phi / 2.0 {
        [0.0, 0.0, -vgst * cox / (2.0 * phi)]
    } else if vgst <= 0.0 {
        [
            vgst * cox / (1.5 * phi) + cox / 3.0,
            0.0,
            -vgst * cox / (2.0 * phi),
        ]
    } else {
        let vds = vgs - vgd;
        if vdsat <= vds {
            [cox / 3.0, 0.0, 0.0]
        } else {
            let vddif = 2.0 * vdsat - vds;
            let vddif1 = vdsat - vds;
            let vddif2 = vddif * vddif;
            [
                cox * (1.0 - vddif1 * vddif1 / vddif2) / 3.0,
                cox * (1.0 - vdsat * vdsat / vddif2) / 3.0,
                0.0,
            ]
        }
    }
}

/// The transistor at the voltages it was last linearized around, as for an NMOS (a
/// PMOS's voltages and currents are the negatives).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct OperatingPoint {
    vgs: f64,
    vds: f64,
    vbs: f64,
    /// Channel current from drain to source, and its slopes with `vgs`, `vds`, `vbs`.
    ids: f64,
    gids: [f64; 3],
    /// Threshold (with the body effect) and saturation voltage.
    von: f64,
    vdsat: f64,
    /// Bulk-source and bulk-drain junction currents and slopes.
    ibs: f64,
    gbs: f64,
    ibd: f64,
    gbd: f64,
    /// Bulk junction charges and capacitances (transient only).
    qbs: f64,
    cbs: f64,
    qbd: f64,
    cbd: f64,
    /// Gate charges and the capacitances that integrate them (transient only).
    qgate: [f64; 3],
    cgate: [f64; 3],
}

/// The gate state at the last accepted time point, for Meyer's integration.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct GateHistory {
    /// `vgs`, `vgd`, `vgb`.
    v: [f64; 3],
    /// Half of Meyer's `Cgs`, `Cgd`, `Cgb`.
    halves: [f64; 3],
}

/// A MOSFET (`M`) with the SPICE3 level-1 (Shichman-Hodges) equations:
///
/// - Channel current `KP·W/Leff·(1 + λ·Vds)` times `(Vgs - Von)²/2` in saturation or
///   `(Vgs - Von - Vds/2)·Vds` in the linear region, with the body effect
///   `Von = VTO + γ·(√(φ - Vbs) - √φ)`. Drain and source swap when `Vds < 0`.
/// - Bulk-source and bulk-drain junction diodes `IS·(e^(V/Vt) - 1)`,
///   with `gmin` across each, and their depletion charges from `CBD`/`CBS` or
///   `CJ`/`CJSW` with the junction areas and perimeters.
/// - Meyer's gate capacitances (when `TOX` is given) plus the constant overlaps, with
///   SPICE3's integration of the gate charge.
/// - `RD`/`RS` (or `RSH` with `NRD`/`NRS`) through internal nodes.
/// - Noise: the channel's thermal and flicker noise, and the thermal noise of `RD` and
///   `RS`. The channel's thermal noise is that of a long channel (van der Ziel):
///   `4·k·T·(2/3)·β·(Vgs - Von)·(1 + α + α²)/(1 + α)`, with `α` = `1 - Vds/Vdsat` in the
///   linear region and 0 in saturation. In saturation this is SPICE2's `(8/3)·k·T·gm`;
///   at `Vds = 0` it is the `4·k·T·gds` of the resistor the channel is there, where
///   SPICE2's formula gives none. The flicker noise is
///   `KF·|Id|^AF/(f·Cox·Leff²)`, one of the forms in use (simulators differ, and no
///   edition of a source was at hand to cite), with `Cox` per area from `TOX`, or from
///   SPICE's default oxide of 100 nm without it.
///
/// The reported currents `Id`, `Ig`, `Is`, `Ib` flow into the terminals.
#[derive(Debug, Clone)]
pub struct Mosfet {
    name: String,
    drain: NodeId,
    gate: NodeId,
    source: NodeId,
    bulk: NodeId,
    model: MosModel,
    off: bool,
    sign: f64,
    /// `KP·W/Leff`.
    beta: f64,
    lambda: f64,
    gamma: f64,
    phi: f64,
    vto: f64,
    /// `VTO - γ·√φ` as for an NMOS.
    vbi: f64,
    /// `Cox·Leff²`, which the flicker noise is divided by.
    flicker_area: f64,
    /// Oxide capacitance of the channel `Cox·W·Leff`, and the overlap capacitances.
    oxide_cap: f64,
    overlap: [f64; 3],
    source_junction: BulkJunction,
    drain_junction: BulkJunction,
    /// `1/RD`, `1/RS` (0 without them).
    gd: f64,
    gs: f64,
    drain_prime: NodeId,
    source_prime: NodeId,
    rd_slots: [Slot; 4],
    rs_slots: [Slot; 4],
    channel: Branch<3>,
    bs: Branch<1>,
    bd: Branch<1>,
    gate_branches: [Branch<1>; 3],
    op: OperatingPoint,
    qbs: StateHistory,
    qbd: StateHistory,
    qgate: [StateHistory; 3],
    gate_history: GateHistory,
}

impl Mosfet {
    /// A transistor with terminals (drain, gate, source, bulk), the given model and
    /// geometry.
    pub fn new(
        name: impl Into<String>,
        (drain, gate, source, bulk): (NodeId, NodeId, NodeId, NodeId),
        model: MosModel,
        geometry: &MosGeometry,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let invalid = |reason: String| SimError::InvalidParameter {
            device: name.clone(),
            reason,
        };
        model.validate().map_err(invalid)?;
        let g = geometry;
        for (what, value) in [("L", g.l), ("W", g.w)] {
            if !(value.is_finite() && value > 0.0) {
                return Err(invalid(format!("{what} must be positive, got {value}")));
            }
        }
        for (what, value) in [
            ("AD", g.ad),
            ("AS", g.r#as),
            ("PD", g.pd),
            ("PS", g.ps),
            ("NRD", g.nrd),
            ("NRS", g.nrs),
        ] {
            if !(value.is_finite() && value >= 0.0) {
                return Err(invalid(format!("{what} must not be negative, got {value}")));
            }
        }
        let leff = g.l - 2.0 * model.ld;
        if leff <= 0.0 {
            return Err(invalid(format!(
                "the effective channel length L - 2·LD must be positive, got {leff}"
            )));
        }
        let p = model.process();
        let sign = model.sign();
        let m = &model;
        // Saturation currents from JS and the areas when all are given, else IS.
        let (is_d, is_s) = if m.js == 0.0 || g.ad == 0.0 || g.r#as == 0.0 {
            (m.is, m.is)
        } else {
            (m.js * g.ad, m.js * g.r#as)
        };
        let bottom = |given: Option<f64>, area: f64| given.unwrap_or(m.cj * area);
        let conductance = |given: Option<f64>, squares: f64| {
            let r = given.unwrap_or(m.rsh * squares);
            if r > 0.0 { 1.0 / r } else { 0.0 }
        };
        Ok(Self {
            sign,
            beta: p.kp * g.w / leff,
            lambda: m.lambda,
            gamma: p.gamma,
            phi: p.phi,
            vto: p.vto,
            vbi: sign * p.vto - p.gamma * p.phi.sqrt(),
            flicker_area: if p.cox > 0.0 {
                p.cox
            } else {
                EPSILON_OX * EPSILON_0 / NOISE_TOX
            } * leff
                * leff,
            oxide_cap: p.cox * leff * g.w,
            overlap: [m.cgso * g.w, m.cgdo * g.w, m.cgbo * leff],
            source_junction: BulkJunction::new(is_s, bottom(m.cbs, g.r#as), m.cjsw * g.ps, m),
            drain_junction: BulkJunction::new(is_d, bottom(m.cbd, g.ad), m.cjsw * g.pd, m),
            gd: conductance(m.rd, g.nrd),
            gs: conductance(m.rs, g.nrs),
            name,
            drain,
            gate,
            source,
            bulk,
            model,
            off: false,
            drain_prime: drain,
            source_prime: source,
            rd_slots: [Slot::NONE; 4],
            rs_slots: [Slot::NONE; 4],
            channel: Branch::unconnected(),
            bs: Branch::unconnected(),
            bd: Branch::unconnected(),
            gate_branches: [Branch::unconnected(); 3],
            op: OperatingPoint::default(),
            qbs: StateHistory::default(),
            qbd: StateHistory::default(),
            qgate: [StateHistory::default(); 3],
            gate_history: GateHistory::default(),
        })
    }

    /// Marks the transistor `off`: a DC solution from scratch starts with all its
    /// voltages at 0 instead of at the threshold.
    pub fn off(mut self) -> Self {
        self.off = true;
        self
    }

    /// The model parameters.
    pub fn model(&self) -> &MosModel {
        &self.model
    }

    /// The threshold voltage at zero bulk bias, derived from the process parameters
    /// when `VTO` is not given.
    pub fn threshold(&self) -> f64 {
        self.vto
    }

    fn has_gate_charge(&self) -> bool {
        self.oxide_cap > 0.0 || self.overlap.iter().any(|&c| c > 0.0)
    }

    fn has_charge(&self) -> bool {
        self.has_gate_charge()
            || self.source_junction.has_charge()
            || self.drain_junction.has_charge()
    }

    /// `(vgs, vds, vbs)` at `x`, as for an NMOS.
    fn voltages(&self, x: Solution<'_>) -> [f64; 3] {
        let v = |n: NodeId| x.voltage(n);
        let s = v(self.source_prime);
        [
            self.sign * (v(self.gate) - s),
            self.sign * (v(self.drain_prime) - s),
            self.sign * (v(self.bulk) - s),
        ]
    }

    /// The DC operating point at `(vgs, vds, vbs)`: SPICE3's `mos1load`.
    fn evaluate_dc(&self, [vgs, vds, vbs]: [f64; 3], gmin: f64) -> OperatingPoint {
        let vbd = vbs - vds;
        let (ibs, gbs) = self.source_junction.current(vbs, gmin);
        let (ibd, gbd) = self.drain_junction.current(vbd, gmin);

        // In reverse mode (vds < 0) drain and source swap roles.
        let reverse = vds < 0.0;
        let (vgx, vdx, vbx) = if reverse {
            (vgs - vds, -vds, vbd)
        } else {
            (vgs, vds, vbs)
        };
        // sqrt(φ - vbx), continued linearly in forward bias as in SPICE3, and its
        // derivative with -vbx. (SPICE3 uses 1/(2·sarg) as the derivative in forward
        // bias too, which only makes its Jacobian approximate there.)
        let (sarg, dsarg) = if vbx <= 0.0 {
            let s = (self.phi - vbx).sqrt();
            (s, 1.0 / (2.0 * s))
        } else {
            let s = self.phi.sqrt();
            let linear = s - vbx / (2.0 * s);
            if linear > 0.0 {
                (linear, 1.0 / (2.0 * s))
            } else {
                (0.0, 0.0)
            }
        };
        let von = self.vbi + self.gamma * sarg;
        let vgst = vgx - von;
        let vdsat = vgst.max(0.0);
        // d(von)/d(-vbx), so that gmbs = gm·arg.
        let arg = self.gamma * dsarg;
        let (cdrain, gm, gds, gmbs) = if vgst <= 0.0 {
            (0.0, 0.0, 0.0, 0.0)
        } else {
            let (beta, lambda) = (self.beta, self.lambda);
            let betap = beta * (1.0 + lambda * vdx);
            if vgst <= vdx {
                let gm = betap * vgst;
                (
                    betap * vgst * vgst * 0.5,
                    gm,
                    lambda * beta * vgst * vgst * 0.5,
                    gm * arg,
                )
            } else {
                let gm = betap * vdx;
                (
                    betap * vdx * (vgst - 0.5 * vdx),
                    gm,
                    betap * (vgst - vdx) + lambda * beta * vdx * (vgst - 0.5 * vdx),
                    gm * arg,
                )
            }
        };
        // The current from drain to source and its slopes with (vgs, vds, vbs).
        let (ids, gids) = if reverse {
            (-cdrain, [-gm, gm + gds + gmbs, -gmbs])
        } else {
            (cdrain, [gm, gds, gmbs])
        };
        OperatingPoint {
            vgs,
            vds,
            vbs,
            ids,
            gids,
            von,
            vdsat,
            ibs,
            gbs,
            ibd,
            gbd,
            ..OperatingPoint::default()
        }
    }

    /// Adds the transient charges to `op`: bulk junction depletion charges, and the gate
    /// charges integrated from the gate history with the average of the old and new
    /// Meyer capacitances (or, at the initial point, `v·C`).
    fn add_charges(&self, op: &mut OperatingPoint, initial: bool) {
        (op.qbs, op.cbs) = self.source_junction.charge(op.vbs);
        (op.qbd, op.cbd) = self.drain_junction.charge(op.vbs - op.vds);
        let (vgs, vds, vbs) = (op.vgs, op.vds, op.vbs);
        let v = [vgs, vgs - vds, vgs - vbs];
        let halves = self.meyer(op);
        let history = &self.gate_history;
        for k in 0..3 {
            if initial {
                op.cgate[k] = 2.0 * halves[k] + self.overlap[k];
                op.qgate[k] = v[k] * op.cgate[k];
            } else {
                op.cgate[k] = halves[k] + history.halves[k] + self.overlap[k];
                op.qgate[k] = self.qgate[k].value() + op.cgate[k] * (v[k] - history.v[k]);
            }
        }
    }

    /// Half of Meyer's `(Cgs, Cgd, Cgb)` at `op`, with source and drain swapped in
    /// reverse mode.
    fn meyer(&self, op: &OperatingPoint) -> [f64; 3] {
        if self.oxide_cap == 0.0 {
            return [0.0; 3];
        }
        let (vgs, vgd) = (op.vgs, op.vgs - op.vds);
        if op.vds >= 0.0 {
            meyer_halves(vgs, vgd, op.von, op.vdsat, self.phi, self.oxide_cap)
        } else {
            let [cgd, cgs, cgb] =
                meyer_halves(vgd, vgs, op.von, op.vdsat, self.phi, self.oxide_cap);
            [cgs, cgd, cgb]
        }
    }

    /// SPICE3's limiting: `fetlim` on the gate voltage (from the side that is the
    /// source), `limvds` on the drain voltage and `pnjlim` on the bulk junction that is
    /// on the source side. Only the junction limiting counts as limited.
    fn limit(&self, [vgs, vds, vbs]: [f64; 3]) -> ([f64; 3], bool) {
        let old = &self.op;
        let von = old.von;
        let (mut vgs, mut vds, mut vbs) = (vgs, vds, vbs);
        let vgd = vgs - vds;
        if old.vds >= 0.0 {
            vgs = fetlim(vgs, old.vgs, von);
            vds = limvds(vgs - vgd, old.vds);
        } else {
            let vgd = fetlim(vgd, old.vgs - old.vds, von);
            vds = -limvds(-(vgs - vgd), -old.vds);
            vgs = vgd + vds;
        }
        let vt = THERMAL_VOLTAGE;
        let limited;
        if vds >= 0.0 {
            (vbs, limited) = pnjlim(vbs, old.vbs, vt, self.source_junction.vcrit);
        } else {
            let (vbd, l) = pnjlim(vbs - vds, old.vbs - old.vds, vt, self.drain_junction.vcrit);
            vbs = vbd + vds;
            limited = l;
        }
        ([vgs, vds, vbs], limited)
    }

    /// The branch currents and slopes of the linearization in `ctx`: channel, bulk
    /// junctions and gate charges.
    fn linear(&self, ctx: &LoadContext<'_>) -> Linear {
        let op = &self.op;
        let mut lin = Linear {
            ds: (op.ids, op.gids),
            bs: (op.ibs, op.gbs),
            bd: (op.ibd, op.gbd),
            gate: [(0.0, 0.0); 3],
        };
        if let Some(integration) = ctx.integration {
            let charging = |history: &StateHistory, q: f64, c: f64| {
                let (a0, rest) = history.companion(integration);
                (a0 * q + rest, a0 * c)
            };
            let (i, g) = charging(&self.qbs, op.qbs, op.cbs);
            lin.bs.0 += i;
            lin.bs.1 += g;
            let (i, g) = charging(&self.qbd, op.qbd, op.cbd);
            lin.bd.0 += i;
            lin.bd.1 += g;
            for k in 0..3 {
                lin.gate[k] = charging(&self.qgate[k], op.qgate[k], op.cgate[k]);
            }
        }
        lin
    }

    /// The terminal currents (into drain, gate, source, bulk) at `x`.
    fn terminal_currents(&self, ctx: &LoadContext<'_>) -> [f64; 4] {
        let op = self.evaluate_dc(self.voltages(ctx.x), ctx.gmin);
        let transient = ctx.mode == Mode::Transient;
        let rate = |h: &StateHistory| if transient { h.rate() } else { 0.0 };
        let ibs = op.ibs + rate(&self.qbs);
        let ibd = op.ibd + rate(&self.qbd);
        let [igs, igd, igb] = self.qgate.each_ref().map(rate);
        let sign = self.sign;
        [
            sign * (op.ids - ibd - igd),
            sign * (igs + igd + igb),
            sign * (-op.ids - ibs - igs),
            sign * (ibs + ibd - igb),
        ]
    }

    /// The small-signal model at the operating point `x`: the DC slopes, the bulk
    /// junction capacitances, and the gate capacitances there (Meyer's plus the
    /// overlaps), as in SPICE3.
    fn small_signal(&self, x: Solution<'_>, gmin: f64) -> OperatingPoint {
        let mut op = self.evaluate_dc(self.voltages(x), gmin);
        self.add_charges(&mut op, true);
        op
    }

    /// The conductance whose thermal noise is the channel's at `op` (see [`Mosfet`]).
    fn noise_conductance(&self, op: &OperatingPoint) -> f64 {
        if op.vdsat <= 0.0 {
            return 0.0;
        }
        let vds = op.vds.abs();
        let alpha = (1.0 - vds / op.vdsat).max(0.0);
        let shape = (1.0 + alpha + alpha * alpha) / (1.0 + alpha);
        2.0 / 3.0 * self.beta * (1.0 + self.lambda * vds) * op.vdsat * shape
    }

    /// The full operating point with charges at `x`, for accepting a time point.
    fn charges_at(&self, ctx: &LoadContext<'_>, initial: bool) -> OperatingPoint {
        let mut op = self.evaluate_dc(self.voltages(ctx.x), ctx.gmin);
        self.add_charges(&mut op, initial);
        op
    }
}

/// See [`Mosfet::linear`].
struct Linear {
    ds: (f64, [f64; 3]),
    bs: (f64, f64),
    bd: (f64, f64),
    gate: [(f64, f64); 3],
}

impl Device for Mosfet {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Conductive(self.drain, self.source));
        out.push(DcEdge::Conductive(self.bulk, self.source));
        out.push(DcEdge::Conductive(self.bulk, self.drain));
        if self.has_gate_charge() {
            out.push(DcEdge::Capacitive(self.gate, self.source));
        }
    }

    fn internal_node_count(&self) -> usize {
        usize::from(self.gd > 0.0) + usize::from(self.gs > 0.0)
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        let mut next = 0;
        if self.gd > 0.0 {
            self.drain_prime = ctx.internal_node(next);
            next += 1;
            self.rd_slots = ctx.conductance_slots(self.drain, self.drain_prime);
        }
        if self.gs > 0.0 {
            self.source_prime = ctx.internal_node(next);
            self.rs_slots = ctx.conductance_slots(self.source, self.source_prime);
        }
        let (d, g, s, b) = (self.drain_prime, self.gate, self.source_prime, self.bulk);
        let (vgs, vds, vbs) = (Port::new(g, s), Port::new(d, s), Port::new(b, s));
        self.channel = Branch::setup(ctx, d, s, [vgs, vds, vbs]);
        self.bs = Branch::setup(ctx, b, s, [vbs]);
        self.bd = Branch::setup(ctx, b, d, [Port::new(b, d)]);
        if self.has_gate_charge() {
            self.gate_branches = [
                Branch::setup(ctx, g, s, [vgs]),
                Branch::setup(ctx, g, d, [Port::new(g, d)]),
                Branch::setup(ctx, g, b, [Port::new(g, b)]),
            ];
        }
        Ok(())
    }

    fn is_nonlinear(&self) -> bool {
        true
    }

    fn linearize(&mut self, ctx: &LoadContext<'_>) -> bool {
        let (v, limited) = match ctx.iteration {
            Iteration::Junction if self.off => ([0.0; 3], false),
            Iteration::Junction => ([self.sign * self.vto, 0.0, -1.0], false),
            Iteration::FromSolution => (self.voltages(ctx.x), false),
            Iteration::Next => self.limit(self.voltages(ctx.x)),
        };
        self.op = self.evaluate_dc(v, ctx.gmin);
        if ctx.integration.is_some() {
            let mut op = self.op;
            self.add_charges(&mut op, false);
            self.op = op;
        }
        limited
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        if self.gd > 0.0 {
            s.conductance(&self.rd_slots, self.gd);
        }
        if self.gs > 0.0 {
            s.conductance(&self.rs_slots, self.gs);
        }
        let sign = self.sign;
        let op = &self.op;
        let (vgs, vds, vbs) = (sign * op.vgs, sign * op.vds, sign * op.vbs);
        let lin = self.linear(ctx);
        self.channel
            .stamp(s, sign * lin.ds.0, lin.ds.1, [vgs, vds, vbs]);
        self.bs.stamp(s, sign * lin.bs.0, [lin.bs.1], [vbs]);
        self.bd.stamp(s, sign * lin.bd.0, [lin.bd.1], [vbs - vds]);
        if ctx.integration.is_some() {
            let v = [vgs, vgs - vds, vgs - vbs];
            for ((branch, (i, g)), v) in self.gate_branches.iter().zip(lin.gate).zip(v) {
                branch.stamp(s, sign * i, [g], [v]);
            }
        }
    }

    fn converged(&self, ctx: &LoadContext<'_>) -> bool {
        // SPICE3's test on the drain and bulk currents, as the linearization predicts
        // them at the new iterate. Only the conduction currents: the charging currents
        // are differences of terms that grow as 1/step, whose rounding alone can exceed
        // abstol at tiny steps, and their charges' voltages are already checked by the
        // node-voltage test.
        let [vgs, vds, vbs] = self.voltages(ctx.x);
        let op = &self.op;
        let ds = predict(op.ids, op.gids, [op.vgs, op.vds, op.vbs], [vgs, vds, vbs]);
        let bs = predict(op.ibs, [op.gbs], [op.vbs], [vbs]);
        let bd = predict(op.ibd, [op.gbd], [op.vbs - op.vds], [vbs - vds]);
        close(ds - bd, op.ids - op.ibd, ctx.reltol, ctx.abstol)
            && close(bs + bd, op.ibs + op.ibd, ctx.reltol, ctx.abstol)
    }

    fn current_names(&self) -> Vec<String> {
        ["Id", "Ig", "Is", "Ib"]
            .iter()
            .map(|i| format!("{i}({})", self.name))
            .collect()
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.extend_from_slice(&self.terminal_currents(ctx));
    }

    fn noise(&self, ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        if self.gd > 0.0 {
            sources.thermal(self.drain, self.drain_prime, self.gd);
        }
        if self.gs > 0.0 {
            sources.thermal(self.source, self.source_prime, self.gs);
        }
        let op = self.evaluate_dc(self.voltages(ctx.op), 0.0);
        let (d, s) = (self.drain_prime, self.source_prime);
        sources.thermal(d, s, self.noise_conductance(&op));
        let (_, flicker) = shot_and_flicker(op.ids, self.model.kf, self.model.af);
        sources.current(d, s, 0.0, flicker / self.flicker_area);
    }

    fn load_ac(&self, ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        // The capacitances at the operating point. The conductances are already there,
        // from `load`.
        let op = self.small_signal(ctx.op, ctx.gmin);
        self.bs.stamp_ac(s, [op.cbs]);
        self.bd.stamp_ac(s, [op.cbd]);
        for (branch, c) in self.gate_branches.iter().zip(op.cgate) {
            branch.stamp_ac(s, [c]);
        }
    }

    fn currents_ac(
        &self,
        ctx: &AcContext<'_>,
        omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        // The branch currents of the small-signal model. The slopes are those of an
        // NMOS for both polarities: negating the voltages and the currents of a PMOS
        // leaves them unchanged.
        let op = self.small_signal(ctx.op, ctx.gmin);
        let y = |g: f64, c: f64| admittance(g, c, omega);
        let ids = self.channel.current_ac(x, op.gids.map(|g| y(g, 0.0)));
        let ibs = self.bs.current_ac(x, [y(op.gbs, op.cbs)]);
        let ibd = self.bd.current_ac(x, [y(op.gbd, op.cbd)]);
        let [igs, igd, igb] =
            [0, 1, 2].map(|k| self.gate_branches[k].current_ac(x, [y(0.0, op.cgate[k])]));
        // Into the drain, gate, source and bulk, as `terminal_currents`.
        out.extend([
            ids - ibd - igd,
            igs + igd + igb,
            -ids - ibs - igs,
            ibs + ibd - igb,
        ]);
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        if !self.has_charge() {
            return;
        }
        let initial = matches!(ctx.mode, Mode::TransientOp { .. });
        let op = self.charges_at(ctx, initial);
        match (ctx.mode, ctx.integration) {
            (Mode::TransientOp { .. }, _) => {
                self.qbs.reset(op.qbs);
                self.qbd.reset(op.qbd);
                for k in 0..3 {
                    self.qgate[k].reset(op.qgate[k]);
                }
            }
            (Mode::Transient, Some(integration)) => {
                self.qbs.accept(integration, op.qbs);
                self.qbd.accept(integration, op.qbd);
                for k in 0..3 {
                    self.qgate[k].accept(integration, op.qgate[k]);
                }
            }
            _ => return,
        }
        let (vgs, vds, vbs) = (op.vgs, op.vds, op.vbs);
        self.gate_history = GateHistory {
            v: [vgs, vgs - vds, vgs - vbs],
            halves: self.meyer(&op),
        };
    }

    fn truncation_step(&mut self, ctx: &LoadContext<'_>) -> f64 {
        match ctx.integration {
            Some(integration) if self.has_charge() => {
                let op = self.charges_at(ctx, false);
                let mut step = self
                    .qbs
                    .truncation_step(integration, op.qbs)
                    .min(self.qbd.truncation_step(integration, op.qbd));
                for k in 0..3 {
                    step = step.min(self.qgate[k].truncation_step(integration, op.qgate[k]));
                }
                step
            }
            _ => f64::INFINITY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nmos() -> MosModel {
        let mut m = MosModel::new(MosPolarity::Nmos);
        for (k, v) in [
            ("vto", 0.7),
            ("kp", 110e-6),
            ("gamma", 0.4),
            ("phi", 0.65),
            ("lambda", 0.04),
        ] {
            m.set(k, v).unwrap();
        }
        m
    }

    fn transistor(model: MosModel) -> Mosfet {
        let g = NodeId::GROUND;
        let geometry = MosGeometry {
            l: 1e-6,
            w: 10e-6,
            ..MosGeometry::default()
        };
        Mosfet::new("M1", (g, g, g, g), model, &geometry).unwrap()
    }

    #[test]
    fn square_law_in_saturation_and_linear_regions() {
        let m = transistor(nmos());
        let beta = 110e-6 * 10.0;
        // Saturation: Id = β/2·(Vgs - Vt)²·(1 + λ·Vds).
        let op = m.evaluate_dc([2.0, 3.0, 0.0], 0.0);
        let expected = beta / 2.0 * 1.3 * 1.3 * (1.0 + 0.04 * 3.0);
        assert!((op.ids - expected).abs() < 1e-12 * expected, "{}", op.ids);
        // Linear: Id = β·(Vgs - Vt - Vds/2)·Vds·(1 + λ·Vds).
        let op = m.evaluate_dc([2.0, 0.5, 0.0], 0.0);
        let expected = beta * (1.3 - 0.25) * 0.5 * (1.0 + 0.04 * 0.5);
        assert!((op.ids - expected).abs() < 1e-12 * expected, "{}", op.ids);
        // Body effect: Vt rises by γ·(√(φ + 2) - √φ) at Vbs = -2 V.
        let op = m.evaluate_dc([2.0, 3.0, -2.0], 0.0);
        let vt = 0.7 + 0.4 * ((0.65f64 + 2.0).sqrt() - 0.65f64.sqrt());
        assert!((op.von - vt).abs() < 1e-12, "{}", op.von);
        // Cut off.
        assert_eq!(m.evaluate_dc([0.5, 3.0, 0.0], 0.0).ids, 0.0);
    }

    #[test]
    fn reverse_mode_mirrors_the_forward_current() {
        let m = transistor(nmos());
        // Swapping drain and source: vgs' = vgs - vds, vds' = -vds, vbs' = vbs - vds.
        let forward = m.evaluate_dc([2.0, 1.0, -0.5], 0.0);
        let reverse = m.evaluate_dc([1.0, -1.0, -1.5], 0.0);
        assert!(
            (forward.ids + reverse.ids).abs() < 1e-15,
            "{} {}",
            forward.ids,
            reverse.ids
        );
    }

    #[test]
    fn slopes_match_finite_differences() {
        let m = transistor(nmos());
        for v in [
            [2.0, 3.0, -1.0],
            [2.0, 0.5, -0.3],
            [1.5, -0.4, -0.2],
            [3.0, -2.5, -1.0],
            [0.4, 1.0, 0.2],
        ] {
            let op = m.evaluate_dc(v, 1e-12);
            for k in 0..3 {
                let h = 1e-7;
                let mut up = v;
                let mut down = v;
                up[k] += h;
                down[k] -= h;
                let slope =
                    (m.evaluate_dc(up, 1e-12).ids - m.evaluate_dc(down, 1e-12).ids) / (2.0 * h);
                let analytic = op.gids[k];
                assert!(
                    (slope - analytic).abs() <= 1e-6 * analytic.abs().max(slope.abs()) + 1e-15,
                    "d ids/d v{k} at {v:?}: {slope} vs {analytic}"
                );
            }
        }
    }

    #[test]
    fn process_parameters_give_kp_gamma_phi_and_vto() {
        let mut m = MosModel::new(MosPolarity::Nmos);
        m.tox = Some(20e-9);
        m.nsub = Some(1e16);
        let p = m.process();
        let cox = 3.9 * 8.854214871e-12 / 20e-9;
        assert!((p.cox - cox).abs() < 1e-18);
        // KP = UO·Cox with UO = 600 cm²/(V·s).
        assert!((p.kp - 600e-4 * cox).abs() < 1e-15);
        // PHI = 2·Vt·ln(NSUB/ni).
        let phi = 2.0 * THERMAL_VOLTAGE * (1e16f64 / 1.45e10).ln();
        assert!((p.phi - phi).abs() < 1e-12, "{}", p.phi);
        let gamma = (2.0 * 11.7 * 8.854214871e-12 * CHARGE * 1e22).sqrt() / cox;
        assert!((p.gamma - gamma).abs() < 1e-12, "{}", p.gamma);
        // A gate of the opposite type to the substrate (TPG = 1), no surface states:
        // VFB = -(Eg/2 + φ/2), and VTO = VFB + γ·√φ + φ.
        let t = TEMPERATURE;
        let eg = 1.16 - 7.02e-4 * t * t / (t + 1108.0);
        let vto = -(eg / 2.0 + phi / 2.0) + gamma * phi.sqrt() + phi;
        assert!((p.vto - vto).abs() < 1e-12, "{} vs {vto}", p.vto);
    }

    #[test]
    fn meyer_capacitances_are_continuous() {
        let (phi, cox) = (0.6, 1e-14);
        let von = 0.7;
        for (a, b) in [
            (von - phi, von - phi + 1e-12),
            (von - phi / 2.0, von - phi / 2.0 + 1e-12),
        ] {
            let x = meyer_halves(a, a - 1.0, von, 0.0, phi, cox);
            let y = meyer_halves(b, b - 1.0, von, 0.0, phi, cox);
            for k in 0..3 {
                assert!((x[k] - y[k]).abs() < 1e-24, "{x:?} {y:?}");
            }
        }
        // Saturation: Cgs = 2/3·Cox (half is Cox/3); linear region at Vds = 0: Cox/2 each.
        assert_eq!(
            meyer_halves(2.0, 0.0, von, 1.3, phi, cox),
            [cox / 3.0, 0.0, 0.0]
        );
        let h = meyer_halves(2.0, 2.0, von, 1.3, phi, cox);
        assert!(
            (h[0] - cox / 4.0).abs() < 1e-26 && (h[1] - cox / 4.0).abs() < 1e-26,
            "{h:?}"
        );
    }

    #[test]
    fn invalid_models_are_rejected() {
        let mut m = MosModel::new(MosPolarity::Pmos);
        assert!(m.set("level", 3.0).unwrap_err().contains("LEVEL=1"));
        assert!(m.set("level", 1.0).is_ok());
        assert!(
            m.set("vdsat", 1.0)
                .unwrap_err()
                .contains("not a SPICE3 level-1")
        );
        m.mj = 1.0;
        assert!(m.validate().unwrap_err().contains("MJ"));
        let geometry = MosGeometry {
            l: 1e-6,
            ..MosGeometry::default()
        };
        let mut m = MosModel::new(MosPolarity::Nmos);
        m.ld = 0.6e-6;
        let g = NodeId::GROUND;
        assert!(Mosfet::new("M1", (g, g, g, g), m, &geometry).is_err());
    }
}
