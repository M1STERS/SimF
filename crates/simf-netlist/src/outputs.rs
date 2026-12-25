//! What a netlist asks of its results: `.save` (which signals to keep), `.four` (the
//! Fourier components of a transient's signals), and the outputs of `.noise` and `.tf`.

use simf_core::{AnalysisKind, Dataset, Fourier, FourierTable, Output, Simulator};
use simf_expr::parse_value;

use crate::ast::{AnalysisCommand, Netlist};
use crate::build::RunError;
use crate::parser::{Line, ParseError};

/// With fewer points than this in a cycle of the highest harmonic of a `.four`, the
/// straight lines between them lower its amplitude by more than about 3 %: a sine
/// taken at N points a cycle and joined by lines keeps (sin(π/N)/(π/N))² of it.
const POINTS_PER_CYCLE: f64 = 10.0;

/// The harmonics of a `.four` line that does not say how many.
const HARMONICS: usize = 9;

/// The most harmonics or periods a `.four` line may ask for.
const MAX_COUNT: f64 = 10_000.0;

/// One signal, or a pattern of signal names, of a `.save` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveEntry {
    /// Line number (1-based).
    pub line: usize,
    /// The name, such as `V(out)`; `*` stands for any characters and `?` for any one.
    /// `all` is every signal.
    pub signal: String,
}

/// A `.four` line.
#[derive(Debug, Clone, PartialEq)]
pub struct FourierCommand {
    /// Line number (1-based).
    pub line: usize,
    /// The fundamental frequency, in hertz.
    pub frequency: f64,
    /// How many harmonics, counting the fundamental.
    pub harmonics: usize,
    /// How many periods are analyzed: the last ones of the transient.
    pub periods: usize,
    /// The signals: a name, and the one subtracted from it in `V(a,b)`.
    pub signals: Vec<(String, Option<String>)>,
}

/// `Name(a)` or `Name(a,b)` at the start of `tokens`: the name, what is in the
/// parentheses, and the fields after them.
fn call(tokens: &[String]) -> Option<(&str, &[String], &[String])> {
    let [name, open, rest @ ..] = tokens else {
        return None;
    };
    let close = rest.iter().position(|t| t == ")")?;
    (open == "(" && close > 0).then(|| (name.as_str(), &rest[..close], &rest[close + 1..]))
}

/// The output of a `.noise` or `.tf` line, `V(node)`, `V(node,node)` or `I(source)`,
/// and the fields after it; `None` if there is no such output.
pub(crate) fn output(tokens: &[String]) -> Option<(Output, &[String])> {
    let (name, arguments, rest) = call(tokens)?;
    let output = match (name.to_ascii_lowercase().as_str(), arguments) {
        ("v", [p]) => Output::Voltage {
            p: p.clone(),
            n: None,
        },
        ("v", [p, n]) => Output::Voltage {
            p: p.clone(),
            n: Some(n.clone()),
        },
        ("i", [device]) => Output::Current(device.clone()),
        _ => return None,
    };
    Some((output, rest))
}

/// Reads a `.save` line. Its `Ix(...)` entries are left out: they are pins that get an
/// ammeter, which puts its own name in the list (see [`saved_pins`]).
pub(crate) fn save(line: &Line) -> Result<Vec<SaveEntry>, ParseError> {
    let error = |message: String| ParseError::new(line.number, message);
    let mut entries = Vec::new();
    let mut rest = &line.tokens[1..];
    if rest.is_empty() {
        return Err(error(
            "expected `.save V(node) I(device) ...`; `*` and `?` stand for any characters".into(),
        ));
    }
    while !rest.is_empty() {
        let (signal, tail) = match call(rest) {
            Some((name, [_], tail)) if name.eq_ignore_ascii_case("ix") => {
                rest = tail;
                continue;
            }
            Some((name, [argument], tail)) => (format!("{name}({argument})"), tail),
            Some((name, [a, b], _)) if name.eq_ignore_ascii_case("v") => {
                return Err(error(format!(
                    "`.save` keeps the voltages of nodes: write `V({a}) V({b})` instead of `V({a},{b})`"
                )));
            }
            Some((name, arguments, _)) => {
                return Err(error(format!(
                    "`.save`: `{name}({})` is not a signal",
                    arguments.join(",")
                )));
            }
            None if matches!(rest[0].as_str(), "(" | ")" | "=")
                || rest.get(1).is_some_and(|t| t == "(") =>
            {
                return Err(error(format!(
                    "`.save`: expected signals such as `V(node)` or `I(device)`, found `{}`",
                    rest.join(" ")
                )));
            }
            None => (rest[0].clone(), &rest[1..]),
        };
        entries.push(SaveEntry {
            line: line.number,
            signal,
        });
        rest = tail;
    }
    Ok(entries)
}

