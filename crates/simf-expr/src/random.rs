//! SimF's random numbers, for the Monte Carlo functions of expressions (`mc`,
//! `gauss`, `agauss`...).
//!
//! The generator is counter-based: the k-th number of a run is a hash of the seed, the
//! run's index and k. A number therefore depends on those three alone. The order in
//! which runs finish, and the thread that evaluates them, change nothing. The hash is
//! SplitMix64 (Steele, Lea and Flood, "Fast splittable pseudorandom number
//! generators", 2014): its mixing function picks a starting point for each seed and
//! run, from which the run's numbers follow as in SplitMix64 itself. Tests pin the
//! first numbers, so the values stay the same from one version of SimF to the next.

use std::cell::Cell;

/// The seed without `.options seed=N`: 1, as in ngspice.
pub const DEFAULT_SEED: u64 = 1;

/// SplitMix64's increment, 2^64 divided by the golden ratio.
const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// SplitMix64's mixing function.
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// How much one run's netlist may take to work out ([`Draws::spend`]). A circuit of 10,000
/// elements takes about a million.
const MAX_WORK: u64 = 50_000_000;

/// The work of a term of a formula each time it is folded or copied, besides one for each
/// byte of the names in it: five million terms at most, so that no formula grows to fill the memory.
pub(crate) const TERM_WORK: u64 = 10;

/// How deep formulas, functions and parameters may go into one another
/// ([`Draws::descend`]), counted together: each level takes some of the stack.
pub(crate) const MAX_DEPTH: usize = 1500;

/// The numbers of one run. Each evaluation of a netlist has its own, so no two
/// threads ever share one.
///
/// It also counts the work of that evaluation: a small netlist can ask for more than any
/// computer can do (a subcircuit that uses another twice, which uses another twice...), and
/// one may come from a file someone downloaded.
#[derive(Debug)]
pub struct Draws {
    /// Where the run's numbers start: a hash of the seed and the run's index.
    start: u64,
    /// How many numbers have been drawn.
    next: Cell<u64>,
    work: Cell<u64>,
    depth: Cell<usize>,
}

/// A level deeper, until it is dropped ([`Draws::descend`]).
#[derive(Debug)]
pub struct Descent<'a> {
    draws: &'a Draws,
    levels: usize,
}

impl Drop for Descent<'_> {
    fn drop(&mut self) {
        let depth = &self.draws.depth;
        depth.set(depth.get() - self.levels);
    }
}

impl Draws {
    /// The numbers of run `run` (counted from 0) with the seed `seed`.
    pub fn new(seed: u64, run: u64) -> Self {
        let seeded = mix(seed.wrapping_add(GAMMA));
        Self {
            start: mix(seeded ^ run.wrapping_add(1).wrapping_mul(GAMMA)),
            next: Cell::new(0),
            work: Cell::new(0),
            depth: Cell::new(0),
        }
    }

    /// Counts `steps` more of work: an error once the run's netlist takes too much. A term of
    /// a formula is `TERM_WORK` steps.
    pub fn spend(&self, steps: u64) -> Result<(), String> {
        let work = self.work.get().saturating_add(steps);
        self.work.set(work);
        if work > MAX_WORK {
            return Err("the netlist is too large to work out: its subcircuits, functions or parameters multiply".into());
        }
        Ok(())
    }

