//! The SPICE3 bipolar junction transistor: the Gummel-Poon model.

use simf_core::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, Iteration, LoadContext, Mode,
    NodeId, NoiseSources, SetupContext, SimError, Slot, Solution, Stamper, StateHistory,
};

use crate::branch::{Branch, Port, admittance, close, predict};
use crate::constants::THERMAL_VOLTAGE;
use crate::diode::shot_and_flicker;
use crate::flicker_parameters;
use crate::junction::Depletion;
use crate::limit::{critical_voltage, pnjlim};

/// NPN or PNP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BjtPolarity {
    /// `.model name NPN(...)`
    Npn,
    /// `.model name PNP(...)`
    Pnp,
}

/// Parameters of a SPICE3 Gummel-Poon model (`.model name NPN(...)` or `PNP(...)`).
/// The defaults are SPICE3's. As in SPICE3, a value of 0 for `VAF`, `VAR`, `IKF`,
/// `IKR`, `IRB` and `VTF` means infinite (the effect is off), which is also their
/// default.
#[derive(Debug, Clone, PartialEq)]
pub struct BjtModel {
    /// NPN or PNP.
    pub polarity: BjtPolarity,
    /// Transport saturation current `IS`, in amperes.
    pub is: f64,
    /// Ideal maximum forward beta `BF`.
    pub bf: f64,
    /// Forward emission coefficient `NF`.
    pub nf: f64,
    /// Forward Early voltage `VAF`, in volts.
    pub vaf: f64,
    /// Corner of forward beta high-current roll-off `IKF`, in amperes.
    pub ikf: f64,
    /// Base-emitter leakage saturation current `ISE`, in amperes.
    pub ise: f64,
    /// Base-emitter leakage emission coefficient `NE`.
    pub ne: f64,
    /// Ideal maximum reverse beta `BR`.
    pub br: f64,
    /// Reverse emission coefficient `NR`.
    pub nr: f64,
    /// Reverse Early voltage `VAR`, in volts.
    pub var: f64,
    /// Corner of reverse beta high-current roll-off `IKR`, in amperes.
    pub ikr: f64,
    /// Base-collector leakage saturation current `ISC`, in amperes.
    pub isc: f64,
    /// Base-collector leakage emission coefficient `NC`.
    pub nc: f64,
    /// Zero-bias base resistance `RB`, in ohms.
    pub rb: f64,
    /// Current where the base resistance falls halfway to its minimum, `IRB`, in
    /// amperes.
    pub irb: f64,
    /// Minimum base resistance at high currents `RBM`, in ohms. `None`: `RB`.
    pub rbm: Option<f64>,
    /// Emitter resistance `RE`, in ohms.
    pub re: f64,
    /// Collector resistance `RC`, in ohms.
    pub rc: f64,
    /// Base-emitter zero-bias depletion capacitance `CJE`, in farads.
    pub cje: f64,
    /// Base-emitter built-in potential `VJE`, in volts.
    pub vje: f64,
    /// Base-emitter junction grading coefficient `MJE`.
    pub mje: f64,
    /// Ideal forward transit time `TF`, in seconds.
    pub tf: f64,
    /// Coefficient of the bias dependence of `TF`, `XTF`.
    pub xtf: f64,
    /// Voltage describing the base-collector voltage dependence of `TF`, `VTF`.
    pub vtf: f64,
    /// High-current parameter of the effect on `TF`, `ITF`, in amperes.
    pub itf: f64,
    /// Excess phase at `1/(2π·TF)`, `PTF`, in degrees.
    pub ptf: f64,
    /// Base-collector zero-bias depletion capacitance `CJC`, in farads.
    pub cjc: f64,
    /// Base-collector built-in potential `VJC`, in volts.
    pub vjc: f64,
    /// Base-collector junction grading coefficient `MJC`.
    pub mjc: f64,
    /// Fraction of the base-collector capacitance connected to the internal base node,
    /// `XCJC`.
    pub xcjc: f64,
    /// Ideal reverse transit time `TR`, in seconds.
    pub tr: f64,
    /// Zero-bias collector-substrate capacitance `CJS`, in farads.
    pub cjs: f64,
    /// Substrate junction built-in potential `VJS`, in volts.
    pub vjs: f64,
    /// Substrate junction exponential factor `MJS`.
    pub mjs: f64,
    /// Forward-bias depletion capacitance coefficient `FC`.
    pub fc: f64,
    /// Flicker noise coefficient `KF`.
    pub kf: f64,
    /// Flicker noise exponent `AF`.
    pub af: f64,
}

impl BjtModel {
    /// A model with every SPICE3 default.
    pub fn new(polarity: BjtPolarity) -> Self {
        Self {
            polarity,
            is: 1e-16,
            bf: 100.0,
            nf: 1.0,
            vaf: 0.0,
            ikf: 0.0,
            ise: 0.0,
            ne: 1.5,
            br: 1.0,
            nr: 1.0,
            var: 0.0,
            ikr: 0.0,
            isc: 0.0,
            nc: 2.0,
            rb: 0.0,
            irb: 0.0,
            rbm: None,
            re: 0.0,
            rc: 0.0,
            cje: 0.0,
            vje: 0.75,
            mje: 0.33,
            tf: 0.0,
            xtf: 0.0,
            vtf: 0.0,
            itf: 0.0,
            ptf: 0.0,
            cjc: 0.0,
            vjc: 0.75,
            mjc: 0.33,
            xcjc: 1.0,
            tr: 0.0,
            cjs: 0.0,
            vjs: 0.75,
            mjs: 0.0,
            fc: 0.5,
            kf: 0.0,
            af: 1.0,
        }
    }

