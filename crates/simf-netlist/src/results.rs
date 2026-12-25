//! Results as files: the `.raw` plot of each analysis, the file names of a simulation
//! with several analyses, and SimF's own file, which holds them all.

use std::path::{Path, PathBuf};

use simf_core::AnalysisKind;
use simf_io::{RawError, RawPlot, RawVariable, Results, ResultsRun};

use crate::build::{Run, Simulation};
use crate::step::StepTarget;

impl Simulation {
    /// What SimF's own results file (see [`simf_io::results`]) holds of the simulation:
    /// every run, with its steps, analyses and Fourier tables, and the warnings.
    pub fn into_results(self, title: impl Into<String>) -> Results {
        Results {
            title: title.into(),
            warnings: self.warnings,
            runs: self
                .runs
                .into_iter()
                .map(|run| ResultsRun {
                    step: run.step,
                    datasets: run.datasets,
                    fourier: run.fourier,
                })
                .collect(),
        }
    }
}

/// The plot of analysis `index`. With `.step`, the runs follow each other in one
/// stepped plot, as in the files LTspice writes; an operating point (or a `.tf`) then gets the
/// first stepped quantity as its first column, as in LTspice, so that it has an axis.
pub fn raw_plot(simulation: &Simulation, index: usize, title: &str) -> Result<RawPlot, RawError> {
    let plot = |run: &Run| RawPlot::from_dataset(&run.datasets[index], title);
    let Some(first) = simulation.steps.first() else {
        return Ok(plot(&simulation.runs[0]));
    };
    let joined = RawPlot::stepped(simulation.runs.iter().map(plot).collect())?;
    if !simulation.runs[0].datasets[index].analysis.is_one_point() {
        return Ok(joined);
    }
    let values = simulation.runs.iter().map(|run| run.step[0].1).collect();
    Ok(joined.with_first_column(ltspice_column(&first.target), values))
}

/// The column LTspice gives a stepped quantity in a stepped operating point: its name
/// in lowercase, and `param`, the source's quantity or the model's type as its type.
fn ltspice_column(target: &StepTarget) -> RawVariable {
    let (name, kind) = match target {
        StepTarget::Param(name) => (name.clone(), "param".to_string()),
        StepTarget::Source(name) => {
            let current = name.starts_with(['i', 'I']);
            let kind = if current { "current" } else { "voltage" };
            (name.clone(), kind.to_string())
        }
        StepTarget::Model {
            kind, parameter, ..
        } => (parameter.clone(), kind.clone()),
    };
    RawVariable {
        name: name.to_ascii_lowercase(),
        kind: kind.to_ascii_lowercase(),
    }
}

/// With several analyses, `out.raw` becomes `out.op.raw`, `out.dc.raw`...
pub fn output_path(base: &Path, analysis: AnalysisKind, analyses: usize) -> PathBuf {
    if analyses == 1 {
        return base.to_path_buf();
    }
    let tag = match analysis {
        AnalysisKind::OperatingPoint => "op",
        AnalysisKind::DcSweep => "dc",
        AnalysisKind::Transient => "tran",
        AnalysisKind::Ac => "ac",
        AnalysisKind::Noise => "noise",
        AnalysisKind::TransferFunction => "tf",
    };
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let name = match base.extension() {
        Some(ext) => format!("{stem}.{tag}.{}", ext.to_string_lossy()),
        None => format!("{stem}.{tag}"),
    };
    base.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_paths_get_an_analysis_tag_when_needed() {
        let base = Path::new("out/results.raw");
        assert_eq!(
            output_path(base, AnalysisKind::DcSweep, 1),
            PathBuf::from("out/results.raw")
        );
        assert_eq!(
            output_path(base, AnalysisKind::DcSweep, 2),
            PathBuf::from("out/results.dc.raw")
        );
        assert_eq!(
            output_path(Path::new("data"), AnalysisKind::OperatingPoint, 2),
            PathBuf::from("data.op")
        );
    }
}
