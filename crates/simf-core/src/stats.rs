//! Counters and timings of the work a [`Simulator`](crate::Simulator) does.

use std::fmt;
use std::time::Duration;

/// What a [`Simulator`](crate::Simulator) has done so far, over every analysis it ran:
/// how many Newton iterations, factorizations and solves, and where the time went.
///
/// The times are measured around the parts of every Newton iteration: evaluating the
/// nonlinear devices' models (`linearize`), writing the matrix (the devices' `load`, or
/// `load_ac`), factoring the matrix, and solving with the factors. Whatever is left of
/// an analysis's run time is the analysis's own bookkeeping, such as step control and
/// recording results.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Statistics {
    /// Unknowns of the circuit's equations: node voltages and branch currents.
    pub unknowns: usize,
    /// Entries of the matrix that can be non-zero.
    pub matrix_entries: usize,
    /// Independent parts a transient solves one by one (see the architecture guide): 0 if
    /// the circuit is solved as a whole.
    pub parts: usize,
    /// How often a time point left out a part because it was at rest.
    pub parts_at_rest: u64,
    /// Waveforms of single parts solved to be used again (see the architecture guide), how
    /// often one was used again, and how often one solved again to check it did not agree.
    pub waveforms: u64,
    /// See [`waveforms`](Self::waveforms).
    pub waveforms_reused: u64,
    /// See [`waveforms`](Self::waveforms).
    pub waveforms_refused: u64,
    /// Solutions of a large part whose iterations started at what it did after the same edge
    /// before (see the architecture guide).
    pub steps_hinted: u64,
    /// Solutions of a large part taken from what it did after the same edge before, from the
    /// same voltages.
    pub steps_repeated: u64,
    /// Newton iterations (one per solve in a linear circuit). At a time point solved by
    /// parts, those of the part that took most.
    pub newton_iterations: u64,
    /// Matrix factorizations.
    pub factorizations: u64,
    /// Factorizations skipped because the matrix had not changed since the last one.
    pub reused_factorizations: u64,
    /// Solves with the factors.
    pub solves: u64,
    /// Transient time points accepted.
    pub accepted_steps: u64,
    /// Transient steps rejected: their truncation error was too large, or Newton did
    /// not converge.
    pub rejected_steps: u64,
    /// Refinement steps: a solve's result missed its equations by more than rounding,
    /// so a correction was solved for and added (see the Newton section of the
    /// architecture guide). Each is also one of the [`solves`](Self::solves).
    pub refinements: u64,
    /// Matrices that the fixed pivot order was not good enough for, so that
    /// the solver that chooses its pivots every time factored them (see
    /// [`FixedPivotLu`](crate::solver::FixedPivotLu)). Once it has stopped choosing orders
    /// for a circuit, every matrix is one.
    pub fallbacks: u64,
    /// Rules that fired (see [`crate::events`]), and analog voltages that crossed a
    /// threshold of a part simulated by events (see [`crate::subsystem`]).
    pub events: u64,
    /// Time spent evaluating the nonlinear devices' models around each iterate: their
    /// `linearize`.
    pub linearize_time: Duration,
    /// Time spent writing the matrix and the right-hand side: the devices' `load` and
    /// `load_ac`.
    pub load_time: Duration,
    /// Time spent factoring matrices.
    pub factor_time: Duration,
    /// Time spent solving with the factors.
    pub solve_time: Duration,
}

/// Adds the work of another run, such as one step of a `.step`. The counts and times
/// add up; the size of the equations is the larger of the two.
impl std::ops::AddAssign for Statistics {
    fn add_assign(&mut self, other: Self) {
        self.unknowns = self.unknowns.max(other.unknowns);
        self.matrix_entries = self.matrix_entries.max(other.matrix_entries);
        self.parts = self.parts.max(other.parts);
        self.parts_at_rest += other.parts_at_rest;
        self.waveforms += other.waveforms;
        self.waveforms_reused += other.waveforms_reused;
        self.waveforms_refused += other.waveforms_refused;
        self.steps_hinted += other.steps_hinted;
        self.steps_repeated += other.steps_repeated;
        self.newton_iterations += other.newton_iterations;
        self.factorizations += other.factorizations;
        self.reused_factorizations += other.reused_factorizations;
        self.solves += other.solves;
        self.accepted_steps += other.accepted_steps;
        self.rejected_steps += other.rejected_steps;
        self.refinements += other.refinements;
        self.fallbacks += other.fallbacks;
        self.events += other.events;
        self.linearize_time += other.linearize_time;
        self.load_time += other.load_time;
        self.factor_time += other.factor_time;
        self.solve_time += other.solve_time;
    }
}

impl fmt::Display for Statistics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        writeln!(
            f,
            "  unknowns           {} ({} matrix entries)",
            self.unknowns, self.matrix_entries
        )?;
        if self.parts > 0 {
            writeln!(
                f,
                "  independent parts  {} (left out at rest {} times)",
                self.parts, self.parts_at_rest
            )?;
        }
        if self.waveforms > 0 {
            writeln!(
                f,
                "  waveforms          {} solved, used again {} times",
                self.waveforms, self.waveforms_reused
            )?;
        }
        if self.waveforms_refused > 0 {
            writeln!(
                f,
                "  waveforms refused  {} did not repeat",
                self.waveforms_refused
            )?;
        }
        if self.steps_hinted > 0 {
            writeln!(
                f,
                "  steps hinted       {} started where one like it ended",
                self.steps_hinted
            )?;
        }
        if self.steps_repeated > 0 {
            writeln!(
                f,
                "  steps repeated     {} of a large part, known already",
                self.steps_repeated
            )?;
        }
        writeln!(f, "  Newton iterations  {}", self.newton_iterations)?;
        writeln!(
            f,
            "  factorizations     {} ({} more skipped: matrix unchanged)",
            self.factorizations, self.reused_factorizations
        )?;
        writeln!(f, "  solves             {}", self.solves)?;
        if self.refinements > 0 {
            writeln!(f, "  refinements        {}", self.refinements)?;
        }
        if self.fallbacks > 0 {
            writeln!(f, "  solver fallbacks   {}", self.fallbacks)?;
        }
        if self.accepted_steps + self.rejected_steps > 0 {
            writeln!(
                f,
                "  time points        {} accepted, {} rejected",
                self.accepted_steps, self.rejected_steps
            )?;
        }
        if self.events > 0 {
            writeln!(f, "  events             {}", self.events)?;
        }
        writeln!(f, "  evaluating devices {:.3} ms", ms(self.linearize_time))?;
        writeln!(f, "  writing the matrix {:.3} ms", ms(self.load_time))?;
        writeln!(f, "  factoring          {:.3} ms", ms(self.factor_time))?;
        write!(f, "  solving            {:.3} ms", ms(self.solve_time))
    }
}