    /// Sets a parameter by its SPICE name (any case), including SPICE3's alternative
    /// names (`VA`, `VB`, `IK`, `PE`, `ME`, `PC`, `MC`, `CCS`, `PS`, `MS`). `XTB`, `EG`
    /// and `XTI` only matter at other temperatures, so they are accepted and have no
    /// effect yet.
    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        match name.to_ascii_lowercase().as_str() {
            "is" => self.is = value,
            "bf" => self.bf = value,
            "nf" => self.nf = value,
            "vaf" | "va" => self.vaf = value,
            "ikf" | "ik" => self.ikf = value,
            "ise" => self.ise = value,
            "ne" => self.ne = value,
            "br" => self.br = value,
            "nr" => self.nr = value,
            "var" | "vb" => self.var = value,
            "ikr" => self.ikr = value,
            "isc" => self.isc = value,
            "nc" => self.nc = value,
            "rb" => self.rb = value,
            "irb" => self.irb = value,
            "rbm" => self.rbm = Some(value),
            "re" => self.re = value,
            "rc" => self.rc = value,
            "cje" => self.cje = value,
            "vje" | "pe" => self.vje = value,
            "mje" | "me" => self.mje = value,
            "tf" => self.tf = value,
            "xtf" => self.xtf = value,
            "vtf" => self.vtf = value,
            "itf" => self.itf = value,
            "ptf" => self.ptf = value,
            "cjc" => self.cjc = value,
            "vjc" | "pc" => self.vjc = value,
            "mjc" | "mc" => self.mjc = value,
            "xcjc" => self.xcjc = value,
            "tr" => self.tr = value,
            "cjs" | "ccs" => self.cjs = value,
            "vjs" | "ps" => self.vjs = value,
            "mjs" | "ms" => self.mjs = value,
            "fc" => self.fc = value,
            "kf" => self.kf = value,
            "af" => self.af = value,
            "xtb" | "eg" | "xti" => {}
            "tnom" if value == 27.0 => {}
            "tnom" => {
                return Err(
                    "a TNOM other than 27 °C is not supported yet (devices run at 27 °C)".into(),
                );
            }
            _ => {
                return Err(format!(
                    "`{name}` is not a SPICE3 Gummel-Poon parameter (IS, BF, NF, VAF, IKF, ISE, NE, BR, NR, VAR, IKR, ISC, NC, RB, IRB, RBM, RE, RC, CJE, VJE, MJE, TF, XTF, VTF, ITF, PTF, CJC, VJC, MJC, XCJC, TR, CJS, VJS, MJS, FC, XTB, EG, XTI, KF, AF, TNOM)"
                ));
            }
        }
        Ok(())
    }

    /// Checks that every parameter is in range.
    pub fn validate(&self) -> Result<(), String> {
        let positive = [
            ("IS", self.is),
            ("BF", self.bf),
            ("NF", self.nf),
            ("NE", self.ne),
            ("BR", self.br),
            ("NR", self.nr),
            ("NC", self.nc),
            ("VJE", self.vje),
            ("VJC", self.vjc),
            ("VJS", self.vjs),
        ];
        for (name, value) in positive {
            if !(value.is_finite() && value > 0.0) {
                return Err(format!("{name} must be positive, got {value}"));
            }
        }
        let non_negative = [
            ("VAF", self.vaf),
            ("IKF", self.ikf),
            ("ISE", self.ise),
            ("VAR", self.var),
            ("IKR", self.ikr),
            ("ISC", self.isc),
            ("RB", self.rb),
            ("IRB", self.irb),
            ("RBM", self.rbm.unwrap_or(0.0)),
            ("RE", self.re),
            ("RC", self.rc),
            ("CJE", self.cje),
            ("TF", self.tf),
            ("XTF", self.xtf),
            ("VTF", self.vtf),
            ("ITF", self.itf),
            ("CJC", self.cjc),
            ("TR", self.tr),
            ("CJS", self.cjs),
        ];
        for (name, value) in non_negative {
            if !(value.is_finite() && value >= 0.0) {
                return Err(format!("{name} must not be negative, got {value}"));
            }
        }
        let fractions = [
            ("MJE", self.mje),
            ("MJC", self.mjc),
            ("MJS", self.mjs),
            ("FC", self.fc),
        ];
        for (name, value) in fractions {
            if !(value.is_finite() && (0.0..1.0).contains(&value)) {
                return Err(format!(
                    "{name} must be at least 0 and below 1, got {value}"
                ));
            }
        }
        if !(self.xcjc.is_finite() && (0.0..=1.0).contains(&self.xcjc)) {
            return Err(format!("XCJC must be between 0 and 1, got {}", self.xcjc));
        }
        flicker_parameters(self.kf, self.af)?;
        if !self.ptf.is_finite() {
            return Err(format!("PTF must be a finite number, got {}", self.ptf));
        }
        if self.ptf != 0.0 && self.tf != 0.0 {
            return Err("excess phase (PTF) is not supported yet".into());
        }
        Ok(())
    }
}

/// The transistor at the junction voltages it was last linearized around. Voltages and
/// currents are those of an NPN; a PNP's are the negatives.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct OperatingPoint {
    /// Internal base-emitter and base-collector voltages.
    vbe: f64,
    vbc: f64,
    /// External base to internal collector, and substrate to internal collector.
    vbx: f64,
    vsc: f64,
    /// Base-emitter current (ideal and leakage) and its slope.
    ibe: f64,
    gpi: f64,
    /// Base-collector current (ideal and leakage) and its slope.
    ibc: f64,
    gmu: f64,
    /// Transport current from collector to emitter and its slopes with `vbe`, `vbc`.
    ict: f64,
    gict: [f64; 2],
    /// Base resistance as a conductance (0 without `RB`).
    gx: f64,
    /// Base-emitter charge and its slopes with `vbe`, `vbc`.
    qbe: f64,
    cbe: [f64; 2],
    /// Base-collector charge (internal part) and capacitance.
    qbc: f64,
    cbc: f64,
    /// External base-collector charge and capacitance.
    qbx: f64,
    cbx: f64,
    /// Collector-substrate charge and capacitance.
    qsc: f64,
    csc: f64,
}