    /// Goes `levels` deeper into formulas until the result is dropped, or an error if that is
    /// too deep.
    pub fn descend(&self, levels: usize) -> Result<Descent<'_>, String> {
        let depth = self.depth.get() + levels;
        if depth > MAX_DEPTH {
            return Err("the formula is too long or nested too deeply: split it, or write its functions or parameters with fewer steps between them".into());
        }
        self.depth.set(depth);
        Ok(Descent {
            draws: self,
            levels,
        })
    }

    /// How many numbers have been drawn (a normal number takes two).
    pub fn count(&self) -> u64 {
        self.next.get()
    }

    /// The next 64 random bits.
    fn bits(&self) -> u64 {
        let k = self.next.get();
        self.next.set(k + 1);
        mix(self
            .start
            .wrapping_add(k.wrapping_add(1).wrapping_mul(GAMMA)))
    }

    /// A number uniformly distributed in [0, 1), with 53 random bits.
    pub fn uniform(&self) -> f64 {
        (self.bits() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A number uniformly distributed in [-1, 1).
    pub fn symmetric(&self) -> f64 {
        2.0 * self.uniform() - 1.0
    }

    /// A number from the standard normal distribution (mean 0, sigma 1), by the
    /// Box-Muller transform of two uniform numbers. The first is taken in (0, 1], so
    /// its logarithm is finite.
    pub fn normal(&self) -> f64 {
        let radius = (1.0 - self.uniform()).ln();
        let angle = std::f64::consts::TAU * self.uniform();
        (-2.0 * radius).sqrt() * angle.cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 100_000;

    fn mean_and_sigma(values: &[f64]) -> (f64, f64) {
        let n = values.len() as f64;
        let mean = values.iter().sum::<f64>() / n;
        let variance = values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0);
        (mean, variance.sqrt())
    }

    /// The values must never change: a netlist's Monte Carlo runs give the same
    /// results in every version of SimF.
    #[test]
    fn the_first_numbers_are_fixed() {
        let draws = Draws::new(DEFAULT_SEED, 0);
        let bits: Vec<u64> = (0..3).map(|_| draws.bits()).collect();
        assert_eq!(
            bits,
            [
                6654953048204110715,
                16628365226939613132,
                2850129661852505442
            ]
        );
        let draws = Draws::new(DEFAULT_SEED, 1);
        assert_eq!(draws.uniform().to_bits(), 4603114842800863958);
        assert_eq!(draws.normal().to_bits(), 4613374368282310495);
    }

    #[test]
    fn a_number_depends_only_on_the_seed_the_run_and_its_place() {
        let a = Draws::new(1, 7);
        let b = Draws::new(1, 7);
        let first: Vec<f64> = (0..5).map(|_| a.uniform()).collect();
        let again: Vec<f64> = (0..5).map(|_| b.uniform()).collect();
        assert_eq!(first, again);
        assert_eq!(a.count(), 5);
        // Another run or another seed gives other numbers.
        assert_ne!(Draws::new(1, 8).uniform(), first[0]);
        assert_ne!(Draws::new(2, 7).uniform(), first[0]);
        // Numbers are not shifted copies of another run's.
        let other: Vec<f64> = (0..5).map(|_| Draws::new(1, 8).uniform()).collect();
        assert!(first.iter().all(|x| !other.contains(x)));
    }

    #[test]
    fn uniform_numbers_fill_zero_to_one_evenly() {
        let draws = Draws::new(1, 0);
        let values: Vec<f64> = (0..N).map(|_| draws.uniform()).collect();
        assert!(values.iter().all(|x| (0.0..1.0).contains(x)));
        // Within 4 standard errors of a uniform distribution's mean (1/2) and
        // variance (1/12; its standard error is sqrt((1/80 - 1/144) / N)).
        let (mean, sigma) = mean_and_sigma(&values);
        let n = N as f64;
        assert!(
            (mean - 0.5).abs() < 4.0 * (1.0 / 12f64).sqrt() / n.sqrt(),
            "{mean}"
        );
        let variance_error = ((1.0 / 80.0 - 1.0 / 144.0) / n).sqrt();
        assert!(
            (sigma * sigma - 1.0 / 12.0).abs() < 4.0 * variance_error,
            "{sigma}"
        );
        // Each tenth of [0, 1) gets a tenth of the numbers.
        let mut bins = [0usize; 10];
        for x in &values {
            bins[(x * 10.0) as usize] += 1;
        }
        let bin_error = (0.1 * 0.9 / n).sqrt();
        for (k, count) in bins.iter().enumerate() {
            let share = *count as f64 / n;
            assert!((share - 0.1).abs() < 4.0 * bin_error, "bin {k}: {share}");
        }
        // Symmetric numbers cover [-1, 1).
        let symmetric: Vec<f64> = (0..N).map(|_| draws.symmetric()).collect();
        assert!(symmetric.iter().all(|x| (-1.0..1.0).contains(x)));
        let (mean, _) = mean_and_sigma(&symmetric);
        assert!(mean.abs() < 4.0 * (1.0 / 3f64).sqrt() / n.sqrt(), "{mean}");
    }

    #[test]
    fn normal_numbers_have_mean_0_and_sigma_1() {
        let draws = Draws::new(1, 0);
        let values: Vec<f64> = (0..N).map(|_| draws.normal()).collect();
        assert!(values.iter().all(|x| x.is_finite()));
        let (mean, sigma) = mean_and_sigma(&values);
        let n = N as f64;
        assert!(mean.abs() < 4.0 / n.sqrt(), "{mean}");
        assert!((sigma - 1.0).abs() < 4.0 / (2.0 * n).sqrt(), "{sigma}");
        // 68.27 % within one sigma, 95.45 % within two.
        for (k, expected) in [(1.0, 0.682_689), (2.0, 0.954_500)] {
            let share = values.iter().filter(|x| x.abs() < k).count() as f64 / n;
            let error = (expected * (1.0 - expected) / n).sqrt();
            assert!(
                (share - expected).abs() < 4.0 * error,
                "within {k}: {share}"
            );
        }
        // Two numbers per normal one.
        assert_eq!(draws.count(), 2 * N as u64);
    }

    #[test]
    fn runs_are_uncorrelated() {
        let (a, b) = (Draws::new(1, 0), Draws::new(1, 1));
        let n = 10_000;
        let pairs: Vec<(f64, f64)> = (0..n).map(|_| (a.symmetric(), b.symmetric())).collect();
        let correlation = pairs.iter().map(|(x, y)| x * y).sum::<f64>() / n as f64 * 3.0;
        assert!(correlation.abs() < 4.0 / (n as f64).sqrt(), "{correlation}");
    }
}
