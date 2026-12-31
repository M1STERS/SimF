//! A simulation on a worker thread: the netlist is read there (building firmware can
//! take seconds) and then simulated, while the window watches its progress through a
//! [`RunControl`] and may stop it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use simf_core::RunControl;
use simf_netlist::arduino::Used;
use simf_netlist::progress::{Progress as Building, Step};
use simf_netlist::{
    AnalysisCommand, ElementKind, Netlist, ParseError, ParseOptions, RunError, RunSettings,
    Simulation,
};

use crate::waves::scale::engineering;

/// What to run: netlist text, read as if it were a file in `dir`.
#[derive(Debug, Clone)]
pub struct Request {
    /// The netlist.
    pub text: String,
    /// The folder its files are looked up in (the schematic's or the netlist's).
    pub dir: PathBuf,
    /// How it is read (libraries, firmware, pins whose currents are wanted).
    pub options: ParseOptions,
    /// How it is run (solver, threads); its control is the job's.
    pub settings: RunSettings,
}

/// What a finished job gives.
#[derive(Debug)]
pub enum Outcome {
    /// The results.
    Finished(Box<Finished>),
    /// Stopped before the end: no results.
    Stopped,
    /// The netlist could not be read.
    Parse(ParseError),
    /// The simulation failed.
    Run(RunError),
    /// The worker itself failed (a bug): what it said.
    Crashed(String),
}

/// The libraries that each sketch compiled for `netlist` used, by its source.
pub(super) fn libraries_used(netlist: &Netlist) -> Vec<(PathBuf, Vec<Used>)> {
    netlist
        .elements
        .iter()
        .filter_map(|e| match &e.kind {
            ElementKind::Mcu(spec) => spec.compiled(),
            _ => None,
        })
        .map(|(path, build)| (path.to_path_buf(), build.libraries.clone()))
        .collect()
}

/// A simulation that ran to its end.
#[derive(Debug)]
pub struct Finished {
    /// Its results.
    pub simulation: Simulation,
    /// The netlist's notes (what compiled the firmware, say).
    pub notes: Vec<String>,
    /// The libraries each sketch it compiled used, by its source.
    pub libraries: Vec<(PathBuf, Vec<Used>)>,
    /// The time from the start to the end, reading included.
    pub elapsed: Duration,
}

/// What the netlist runs, known once it has been read.
#[derive(Debug, Clone)]
struct Shape {
    /// Each analysis: its command (`.tran`) and, for a transient, its stop time.
    analyses: Vec<(String, Option<f64>)>,
    /// The number of runs of its `.step` lines (1 without).
    runs: usize,
}

/// How far a job has gone, for the progress bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    /// What it is doing: "reading the netlist", ".tran: 3.2 ms of 10 ms", "3 of 12 runs
    /// done".
    pub text: String,
    /// How much of it is done, from 0 to 1, when that is known.
    pub fraction: Option<f64>,
}

/// A simulation running on its own thread.
#[derive(Debug)]
pub struct Job {
    control: Arc<RunControl>,
    shape: Arc<OnceLock<Shape>>,
    simulating: Arc<AtomicBool>,
    handle: Option<JoinHandle<Outcome>>,
    started: Instant,
    building: Building,
}

impl Job {
    /// Starts `request` on a new thread.
    pub fn start(request: Request) -> Self {
        let control = Arc::new(RunControl::new());
        // (cargo tells its own at the same place: see `SimfApp::builders`.)
        let building = request.options.firmware.progress.clone();
        let shape = Arc::new(OnceLock::new());
        let simulating = Arc::new(AtomicBool::new(false));
        let handle = {
            let (control, shape, simulating) = (control.clone(), shape.clone(), simulating.clone());
            std::thread::Builder::new()
                .name("simf-run".into())
                .spawn(move || work(request, &control, &shape, &simulating))
                .expect("a thread can be started")
        };
        Self {
            control,
            shape,
            simulating,
            handle: Some(handle),
            started: Instant::now(),
            building,
        }
    }