/// The device currents of the linearized model, including the charging currents in a
/// transient: `(current at the operating point, slopes)` for each branch.
struct Linear {
    be: (f64, [f64; 2]),
    bc: (f64, [f64; 1]),
    ce: (f64, [f64; 2]),
    bx: (f64, [f64; 1]),
    sc: (f64, [f64; 1]),
}

/// A bipolar transistor (`Q`) with the SPICE3 Gummel-Poon equations:
///
/// - DC: transport current `(Ibe_ideal - Ibc_ideal)/qb` with the base charge `qb`
///   (Early effect and high injection), ideal base currents divided by `BF` and `BR`,
///   and leakage currents with `ISE`/`NE` and `ISC`/`NC`. A conductance `gmin` is in
///   parallel with each junction (SPICE3 put it inside the ideal junction currents,
///   where the transport current carried it to the collector; see the
///   differences page of the documentation).
/// - Base resistance falling from `RB` to `RBM` with current (through `qb`, or `IRB`),
///   and ohmic `RE` and `RC`, each through an internal node.
/// - Charge: depletion charges of the base-emitter, base-collector (split by `XCJC`
///   between the internal and external base) and collector-substrate junctions, plus
///   diffusion charges `TF` (bias-dependent through `XTF`, `VTF`, `ITF`) and `TR`.
/// - Noise: shot noise of the collector current, `2·q·|Ic|` from collector to emitter,
///   and of the base current, `2·q·|Ib|` from base to emitter, with its flicker noise
///   `KF·|Ib|^AF/f`; thermal noise of the resistances, the base's at its bias.
///
/// `area` multiplies the currents and capacitances and divides the resistances. The
/// reported currents `Ic`, `Ib`, `Ie` and `Is` flow into the terminals (`Is` is the
/// charging current of `CJS`, also when the substrate is ground).
#[derive(Debug, Clone)]
pub struct Bjt {
    name: String,
    collector: NodeId,
    base: NodeId,
    emitter: NodeId,
    substrate: NodeId,
    has_substrate: bool,
    model: BjtModel,
    off: bool,
    /// +1 for NPN, -1 for PNP.
    sign: f64,
    csat: f64,
    c2: f64,
    c4: f64,
    /// `NF·Vt`, `NR·Vt`, `NE·Vt`, `NC·Vt`.
    vtf: f64,
    vtr: f64,
    vte: f64,
    vtc: f64,
    inv_vaf: f64,
    inv_var: f64,
    oik: f64,
    oikr: f64,
    rbpr: f64,
    rbpi: f64,
    xjrb: f64,
    /// `area/RC`, `area/RE` (0 without them).
    gc: f64,
    ge: f64,
    vcrit: f64,
    /// `1/(1.44·VTF)` (0 without `VTF`), and `ITF·area`.
    ovtf: f64,
    xjtf: f64,
    be_depletion: Depletion,
    bc_depletion: Depletion,
    bx_depletion: Depletion,
    czcs: f64,
    /// Internal nodes (the external ones without the resistances).
    collector_prime: NodeId,
    base_prime: NodeId,
    emitter_prime: NodeId,
    rb_slots: [Slot; 4],
    rc_slots: [Slot; 4],
    re_slots: [Slot; 4],
    be: Branch<2>,
    bc: Branch<1>,
    ce: Branch<2>,
    bx: Branch<1>,
    sc: Branch<1>,
    op: OperatingPoint,
    /// The last two operating points computed with their charges, and `gmin` there: at the
    /// voltages looked at last, and at the last accepted time point.
    known: [Option<(OperatingPoint, f64)>; 2],
    qbe: StateHistory,
    qbc: StateHistory,
    qbx: StateHistory,
    qsc: StateHistory,
}

impl Bjt {
    /// A transistor with the given terminals, model and area factor. The substrate is
    /// ground unless `substrate` is given.
    pub fn new(
        name: impl Into<String>,
        (collector, base, emitter): (NodeId, NodeId, NodeId),
        substrate: Option<NodeId>,
        model: BjtModel,
        area: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let invalid = |reason: String| SimError::InvalidParameter {
            device: name.clone(),
            reason,
        };
        model.validate().map_err(invalid)?;
        if !(area.is_finite() && area > 0.0) {
            return Err(invalid(format!(
                "the area factor must be positive, got {area}"
            )));
        }
        let m = &model;
        let vt = THERMAL_VOLTAGE;
        let inverse = |v: f64| if v == 0.0 { 0.0 } else { 1.0 / v };
        let csat = m.is * area;
        let rbm = m.rbm.unwrap_or(m.rb);
        let ctot = m.cjc * area;
        Ok(Self {
            sign: match m.polarity {
                BjtPolarity::Npn => 1.0,
                BjtPolarity::Pnp => -1.0,
            },
            csat,
            c2: m.ise * area,
            c4: m.isc * area,
            vtf: m.nf * vt,
            vtr: m.nr * vt,
            vte: m.ne * vt,
            vtc: m.nc * vt,
            inv_vaf: inverse(m.vaf),
            inv_var: inverse(m.var),
            oik: inverse(m.ikf * area),
            oikr: inverse(m.ikr * area),
            rbpr: rbm / area,
            rbpi: m.rb / area - rbm / area,
            xjrb: m.irb * area,
            gc: inverse(m.rc) * area,
            ge: inverse(m.re) * area,
            vcrit: critical_voltage(csat, vt),
            ovtf: inverse(1.44 * m.vtf),
            xjtf: m.itf * area,
            be_depletion: Depletion::new(m.cje * area, m.vje, m.mje, m.fc),
            bc_depletion: Depletion::new(ctot * m.xcjc, m.vjc, m.mjc, m.fc),
            bx_depletion: Depletion::new(ctot * (1.0 - m.xcjc), m.vjc, m.mjc, m.fc),
            czcs: m.cjs * area,
            name,
            collector,
            base,
            emitter,
            substrate: substrate.unwrap_or(NodeId::GROUND),
            has_substrate: substrate.is_some(),
            model,
            off: false,
            collector_prime: collector,
            base_prime: base,
            emitter_prime: emitter,
            rb_slots: [Slot::NONE; 4],
            rc_slots: [Slot::NONE; 4],
            re_slots: [Slot::NONE; 4],
            be: Branch::unconnected(),
            bc: Branch::unconnected(),
            ce: Branch::unconnected(),
            bx: Branch::unconnected(),
            sc: Branch::unconnected(),
            op: OperatingPoint::default(),
            known: [None; 2],
            qbe: StateHistory::default(),
            qbc: StateHistory::default(),
            qbx: StateHistory::default(),
            qsc: StateHistory::default(),
        })
    }