/// The instance and the pin of each `Ix(instance:pin)` of a `.save` line, as written.
pub(crate) fn saved_pins(tokens: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut pins = Vec::new();
    let mut rest = &tokens[1..];
    while !rest.is_empty() {
        let Some((name, arguments, tail)) = call(rest) else {
            rest = &rest[1..];
            continue;
        };
        rest = tail;
        if !name.eq_ignore_ascii_case("ix") {
            continue;
        }
        let split = match arguments {
            [one] => one
                .rsplit_once(':')
                .filter(|(i, p)| !i.is_empty() && !p.is_empty() && !i.contains(['*', '?'])),
            _ => None,
        };
        let Some((instance, pin)) = split else {
            return Err(format!(
                "`Ix({})`: a pin's current is written `Ix(instance:pin)`, such as `Ix(X1:out)`; only the pin may have `*` or `?`",
                arguments.join(",")
            ));
        };
        pins.push((instance.to_string(), pin.to_string()));
    }
    Ok(pins)
}

/// Reads `.four frequency [harmonics [periods]] signal ...`.
pub(crate) fn four(line: &Line) -> Result<FourierCommand, ParseError> {
    let error = |message: String| ParseError::new(line.number, message);
    let form = "expected `.four frequency [harmonics [periods]] V(node) ...`";
    let tokens = &line.tokens[1..];
    let first = (0..tokens.len())
        .find(|&k| tokens.get(k + 1).is_some_and(|t| t == "("))
        .ok_or_else(|| error(form.into()))?;
    let numbers = tokens[..first]
        .iter()
        .map(|t| {
            parse_value(t)
                .ok_or_else(|| error(format!("{form}; `{t}` is not a number or a signal")))
        })
        .collect::<Result<Vec<f64>, _>>()?;
    let [frequency, counts @ ..] = &numbers[..] else {
        return Err(error(format!("{form}; the frequency is missing")));
    };
    if !(*frequency > 0.0 && frequency.is_finite()) {
        return Err(error(format!(
            "the frequency of `.four` must be positive, got {frequency} Hz"
        )));
    }
    let count = |k: usize, what: &str, default: usize| match counts.get(k) {
        None => Ok(default),
        Some(&n) if n >= 1.0 && n.fract() == 0.0 && n <= MAX_COUNT => Ok(n as usize),
        Some(n) => Err(error(format!(
            "the number of {what} of `.four` must be a whole number from 1 to {MAX_COUNT}, got {n}"
        ))),
    };
    if counts.len() > 2 {
        return Err(error(form.into()));
    }
    let harmonics = count(0, "harmonics", HARMONICS)?;
    let periods = count(1, "periods", 1)?;
    let mut signals = Vec::new();
    let mut rest = &tokens[first..];
    while !rest.is_empty() {
        let (signal, tail) = match call(rest) {
            Some((name, [p, n], tail)) if name.eq_ignore_ascii_case("v") => (
                (
                    format!("{name}({p})"),
                    (n != "0").then(|| format!("{name}({n})")),
                ),
                tail,
            ),
            Some((name, [argument], tail)) => ((format!("{name}({argument})"), None), tail),
            _ => {
                return Err(error(format!(
                    "{form}; found `{}` where a signal was expected",
                    rest.join(" ")
                )));
            }
        };
        signals.push(signal);
        rest = tail;
    }
    Ok(FourierCommand {
        line: line.number,
        frequency: *frequency,
        harmonics,
        periods,
        signals,
    })
}

