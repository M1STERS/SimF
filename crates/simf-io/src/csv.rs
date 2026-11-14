//! CSV output: one column per signal (axis first), one row per point. A complex signal
//! (AC analysis) takes two columns, `Re(name)` and `Im(name)`.

use std::io::{self, Write};

use simf_core::Dataset;

/// Writes `dataset` as CSV. Values use the shortest exponent form that reads back to
/// the same f64, so no precision is lost.
pub fn write_csv(dataset: &Dataset, out: impl Write) -> io::Result<()> {
    write_csv_runs(&[(&[], dataset)], out)
}

/// The step values of a run of a `.step`, each with its name, and the run's results.
pub type StepRun<'a> = (&'a [(String, f64)], &'a Dataset);

/// Writes the results of the runs of a `.step`, one after the other. Each row starts
/// with the step values of its run, in columns named after what was stepped. The runs
/// must have the same steps and signals; the first one gives the header.
pub fn write_csv_runs(runs: &[StepRun<'_>], mut out: impl Write) -> io::Result<()> {
    let Some((first_step, first)) = runs.first() else {
        return Ok(());
    };
    let signals: Vec<_> = first.axis.iter().chain(&first.signals).collect();
    let header: Vec<String> = first_step
        .iter()
        .map(|(name, _)| name.clone())
        .chain(signals.iter().flat_map(|s| {
            if s.is_complex() {
                vec![format!("Re({})", s.name), format!("Im({})", s.name)]
            } else {
                vec![s.name.clone()]
            }
        }))
        .map(|name| quote(&name))
        .collect();
    writeln!(out, "{}", header.join(","))?;
    let mut row = String::new();
    for (step, dataset) in runs {
        let signals: Vec<_> = dataset.axis.iter().chain(&dataset.signals).collect();
        for p in 0..dataset.len() {
            row.clear();
            let values = step.iter().map(|(_, value)| *value);
            for (i, value) in values
                .chain(signals.iter().map(|s| s.values[p]))
                .enumerate()
            {
                if i > 0 {
                    row.push(',');
                }
                row.push_str(&format!("{value:e}"));
                let signal = i.checked_sub(step.len()).map(|s| signals[s]);
                if let Some(imaginary) = signal.and_then(|s| s.imaginary.as_ref()) {
                    row.push_str(&format!(",{:e}", imaginary[p]));
                }
            }
            writeln!(out, "{row}")?;
        }
    }
    Ok(())
}

fn quote(field: &str) -> String {
    if field.contains([',', '"', '\n']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simf_core::{AnalysisKind, Signal, SignalKind};

    #[test]
    fn writes_axis_then_signals() {
        let mut axis = Signal::new("V1", SignalKind::Voltage);
        axis.values = vec![0.0, 1.0];
        let mut out = Signal::new("V(a,b)", SignalKind::Voltage);
        out.values = vec![0.0, 0.25];
        let ds = Dataset {
            analysis: AnalysisKind::DcSweep,
            axis: Some(axis),
            signals: vec![out],
            events: Vec::new(),
        };
        let mut bytes = Vec::new();
        write_csv(&ds, &mut bytes).unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "V1,\"V(a,b)\"\n0e0,0e0\n1e0,2.5e-1\n"
        );
    }

    #[test]
    fn complex_signals_take_two_columns() {
        let mut axis = Signal::new("frequency", SignalKind::Frequency);
        axis.values = vec![10.0, 100.0];
        let mut out = Signal::new_complex("V(out)", SignalKind::Voltage);
        out.push_complex(simf_core::Complex64::new(0.5, -0.5));
        out.push_complex(simf_core::Complex64::new(0.0, -0.1));
        let ds = Dataset {
            analysis: AnalysisKind::Ac,
            axis: Some(axis),
            signals: vec![out],
            events: Vec::new(),
        };
        let mut bytes = Vec::new();
        write_csv(&ds, &mut bytes).unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "frequency,Re(V(out)),Im(V(out))\n1e1,5e-1,-5e-1\n1e2,0e0,-1e-1\n"
        );
    }

    #[test]
    fn the_runs_of_a_step_follow_each_other_after_their_step_values() {
        let op = |v: f64| {
            let mut out = Signal::new("V(out)", SignalKind::Voltage);
            out.values = vec![v];
            Dataset {
                analysis: AnalysisKind::OperatingPoint,
                axis: None,
                signals: vec![out],
                events: Vec::new(),
            }
        };
        let (first, second) = (op(0.5), op(0.75));
        let step_1 = [("r".to_string(), 1e3), ("V1".to_string(), 1.0)];
        let step_2 = [("r".to_string(), 3e3), ("V1".to_string(), 1.0)];
        let mut bytes = Vec::new();
        write_csv_runs(&[(&step_1[..], &first), (&step_2[..], &second)], &mut bytes).unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "r,V1,V(out)\n1e3,1e0,5e-1\n3e3,1e0,7.5e-1\n"
        );
    }
}