    /// Marks the transistor `off`: a DC solution from scratch starts with both
    /// junctions at 0 V instead of the base-emitter junction at its critical voltage.
    pub fn off(mut self) -> Self {
        self.off = true;
        self
    }

    /// The model parameters.
    pub fn model(&self) -> &BjtModel {
        &self.model
    }

    fn has_base_resistance(&self) -> bool {
        self.model.rb > 0.0
    }

    fn has_charge(&self) -> bool {
        self.be_depletion.is_present()
            || self.bc_depletion.is_present()
            || self.bx_depletion.is_present()
            || self.czcs > 0.0
            || self.model.tf > 0.0
            || self.model.tr > 0.0
    }

    /// `(vbe, vbc, vbx, vsc)` at `x`, as for an NPN.
    fn voltages(&self, x: Solution<'_>) -> [f64; 4] {
        let v = |p: NodeId, n: NodeId| self.sign * (x.voltage(p) - x.voltage(n));
        [
            v(self.base_prime, self.emitter_prime),
            v(self.base_prime, self.collector_prime),
            v(self.base, self.collector_prime),
            v(self.substrate, self.collector_prime),
        ]
    }

    /// The ideal current of a junction with saturation current `csat` and `N·Vt` =
    /// `vtn`, and its slope. Below `-5·N·Vt`, SPICE3 replaces the exponential by
    /// `-csat` and uses the chord `-csat/v` as the slope.
    fn ideal(&self, v: f64, vtn: f64) -> (f64, f64) {
        if v > -5.0 * vtn {
            let ev = (v / vtn).exp();
            (self.csat * (ev - 1.0), self.csat * ev / vtn)
        } else {
            let g = -self.csat / v;
            (g * v, g)
        }
    }

    /// The leakage current of a junction with saturation current `c` and `N·Vt` =
    /// `vtn` (switching to `-c` where the ideal current does, below `-5·ideal_vtn`),
    /// plus `gmin` in parallel with the junction, and its slope.
    fn leakage(c: f64, v: f64, vtn: f64, ideal_vtn: f64, gmin: f64) -> (f64, f64) {
        let (i, g) = if c == 0.0 {
            (0.0, 0.0)
        } else if v > -5.0 * ideal_vtn {
            let ev = (v / vtn).exp();
            (c * (ev - 1.0), c * ev / vtn)
        } else {
            let g = -c / v;
            (g * v, g)
        };
        (i + gmin * v, g + gmin)
    }