    /// Asks the simulation to stop. Reading the netlist (and building firmware) is not
    /// interrupted, but nothing is simulated after it.
    pub fn stop(&self) {
        self.control.stop();
    }

    /// Whether [`Job::stop`] was called.
    pub fn is_stopping(&self) -> bool {
        self.control.is_stopped()
    }

    /// The time since it started.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Whether it has ended (its outcome is ready).
    pub fn is_done(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Its outcome, once it has ended (once: later calls give `None`).
    pub fn take(&mut self) -> Option<Outcome> {
        if !self.is_done() {
            return None;
        }
        self.handle.take().map(join)
    }

    /// Waits for it to end and gives its outcome.
    pub fn wait(mut self) -> Outcome {
        match self.handle.take() {
            Some(handle) => join(handle),
            None => Outcome::Crashed("the outcome was already taken".into()),
        }
    }

    /// How far it has gone.
    pub fn progress(&self) -> Progress {
        match self.shape.get() {
            Some(shape) if self.simulating.load(Ordering::Relaxed) => {
                progress(shape, &self.control)
            }
            _ => match self.building.now() {
                Some(step) => Progress {
                    text: building(&step),
                    fraction: step.fraction,
                },
                None => Progress {
                    text: "reading the netlist".into(),
                    fraction: None,
                },
            },
        }
    }
}

/// What is said of a build under way: "Building night_light… 45 %".
pub(crate) fn building(step: &Step) -> String {
    match step.percent() {
        Some(percent) => format!("Building {}… {percent} %", step.name),
        None => format!("Building {}…", step.name),
    }
}

fn join(handle: JoinHandle<Outcome>) -> Outcome {
    handle.join().unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown".into());
        Outcome::Crashed(message)
    })
}

/// The progress of a job whose netlist has been read.
fn progress(shape: &Shape, control: &RunControl) -> Progress {
    if shape.runs > 1 {
        let done = control.runs_done().min(shape.runs);
        return Progress {
            text: format!("{done} of {} runs done", shape.runs),
            fraction: Some(done as f64 / shape.runs as f64),
        };
    }
    let stage = control.stage();
    let Some((command, stop)) = shape.analyses.get(stage) else {
        return Progress {
            text: "simulating".into(),
            fraction: None,
        };
    };
    let fraction = control.fraction();
    let of = if shape.analyses.len() > 1 {
        format!(" (analysis {} of {})", stage + 1, shape.analyses.len())
    } else {
        String::new()
    };
    let text = match (command.as_str(), stop) {
        (".op", _) => format!(".op: finding the operating point{of}"),
        (_, Some(stop)) => format!(
            "{command}: {} of {}{of}",
            engineering(fraction * stop, "s"),
            engineering(*stop, "s")
        ),
        _ => format!("{command}: {:.0} %{of}", fraction * 100.0),
    };
    Progress {
        text,
        fraction: (command != ".op").then_some(fraction),
    }
}

