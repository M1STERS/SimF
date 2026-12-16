//! Results turned into plots for the viewer: each plot of a `.raw` file (SimF's or
//! LTspice's) becomes its signals and its runs, each run a [`Table`].
//!
//! - A complex (AC) signal becomes two columns: its magnitude in dB and its phase in
//!   degrees ([`scale::decibels`], [`scale::degrees`]).
//! - A stepped plot is split into its runs where the axis returns to its first value
//!   ([`RawPlot::runs`]). The runs are named by the `.step` lines of an LTspice log of
//!   the same name beside the file when their count matches, else `run 1`, `run 2`….
//! - A sweep that runs downwards is turned round (the line drawn is the same).
//! - An operating point has no axis: its points are listed, not drawn.

use std::path::{Path, PathBuf};

use simf_core::{AnalysisKind, Dataset};
use simf_io::{RawData, RawPlot, read_raw};
use simf_netlist::{Run as SimRun, Simulation};

use super::scale;
use super::store::{BLOCK, LIVE_BUDGET, Table};

/// What kind of analysis made a plot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlotKind {
    /// `.tran`.
    Transient,
    /// `.ac`: complex signals, shown as dB and degrees.
    Ac,
    /// `.dc` (and any other swept plot).
    Sweep,
    /// `.op`: no axis, a list of values.
    OperatingPoint,
}

/// One signal of a plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalInfo {
    /// Its name, such as `V(out)`.
    pub name: String,
    /// Its unit: `V`, `A`, `s`, `Hz`, or empty.
    pub unit: String,
}

/// One run of a plot: the whole plot, or one step of a `.step`.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Its name (`r=2k`, `run 3`), empty for a plot without steps.
    pub label: String,
    /// Its points. Signal `s` is column `s`, or, in an AC plot, columns `2s` (dB) and
    /// `2s + 1` (degrees).
    pub table: Table,
}

/// One plot: an analysis's signals and runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Plot {
    /// The `Plotname:` line, such as `Transient Analysis`.
    pub name: String,
    /// What made it.
    pub kind: PlotKind,
    /// The axis (time, frequency, the swept value); for an operating point, what names
    /// its points.
    pub axis: SignalInfo,
    /// Whether the axis starts logarithmic (an AC sweep by decades or octaves).
    pub log_axis: bool,
    /// The signals, the axis left out.
    pub signals: Vec<SignalInfo>,
    /// The runs, at least one unless `problem` says why not.
    pub runs: Vec<Run>,
    /// Why some or all runs could not be read.
    pub problem: Option<String>,
}

impl Plot {
    /// Whether the plot has several runs (a `.step`).
    pub fn is_stepped(&self) -> bool {
        self.runs.len() > 1
    }

    /// The columns of signal `s` in each run's table: one, or (AC) dB then degrees.
    pub fn columns(&self, s: usize) -> (usize, Option<usize>) {
        match self.kind {
            PlotKind::Ac => (2 * s, Some(2 * s + 1)),
            _ => (s, None),
        }
    }

    /// The first and last value of the axis over all runs.
    pub fn x_range(&self) -> Option<(f64, f64)> {
        self.runs
            .iter()
            .filter_map(|r| r.table.x_range())
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Finds a signal by name, ignoring case.
    pub fn signal(&self, name: &str) -> Option<usize> {
        self.signals
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
    }
}

/// The plots of one file (or one simulation).
#[derive(Debug, Clone, PartialEq)]
pub struct Waves {
    /// Where they came from: the file, or the simulation's title.
    pub source: String,
    /// The file, if they came from one.
    pub path: Option<PathBuf>,
    /// The plots, in the file's order.
    pub plots: Vec<Plot>,
}

impl Waves {
    /// Reads a `.raw` file, and the `.step` lines of an LTspice log beside it.
    pub fn open(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read the file: {e}"))?;
        let raw = read_raw(&bytes).map_err(|e| e.to_string())?;
        let labels = log_beside(path)
            .map(|text| step_labels(&text))
            .unwrap_or_default();
        Ok(Self {
            source: path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into(),
            ),
            path: Some(path.to_path_buf()),
            plots: raw.iter().map(|p| plot(p, &labels)).collect(),
        })
    }

