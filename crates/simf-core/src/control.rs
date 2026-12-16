//! Watching a run from another thread, and stopping it.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// Shared between a run and whoever watches it (a window, say), through an
/// [`Arc`](std::sync::Arc): the watcher reads how far the run has gone and may ask it to
/// stop; a [`Simulator`](crate::Simulator) given one with
/// [`Simulator::set_control`](crate::Simulator::set_control) reports its progress here
/// and, once [`RunControl::stop`] is called, ends the analysis it is running with
/// [`SimError::Stopped`](crate::SimError::Stopped) at its next Newton iteration, time
/// step or sweep point.
///
/// Reading it never changes a run: a run with a control that is never stopped gives the
/// same results, bit for bit, as one without.
#[derive(Debug, Default)]
pub struct RunControl {
    stopped: AtomicBool,
    /// How far the analysis now running is, from 0 to 1, as the bits of an `f64`.
    fraction: AtomicU64,
    /// The caller's counters (see [`RunControl::set_stage`]).
    stage: AtomicUsize,
    runs_done: AtomicUsize,
}

impl RunControl {
    /// A control of a run that has not started.
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the run to stop. It stops at its next Newton iteration, time step or sweep
    /// point; the analysis it was running ends with
    /// [`SimError::Stopped`](crate::SimError::Stopped).
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    /// Whether [`RunControl::stop`] was called.
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// How far the analysis now running is, from 0 to 1: a transient's time over its
    /// `tstop` (0 for an open-ended one), a sweep's points done over its points; 0
    /// while an operating point is being found.
    pub fn fraction(&self) -> f64 {
        f64::from_bits(self.fraction.load(Ordering::Relaxed))
    }

    /// Sets [`RunControl::fraction`] (the simulator does).
    pub fn set_fraction(&self, fraction: f64) {
        self.fraction
            .store(fraction.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// The caller's stage: what the code that runs the analyses counts (the netlist
    /// runner: the index of the analysis running). The simulator never sets it.
    pub fn stage(&self) -> usize {
        self.stage.load(Ordering::Relaxed)
    }

    /// Sets [`RunControl::stage`], and the fraction back to 0.
    pub fn set_stage(&self, stage: usize) {
        self.stage.store(stage, Ordering::Relaxed);
        self.set_fraction(0.0);
    }

    /// How many runs of a `.step` have finished (the caller counts them).
    pub fn runs_done(&self) -> usize {
        self.runs_done.load(Ordering::Relaxed)
    }

    /// Counts one more finished run.
    pub fn run_done(&self) {
        self.runs_done.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_and_stop() {
        let control = RunControl::new();
        assert!(!control.is_stopped());
        assert_eq!(control.fraction(), 0.0);
        control.set_fraction(0.25);
        assert_eq!(control.fraction(), 0.25);
        control.set_fraction(1.5);
        assert_eq!(control.fraction(), 1.0);
        control.set_fraction(-1.0);
        assert_eq!(control.fraction(), 0.0);
        control.set_fraction(0.5);
        control.set_stage(2);
        assert_eq!((control.stage(), control.fraction()), (2, 0.0));
        control.run_done();
        control.run_done();
        assert_eq!(control.runs_done(), 2);
        control.stop();
        assert!(control.is_stopped());
    }
}