    /// The full operating point at the given junction voltages; charges only when
    /// `with_charge`. This follows SPICE3's `bjtload`.
    fn evaluate(
        &self,
        [vbe, vbc, vbx, vsc]: [f64; 4],
        gmin: f64,
        with_charge: bool,
    ) -> OperatingPoint {
        let m = &self.model;
        // gmin is in parallel with each junction, so it only adds to the base current.
        let (cbe, gbe) = self.ideal(vbe, self.vtf);
        let (cben, gben) = Self::leakage(self.c2, vbe, self.vte, self.vtf, gmin);
        let (cbc, gbc) = self.ideal(vbc, self.vtr);
        let (cbcn, gbcn) = Self::leakage(self.c4, vbc, self.vtc, self.vtr, gmin);

        // The normalized base charge qb (Early effect and high injection).
        let q1 = 1.0 / (1.0 - self.inv_vaf * vbc - self.inv_var * vbe);
        let (qb, dqbdve, dqbdvc) = if self.oik == 0.0 && self.oikr == 0.0 {
            (q1, q1 * q1 * self.inv_var, q1 * q1 * self.inv_vaf)
        } else {
            let q2 = self.oik * cbe + self.oikr * cbc;
            let arg = (1.0 + 4.0 * q2).max(0.0);
            let sqarg = if arg == 0.0 { 1.0 } else { arg.sqrt() };
            let qb = q1 * (1.0 + sqarg) / 2.0;
            (
                qb,
                q1 * (qb * self.inv_var + self.oik * gbe / sqarg),
                q1 * (qb * self.inv_vaf + self.oikr * gbc / sqarg),
            )
        };

        let ict = (cbe - cbc) / qb;
        let go = (gbc + (cbe - cbc) * dqbdvc / qb) / qb;
        let gm = (gbe - (cbe - cbc) * dqbdve / qb) / qb - go;
        let cb = cbe / m.bf + cben + cbc / m.br + cbcn;

        // The base resistance falls from RB towards RBM as qb (or the base current,
        // with IRB) grows.
        let gx = if !self.has_base_resistance() {
            0.0
        } else if self.xjrb != 0.0 {
            let arg1 = (cb / self.xjrb).max(1e-9);
            let arg2 = (-1.0 + (1.0 + 14.59025 * arg1).sqrt()) / 2.4317 / arg1.sqrt();
            let tan = arg2.tan();
            1.0 / (self.rbpr + 3.0 * self.rbpi * (tan - arg2) / arg2 / tan / tan)
        } else {
            1.0 / (self.rbpr + self.rbpi / qb)
        };

        let mut op = OperatingPoint {
            vbe,
            vbc,
            vbx,
            vsc,
            ibe: cbe / m.bf + cben,
            gpi: gbe / m.bf + gben,
            ibc: cbc / m.br + cbcn,
            gmu: gbc / m.br + gbcn,
            ict,
            gict: [gm + go, -go],
            gx,
            ..OperatingPoint::default()
        };
        if !with_charge {
            return op;
        }

        // Diffusion charge TF·cbe, modulated by XTF, VTF, ITF and divided by qb.
        let (mut cbe_tf, mut gbe_tf, mut dqbe_dvbc) = (cbe, gbe, 0.0);
        if m.tf != 0.0 && vbe > 0.0 {
            let (mut argtf, mut arg2, mut arg3) = (0.0, 0.0, 0.0);
            if m.xtf != 0.0 {
                argtf = m.xtf;
                if self.ovtf != 0.0 {
                    argtf *= (vbc * self.ovtf).exp();
                }
                arg2 = argtf;
                if self.xjtf != 0.0 {
                    let temp = cbe / (cbe + self.xjtf);
                    argtf *= temp * temp;
                    arg2 = argtf * (3.0 - temp - temp);
                }
                arg3 = cbe * argtf * self.ovtf;
            }
            cbe_tf = cbe * (1.0 + argtf) / qb;
            gbe_tf = (gbe * (1.0 + arg2) - cbe_tf * dqbdve) / qb;
            dqbe_dvbc = m.tf * (arg3 - cbe_tf * dqbdvc) / qb;
        }
        let (qe, ce) = self.be_depletion.charge(vbe);
        op.qbe = m.tf * cbe_tf + qe;
        op.cbe = [m.tf * gbe_tf + ce, dqbe_dvbc];
        let (qc, cc) = self.bc_depletion.charge(vbc);
        op.qbc = m.tr * cbc + qc;
        op.cbc = m.tr * gbc + cc;
        (op.qbx, op.cbx) = self.bx_depletion.charge(vbx);
        // The substrate junction: depletion charge in reverse bias, SPICE3's linear
        // capacitance growth in forward bias.
        let (vjs, mjs, czcs) = (m.vjs, m.mjs, self.czcs);
        (op.qsc, op.csc) = if czcs == 0.0 {
            (0.0, 0.0)
        } else if vsc < 0.0 {
            let arg = 1.0 - vsc / vjs;
            let sarg = (-mjs * arg.ln()).exp();
            (vjs * czcs * (1.0 - arg * sarg) / (1.0 - mjs), czcs * sarg)
        } else {
            (
                vsc * czcs * (1.0 + mjs * vsc / (2.0 * vjs)),
                czcs * (1.0 + mjs * vsc / vjs),
            )
        };
        op
    }

    /// The operating point at these voltages with its charges, if it is known: computed at the
    /// very same numbers, so what is found is what [`evaluate`](Self::evaluate) would give, bit
    /// for bit (see the diode's).
    fn known(&self, v: [f64; 4], gmin: f64) -> Option<&OperatingPoint> {
        self.known
            .iter()
            .flatten()
            .find(|(op, at)| {
                let same = |a: f64, b: f64| a.to_bits() == b.to_bits();
                [op.vbe, op.vbc, op.vbx, op.vsc]
                    .into_iter()
                    .zip(v)
                    .all(|(a, b)| same(a, b))
                    && same(*at, gmin)
            })
            .map(|(op, _)| op)
    }

    /// [`evaluate`](Self::evaluate) with the charges, kept for the next time.
    fn evaluate_and_keep(&mut self, v: [f64; 4], gmin: f64) -> OperatingPoint {
        if let Some(op) = self.known(v, gmin) {
            return *op;
        }
        let op = self.evaluate(v, gmin, true);
        self.known[0] = Some((op, gmin));
        op
    }

    /// The branch currents and slopes of the linearization in `ctx`.
    fn linear(&self, ctx: &LoadContext<'_>) -> Linear {
        let op = &self.op;
        let mut lin = Linear {
            be: (op.ibe, [op.gpi, 0.0]),
            bc: (op.ibc, [op.gmu]),
            ce: (op.ict, op.gict),
            bx: (0.0, [0.0]),
            sc: (0.0, [0.0]),
        };
        if let Some(integration) = ctx.integration {
            let charging = |history: &StateHistory, q: f64| {
                let (a0, rest) = history.companion(integration);
                (a0 * q + rest, a0)
            };
            let (i, a0) = charging(&self.qbe, op.qbe);
            lin.be.0 += i;
            lin.be.1[0] += a0 * op.cbe[0];
            lin.be.1[1] += a0 * op.cbe[1];
            let (i, a0) = charging(&self.qbc, op.qbc);
            lin.bc.0 += i;
            lin.bc.1[0] += a0 * op.cbc;
            let (i, a0) = charging(&self.qbx, op.qbx);
            lin.bx = (i, [a0 * op.cbx]);
            let (i, a0) = charging(&self.qsc, op.qsc);
            lin.sc = (i, [a0 * op.csc]);
        }
        lin
    }

