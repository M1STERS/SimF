//! The points of a run as the parts on the schematic read them (LEDs, meters, scopes), from
//! the results of an analysis or from a piece of a live run.

use std::borrow::Cow;

use simf_core::{Dataset, Tape};

/// Points of a run.
pub(super) trait Points {
    /// The time of each point (or the value of another axis), if there is an axis.
    fn times(&self) -> Option<&[f64]>;

    /// The value of the signal `name` (in any case) at every point, if there is one.
    fn values_of(&self, name: &str) -> Option<Cow<'_, [f64]>>;

    /// The number of points.
    fn count(&self) -> usize;
}

impl Points for Dataset {
    fn times(&self) -> Option<&[f64]> {
        Some(&self.axis.as_ref()?.values)
    }

    fn values_of(&self, name: &str) -> Option<Cow<'_, [f64]>> {
        let mut signals = self.signals.iter();
        let signal = signals.find(|s| s.name.eq_ignore_ascii_case(name))?;
        Some(Cow::Borrowed(&signal.values))
    }

    fn count(&self) -> usize {
        self.len()
    }
}

/// Some signals of a piece of a live run: the points where one of them moves, and those needed
/// for the lines between them.
#[derive(Debug, Default)]
pub(super) struct Picked {
    names: Vec<String>,
    times: Vec<f64>,
    values: Vec<Vec<f64>>,
}

impl Picked {
    /// The signals `names` (in any case) of `tape`, those it has.
    pub(super) fn new(tape: &Tape, names: impl IntoIterator<Item = String>) -> Self {
        let tracks = tape.solved().tracks();
        let find = |name: &String| {
            let mut tracks = tracks.iter();
            tracks.position(|t| t.name().eq_ignore_ascii_case(name))
        };
        let names = names.into_iter();
        let (names, signals): (Vec<String>, Vec<usize>) = names
            .filter_map(|name| find(&name).map(|at| (name, at)))
            .unzip();
        let (times, values) = tape.series(&signals, f64::NEG_INFINITY, f64::INFINITY);
        Self {
            names,
            times,
            values,
        }
    }
}

impl Points for Picked {
    fn times(&self) -> Option<&[f64]> {
        Some(&self.times)
    }

    fn values_of(&self, name: &str) -> Option<Cow<'_, [f64]>> {
        let mut names = self.names.iter();
        let at = names.position(|own| own.eq_ignore_ascii_case(name))?;
        Some(Cow::Borrowed(&self.values[at]))
    }

    fn count(&self) -> usize {
        self.times.len()
    }
}

#[cfg(test)]
mod tests {
    use simf_core::{AnalysisKind, Signal, SignalKind};

    use super::super::meters::MeterSignal;
    use super::*;

    /// A meter reads the same in the points of a live run, where a signal is stored only
    /// where it changes, as in the results of the same run.
    #[test]
    fn a_piece_of_a_live_run_reads_as_the_results_do() {
        let signal = |name: &str, kind, values: &[f64]| Signal {
            values: values.to_vec(),
            ..Signal::new(name, kind)
        };
        let results = Dataset {
            analysis: AnalysisKind::Transient,
            axis: Some(signal("time", SignalKind::Time, &[0.0, 1.0, 2.0, 3.0])),
            signals: vec![
                signal("V(a)", SignalKind::Voltage, &[5.0, 5.0, 5.0, 4.0]),
                signal("V(b)", SignalKind::Voltage, &[1.0, 2.0, 2.0, 2.0]),
                signal("I(R1)", SignalKind::Current, &[0.5, 0.5, 0.5, 0.5]),
            ],
            events: Vec::new(),
        };
        let live: Tape = simf_core::Recording::from_dataset(&results).unwrap().into();
        let live = Picked::new(&live, ["v(a)", "V(b)", "I(R1)"].map(String::from));
        let between = MeterSignal::Voltage {
            plus: Some("a".into()),
            minus: Some("B".into()),
        };
        let current = MeterSignal::Current("i(r1)".into());
        assert_eq!(live.count(), results.count());
        assert_eq!(Points::times(&live), Points::times(&results));
        for (meter, want) in [(&between, [4.0, 3.0, 3.0, 2.0]), (&current, [0.5; 4])] {
            assert_eq!(meter.values(&results, 0..4).unwrap(), want);
            assert_eq!(meter.values(&live, 0..4).unwrap(), want);
            assert_eq!(meter.values(&live, 1..3).unwrap(), want[1..3]);
        }
        let missing = MeterSignal::Current("I(R9)".into());
        assert_eq!(missing.values(&live, 0..4).unwrap_err(), "I(R9)");
    }
}
