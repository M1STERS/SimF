//! The depletion charge of a pn junction, as SPICE3 computes it for diodes and
//! bipolar transistors.

/// SPICE3's depletion charge: `q = VJ·CJ0·(1 - (1 - v/VJ)^(1-M))/(1 - M)`, whose
/// capacitance `CJ0·(1 - v/VJ)^-M` would grow without bound at `v = VJ`. Above
/// `FC·VJ` the capacitance is instead extrapolated linearly, with the constants `F1`,
/// `F2`, `F3` keeping charge and capacitance continuous there.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Depletion {
    czero: f64,
    vj: f64,
    m: f64,
    /// `FC·VJ`.
    limit: f64,
    f1: f64,
    f2: f64,
    f3: f64,
}

impl Depletion {
    /// A junction with zero-bias capacitance `czero`, potential `vj`, grading
    /// coefficient `m` and forward-bias coefficient `fc`.
    pub fn new(czero: f64, vj: f64, m: f64, fc: f64) -> Self {
        Self {
            czero,
            vj,
            m,
            limit: fc * vj,
            f1: vj * (1.0 - (1.0 - fc).powf(1.0 - m)) / (1.0 - m),
            f2: (1.0 - fc).powf(1.0 + m),
            f3: 1.0 - fc * (1.0 + m),
        }
    }

    /// Whether the junction has any capacitance.
    pub fn is_present(&self) -> bool {
        self.czero > 0.0
    }

    /// The charge and capacitance at voltage `v`.
    pub fn charge(&self, v: f64) -> (f64, f64) {
        let (czero, vj, m) = (self.czero, self.vj, self.m);
        if czero == 0.0 {
            (0.0, 0.0)
        } else if v < self.limit {
            let arg = 1.0 - v / vj;
            let sarg = (-m * arg.ln()).exp();
            (vj * czero * (1.0 - arg * sarg) / (1.0 - m), czero * sarg)
        } else {
            let limit = self.limit;
            let czof2 = czero / self.f2;
            (
                czero * self.f1
                    + czof2 * (self.f3 * (v - limit) + m / (2.0 * vj) * (v * v - limit * limit)),
                czof2 * (self.f3 + m * v / vj),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_and_capacitance_are_continuous_at_fc_vj() {
        let d = Depletion::new(1e-12, 0.7, 0.33, 0.5);
        let (q1, c1) = d.charge(0.35 - 1e-12);
        let (q2, c2) = d.charge(0.35);
        assert!((q1 - q2).abs() < 1e-22, "{q1} {q2}");
        assert!((c1 - c2).abs() < 1e-20, "{c1} {c2}");
    }

    #[test]
    fn capacitance_is_the_slope_of_the_charge() {
        let d = Depletion::new(2e-12, 0.75, 0.5, 0.5);
        for v in [-10.0, -1.0, 0.0, 0.3, 0.5, 0.9] {
            let h = 1e-7;
            let slope = (d.charge(v + h).0 - d.charge(v - h).0) / (2.0 * h);
            let (_, c) = d.charge(v);
            assert!((slope - c).abs() < 1e-6 * c, "{v}: {slope} {c}");
        }
        assert_eq!(Depletion::new(0.0, 0.75, 0.5, 0.5).charge(0.4), (0.0, 0.0));
    }
}
