//! SPICE3's defaults for waveform values a netlist leaves out.
//!
//! In SPICE3 (and ngspice and PSpice) a missing PULSE rise or fall time is the `.tran`
//! step, a missing pulse width or period is the stop time, and so on; several values
//! written as 0 count as missing too. These defaults depend on the `.tran` line, so they
//! are applied when the circuit is built, and `simf-core` only ever sees explicit
//! values.

use simf_core::Transient;
use simf_core::waveform::{
    AcStimulus, Exponential, Function, PiecewiseLinear, Pulse, Sine, SourceValue, Waveform,
};

use crate::ast::{SourceSpec, WaveformSpec};

/// The times SPICE3's waveform defaults are made of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformDefaults {
    /// The `.tran` step: the default rise, fall and exponential times.
    pub tstep: f64,
    /// The `.tran` stop time: the default pulse width, and one over the default sine
    /// frequency.
    pub tstop: f64,
}

impl WaveformDefaults {
    /// Used when a netlist has no `.tran`: then only the value at t = 0 is evaluated,
    /// which none of the defaults change.
    pub const NO_TRANSIENT: Self = Self {
        tstep: 1.0,
        tstop: 1.0,
    };

    /// The defaults of a `.tran`. LTspice syntax allows a step of 0; then the
    /// transient's maximum step takes its place.
    pub fn from_transient(transient: &Transient) -> Self {
        let tstep = if transient.tstep > 0.0 {
            transient.tstep
        } else {
            transient.max_step()
        };
        Self {
            tstep,
            tstop: transient.tstop,
        }
    }
}

impl SourceSpec {
    /// The source's value with every default filled in.
    pub fn resolve(&self, defaults: WaveformDefaults) -> SourceValue {
        SourceValue {
            dc: self.dc,
            waveform: self.waveform.as_ref().map(|w| w.resolve(defaults)),
            ac: self
                .ac
                .map(|(magnitude, phase)| AcStimulus { magnitude, phase }),
        }
    }
}

impl WaveformSpec {
    /// The waveform with every default filled in.
    pub fn resolve(&self, defaults: WaveformDefaults) -> Waveform {
        let WaveformDefaults { tstep, tstop } = defaults;
        match self {
            WaveformSpec::Pulse(v) => Waveform::Pulse(Pulse {
                v1: v[0],
                v2: v[1],
                delay: given(v, 2).unwrap_or(0.0),
                rise: nonzero(v, 3).unwrap_or(tstep),
                fall: nonzero(v, 4).unwrap_or(tstep),
                width: nonzero(v, 5).unwrap_or(tstop),
                // SPICE3's default period is tstop, so the pulse never repeats within
                // the analysis; an infinite period says the same without a cycle
                // boundary at tstop itself.
                period: nonzero(v, 6).unwrap_or(f64::INFINITY),
                cycles: given(v, 7).filter(|&n| n > 0.0).map(|n| n.round() as u64),
            }),
            WaveformSpec::Sine(v) => Waveform::Sine(Sine {
                offset: v[0],
                amplitude: v[1],
                frequency: nonzero(v, 2).unwrap_or(1.0 / tstop),
                delay: given(v, 3).unwrap_or(0.0),
                damping: given(v, 4).unwrap_or(0.0),
                phase: given(v, 5).unwrap_or(0.0),
                cycles: given(v, 6).filter(|&n| n > 0.0),
            }),
            WaveformSpec::Exponential(v) => {
                let delay1 = given(v, 2).unwrap_or(0.0);
                Waveform::Exponential(Exponential {
                    v1: v[0],
                    v2: v[1],
                    delay1,
                    tau1: nonzero(v, 3).unwrap_or(tstep),
                    delay2: nonzero(v, 4).unwrap_or(delay1 + tstep),
                    tau2: nonzero(v, 5).unwrap_or(tstep),
                })
            }
            WaveformSpec::PiecewiseLinear(points) => Waveform::PiecewiseLinear(PiecewiseLinear {
                points: points.clone(),
            }),
            WaveformSpec::Function(settings) => Waveform::Function(Function::new(settings.clone())),
        }
    }
}

/// Value `i`, if written.
fn given(values: &[f64], i: usize) -> Option<f64> {
    values.get(i).copied()
}

/// Value `i`, if written and not 0 (SPICE3 treats 0 as "use the default" here).
fn nonzero(values: &[f64], i: usize) -> Option<f64> {
    given(values, i).filter(|&v| v != 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULTS: WaveformDefaults = WaveformDefaults {
        tstep: 1e-6,
        tstop: 5e-3,
    };

    fn pulse(values: &[f64]) -> Pulse {
        match WaveformSpec::Pulse(values.to_vec()).resolve(DEFAULTS) {
            Waveform::Pulse(p) => p,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pulse_values_as_written() {
        assert_eq!(
            pulse(&[0.0, 1.0, 1e-3, 1e-6, 2e-6, 3e-3, 10e-3, 4.0]),
            Pulse {
                v1: 0.0,
                v2: 1.0,
                delay: 1e-3,
                rise: 1e-6,
                fall: 2e-6,
                width: 3e-3,
                period: 10e-3,
                cycles: Some(4),
            }
        );
    }

    #[test]
    fn pulse_uses_spice3_defaults() {
        // Missing: TD = 0, TR = TF = tstep, PW = tstop, a single pulse.
        let p = pulse(&[0.0, 5.0]);
        assert_eq!(
            (p.delay, p.rise, p.fall, p.width, p.period, p.cycles),
            (0.0, 1e-6, 1e-6, 5e-3, f64::INFINITY, None)
        );
        // Zero edges, width and period count as missing.
        let p = pulse(&[0.0, 1.0, 1e-3, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(
            (p.rise, p.fall, p.width, p.period),
            (1e-6, 1e-6, 5e-3, f64::INFINITY)
        );
        // A zero delay is just 0.
        assert_eq!(pulse(&[0.0, 1.0, 0.0, 1e-9]).delay, 0.0);
    }

    #[test]
    fn sine_and_exp_use_spice3_defaults() {
        let Waveform::Sine(s) = WaveformSpec::Sine(vec![1.0, 2.0]).resolve(DEFAULTS) else {
            panic!()
        };
        assert_eq!(s.frequency, 200.0);
        assert_eq!(
            (s.delay, s.damping, s.phase, s.cycles),
            (0.0, 0.0, 0.0, None)
        );

        let Waveform::Exponential(e) =
            WaveformSpec::Exponential(vec![0.0, 1.0, 2e-3]).resolve(DEFAULTS)
        else {
            panic!()
        };
        assert_eq!(
            (e.delay1, e.tau1, e.delay2, e.tau2),
            (2e-3, 1e-6, 2e-3 + 1e-6, 1e-6)
        );
    }

    #[test]
    fn a_zero_tran_step_uses_the_maximum_step() {
        let tran = Transient {
            tmax: Some(1e-6),
            ..Transient::new(0.0, 5e-3)
        };
        assert_eq!(
            WaveformDefaults::from_transient(&tran),
            WaveformDefaults {
                tstep: 1e-6,
                tstop: 5e-3
            }
        );
        // Without tmax either, the maximum step is (tstop - tstart) / 50.
        let defaults = WaveformDefaults::from_transient(&Transient::new(0.0, 5e-3));
        assert_eq!(defaults.tstep, 1e-4);
        let defaults = WaveformDefaults::from_transient(&Transient::new(2e-6, 5e-3));
        assert_eq!(defaults.tstep, 2e-6);
    }
}
