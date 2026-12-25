//! What a device tells a noise analysis: its sources of noise at the operating point.

use crate::constants::{BOLTZMANN, TEMPERATURE};
use crate::{AcSolution, Complex64, NodeId};

/// Where a source of noise acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// A current from the first row's node, through the source, to the second's.
    Current(Option<usize>, Option<usize>),
    /// A voltage in the equation of a branch.
    Branch(usize),
}

/// One source of noise: its place, and its power spectral density `white + flicker/f`,
/// in A²/Hz (or V²/Hz for a voltage in a branch).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Source {
    place: Place,
    white: f64,
    flicker: f64,
}

/// The sources of noise of one device, filled by [`Device::noise`](crate::Device::noise).
/// They are independent of each other, so their powers add up.
#[derive(Debug, Default)]
pub struct NoiseSources {
    sources: Vec<Source>,
}

impl NoiseSources {
    /// Thermal noise of a conductance of `siemens` between two nodes, at 27 °C: a
    /// current of `4·k·T·G` A²/Hz (Johnson and Nyquist, 1928).
    pub fn thermal(&mut self, p: NodeId, n: NodeId, siemens: f64) {
        self.current(p, n, 4.0 * BOLTZMANN * TEMPERATURE * siemens.abs(), 0.0);
    }

    /// Thermal noise of a resistance of `ohms` that is part of the equation of the
    /// branch in row `branch`, at 27 °C: a voltage of `4·k·T·R` V²/Hz.
    pub fn thermal_in_branch(&mut self, branch: usize, ohms: f64) {
        self.sources.push(Source {
            place: Place::Branch(branch),
            white: 4.0 * BOLTZMANN * TEMPERATURE * ohms.abs(),
            flicker: 0.0,
        });
    }

    /// A noise current between two nodes, of `white + flicker/f` A²/Hz at the frequency
    /// `f`.
    pub fn current(&mut self, p: NodeId, n: NodeId, white: f64, flicker: f64) {
        self.sources.push(Source {
            place: Place::Current(p.row(), n.row()),
            white,
            flicker,
        });
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// The power density these sources give the output at `frequency`: each source's,
    /// times the square of its gain to the output. `adjoint` holds those gains: the
    /// output that one unit in each equation's right-hand side gives.
    pub(crate) fn at_output(&self, adjoint: AcSolution<'_>, frequency: f64) -> f64 {
        let gain =
            |row: Option<usize>| row.map_or(Complex64::new(0.0, 0.0), |r| adjoint.unknown(r));
        self.sources
            .iter()
            .map(|source| {
                let gain = match source.place {
                    Place::Current(p, n) => gain(n) - gain(p),
                    Place::Branch(k) => gain(Some(k)),
                };
                gain.norm_sqr() * (source.white + source.flicker / frequency)
            })
            .sum()
    }
}

/// The noise in a band, as an rms value: the square root of the integral over the
/// frequency of the square of `density` (in V/√Hz or A/√Hz), given at `frequencies` in
/// rising order.
///
/// Between two frequencies the power density is taken as `f^a`, the straight line that
/// a plot with two logarithmic axes shows, which is exact for white and for flicker
/// noise. `None` for fewer than two frequencies, which are no band.
pub fn total_noise(frequencies: &[f64], density: &[f64]) -> Option<f64> {
    if frequencies.len() < 2 || frequencies.len() != density.len() {
        return None;
    }
    if density.contains(&f64::INFINITY) {
        return Some(f64::INFINITY);
    }
    let mut power = 0.0;
    for (f, d) in frequencies.windows(2).zip(density.windows(2)) {
        let (s0, s1) = (d[0] * d[0], d[1] * d[1]);
        let ratio = (f[1] / f[0]).ln();
        power += if ratio <= 0.0 {
            0.0
        } else if s0 > 0.0 && s1 > 0.0 {
            // ∫ s0·(f/f0)^a df = s0·f0·(e^((a+1)·ln(f1/f0)) - 1)/(a+1)
            let exponent = (s1 / s0).ln() / ratio + 1.0;
            let x = exponent * ratio;
            let factor = if x.abs() < 1e-9 {
                ratio
            } else {
                x.exp_m1() / exponent
            };
            s0 * f[0] * factor
        } else {
            0.5 * (s0 + s1) * (f[1] - f[0])
        };
    }
    Some(power.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_of_white_and_flicker_noise_is_exact() {
        let f = [1.0, 10.0, 1e3];
        // White: 2 V/√Hz over 999 Hz.
        let white = total_noise(&f, &[2.0; 3]).unwrap();
        assert!((white - 2.0 * 999f64.sqrt()).abs() < 1e-12 * white);
        // Flicker: a power of 1/f, whose integral is ln(1000).
        let flicker: Vec<f64> = f.iter().map(|f| f.powf(-0.5)).collect();
        let total = total_noise(&f, &flicker).unwrap();
        assert!(
            (total - 1e3f64.ln().sqrt()).abs() < 1e-12 * total,
            "{total}"
        );
        // A power of 1/f²: 1 - 1/1000.
        let steep: Vec<f64> = f.iter().map(|f| 1.0 / f).collect();
        let total = total_noise(&f, &steep).unwrap();
        assert!((total - 0.999f64.sqrt()).abs() < 1e-12, "{total}");
    }

    #[test]
    fn a_band_needs_two_frequencies() {
        assert_eq!(total_noise(&[1.0], &[1.0]), None);
        assert_eq!(total_noise(&[], &[]), None);
        let infinite = f64::INFINITY;
        assert_eq!(
            total_noise(&[1.0, 2.0, 3.0], &[infinite, infinite, 1.0]),
            Some(infinite)
        );
        assert_eq!(total_noise(&[1.0, 2.0], &[0.0, 0.0]), Some(0.0));
        // A point with no noise at one end: the straight line between them.
        assert_eq!(total_noise(&[1.0, 3.0], &[0.0, 2.0]), Some(2.0));
    }
}
