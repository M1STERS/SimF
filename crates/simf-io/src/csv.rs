//! CSV output: one column per signal (axis first), one row per point. A complex signal
//! (AC analysis) takes two columns, `Re(name)` and `Im(name)`.

use std::io::{self, Write};

use simf_core::Dataset;

/// Writes `dataset` as CSV. Values use the shortest exponent form that reads back to
/// the same f64, so no precision is lost.
pub fn write_csv(dataset: &Dataset, mut out: impl Write) -> io::Result<()> {
    let signals: Vec<_> = dataset.axis.iter().chain(&dataset.signals).collect();
    let header: Vec<String> = signals
        .iter()
        .flat_map(|s| {
            if s.is_complex() {
                vec![format!("Re({})", s.name), format!("Im({})", s.name)]
            } else {
                vec![s.name.clone()]
            }
        })
        .map(|name| quote(&name))
        .collect();
    writeln!(out, "{}", header.join(","))?;
    let mut row = String::new();
    for p in 0..dataset.len() {
        row.clear();
        for (i, signal) in signals.iter().enumerate() {
            if i > 0 {
                row.push(',');
            }
            row.push_str(&format!("{:e}", signal.values[p]));
            if let Some(imaginary) = &signal.imaginary {
                row.push_str(&format!(",{:e}", imaginary[p]));
            }
        }
        writeln!(out, "{row}")?;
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
        };
        let mut bytes = Vec::new();
        write_csv(&ds, &mut bytes).unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "frequency,Re(V(out)),Im(V(out))\n1e1,5e-1,-5e-1\n1e2,0e0,-1e-1\n"
        );
    }
}