    /// SPICE3's limiting of the junction voltages: `pnjlim` with `Vt` on both.
    fn limit(&self, [vbe, vbc, vbx, vsc]: [f64; 4]) -> ([f64; 4], bool) {
        let vt = THERMAL_VOLTAGE;
        let (vbe, limited_be) = pnjlim(vbe, self.op.vbe, vt, self.vcrit);
        let (vbc, limited_bc) = pnjlim(vbc, self.op.vbc, vt, self.vcrit);
        ([vbe, vbc, vbx, vsc], limited_be || limited_bc)
    }

    /// The terminal currents (into collector, base, emitter, substrate) at `x`.
    fn terminal_currents(&self, ctx: &LoadContext<'_>) -> [f64; 4] {
        let transient = ctx.mode == Mode::Transient;
        let v = self.voltages(ctx.x);
        let op = match self.known(v, ctx.gmin) {
            Some(op) => *op,
            None => self.evaluate(v, ctx.gmin, false),
        };
        let rate = |history: &StateHistory| if transient { history.rate() } else { 0.0 };
        let ibe = op.ibe + rate(&self.qbe);
        let ibc = op.ibc + rate(&self.qbc);
        let ibx = rate(&self.qbx);
        let isc = rate(&self.qsc);
        let sign = self.sign;
        [
            sign * (op.ict - ibc - ibx - isc),
            sign * (ibe + ibc + ibx),
            -sign * (ibe + op.ict),
            sign * isc,
        ]
    }

    /// The charges `(qbe, qbc, qbx, qsc)` at `x`.
    fn charges(&mut self, x: Solution<'_>, gmin: f64) -> [f64; 4] {
        let op = self.evaluate_and_keep(self.voltages(x), gmin);
        [op.qbe, op.qbc, op.qbx, op.qsc]
    }
}