    /// The results of one simulation (one analysis, no steps).
    pub fn from_dataset(dataset: &Dataset, source: &str) -> Self {
        Self {
            source: source.to_string(),
            path: None,
            plots: vec![plot(&RawPlot::from_dataset(dataset, source), &[])],
        }
    }

    /// A live run's results so far: its first points (`first`, a transient), in a plot
    /// whose table keeps at most [`live_budget`] points as more are pushed.
    pub fn live(first: &Dataset, source: &str) -> Self {
        let mut waves = Self::from_dataset(first, source);
        for plot in &mut waves.plots {
            let budget = live_budget(plot.signals.len());
            for run in &mut plot.runs {
                run.table =
                    std::mem::replace(&mut run.table, Table::empty(0)).with_budget(Some(budget));
            }
        }
        waves
    }

    /// Adds a live run's next points (`more`, with the signals of the first) to the
    /// end of its plot. Signals are matched by name.
    pub fn push(&mut self, more: &Dataset) -> Result<(), String> {
        let plot = self
            .plots
            .first_mut()
            .ok_or_else(|| "no plot to add points to".to_string())?;
        let Some(axis) = &more.axis else {
            return Err("the points have no time axis".into());
        };
        let columns: Vec<&[f64]> = plot
            .signals
            .iter()
            .map(|s| {
                more.signal(&s.name)
                    .map(|signal| signal.values.as_slice())
                    .ok_or_else(|| format!("the points have no {}", s.name))
            })
            .collect::<Result<_, _>>()?;
        let table = &mut plot
            .runs
            .first_mut()
            .ok_or_else(|| "no run to add points to".to_string())?
            .table;
        let mut values = vec![0.0; columns.len()];
        for (k, &t) in axis.values.iter().enumerate() {
            for (value, column) in values.iter_mut().zip(&columns) {
                *value = column.get(k).copied().unwrap_or(f64::NAN);
            }
            table.push(t, &values).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// The results of a simulation: a plot per analysis, in the netlist's order, whose
    /// runs are those of its `.step` lines, named as SimF names them (`r=2000`).
    pub fn from_simulation(simulation: &Simulation, source: &str) -> Self {
        let analyses = simulation.runs.first().map_or(0, |r| r.datasets.len());
        let stepped = !simulation.steps.is_empty();
        let labels: Vec<String> = if stepped {
            simulation.runs.iter().map(SimRun::label).collect()
        } else {
            Vec::new()
        };
        let plots = (0..analyses)
            .map(|index| {
                let raw = |run: &SimRun| RawPlot::from_dataset(&run.datasets[index], source);
                let first = &simulation.runs[0];
                if first.datasets[index].analysis == AnalysisKind::OperatingPoint {
                    // One point per run, listed with the run's label.
                    let runs: Vec<RawPlot> = simulation.runs.iter().map(raw).collect();
                    return match RawPlot::stepped(runs) {
                        Ok(joined) => plot(&joined, &labels),
                        Err(e) => Plot {
                            problem: Some(e.to_string()),
                            ..plot(&raw(first), &[])
                        },
                    };
                }
                // Each run is a plot of its own; their runs are put together, so a run
                // never depends on where its axis returns to its first value.
                let mut joined = plot(&raw(first), &[]);
                joined.runs.truncate(1);
                for (r, run) in simulation.runs.iter().enumerate().skip(1) {
                    let one = plot(&raw(run), &[]);
                    if let Some(problem) = one.problem {
                        joined.problem = Some(problem);
                    }
                    joined.runs.extend(one.runs.into_iter().take(1));
                    debug_assert_eq!(joined.runs.len(), r + 1);
                }
                if stepped {
                    for (run, label) in joined.runs.iter_mut().zip(&labels) {
                        run.label = label.clone();
                    }
                }
                joined
            })
            .collect();
        Self {
            source: source.to_string(),
            path: None,
            plots,
        }
    }
}

/// The values (axis and signals) a live run's table keeps at most: 16 Mi, 128 MiB of
/// numbers, before its pyramid.
pub const LIVE_VALUES: usize = 1 << 24;

/// The points a live run's table of `signals` signals keeps: [`LIVE_BUDGET`] points,
/// fewer when that many would hold more than [`LIVE_VALUES`] values (a circuit with a
/// chip has dozens of signals).
pub fn live_budget(signals: usize) -> usize {
    (LIVE_VALUES / (signals + 1)).clamp(4 * BLOCK, LIVE_BUDGET)
}

/// The text of the LTspice log that goes with a raw file: `x.log` for `x.raw`, and for
/// the operating point LTspice writes beside a transient, `x.op.raw`, also `x.log`.
fn log_beside(path: &Path) -> Option<String> {
    let mut candidates = vec![path.with_extension("log")];
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && let Some(base) = stem.strip_suffix(".op")
    {
        candidates.push(path.with_file_name(format!("{base}.log")));
    }
    let bytes = candidates.iter().find_map(|p| std::fs::read(p).ok())?;
    Some(decode(&bytes))
}

/// Log text, written by LTspice in UTF-8 or (older versions) UTF-16LE.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let nuls = bytes.iter().filter(|&&b| b == 0).count();
    if bytes.len() >= 2 && nuls * 4 > bytes.len() {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
            .trim_start_matches('\u{feff}')
            .to_string()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// The runs a log names, in order: what follows `.step` on each of its `.step` lines
/// (`r=316.227766016838`).
pub fn step_labels(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| line.trim().strip_prefix(".step "))
        .map(|rest| rest.trim().to_string())
        .collect()
}

/// A unit from a raw file's variable type.
fn unit(kind: &str) -> &'static str {
    let kind = kind.to_ascii_lowercase();
    if kind.contains("current") {
        "A"
    } else if kind.contains("voltage") {
        "V"
    } else if kind == "time" {
        "s"
    } else if kind == "frequency" {
        "Hz"
    } else {
        ""
    }
}

fn info(variable: &simf_io::RawVariable) -> SignalInfo {
    SignalInfo {
        name: variable.name.clone(),
        unit: unit(&variable.kind).to_string(),
    }
}

/// One plot of a raw file, its runs named by `labels` when their count matches.
pub fn plot(raw: &RawPlot, labels: &[String]) -> Plot {
    let complex = matches!(raw.data, RawData::Complex(_));
    let name = raw.plotname.clone();
    let lower = name.to_ascii_lowercase();
    let kind = if lower.contains("operating point") {
        PlotKind::OperatingPoint
    } else if complex || lower.contains("ac analysis") {
        PlotKind::Ac
    } else if lower.contains("transient") {
        PlotKind::Transient
    } else {
        PlotKind::Sweep
    };
    let mut result = Plot {
        name,
        kind,
        axis: SignalInfo {
            name: "point".into(),
            unit: String::new(),
        },
        log_axis: false,
        signals: Vec::new(),
        runs: Vec::new(),
        problem: None,
    };
    if raw.variables.is_empty() {
        result.problem = Some("the plot has no variables".into());
        return result;
    }
    if kind == PlotKind::OperatingPoint {
        operating_point(raw, labels, &mut result);
        return result;
    }

    result.axis = info(&raw.variables[0]);
    result.signals = raw.variables[1..].iter().map(info).collect();
    // A decade sweep (AC, or real like .noise) opens with a logarithmic x axis.
    result.log_axis = raw.has_flag("log");
    let ranges = raw.runs();
    let count = ranges.len();
    let named = labels.len() == count && count > 1;
    for (r, range) in ranges.into_iter().enumerate() {
        let (x, columns): (Vec<f64>, Vec<Vec<f64>>) = match &raw.data {
            RawData::Real(data) => (
                data[0][range.clone()].to_vec(),
                data[1..]
                    .iter()
                    .map(|c| c[range.clone()].to_vec())
                    .collect(),
            ),
            RawData::Complex(data) => (
                data[0][range.clone()].iter().map(|z| z.re).collect(),
                data[1..]
                    .iter()
                    .flat_map(|c| {
                        let z = &c[range.clone()];
                        [
                            z.iter().map(|z| scale::decibels(z.re, z.im)).collect(),
                            z.iter().map(|z| scale::degrees(z.re, z.im)).collect(),
                        ]
                    })
                    .collect(),
            ),
        };
        let label = if named {
            labels[r].clone()
        } else if count > 1 {
            format!("run {}", r + 1)
        } else {
            String::new()
        };
        match table(x, columns) {
            Ok(table) => result.runs.push(Run { label, table }),
            Err(e) => {
                let which = if label.is_empty() {
                    String::new()
                } else {
                    format!(" ({label})")
                };
                result.problem = Some(format!("{}{which}: {e}", result.axis.name));
            }
        }
    }
    result
}

/// A table of one run, turned round if its axis runs downwards.
fn table(mut x: Vec<f64>, mut columns: Vec<Vec<f64>>) -> Result<Table, String> {
    if x.len() > 1 && x[0] > x[x.len() - 1] {
        x.reverse();
        for c in &mut columns {
            c.reverse();
        }
    }
    Table::new(x, columns).map_err(|e| e.to_string())
}

/// An operating point: one point per step. A stepped one from LTspice or SimF has the
/// stepped quantity first (type `param`): it names the points and is not a signal.
fn operating_point(raw: &RawPlot, labels: &[String], result: &mut Plot) {
    let RawData::Real(data) = &raw.data else {
        result.problem = Some("an operating point with complex values".into());
        return;
    };
    let points = raw.points();
    let param = raw.variables[0].kind.eq_ignore_ascii_case("param") && raw.variables.len() > 1;
    let first = usize::from(param);
    result.signals = raw.variables[first..].iter().map(info).collect();
    let columns: Vec<Vec<f64>> = data[first..].to_vec();
    if param {
        result.axis = info(&raw.variables[0]);
    }
    let point_label = |p: usize| {
        if labels.len() == points && points > 1 {
            labels[p].clone()
        } else if param {
            format!("{}={}", raw.variables[0].name, data[0][p])
        } else if points > 1 {
            format!("point {}", p + 1)
        } else {
            String::new()
        }
    };
    // The first column names one quantity: with a second `.step`, the same name
    // comes back; the point number tells them apart.
    let mut names: Vec<String> = (0..points).map(point_label).collect();
    let repeated = (0..points).any(|p| names[..p].contains(&names[p]));
    if repeated {
        for (p, name) in names.iter_mut().enumerate() {
            *name = format!("point {}: {name}", p + 1);
        }
    }
    for p in 0..points {
        let values = columns.iter().map(|c| vec![c[p]]).collect();
        let table = Table::new(vec![0.0], values).expect("one point");
        result.runs.push(Run {
            label: names[p].clone(),
            table,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_lines_of_a_log() {
        let log = "LTspice 26.0.2\n\n.step r=100\nsolver = Normal\n.OP point found.\n\n\
                   .step r=316.227766016838\n  .step r=1000 c=1n \n.stepped not\n";
        assert_eq!(
            step_labels(log),
            ["r=100", "r=316.227766016838", "r=1000 c=1n"]
        );
    }

    #[test]
    fn utf16_logs_are_read() {
        let text = "\u{feff}.step r=1\n.step r=2\n";
        let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(step_labels(&decode(&bytes)), ["r=1", "r=2"]);
        assert_eq!(decode(b".step x=1"), ".step x=1");
    }

    #[test]
    fn units_from_variable_types() {
        assert_eq!(unit("voltage"), "V");
        assert_eq!(unit("device_current"), "A");
        assert_eq!(unit("subckt_current"), "A");
        assert_eq!(unit("time"), "s");
        assert_eq!(unit("frequency"), "Hz");
        assert_eq!(unit("param"), "");
    }

    #[test]
    fn a_downward_sweep_is_turned_round() {
        let t = table(vec![3.0, 2.0, 1.0], vec![vec![30.0, 20.0, 10.0]]).unwrap();
        assert_eq!(t.x(), [1.0, 2.0, 3.0]);
        assert_eq!(t.y(0), [10.0, 20.0, 30.0]);
        assert!(table(vec![1.0, 3.0, 2.0], vec![vec![0.0; 3]]).is_err());
    }
}