fn work(
    request: Request,
    control: &Arc<RunControl>,
    shape: &OnceLock<Shape>,
    simulating: &AtomicBool,
) -> Outcome {
    let started = Instant::now();
    let netlist = match simf_netlist::parse_with(&request.text, &request.dir, &request.options) {
        Ok(netlist) => netlist,
        Err(error) => return Outcome::Parse(error),
    };
    let analyses = netlist
        .analyses
        .iter()
        .map(|a| match &a.command {
            AnalysisCommand::Op => (".op".to_string(), None),
            AnalysisCommand::Dc(_) => (".dc".to_string(), None),
            AnalysisCommand::Ac(_) => (".ac".to_string(), None),
            AnalysisCommand::Noise(_) => (".noise".to_string(), None),
            AnalysisCommand::Tf(_) => (".tf".to_string(), None),
            AnalysisCommand::Tran(spec) => (".tran".to_string(), Some(spec.tstop)),
        })
        .collect();
    let runs = netlist.steps.iter().map(|s| s.values.len()).product();
    let _ = shape.set(Shape { analyses, runs });
    if control.is_stopped() {
        return Outcome::Stopped;
    }
    simulating.store(true, Ordering::Relaxed);
    let settings = RunSettings {
        control: Some(control.clone()),
        ..request.settings
    };
    match simf_netlist::simulate_with(&netlist, &settings) {
        Ok(simulation) => Outcome::Finished(Box::new(Finished {
            simulation,
            notes: netlist.notes().to_vec(),
            libraries: libraries_used(&netlist),
            elapsed: started.elapsed(),
        })),
        Err(RunError::Stopped) => Outcome::Stopped,
        Err(error) => Outcome::Run(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(text: &str) -> Request {
        Request {
            text: text.into(),
            dir: PathBuf::from("."),
            options: ParseOptions::default(),
            settings: RunSettings::default(),
        }
    }

    #[test]
    fn a_job_runs_to_its_end() {
        let job = Job::start(request(
            "rc\nV1 in 0 PULSE(0 1 0 1n 1n 1 2)\nR1 in out 1k\nC1 out 0 1u\n.tran 5m\n",
        ));
        let Outcome::Finished(finished) = job.wait() else {
            panic!("not finished");
        };
        let tran = &finished.simulation.runs[0].datasets[0];
        let out = tran
            .signal("V(out)")
            .unwrap()
            .values
            .last()
            .copied()
            .unwrap();
        assert!((out - (1.0 - (-5.0f64).exp())).abs() < 1e-3, "{out}");
    }

    #[test]
    fn errors_come_back() {
        let job = Job::start(request("bad\nR1 a 0\n.op\n"));
        assert!(matches!(job.wait(), Outcome::Parse(e) if e.line == 2));
        let job = Job::start(request("float\nV1 a 0 1\nC1 a b 1u\nR1 b c 1k\n.op\n"));
        assert!(matches!(job.wait(), Outcome::Run(_)));
    }

    #[test]
    fn a_long_job_stops() {
        let mut job = Job::start(request(
            "rc\nV1 in 0 1\nR1 in out 1k\nC1 out 0 1u\n.tran 1n 100\n",
        ));
        while job.progress().fraction.is_none_or(|f| f == 0.0) {
            std::thread::yield_now();
        }
        let progress = job.progress();
        assert!(progress.text.starts_with(".tran: "), "{progress:?}");
        assert!(progress.text.ends_with(" of 100 s"), "{progress:?}");
        job.stop();
        assert!(job.is_stopping());
        while !job.is_done() {
            std::thread::yield_now();
        }
        assert!(matches!(job.take(), Some(Outcome::Stopped)));
        assert!(job.take().is_none());
    }

    #[test]
    fn progress_texts() {
        let control = RunControl::new();
        let shape = Shape {
            analyses: vec![(".op".into(), None), (".tran".into(), Some(10e-3))],
            runs: 1,
        };
        let p = progress(&shape, &control);
        assert_eq!(p.text, ".op: finding the operating point (analysis 1 of 2)");
        assert_eq!(p.fraction, None);
        control.set_stage(1);
        control.set_fraction(0.32);
        let p = progress(&shape, &control);
        assert_eq!(p.text, ".tran: 3.2 ms of 10 ms (analysis 2 of 2)");
        assert_eq!(p.fraction, Some(0.32));
        let ac = Shape {
            analyses: vec![(".ac".into(), None)],
            runs: 1,
        };
        control.set_stage(0);
        control.set_fraction(0.5);
        assert_eq!(progress(&ac, &control).text, ".ac: 50 %");
        let stepped = Shape {
            analyses: vec![(".tran".into(), Some(1.0))],
            runs: 12,
        };
        control.run_done();
        control.run_done();
        control.run_done();
        let p = progress(&stepped, &control);
        assert_eq!(p.text, "3 of 12 runs done");
        assert_eq!(p.fraction, Some(0.25));
    }
}
