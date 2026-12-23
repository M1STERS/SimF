//! Writes a generated benchmark circuit to stdout, to run it with the `simf` command:
//!
//! ```sh
//! cargo run -p simf-bench --example generate -- grid 40 > grid.cir
//! cargo run --release -p simf-cli -- run grid.cir --stats -q
//! ```

use std::process::ExitCode;

const USAGE: &str = "usage: generate <grid | rc-ladder | diode-ladder | inverter-chain | ring | opamp-chain | monte-carlo-ac | digital-chain> <size> [periods]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let size = args.get(1).and_then(|s| s.parse::<usize>().ok());
    let periods = args
        .get(2)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(5);
    let netlist = match (args.first().map(String::as_str), size) {
        (Some("grid"), Some(n)) if n >= 2 => simf_bench::resistor_grid(n),
        (Some("rc-ladder"), Some(n)) if n >= 1 => simf_bench::rc_ladder(n),
        (Some("diode-ladder"), Some(n)) if n >= 1 => simf_bench::diode_ladder(n),
        (Some("inverter-chain"), Some(n)) if n >= 1 => simf_bench::inverter_chain(n),
        (Some("ring"), Some(n)) if n >= 3 && n % 2 == 1 => simf_bench::ring_oscillator(n, periods),
        (Some("opamp-chain"), Some(n)) if n >= 1 => simf_bench::opamp_chain(n),
        (Some("monte-carlo-ac"), Some(n)) if n >= 1 => simf_bench::monte_carlo_ac(n),
        (Some("digital-chain"), Some(n)) if n >= 1 => simf_bench::digital_chain(n, periods),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    print!("{netlist}");
    ExitCode::SUCCESS
}
