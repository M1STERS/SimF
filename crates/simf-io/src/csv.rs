//! CSV output: one column per signal (axis first), one row per point.

use std::io::{self, Write};

use simf_core::Dataset;

/// Writes `dataset` as CSV. Values use the shortest exponent form that reads back to
/// the same f64, so no precision is lost.
pub fn write_csv(dataset: &Dataset, mut out: impl Write) -> io::Result<()> {
    let signals: Vec<_> = dataset.axis.iter().chain(&dataset.signals).collect();
    let header: Vec<String> = signals.iter().map(|s| quote(&s.name)).collect();
    writeln!(out, "{}", header.join(","))?;
    let mut row = String::new();
    for p in 0..dataset.len() {
        row.clear();
        for (i, signal) in signals.iter().enumerate() {
            if i > 0 {
                row.push(',');
            }
            row.push_str(&format!("{:e}", signal.values[p]));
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
}
