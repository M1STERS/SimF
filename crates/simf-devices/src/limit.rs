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

/// SPICE3's limiting of a MOSFET's gate-source voltage (`DEVfetlim`), around the
/// threshold `vto`.
///
/// `new` is the voltage from the latest Newton solution and `old` the one the device
/// was linearized at. A device that is off may turn on only to just above the
/// threshold; one that is on may move by about twice its overdrive (plus 2 V) per
/// iteration; one far on that is turning off stops 2 V above the threshold first.
pub fn fetlim(new: f64, old: f64, vto: f64) -> f64 {
    let vtsthi = (2.0 * (old - vto)).abs() + 2.0;
    let vtstlo = vtsthi / 2.0 + 2.0;
    let vtox = vto + 3.5;
    let delv = new - old;
    if old >= vto {
        if old >= vtox {
            if delv <= 0.0 {
                // Going off.
                if new >= vtox {
                    if -delv > vtstlo {
                        return old - vtstlo;
                    }
                    new
                } else {
                    new.max(vto + 2.0)
                }
            } else if delv >= vtsthi {
                // Staying on.
                old + vtsthi
            } else {
                new
            }
        } else if delv <= 0.0 {
            // The middle region, decreasing.
            new.max(vto - 0.5)
        } else {
            // The middle region, increasing.
            new.min(vto + 4.0)
        }
    } else if delv <= 0.0 {
        // Off and going further off.
        if -delv > vtsthi { old - vtsthi } else { new }
    } else {
        // Off and turning on.
        let vtemp = vto + 0.5;
        if new <= vtemp {
            if delv > vtstlo { old + vtstlo } else { new }
        } else {
            vtemp
        }
    }
}

/// SPICE3's limiting of a MOSFET's drain-source voltage (`DEVlimvds`): below 3.5 V it
/// may rise to 4 V and fall to -0.5 V per iteration; above, it may rise to `3·old + 2`
/// and not fall below 2 V in one iteration.
pub fn limvds(new: f64, old: f64) -> f64 {
    if old >= 3.5 {
        if new > old {
            new.min(3.0 * old + 2.0)
        } else if new < 3.5 {
            new.max(2.0)
        } else {
            new
        }
    } else if new > old {
        new.min(4.0)
    } else {
        new.max(-0.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fet_voltages_move_in_bounded_steps() {
        // Off (old below vto = 1): turning on stops at vto + 0.5.
        assert_eq!(fetlim(10.0, 0.0, 1.0), 1.5);
        // Small changes pass.
        assert_eq!(fetlim(0.2, 0.0, 1.0), 0.2);
        assert_eq!(fetlim(1.2, 1.1, 1.0), 1.2);
        // In the middle region, at most vto + 4 going up and vto - 0.5 going down.
        assert_eq!(fetlim(20.0, 2.0, 1.0), 5.0);
        assert_eq!(fetlim(-20.0, 2.0, 1.0), 0.5);
        // Far on (old = 10): a rise of more than |2·(old - vto)| + 2 = 20 is cut.
        assert_eq!(fetlim(40.0, 10.0, 1.0), 30.0);
        // Far on and falling below vto + 3.5: stop at vto + 2 first.
        assert_eq!(fetlim(0.0, 10.0, 1.0), 3.0);
        // Drain-source steps.
        assert_eq!(limvds(10.0, 0.0), 4.0);
        assert_eq!(limvds(-10.0, 0.0), -0.5);
        assert_eq!(limvds(50.0, 5.0), 17.0);
        assert_eq!(limvds(0.0, 5.0), 2.0);
        assert_eq!(limvds(4.0, 5.0), 4.0);
    }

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
