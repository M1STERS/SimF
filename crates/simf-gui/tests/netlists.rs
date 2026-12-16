//! Every circuit of `tests/circuits` opens in the window as a text netlist, and Run gives
//! the command line's results bit for bit, with no problem listed.

mod common;

use std::time::Instant;

use simf_core::Dataset;
use simf_gui::SimfApp;
use simf_netlist::Simulation;

fn bits(dataset: &Dataset) -> Vec<(String, Vec<u64>)> {
    dataset
        .axis
        .iter()
        .chain(&dataset.signals)
        .map(|s| {
            let values = s.values.iter().chain(s.imaginary.iter().flatten());
            (s.name.clone(), values.map(|v| v.to_bits()).collect())
        })
        .collect()
}

fn all_bits(simulation: &Simulation) -> Vec<Vec<(String, Vec<u64>)>> {
    simulation
        .runs
        .iter()
        .flat_map(|run| run.datasets.iter().map(bits))
        .collect()
}

#[test]
fn every_test_circuit_opens_and_runs_as_the_command_line_runs_it() {
    let libraries = common::libraries();
    let mut ran = 0;
    let mut slowest = (0.0, String::new());
    for name in common::circuits() {
        let path = common::circuit(&name);
        let mut app = SimfApp::from_path(&path, libraries.clone()).unwrap();
        assert!(app.text_netlist().is_some(), "{}", path.display());
        let start = Instant::now();
        app.run();
        app.wait_for_run();
        let seconds = start.elapsed().as_secs_f64();
        if seconds > slowest.0 {
            slowest = (seconds, path.display().to_string());
        }
        // Warnings only; one about a line of the netlist points at it.
        for problem in app.problems() {
            assert!(problem.warning, "{}: {problem:?}", path.display());
            if problem.message.starts_with("line ") {
                assert!(problem.line.is_some(), "{}: {problem:?}", path.display());
            }
        }
        let netlist = simf_netlist::parse_file_with_libraries(&path, &libraries).unwrap();
        let cli = simf_netlist::simulate(&netlist).unwrap();
        let gui = app.simulation().expect("results after the run");
        assert!(
            all_bits(gui) == all_bits(&cli),
            "{}: the window's results differ from the command line's",
            path.display()
        );
        // The viewer shows the results: the first analysis, with all its signals.
        let plot = app.waves().expect("results in the viewer").plot();
        assert_eq!(
            plot.signals.len(),
            cli.runs[0].datasets[0].signals.len(),
            "{}",
            path.display()
        );
        ran += 1;
    }
    assert!(ran >= 79, "only {ran} circuits ran");
    eprintln!("slowest: {:.2} s {}", slowest.0, slowest.1);
}