/// Whether `signal` is the voltage of ground.
fn is_ground(signal: &str) -> bool {
    signal.eq_ignore_ascii_case("v(0)")
}

/// Whether `name` matches `pattern`, where `*` is any characters and `?` any one.
/// Letters match in any case.
pub(crate) fn matches(pattern: &str, name: &str) -> bool {
    let lower = |s: &str| s.to_lowercase().chars().collect::<Vec<char>>();
    let (pattern, name) = (lower(pattern), lower(name));
    let (mut p, mut n) = (0, 0);
    // Where to go on if what follows the last `*` does not match: with one more
    // character in the `*`.
    let mut retry: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                retry = Some((p + 1, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => {
                let Some((after, from)) = retry else {
                    return false;
                };
                retry = Some((after, from + 1));
                (p, n) = (after, from + 1);
            }
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

impl SaveEntry {
    /// Whether the entry asks for the signal `name`. `I(Q1)` asks for every current of
    /// a transistor, `Ic(Q1)`, `Ib(Q1)` and the others.
    fn wants(&self, name: &str) -> bool {
        if self.signal.eq_ignore_ascii_case("all") || matches(&self.signal, name) {
            return true;
        }
        self.signal
            .strip_prefix(['i', 'I'])
            .filter(|rest| rest.starts_with('('))
            .is_some_and(|rest| matches(&format!("i?{rest}"), name))
    }

    /// Whether it has a `*` or a `?`.
    fn is_pattern(&self) -> bool {
        self.signal.contains(['*', '?'])
    }
}

impl Netlist {
    /// Makes `simulator` record only the signals of the `.save` lines, and those of the
    /// `.four` lines, if there is a `.save`.
    pub(crate) fn apply_saves(&self, simulator: &mut Simulator) -> Result<(), RunError> {
        if self.saves.is_empty() {
            return Ok(());
        }
        let names = simulator.signal_names();
        for entry in &self.saves {
            if entry.signal.eq_ignore_ascii_case("all") || names.iter().any(|n| entry.wants(n)) {
                continue;
            }
            if entry.is_pattern() {
                simulator.warn(format!(
                    "line {}: `.save {}` matches no signal",
                    entry.line, entry.signal
                ));
                continue;
            }
            let hint = if entry.signal.contains('(') {
                "nodes are written `V(node)`, currents `I(device)`"
            } else {
                "to keep a node's voltage, write `V(node)`"
            };
            return Err(RunError::InvalidCommand {
                line: entry.line,
                reason: format!("`.save`: there is no signal `{}`; {hint}", entry.signal),
            });
        }
        let four: Vec<&String> = self
            .fourier
            .iter()
            .flat_map(|f| &f.signals)
            .flat_map(|(p, n)| std::iter::once(p).chain(n))
            .collect();
        simulator.record_where(|name| {
            self.saves.iter().any(|entry| entry.wants(name))
                || four.iter().any(|f| f.eq_ignore_ascii_case(name))
        });
        Ok(())
    }

    /// Checks what can be checked of the `.four` lines before a run: that there is a
    /// transient, that each saves enough periods, and that `simulator` has their signals.
    pub(crate) fn check_fourier(&self, simulator: &Simulator) -> Result<(), RunError> {
        if self.fourier.is_empty() {
            return Ok(());
        }
        let names = simulator.signal_names();
        for command in &self.fourier {
            let invalid = |reason: String| RunError::InvalidCommand {
                line: command.line,
                reason,
            };
            let mut transients = self
                .analyses
                .iter()
                .filter_map(|a| match &a.command {
                    AnalysisCommand::Tran(spec) => Some(spec),
                    _ => None,
                })
                .peekable();
            if transients.peek().is_none() {
                return Err(invalid(
                    "`.four` analyzes the results of a transient: add a `.tran`".into(),
                ));
            }
            for spec in transients {
                Fourier::check_span(spec.tstop - spec.tstart, command.frequency, command.periods)
                    .map_err(|reason| invalid(format!("`.four`: {reason}")))?;
            }
            for signal in command
                .signals
                .iter()
                .flat_map(|(p, n)| std::iter::once(p).chain(n))
            {
                if !is_ground(signal) && !names.iter().any(|n| n.eq_ignore_ascii_case(signal)) {
                    return Err(invalid(format!("`.four`: there is no signal `{signal}`")));
                }
            }
        }
        Ok(())
    }

    /// The Fourier components that the netlist's `.four` lines ask for, of the
    /// transients among `datasets` (one for each analysis, in file order), and warnings
    /// about results that may be inaccurate.
    pub fn fourier_tables(
        &self,
        datasets: &[Dataset],
    ) -> Result<(Vec<FourierTable>, Vec<String>), RunError> {
        let mut tables = Vec::new();
        let mut warnings = Vec::new();
        for command in &self.fourier {
            let invalid = |reason: String| RunError::InvalidCommand {
                line: command.line,
                reason: format!("`.four`: {reason}"),
            };
            for (analysis, dataset) in datasets
                .iter()
                .enumerate()
                .filter(|(_, d)| d.analysis == AnalysisKind::Transient)
            {
                let times = dataset.axis.as_ref().map_or(&[][..], |a| &a.values);
                let values = |name: &String| {
                    if is_ground(name) {
                        return Ok(vec![0.0; times.len()]);
                    }
                    dataset
                        .signal(name)
                        .map(|s| s.values.clone())
                        .ok_or_else(|| invalid(format!("there is no signal `{name}`")))
                };
                for (p, n) in &command.signals {
                    let mut signal = p.clone();
                    let mut difference = values(p)?;
                    if let Some(n) = n {
                        // `V(a)` and `V(b)` are shown as they were written, `V(a,b)`.
                        let of = n.split_once('(').map_or("", |(_, of)| of);
                        signal = format!("{},{of}", p.trim_end_matches(')'));
                        for (v, other) in difference.iter_mut().zip(values(n)?) {
                            *v -= other;
                        }
                    }
                    let fourier = Fourier::new(
                        times,
                        &difference,
                        command.frequency,
                        command.harmonics,
                        command.periods,
                    )
                    .map_err(invalid)?;
                    if fourier.points_per_cycle < POINTS_PER_CYCLE {
                        let warning = format!(
                            "line {}: the transient has only {:.1} points per cycle of the highest harmonic of `.four`, so its amplitude may be wrong by more than 3 %; give `.tran` a maximum step of {:.3e} s or less, or ask for fewer harmonics",
                            command.line,
                            fourier.points_per_cycle,
                            1.0 / (2.0
                                * POINTS_PER_CYCLE
                                * command.frequency
                                * command.harmonics as f64),
                        );
                        if !warnings.contains(&warning) {
                            warnings.push(warning);
                        }
                    }
                    tables.push(FourierTable {
                        analysis,
                        signal,
                        fourier,
                    });
                }
            }
        }
        Ok((tables, warnings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ParseOptions, RunSettings, Simulation, parse, parse_with, simulate, simulate_with,
    };
    use std::path::Path;

    const RC: &str = "t
V1 in 0 SIN(0 1 1k)
R1 in out 1k
C1 out 0 100n
";

    fn run(source: &str) -> Simulation {
        simulate(&parse(source).unwrap()).unwrap()
    }

    fn names(simulation: &Simulation, k: usize) -> Vec<String> {
        simulation.runs[0].datasets[k]
            .signals
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    #[test]
    fn patterns() {
        for (pattern, name, expected) in [
            ("V(out)", "v(OUT)", true),
            ("V(out)", "V(out1)", false),
            ("V(o*)", "V(out)", true),
            ("V(o*)", "V(o)", true),
            ("V(o*t)", "V(oatbt)", true),
            ("V(o?t)", "V(out)", true),
            ("V(o?t)", "V(ot)", false),
            ("*", "", true),
            ("?", "", false),
            ("a*b*c", "aXbYbZc", true),
            ("a*b*c", "aXbYbZ", false),
            ("**", "x", true),
        ] {
            assert_eq!(matches(pattern, name), expected, "{pattern} {name}");
        }
    }

    #[test]
    fn save_keeps_the_signals_it_names_and_does_not_change_them() {
        let all = run(&format!("{RC}.tran 1m\n.op\n.ac lin 1 1k 1k\n"));
        let some = run(&format!(
            "{RC}.tran 1m\n.op\n.ac lin 1 1k 1k\n.save v(OUT) I(r1)\n"
        ));
        for k in 0..3 {
            assert_eq!(names(&some, k), ["V(out)", "I(R1)"]);
            let (a, b) = (&all.runs[0].datasets[k], &some.runs[0].datasets[k]);
            assert_eq!(a.axis, b.axis);
            for signal in &b.signals {
                assert_eq!(Some(signal), a.signal(&signal.name));
            }
        }
    }

    #[test]
    fn save_patterns_and_lines_add_up() {
        let s = run(&format!("{RC}.op\n.save V(*)\n.save I(?1)\n"));
        assert_eq!(names(&s, 0), names(&run(&format!("{RC}.op\n")), 0));
        let s = run(&format!("{RC}.op\n.save V(o*) I(V1)\n"));
        assert_eq!(names(&s, 0), ["V(out)", "I(V1)"]);
        let s = run(&format!("{RC}.op\n.save all\n"));
        assert_eq!(names(&s, 0).len(), 5);
        let s = run(&format!("{RC}.op\n.save V(out) V(z*)\n"));
        assert_eq!(names(&s, 0), ["V(out)"]);
        assert_eq!(s.warnings, ["line 6: `.save V(z*)` matches no signal"]);
        // Every current of a transistor.
        let s = run("t\nV1 c 0 5\nV2 b 0 0.7\nQ1 c b 0 QN\n.model QN NPN\n.op\n.save I(q1)\n");
        assert_eq!(names(&s, 0), ["Ic(Q1)", "Ib(Q1)", "Ie(Q1)", "Is(Q1)"]);
    }

    /// The window shows every signal, whatever `.save` says.
    #[test]
    fn a_run_can_keep_every_signal() {
        let netlist = parse(&format!("{RC}.op\n.save V(out)\n")).unwrap();
        let settings = RunSettings {
            all_signals: true,
            ..RunSettings::default()
        };
        assert_eq!(
            names(&simulate_with(&netlist, &settings).unwrap(), 0).len(),
            5
        );
    }

    const DIVIDER: &str = "t
V1 in 0 3
X1 in out divider
X2 out 0 load
.subckt divider a b
R1 a b 1k
X9 b b load
.ends
.subckt load p n
R1 p n 2k
.ends
.op
";

    #[test]
    fn save_ix_measures_the_current_into_a_pin() {
        let s = run(&format!("{DIVIDER}.save Ix(x1:A) V(out)\n"));
        assert_eq!(names(&s, 0), ["V(out)", "I(X1:a)"]);
        let current = s.runs[0].datasets[0].signal("I(X1:a)").unwrap().values[0];
        assert!((current - 1e-3).abs() < 1e-12, "{current}");
        // Every pin; the currents of what is inside are not among them.
        let s = run(&format!("{DIVIDER}.save Ix(X1:*)\n"));
        assert_eq!(names(&s, 0), ["I(X1:a)", "I(X1:b)"]);
        // A pin of an instance inside another, and one that the caller wants, too.
        let options = ParseOptions {
            pin_currents: vec!["x1.a".into()],
            ..ParseOptions::default()
        };
        let source = format!("{DIVIDER}.save Ix(X1:X9:p) Ix(X1:a)\n");
        let s = simulate(&parse_with(&source, Path::new("."), &options).unwrap()).unwrap();
        assert_eq!(names(&s, 0), ["I(X1:a)", "I(X1:X9:p)"]);
    }

    #[test]
    fn save_errors_carry_the_line() {
        let parse_error = |line: &str| {
            parse(&format!("{DIVIDER}{line}\n"))
                .expect_err(line)
                .to_string()
        };
        for (line, expected) in [
            (".save", "line 13: expected `.save V(node)"),
            (".save V(a,b)", "write `V(a) V(b)` instead of `V(a,b)`"),
            (".save V(a", "found `V ( a`"),
            (".save I(a,b,c)", "`I(a,b,c)` is not a signal"),
            (
                ".save Ix(X1)",
                "line 13: `Ix(X1)`: a pin's current is written",
            ),
            (".save Ix(*:a)", "only the pin may have"),
            (".save Ix(X1:c)", "`X1` has no pin `c`; its pins are a, b"),
            (".save Ix(X1:c*)", "`X1` has no pin `c*`; its pins are a, b"),
            (
                ".save Ix(X7:a)",
                "line 13: `Ix(X7:a)`: there is no instance `x7`",
            ),
            (".save Ix(X7:*)", "there is no instance `x7`"),
            (
                ".subckt s a\n.save V(a)\n.ends\nX5 in s",
                "line 14: `.save` is not allowed inside a subcircuit",
            ),
        ] {
            let error = parse_error(line);
            assert!(error.contains(expected), "{line}: {error}");
        }
        for (line, expected) in [
            (
                ".save V(nope)",
                "line 6: `.save`: there is no signal `V(nope)`; nodes are written",
            ),
            (".save out", "there is no signal `out`; to keep a node's"),
        ] {
            let netlist = parse(&format!("{RC}.op\n{line}\n")).unwrap();
            let error = simulate(&netlist).unwrap_err().to_string();
            assert!(error.contains(expected), "{line}: {error}");
        }
    }

    /// A square wave's series: 4/(π·n) for the odd harmonics.
    #[test]
    fn four_of_a_square_wave() {
        let s = run("t
V1 a 0 PULSE(-1 3 0 1n 1n 0.499999m 1m)
R1 a b 1k
R2 b 0 1k
.tran 0 3m 0 10u
.four 1k 5 2 V(a) V(a,b) V(b,0)
.four 1k I(R1)
.save V(b)
");
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        let tables = &s.runs[0].fourier;
        let labels: Vec<&str> = tables.iter().map(|t| t.signal.as_str()).collect();
        assert_eq!(labels, ["V(a)", "V(a,b)", "V(b)", "I(R1)"]);
        let counts: Vec<usize> = tables.iter().map(|t| t.fourier.harmonics.len()).collect();
        assert_eq!(counts, [5, 5, 5, 9]);
        for (table, scale) in tables.iter().zip([1.0, 0.5, 0.5, 0.5e-3]) {
            let f = &table.fourier;
            assert!((f.dc - scale).abs() < 1e-4 * scale, "{table:?}");
            for (k, h) in f.harmonics.iter().enumerate() {
                let n = (k + 1) as f64;
                let expected = match k % 2 {
                    0 => 2.0 * scale * 4.0 / (std::f64::consts::PI * n),
                    _ => 0.0,
                };
                assert!((h.amplitude - expected).abs() < 1e-4 * scale, "{table:?}");
            }
        }
        // `.save` keeps what `.four` needs.
        assert_eq!(names(&s, 0), ["V(a)", "V(b)", "I(R1)"]);
    }

    #[test]
    fn four_warns_about_a_coarse_transient() {
        let s = run(&format!("{RC}.tran 0 2m 0 50u\n.four 1k V(out)\n"));
        assert_eq!(s.warnings.len(), 1, "{:?}", s.warnings);
        assert!(
            s.warnings[0].starts_with("line 6: the transient has only"),
            "{}",
            s.warnings[0]
        );
        // The step it recommends is enough.
        let step = s.warnings[0]
            .split_once("maximum step of ")
            .and_then(|(_, rest)| rest.split_once(" s or less"))
            .unwrap()
            .0;
        let s = run(&format!("{RC}.tran 0 2m 0 {step}\n.four 1k V(out)\n"));
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    }

    /// Asked for before the run, so that a long one is not lost at its end.
    #[test]
    fn four_is_checked_before_the_run() {
        let check = |lines: &str| {
            let netlist = parse(&format!("{RC}{lines}\n")).unwrap();
            let simulator = crate::prepare(&netlist, &RunSettings::default()).unwrap();
            netlist.check_fourier(&simulator).map_err(|e| e.to_string())
        };
        let error = check(".tran 0 2m 0 10u\n.four 1k 9 3 V(out)").unwrap_err();
        assert!(
            error.starts_with("line 6: `.four`: 3 periods of 1000 Hz take"),
            "{error}"
        );
        // Only what is saved counts.
        assert!(check(".tran 0 2m 1.5m 10u\n.four 1k V(out)").is_err());
        assert_eq!(check(".tran 0 3m 0 10u\n.four 1k 9 3 V(out)"), Ok(()));
    }

    /// `V(0,b)` is `-V(b)`.
    #[test]
    fn four_against_ground_from_either_side() {
        let s = run(&format!(
            "{RC}.tran 0 2m 0 2u\n.four 1k 2 V(out) V(0,out)\n"
        ));
        let [a, b] = &s.runs[0].fourier[..] else {
            panic!("{:?}", s.runs[0].fourier);
        };
        assert_eq!(b.signal, "V(0,out)");
        assert_eq!(b.fourier.dc, -a.fourier.dc);
        let (a, b) = (&a.fourier.harmonics[0], &b.fourier.harmonics[0]);
        assert!((a.amplitude - b.amplitude).abs() < 1e-12);
        assert!(((a.phase - b.phase).abs() - 180.0).abs() < 1e-9);
    }

    /// The runs of a `.step` have the same signals, whatever the values.
    #[test]
    fn stepped_noise_has_the_same_signals_in_every_run() {
        let s = run("t
.param rs=0
V1 a 0 1
L1 a b 1m Rser={rs}
R1 b 0 1k
.noise V(b) V1 list 1k
.step param rs list 0 10
");
        let names = |k: usize| -> Vec<&str> {
            let signals = &s.runs[k].datasets[0].signals;
            signals.iter().map(|s| s.name.as_str()).collect()
        };
        assert_eq!(names(0), names(1));
        assert_eq!(s.runs[0].datasets[0].signal("V(L1)").unwrap().values, [0.0]);
    }

    #[test]
    fn four_errors_carry_the_line() {
        for (line, expected) in [
            (".four", "line 6: expected `.four frequency"),
            (".four 1k", "expected `.four frequency"),
            (".four V(out)", "the frequency is missing"),
            (".four 0 V(out)", "must be positive, got 0 Hz"),
            (
                ".four 1k 2.5 V(out)",
                "harmonics of `.four` must be a whole",
            ),
            (".four 1k 9 0 V(out)", "periods of `.four` must be a whole"),
            (".four 1k 9 1 1 V(out)", "expected `.four frequency"),
            (".four 1k x V(out)", "`x` is not a number or a signal"),
            (".four 1k V(out) 5", "found `5` where a signal"),
        ] {
            let error = parse(&format!("{RC}.tran 2m\n{line}\n"))
                .expect_err(line)
                .to_string();
            assert!(error.contains(expected), "{line}: {error}");
        }
        for (lines, expected) in [
            (
                ".op\n.four 1k V(out)",
                "line 6: `.four` analyzes the results of a transient: add a `.tran`",
            ),
            (
                ".tran 2m\n.four 1k V(nope)",
                "line 6: `.four`: there is no signal `V(nope)`",
            ),
            (
                ".tran 2m\n.four 1k 9 3 V(out)",
                "line 6: `.four`: 3 periods of 1000 Hz take",
            ),
        ] {
            let netlist = parse(&format!("{RC}{lines}\n")).unwrap();
            let error = simulate(&netlist).unwrap_err().to_string();
            assert!(error.starts_with(expected), "{lines}: {error}");
        }
    }
}
