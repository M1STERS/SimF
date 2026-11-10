//! Voltage limiting for Newton-Raphson.
//!
//! The current of a pn junction grows like `e^(v/vt)`, so a Newton step that moves a
//! junction voltage by a volt changes its current by a factor of 10^17 and the
//! iteration diverges or overflows. Limiting replaces such a step by one that moves the
//! *current* by a sensible amount instead, as SPICE3 does.

/// SPICE3's junction voltage limiting (`DEVpnjlim`).
///
/// `new` is the voltage from the latest Newton solution, `old` the one the device was
/// linearized at, `vt` the junction's `n·Vt` and `vcrit` its critical voltage (see
/// [`critical_voltage`]). Above `vcrit` a jump of more than `2·vt` is replaced by the
/// logarithmic step that follows the exponential. Returns the limited voltage and
/// whether it was limited.
pub fn pnjlim(new: f64, old: f64, vt: f64, vcrit: f64) -> (f64, bool) {
    if new > vcrit && (new - old).abs() > 2.0 * vt {
        let limited = if old > 0.0 {
            let arg = 1.0 + (new - old) / vt;
            if arg > 0.0 {
                old + vt * arg.ln()
            } else {
                vcrit
            }
        } else {
            vt * (new / vt).ln()
        };
        (limited, true)
    } else {
        (new, false)
    }
}

/// The voltage above which a junction's current changes so fast that Newton steps
/// must be limited: where the curvature of `is·e^(v/vt)` is largest relative to its
/// slope, `vt·ln(vt / (√2·is))`.
pub fn critical_voltage(is: f64, vt: f64) -> f64 {
    vt * (vt / (std::f64::consts::SQRT_2 * is)).ln()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VT: f64 = 0.025;

    #[test]
    fn small_steps_and_low_voltages_pass_unchanged() {
        let vcrit = critical_voltage(1e-14, VT);
        assert!((0.6..0.8).contains(&vcrit), "{vcrit}");
        assert_eq!(pnjlim(0.5, 0.0, VT, vcrit), (0.5, false));
        assert_eq!(pnjlim(0.71, 0.70, VT, vcrit), (0.71, false));
        // Going down is never limited below vcrit.
        assert_eq!(pnjlim(-5.0, 0.7, VT, vcrit), (-5.0, false));
    }

    #[test]
    fn large_forward_steps_are_logarithmic() {
        let vcrit = critical_voltage(1e-14, VT);
        // From 0.7 V, a jump to 10 V becomes 0.7 + vt·ln(1 + 9.3/vt).
        let (v, limited) = pnjlim(10.0, 0.7, VT, vcrit);
        assert!(limited);
        assert!((v - (0.7 + VT * (1.0 + 9.3 / VT).ln())).abs() < 1e-15);
        assert!(v < 0.9);
        // From a reverse-biased start, the step goes to vt·ln(new/vt).
        let (v, limited) = pnjlim(10.0, -1.0, VT, vcrit);
        assert!(limited);
        assert!((v - VT * (10.0 / VT).ln()).abs() < 1e-15);
        // A large step down from above vcrit to just above it lands on vcrit.
        let (v, limited) = pnjlim(vcrit + 0.01, 5.0, VT, vcrit);
        assert!(limited);
        assert_eq!(v, vcrit);
    }
}