impl Device for Bjt {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        // The junctions connect all three terminals; the substrate only through a
        // capacitance.
        out.push(DcEdge::Conductive(self.base, self.emitter));
        out.push(DcEdge::Conductive(self.base, self.collector));
        if self.has_substrate {
            out.push(DcEdge::Capacitive(self.substrate, self.collector));
        }
    }

    fn internal_node_count(&self) -> usize {
        usize::from(self.gc > 0.0)
            + usize::from(self.has_base_resistance())
            + usize::from(self.ge > 0.0)
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        let mut next = 0;
        let mut internal = |ctx: &mut SetupContext<'_>, needed: bool, external: NodeId| {
            if needed {
                next += 1;
                ctx.internal_node(next - 1)
            } else {
                external
            }
        };
        self.collector_prime = internal(ctx, self.gc > 0.0, self.collector);
        self.base_prime = internal(ctx, self.has_base_resistance(), self.base);
        self.emitter_prime = internal(ctx, self.ge > 0.0, self.emitter);
        let (c, b, e) = (self.collector_prime, self.base_prime, self.emitter_prime);
        if self.has_base_resistance() {
            self.rb_slots = ctx.conductance_slots(self.base, b);
        }
        if self.gc > 0.0 {
            self.rc_slots = ctx.conductance_slots(self.collector, c);
        }
        if self.ge > 0.0 {
            self.re_slots = ctx.conductance_slots(self.emitter, e);
        }
        let (vbe, vbc) = (Port::new(b, e), Port::new(b, c));
        self.be = Branch::setup(ctx, b, e, [vbe, vbc]);
        self.bc = Branch::setup(ctx, b, c, [vbc]);
        self.ce = Branch::setup(ctx, c, e, [vbe, vbc]);
        if self.bx_depletion.is_present() {
            self.bx = Branch::setup(ctx, self.base, c, [Port::new(self.base, c)]);
        }
        if self.czcs > 0.0 {
            self.sc = Branch::setup(ctx, self.substrate, c, [Port::new(self.substrate, c)]);
        }
        Ok(())
    }

    fn is_nonlinear(&self) -> bool {
        true
    }

    fn linearize(&mut self, ctx: &LoadContext<'_>) -> bool {
        let (v, limited) = match ctx.iteration {
            Iteration::Junction if self.off => ([0.0; 4], false),
            Iteration::Junction => ([self.vcrit, 0.0, 0.0, 0.0], false),
            Iteration::FromSolution => (self.voltages(ctx.x), false),
            Iteration::Next => self.limit(self.voltages(ctx.x)),
        };
        self.op = if ctx.integration.is_some() {
            self.evaluate_and_keep(v, ctx.gmin)
        } else {
            self.evaluate(v, ctx.gmin, false)
        };
        limited
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        let op = &self.op;
        if self.has_base_resistance() {
            s.conductance(&self.rb_slots, op.gx);
        }
        if self.gc > 0.0 {
            s.conductance(&self.rc_slots, self.gc);
        }
        if self.ge > 0.0 {
            s.conductance(&self.re_slots, self.ge);
        }
        // The equations are those of an NPN; a PNP's voltages and currents are negated,
        // which leaves the slopes unchanged.
        let sign = self.sign;
        let (vbe, vbc) = (sign * op.vbe, sign * op.vbc);
        let lin = self.linear(ctx);
        self.be.stamp(s, sign * lin.be.0, lin.be.1, [vbe, vbc]);
        self.bc.stamp(s, sign * lin.bc.0, lin.bc.1, [vbc]);
        self.ce.stamp(s, sign * lin.ce.0, lin.ce.1, [vbe, vbc]);
        if ctx.integration.is_some() {
            self.bx.stamp(s, sign * lin.bx.0, lin.bx.1, [sign * op.vbx]);
            self.sc.stamp(s, sign * lin.sc.0, lin.sc.1, [sign * op.vsc]);
        }
    }

    fn converged(&self, ctx: &LoadContext<'_>) -> bool {
        // SPICE3's test on the collector and base currents, as the linearization
        // predicts them at the new iterate. Only the conduction currents: the charging
        // currents are differences of terms that grow as 1/step, whose rounding alone
        // can exceed abstol at tiny steps, and their charges' voltages are already
        // checked by the node-voltage test.
        let [vbe, vbc, ..] = self.voltages(ctx.x);
        let op = &self.op;
        let (new, at) = ([vbe, vbc], [op.vbe, op.vbc]);
        let be = predict(op.ibe, [op.gpi, 0.0], at, new);
        let bc = predict(op.ibc, [op.gmu], [op.vbc], [vbc]);
        let ce = predict(op.ict, op.gict, at, new);
        close(ce - bc, op.ict - op.ibc, ctx.reltol, ctx.abstol)
            && close(be + bc, op.ibe + op.ibc, ctx.reltol, ctx.abstol)
    }

    fn current_names(&self) -> Vec<String> {
        ["Ic", "Ib", "Ie", "Is"]
            .iter()
            .map(|i| format!("{i}({})", self.name))
            .collect()
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.extend_from_slice(&self.terminal_currents(ctx));
    }

    fn noise(&self, ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        // Without gmin, which is an aid of the solution, not a current of a junction.
        let op = self.evaluate(self.voltages(ctx.op), 0.0, false);
        if self.has_base_resistance() {
            sources.thermal(self.base, self.base_prime, op.gx);
        }
        if self.gc > 0.0 {
            sources.thermal(self.collector, self.collector_prime, self.gc);
        }
        if self.ge > 0.0 {
            sources.thermal(self.emitter, self.emitter_prime, self.ge);
        }
        let (shot, _) = shot_and_flicker(op.ict - op.ibc, 0.0, 1.0);
        sources.current(self.collector_prime, self.emitter_prime, shot, 0.0);
        let (shot, flicker) = shot_and_flicker(op.ibe + op.ibc, self.model.kf, self.model.af);
        sources.current(self.base_prime, self.emitter_prime, shot, flicker);
    }

    fn load_ac(&self, ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        // The capacitances at the operating point. The conductances (and the base
        // resistance at its operating-point value) are already there, from `load`.
        let op = self.evaluate(self.voltages(ctx.op), ctx.gmin, true);
        self.be.stamp_ac(s, op.cbe);
        self.bc.stamp_ac(s, [op.cbc]);
        self.bx.stamp_ac(s, [op.cbx]);
        self.sc.stamp_ac(s, [op.csc]);
    }

    fn currents_ac(
        &self,
        ctx: &AcContext<'_>,
        omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        // The branch currents of the small-signal model. The slopes are those of an
        // NPN for both polarities: negating the voltages and the currents of a PNP
        // leaves them unchanged.
        let op = self.evaluate(self.voltages(ctx.op), ctx.gmin, true);
        let y = |g: f64, c: f64| admittance(g, c, omega);
        let ibe = self
            .be
            .current_ac(x, [y(op.gpi, op.cbe[0]), y(0.0, op.cbe[1])]);
        let ibc = self.bc.current_ac(x, [y(op.gmu, op.cbc)]);
        let ict = self
            .ce
            .current_ac(x, [y(op.gict[0], 0.0), y(op.gict[1], 0.0)]);
        let ibx = self.bx.current_ac(x, [y(0.0, op.cbx)]);
        let isc = self.sc.current_ac(x, [y(0.0, op.csc)]);
        // Into the collector, base, emitter and substrate, as `terminal_currents`.
        out.extend([ict - ibc - ibx - isc, ibe + ibc + ibx, -(ibe + ict), isc]);
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        if !self.has_charge() {
            return;
        }
        let charges = self.charges(ctx.x, ctx.gmin);
        // (Looked at last, or known already.)
        self.known[1] = self
            .known(self.voltages(ctx.x), ctx.gmin)
            .map(|op| (*op, ctx.gmin));
        let histories = [&mut self.qbe, &mut self.qbc, &mut self.qbx, &mut self.qsc];
        for (history, q) in histories.into_iter().zip(charges) {
            match (ctx.mode, ctx.integration) {
                (Mode::TransientOp { .. }, _) => history.reset(q),
                (Mode::Transient, Some(integration)) => history.accept(integration, q),
                _ => {}
            }
        }
    }

    fn truncation_step(&mut self, ctx: &LoadContext<'_>) -> f64 {
        match ctx.integration {
            Some(integration) if self.has_charge() => {
                let charges = self.charges(ctx.x, ctx.gmin);
                [&self.qbe, &self.qbc, &self.qbx, &self.qsc]
                    .into_iter()
                    .zip(charges)
                    .map(|(history, q)| history.truncation_step(integration, q))
                    .fold(f64::INFINITY, f64::min)
            }
            _ => f64::INFINITY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_model() -> BjtModel {
        let mut m = BjtModel::new(BjtPolarity::Npn);
        for (k, v) in [
            ("is", 1e-14),
            ("bf", 200.0),
            ("vaf", 80.0),
            ("ikf", 0.05),
            ("ise", 1e-13),
            ("ne", 1.6),
            ("br", 4.0),
            ("var", 20.0),
            ("ikr", 0.01),
            ("isc", 1e-12),
            ("nc", 1.8),
            ("rb", 50.0),
            ("rbm", 10.0),
            ("cje", 20e-12),
            ("tf", 400e-12),
            ("xtf", 2.0),
            ("vtf", 4.0),
            ("itf", 0.4),
            ("cjc", 8e-12),
            ("xcjc", 0.6),
            ("tr", 50e-9),
            ("cjs", 2e-12),
            ("mjs", 0.4),
        ] {
            m.set(k, v).unwrap();
        }
        m
    }

    fn transistor(model: BjtModel) -> Bjt {
        let g = NodeId::GROUND;
        Bjt::new("Q1", (g, g, g), None, model, 1.0).unwrap()
    }

    #[test]
    fn an_operating_point_kept_is_the_one_computed() {
        let mut q = transistor(full_model());
        let v: [f64; 4] = [0.65, -0.1, -3.0, -5.0];
        // The same, then one number after the other changed by the least there is.
        let mut points = vec![(v, 1e-12), (v, 1e-12), (v, 1e-3)];
        for k in 0..4 {
            let mut w = v;
            w[k] = w[k].next_up();
            points.extend([(w, 1e-3), (v, 1e-3)]);
        }
        for (v, gmin) in points {
            let wanted = q.evaluate(v, gmin, true);
            let got = q.evaluate_and_keep(v, gmin);
            assert_eq!(format!("{got:?}"), format!("{wanted:?}"), "{v:?} {gmin}");
            assert_eq!([got.vbe, got.vbc, got.vbx, got.vsc], v);
        }
        assert!(q.known(v, 1e-12).is_none());
    }

    #[test]
    fn slopes_match_finite_differences() {
        let q = transistor(full_model());
        // Junction voltages above -5·N·Vt, where the slopes are true derivatives.
        let points = [
            [0.65, -0.1, -3.0, -5.0],
            [0.75, 0.2, 0.1, -1.0],
            [0.8, 0.7, 0.6, 0.3],
            [-0.1, -0.05, -2.0, -8.0],
            [0.3, 0.5, 0.5, 0.0],
        ];
        for v in points {
            let op = q.evaluate(v, 1e-12, true);
            let h = 1e-7;
            let at = |k: usize, d: f64| {
                let mut w = v;
                w[k] += d;
                q.evaluate(w, 1e-12, true)
            };
            let slope = |f: &dyn Fn(&OperatingPoint) -> f64, k: usize| {
                (f(&at(k, h)) - f(&at(k, -h))) / (2.0 * h)
            };
            let check = |what: &str, numeric: f64, analytic: f64| {
                assert!(
                    (numeric - analytic).abs() <= 1e-5 * analytic.abs().max(numeric.abs()) + 1e-15,
                    "{what} at {v:?}: {numeric} vs {analytic}"
                );
            };
            check("gpi", slope(&|o| o.ibe, 0), op.gpi);
            check("gmu", slope(&|o| o.ibc, 1), op.gmu);
            check("dict/dvbe", slope(&|o| o.ict, 0), op.gict[0]);
            check("dict/dvbc", slope(&|o| o.ict, 1), op.gict[1]);
            check("dqbe/dvbc", slope(&|o| o.qbe, 1), op.cbe[1]);
            check("cbc", slope(&|o| o.qbc, 1), op.cbc);
            check("cbx", slope(&|o| o.qbx, 2), op.cbx);
            check("csc", slope(&|o| o.qsc, 3), op.csc);
            if v[0].abs() > 1e-3 {
                // TF·cbe has a kink at vbe = 0, where SPICE3 starts the modulation.
                check("dqbe/dvbe", slope(&|o| o.qbe, 0), op.cbe[0]);
            }
        }
    }

    #[test]
    fn deep_reverse_bias_uses_the_chord_as_slope() {
        // Below -5·N·Vt, SPICE3 takes the junction currents as -IS and -ISC and the
        // slope as current/voltage, so (with gmin) the linearization passes through
        // the origin.
        let q = transistor(full_model());
        let op = q.evaluate([0.7, -3.0, -3.0, -5.0], 1e-12, false);
        assert!(
            (op.ibc - op.gmu * op.vbc).abs() < 1e-25,
            "{} {}",
            op.ibc,
            op.gmu
        );
        let expected = -1e-14 / 4.0 - 1e-12 - 1e-12 * 3.0;
        assert!(
            (op.ibc - expected).abs() < 1e-24,
            "{} vs {expected}",
            op.ibc
        );
    }

    #[test]
    fn forward_active_follows_the_textbook_limits() {
        // With only IS and BF: Ic = IS·e^(vbe/Vt), Ib = Ic/BF.
        let mut m = BjtModel::new(BjtPolarity::Npn);
        m.bf = 150.0;
        let q = transistor(m);
        let op = q.evaluate([0.7, -5.0, -5.0, 0.0], 0.0, false);
        let ic = 1e-16 * ((0.7 / THERMAL_VOLTAGE).exp() - 1.0);
        let collector = op.ict - op.ibc;
        assert!((collector - ic).abs() < 1e-9 * ic, "{collector} vs {ic}");
        assert!((op.ibe - ic / 150.0).abs() < 1e-9 * ic / 150.0);
        // VAF raises Ic by (1 - vbc/VAF).
        let mut m = BjtModel::new(BjtPolarity::Npn);
        m.vaf = 50.0;
        let op = transistor(m).evaluate([0.7, -5.0, -5.0, 0.0], 0.0, false);
        assert!((op.ict - ic * 1.1).abs() < 1e-6 * ic, "{}", op.ict / ic);
    }

    #[test]
    fn invalid_models_are_rejected() {
        let mut m = BjtModel::new(BjtPolarity::Pnp);
        assert!(
            m.set("Rco", 1.0)
                .unwrap_err()
                .contains("not a SPICE3 Gummel-Poon")
        );
        assert!(m.set("VA", 100.0).is_ok());
        assert_eq!(m.vaf, 100.0);
        m.bf = 0.0;
        assert!(m.validate().unwrap_err().contains("BF must be positive"));
        let mut m = BjtModel::new(BjtPolarity::Npn);
        m.ptf = 30.0;
        assert!(m.validate().is_ok(), "PTF without TF has no effect");
        m.tf = 1e-9;
        assert!(m.validate().unwrap_err().contains("PTF"));
    }
}
