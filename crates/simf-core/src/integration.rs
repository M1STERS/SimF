//! Numerical integration of charges and fluxes.
//!
//! A capacitor's current is the time derivative of its charge, `i = dq/dt`; an
//! inductor's voltage is the derivative of its flux. In a transient step from `t(n)` to
//! `t(n+1) = t(n) + h`, every integration formula used here writes the derivative at the
//! new point as a linear function of the new value:
//!
//! ```text
//! dq/dt(n+1) ≈ a0·q(n+1) + rest,   rest = a1·q(n) + a2·q(n-1) + b·dq/dt(n)
//! ```
//!
//! so a reactive element becomes a conductance (`a0·C`) plus a current source (`rest`),
//! its *companion model*. [`StateHistory`] keeps the past values one quantity needs and
//! estimates the local truncation error (LTE) of a step, which drives the step size.

use crate::SimOptions;

/// The formula used to integrate charges and fluxes in a transient analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IntegrationMethod {
    /// Trapezoidal rule (second order). The SPICE default: accurate and free of
    /// numerical damping, which also means it can ring on stiff circuits. SimF takes
    /// one Backward Euler step after every breakpoint, and another where a value is seen
    /// to ring (not with a fixed step), to prevent that.
    #[default]
    Trapezoidal,
    /// Second-order backward differentiation (Gear-2, BDF2). Damps stiff components,
    /// at the cost of slightly damping oscillations too.
    Gear2,
    /// Backward Euler (first order). Very stable, strongly damping.
    BackwardEuler,
}

impl IntegrationMethod {
    /// The highest order of the method.
    pub fn max_order(self) -> usize {
        match self {
            IntegrationMethod::Trapezoidal | IntegrationMethod::Gear2 => 2,
            IntegrationMethod::BackwardEuler => 1,
        }
    }
}

/// The integration formula for one transient step, handed to devices in
/// [`LoadContext::integration`](crate::LoadContext::integration).
#[derive(Debug, Clone, PartialEq)]
pub struct Integration {
    method: IntegrationMethod,
    order: usize,
    /// This step and the two before it: h(n), h(n-1), h(n-2).
    steps: [f64; 3],
    a: [f64; 3],
    b: f64,
    reltol: f64,
    abstol: f64,
    chgtol: f64,
    trtol: f64,
    strict: bool,
}

impl Integration {
    /// The formula for a step of `steps[0]` seconds, given the previous two steps.
    /// `order` 1 always means Backward Euler.
    pub(crate) fn new(
        method: IntegrationMethod,
        order: usize,
        steps: [f64; 3],
        options: &SimOptions,
    ) -> Self {
        let order = order.clamp(1, method.max_order());
        let h = steps[0];
        let (a, b) = match (method, order) {
            (_, 1) => ([1.0 / h, -1.0 / h, 0.0], 0.0),
            (IntegrationMethod::Trapezoidal, _) => ([2.0 / h, -2.0 / h, 0.0], -1.0),
            (_, _) => {
                // Variable-step BDF2.
                let h1 = steps[1];
                (
                    [
                        (2.0 * h + h1) / (h * (h + h1)),
                        -(h + h1) / (h * h1),
                        h / (h1 * (h + h1)),
                    ],
                    0.0,
                )
            }
        };
        Self {
            method,
            order,
            steps,
            a,
            b,
            reltol: options.reltol,
            abstol: options.abstol,
            chgtol: options.chgtol,
            trtol: options.trtol,
            strict: options.strict_steps,
        }
    }

    /// The method in use.
    pub fn method(&self) -> IntegrationMethod {
        self.method
    }

    /// The order of this step: 1 (Backward Euler) or 2.
    pub fn order(&self) -> usize {
        self.order
    }

    /// The step size in seconds.
    pub fn step(&self) -> f64 {
        self.steps[0]
    }

    /// The coefficient `a0` of the new value in the derivative.
    pub fn a0(&self) -> f64 {
        self.a[0]
    }

    /// The coefficients of the last two values in the derivative, of a method that does not
    /// use the last derivative.
    pub(crate) fn past(&self) -> (f64, f64) {
        debug_assert_eq!(self.b, 0.0);
        (self.a[1], self.a[2])
    }

    /// The error constant of the method at this order, used by the LTE estimate.
    fn error_constant(&self) -> f64 {
        match (self.method, self.order) {
            (_, 1) => 0.5,
            (IntegrationMethod::Trapezoidal, _) => 1.0 / 12.0,
            (_, _) => 2.0 / 9.0,
        }
    }
}

/// The history of one integrated quantity (a charge or a flux): its values at the
/// last accepted time points and its derivative at the last one.
///
/// Devices keep one per quantity, update it only when a time point is accepted, and
/// use it to build their companion model and their truncation-error estimate.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StateHistory {
    /// `q(n)`, `q(n-1)`, `q(n-2)`.
    q: [f64; 3],
    /// `dq/dt(n)`.
    dq: f64,
}

impl StateHistory {
    /// Starts the history at a DC (or initial-condition) point: constant value `q0`,
    /// zero derivative.
    pub fn reset(&mut self, q0: f64) {
        self.q = [q0; 3];
        self.dq = 0.0;
    }

    /// `(a0, rest)` such that the derivative at the new point is `a0·q(n+1) + rest`.
    pub fn companion(&self, integration: &Integration) -> (f64, f64) {
        let a = &integration.a;
        (
            a[0],
            a[1] * self.q[0] + a[2] * self.q[1] + integration.b * self.dq,
        )
    }

    /// The derivative at the new point for a new value `q`.
    pub fn derivative(&self, integration: &Integration, q: f64) -> f64 {
        let (a0, rest) = self.companion(integration);
        a0 * q + rest
    }

    /// Commits the new value `q` of an accepted step.
    pub fn accept(&mut self, integration: &Integration, q: f64) {
        self.dq = self.derivative(integration, q);
        self.q = [q, self.q[0], self.q[1]];
    }

    /// The value at the last accepted point.
    pub fn value(&self) -> f64 {
        self.q[0]
    }

    /// The derivative at the last accepted point (a capacitor's current, an
    /// inductor's voltage).
    pub fn rate(&self) -> f64 {
        self.dq
    }

    /// The largest step that would keep this quantity's local truncation error within
    /// tolerance, given the new value `q` of the step just solved.
    ///
    /// This is SPICE's estimate (`CKTterr`): the next derivative of `q` is approximated
    /// by divided differences over the last points and compared with a tolerance that
    /// combines `reltol`, `abstol` and `chgtol`, scaled by `trtol`. With
    /// [`SimOptions::strict_steps`], `reltol` applies to the smaller of the step's two rates
    /// only.
    pub fn truncation_step(&self, integration: &Integration, q: f64) -> f64 {
        let order = integration.order;
        let h = integration.steps[0];
        let rate = self.derivative(integration, q);

        let (reference, charge) = if integration.strict {
            (rate.abs().min(self.dq.abs()), 0.0)
        } else {
            (rate.abs().max(self.dq.abs()), q.abs().max(self.q[0].abs()))
        };
        let current_tol = integration.abstol + integration.reltol * reference;
        let charge_tol = integration.reltol * charge.max(integration.chgtol) / h;
        let tol = current_tol.max(charge_tol);

        // Divided differences of order `order + 1` over q(n+1), q(n), q(n-1), q(n-2).
        let mut diff = [q, self.q[0], self.q[1], self.q[2]];
        let mut spans = integration.steps;
        let mut j = order;
        loop {
            for i in 0..=j {
                diff[i] = (diff[i] - diff[i + 1]) / spans[i];
            }
            if j == 0 {
                break;
            }
            j -= 1;
            for i in 0..=j {
                spans[i] = spans[i + 1] + integration.steps[i];
            }
        }

        let error = integration.error_constant() * diff[0].abs();
        let step = integration.trtol * tol / error.max(integration.abstol);
        match order {
            1 => step,
            _ => step.sqrt(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn integration(method: IntegrationMethod, order: usize, steps: [f64; 3]) -> Integration {
        Integration::new(method, order, steps, &SimOptions::default())
    }

    /// History of `f` at the accepted times `t(n) > t(n-1) > t(n-2)`.
    fn history(f: impl Fn(f64) -> f64, times: [f64; 3], rate: f64) -> StateHistory {
        StateHistory {
            q: times.map(&f),
            dq: rate,
        }
    }

    #[test]
    fn backward_euler_is_exact_for_lines() {
        let int = integration(IntegrationMethod::BackwardEuler, 2, [0.1, 0.1, 0.1]);
        assert_eq!(int.order(), 1);
        let h = history(|t| 3.0 * t + 1.0, [1.0, 0.9, 0.8], 0.0);
        assert!((h.derivative(&int, 3.0 * 1.1 + 1.0) - 3.0).abs() < 1e-12);
    }

    #[test]
    fn trapezoidal_is_exact_for_quadratics() {
        // q = t², dq/dt = 2t. Trapezoidal: dq(n+1) = 2/h·(q(n+1)-q(n)) - dq(n).
        let int = integration(IntegrationMethod::Trapezoidal, 2, [0.25, 0.1, 0.1]);
        let h = history(|t| t * t, [1.0, 0.9, 0.8], 2.0);
        assert!((h.derivative(&int, 1.25f64.powi(2)) - 2.5).abs() < 1e-12);
    }

    #[test]
    fn gear2_is_exact_for_quadratics_with_uneven_steps() {
        let int = integration(IntegrationMethod::Gear2, 2, [0.3, 0.1, 0.2]);
        let q = |t: f64| 2.0 * t * t - t + 0.5;
        let h = history(q, [1.0, 0.9, 0.7], 0.0);
        assert!((h.derivative(&int, q(1.3)) - (4.0 * 1.3 - 1.0)).abs() < 1e-10);
    }

    #[test]
    fn gear2_with_equal_steps_is_the_classic_formula() {
        let h = 0.01;
        let int = integration(IntegrationMethod::Gear2, 2, [h, h, h]);
        let expected = [3.0 / (2.0 * h), -4.0 / (2.0 * h), 1.0 / (2.0 * h)];
        for (a, e) in int.a.iter().zip(expected) {
            assert!((a - e).abs() < 1e-9 * e.abs());
        }
    }

    #[test]
    fn accept_shifts_the_history() {
        let int = integration(IntegrationMethod::Trapezoidal, 1, [0.5, 0.5, 0.5]);
        let mut h = StateHistory::default();
        h.reset(2.0);
        h.accept(&int, 3.0);
        assert_eq!(h.value(), 3.0);
        assert_eq!(h.rate(), 2.0);
        assert_eq!(h.q, [3.0, 2.0, 2.0]);
    }

    #[test]
    fn truncation_step_matches_a_hand_computation() {
        // q = t³ sampled with h = 1e-3 everywhere; trapezoidal order 2.
        let h = 1e-3;
        let int = integration(IntegrationMethod::Trapezoidal, 2, [h, h, h]);
        let q = |t: f64| t.powi(3);
        let hist = history(q, [3.0 * h, 2.0 * h, h], 3.0 * (3.0 * h).powi(2));
        let new = q(4.0 * h);
        // Third divided difference of t³ is exactly 1.
        let o = SimOptions::default();
        let rate = hist.derivative(&int, new);
        let tol = (o.abstol + o.reltol * rate.abs().max(hist.dq.abs()))
            .max(o.reltol * new.abs().max(hist.q[0].abs()).max(o.chgtol) / h);
        let expected = (o.trtol * tol / (1.0 / 12.0f64).max(o.abstol)).sqrt();
        let step = hist.truncation_step(&int, new);
        assert!(
            (step - expected).abs() <= 1e-9 * expected,
            "{step} vs {expected}"
        );
    }

    #[test]
    fn strict_steps_compare_with_the_smaller_rate_and_not_with_the_charge() {
        // q = 1 + t³: a large charge, whose rate rises from 2.7e-5 to 4.7e-5.
        let h: f64 = 1e-3;
        let q = |t: f64| 1.0 + t.powi(3);
        let old = 3.0 * (3.0 * h).powi(2);
        let hist = history(q, [3.0 * h, 2.0 * h, h], old);
        let new = q(4.0 * h);
        let step = |strict_steps| {
            let o = SimOptions {
                strict_steps,
                ..SimOptions::default()
            };
            let int = Integration::new(IntegrationMethod::Trapezoidal, 2, [h; 3], &o);
            hist.truncation_step(&int, new)
        };
        // The third divided difference of t³ is 1, and the rule's error constant 1/12.
        let expected = |tolerance: f64| (7.0 * tolerance * 12.0).sqrt();
        // SPICE's rule: a thousandth of the charge, over the step.
        assert!((step(false) / expected(1e-3 * new / h) - 1.0).abs() < 1e-6);
        // The strict one: a thousandth of the rate at the start, plus abstol.
        assert!((step(true) / expected(1e-3 * old + 1e-12) - 1.0).abs() < 1e-6);
        // From rest, the absolute tolerances are left: abstol, or chgtol over the step.
        let still = history(|_| 0.0, [3.0 * h, 2.0 * h, h], 0.0);
        let o = SimOptions {
            strict_steps: true,
            ..SimOptions::default()
        };
        let int = Integration::new(IntegrationMethod::Trapezoidal, 2, [h; 3], &o);
        let third = 1e-9 / (6.0 * h.powi(3));
        let expected = (7.0 * 1e-12 * 12.0 / third).sqrt();
        assert!((still.truncation_step(&int, 1e-9) / expected - 1.0).abs() < 1e-6);
    }

    #[test]
    fn smooth_quantities_allow_larger_steps() {
        let int = integration(IntegrationMethod::Trapezoidal, 2, [1e-6; 3]);
        let flat = history(|_| 1e-6, [3e-6, 2e-6, 1e-6], 0.0);
        let bent = history(|t| (t * 1e6).powi(3) * 1e-6, [3e-6, 2e-6, 1e-6], 0.0);
        assert!(flat.truncation_step(&int, 1e-6) > bent.truncation_step(&int, 64e-6));
    }
}
