//! The simulation command as the dialog edits it: one set of fields per analysis, read
//! from the command's text and written back as text. The netlist reader is what
//! decides what the text means; the dialog only checks that its numbers are numbers.

use simf_netlist::parse_value;

/// The analyses the dialog offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Analysis {
    /// `.tran`.
    #[default]
    Tran,
    /// `.ac`.
    Ac,
    /// `.dc`.
    Dc,
    /// `.op`.
    Op,
}

impl Analysis {
    /// All of them, in the dialog's order.
    pub const ALL: [Analysis; 4] = [Analysis::Tran, Analysis::Ac, Analysis::Dc, Analysis::Op];

    /// The dot command, such as `.tran`.
    pub fn command(self) -> &'static str {
        match self {
            Analysis::Tran => ".tran",
            Analysis::Ac => ".ac",
            Analysis::Dc => ".dc",
            Analysis::Op => ".op",
        }
    }

    /// What it computes, for the dialog's tabs.
    pub fn title(self) -> &'static str {
        match self {
            Analysis::Tran => "Transient",
            Analysis::Ac => "AC sweep",
            Analysis::Dc => "DC sweep",
            Analysis::Op => "Operating point",
        }
    }
}

/// How an AC sweep spaces its frequencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Spacing {
    /// `dec`: points per decade.
    #[default]
    Decade,
    /// `oct`: points per octave.
    Octave,
    /// `lin`: points in all, evenly spaced.
    Linear,
}

impl Spacing {
    /// All of them.
    pub const ALL: [Spacing; 3] = [Spacing::Decade, Spacing::Octave, Spacing::Linear];

    /// The keyword, such as `dec`.
    pub fn keyword(self) -> &'static str {
        match self {
            Spacing::Decade => "dec",
            Spacing::Octave => "oct",
            Spacing::Linear => "lin",
        }
    }

    /// What its point count counts.
    pub fn points_label(self) -> &'static str {
        match self {
            Spacing::Decade => "Points per decade",
            Spacing::Octave => "Points per octave",
            Spacing::Linear => "Points in all",
        }
    }

    fn read(word: &str) -> Option<Self> {
        Spacing::ALL
            .into_iter()
            .find(|s| s.keyword().eq_ignore_ascii_case(word))
    }
}

/// The dialog's fields: the analysis chosen, and the values of every analysis, kept as
/// written (`10m`, `1meg`) so that changing tabs loses nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    /// The analysis the command runs.
    pub analysis: Analysis,
    /// `.tran`: the stop time.
    pub stop: String,
    /// `.tran`: the time step for printing (empty or `0`: chosen by the simulator).
    pub step: String,
    /// `.tran`: when recording starts (empty: at 0).
    pub start: String,
    /// `.tran`: the largest time step (empty: no limit of its own).
    pub max_step: String,
    /// `.tran`: start from the initial conditions, without an operating point.
    pub uic: bool,
    /// `.ac`: how the frequencies are spaced.
    pub spacing: Spacing,
    /// `.ac`: the number of points.
    pub points: String,
    /// `.ac`: the first frequency.
    pub fstart: String,
    /// `.ac`: the last frequency.
    pub fstop: String,
    /// `.dc`: the source swept.
    pub source: String,
    /// `.dc`: its first value.
    pub from: String,
    /// `.dc`: its last value.
    pub to: String,
    /// `.dc`: the increment.
    pub by: String,
}

impl Default for Fields {
    fn default() -> Self {
        Self {
            analysis: Analysis::Tran,
            stop: "10m".into(),
            step: String::new(),
            start: String::new(),
            max_step: String::new(),
            uic: false,
            spacing: Spacing::Decade,
            points: "20".into(),
            fstart: "1".into(),
            fstop: "1meg".into(),
            source: String::new(),
            from: "0".into(),
            to: "5".into(),
            by: "0.1".into(),
        }
    }
}

impl Fields {
    /// The fields of `command`, over the defaults, when it is one of the forms the
    /// dialog writes (`.op`, `.tran [step] stop [start [max]] [uic]`, `.ac dec|oct|lin
    /// points fstart fstop`, `.dc [lin] source from to by`); `None` for any other text,
    /// which is then edited as text. An empty command gives the defaults.
    pub fn read(command: &str) -> Option<Fields> {
        let mut fields = Fields::default();
        let tokens: Vec<&str> = command.split_whitespace().collect();
        let Some((first, args)) = tokens.split_first() else {
            return Some(fields);
        };
        let word = first.to_ascii_lowercase();
        match (word.as_str(), args) {
            (".op", []) => fields.analysis = Analysis::Op,
            (".tran", _) => {
                let uic = args.last().is_some_and(|a| a.eq_ignore_ascii_case("uic"));
                let times = if uic { &args[..args.len() - 1] } else { args };
                if times.iter().any(|t| !is_value(t)) {
                    return None;
                }
                let owned: Vec<String> = times.iter().map(|t| t.to_string()).collect();
                match &owned[..] {
                    [stop] => fields.stop = stop.clone(),
                    [step, stop] => (fields.step, fields.stop) = (step.clone(), stop.clone()),
                    [step, stop, start] => {
                        (fields.step, fields.stop, fields.start) =
                            (step.clone(), stop.clone(), start.clone());
                    }
                    [step, stop, start, max] => {
                        (fields.step, fields.stop, fields.start, fields.max_step) =
                            (step.clone(), stop.clone(), start.clone(), max.clone());
                    }
                    _ => return None,
                }
                fields.analysis = Analysis::Tran;
                fields.uic = uic;
            }
            (".ac", [spacing, points, fstart, fstop]) => {
                fields.spacing = Spacing::read(spacing)?;
                if ![points, fstart, fstop].iter().all(|v| is_value(v)) {
                    return None;
                }
                fields.analysis = Analysis::Ac;
                (fields.points, fields.fstart, fields.fstop) =
                    (points.to_string(), fstart.to_string(), fstop.to_string());
            }
            (".dc", _) => {
                let args = match args.split_first() {
                    Some((lin, rest)) if lin.eq_ignore_ascii_case("lin") => rest,
                    _ => args,
                };
                let [source, from, to, by] = args else {
                    return None;
                };
                if ![from, to, by].iter().all(|v| is_value(v)) || is_value(source) {
                    return None;
                }
                fields.analysis = Analysis::Dc;
                (fields.source, fields.from, fields.to, fields.by) = (
                    source.to_string(),
                    from.to_string(),
                    to.to_string(),
                    by.to_string(),
                );
            }
            _ => return None,
        }
        Some(fields)
    }

    /// The command these fields write, such as `.tran 0 10m`.
    pub fn text(&self) -> String {
        let value = |v: &str| v.trim().to_string();
        match self.analysis {
            Analysis::Op => ".op".into(),
            Analysis::Tran => {
                let (step, start, max) =
                    (value(&self.step), value(&self.start), value(&self.max_step));
                let mut words = vec![".tran".to_string()];
                if step.is_empty() && start.is_empty() && max.is_empty() {
                    words.push(value(&self.stop));
                } else {
                    words.push(if step.is_empty() { "0".into() } else { step });
                    words.push(value(&self.stop));
                    if !start.is_empty() || !max.is_empty() {
                        words.push(if start.is_empty() { "0".into() } else { start });
                    }
                    if !max.is_empty() {
                        words.push(max);
                    }
                }
                if self.uic {
                    words.push("uic".into());
                }
                words.join(" ")
            }
            Analysis::Ac => format!(
                ".ac {} {} {} {}",
                self.spacing.keyword(),
                value(&self.points),
                value(&self.fstart),
                value(&self.fstop)
            ),
            Analysis::Dc => format!(
                ".dc {} {} {} {}",
                value(&self.source),
                value(&self.from),
                value(&self.to),
                value(&self.by)
            ),
        }
    }

    /// What is wrong with the fields of the chosen analysis, as the dialog shows it
    /// (empty: the command can be written). Only the form is checked: whether the
    /// values make sense is the netlist's to say when the simulation runs.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut number = |label: &str, text: &str, required: bool| {
            let text = text.trim();
            if text.is_empty() {
                if required {
                    problems.push(format!("{label}: a value is needed"));
                }
            } else if !is_value(text) {
                problems.push(format!(
                    "{label}: `{text}` is not a number (write 10m, 1meg, 2.5u…)"
                ));
            }
        };
        match self.analysis {
            Analysis::Op => {}
            Analysis::Tran => {
                number("Stop time", &self.stop, true);
                number("Time step", &self.step, false);
                number("Start recording at", &self.start, false);
                number("Largest step", &self.max_step, false);
            }
            Analysis::Ac => {
                number(self.spacing.points_label(), &self.points, true);
                number("First frequency", &self.fstart, true);
                number("Last frequency", &self.fstop, true);
            }
            Analysis::Dc => {
                number("From", &self.from, true);
                number("To", &self.to, true);
                number("Step", &self.by, true);
            }
        }
        if self.analysis == Analysis::Ac
            && let Some(points) = parse_value(self.points.trim())
            && !(points >= 1.0 && points.fract() == 0.0)
        {
            problems.push(format!(
                "{}: a whole number of at least 1",
                self.spacing.points_label()
            ));
        }
        if self.analysis == Analysis::Dc {
            let source = self.source.trim();
            if source.is_empty() {
                problems.push("Source: pick the source to sweep".into());
            } else if source.contains(char::is_whitespace) || is_value(source) {
                problems.push(format!("Source: `{source}` is not a part's name"));
            }
        }
        problems
    }
}

/// Whether `text` reads as a number as the netlist reads it (`10m`, `1meg`, `2.5`).
fn is_value(text: &str) -> bool {
    parse_value(text).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_read_into_fields() {
        let f = Fields::read(".tran 10m").unwrap();
        assert_eq!(
            (f.analysis, f.stop.as_str(), f.step.as_str()),
            (Analysis::Tran, "10m", "")
        );
        let f = Fields::read(".TRAN 1u 5m 1m 10n UIC").unwrap();
        assert_eq!(
            (
                f.step.as_str(),
                f.stop.as_str(),
                f.start.as_str(),
                f.max_step.as_str(),
                f.uic
            ),
            ("1u", "5m", "1m", "10n", true)
        );
        let f = Fields::read(".ac oct 5 10 100k").unwrap();
        assert_eq!(
            (f.analysis, f.spacing, f.points.as_str()),
            (Analysis::Ac, Spacing::Octave, "5")
        );
        let f = Fields::read(".dc lin V1 0 5 0.5").unwrap();
        assert_eq!(
            (
                f.analysis,
                f.source.as_str(),
                f.from.as_str(),
                f.to.as_str(),
                f.by.as_str()
            ),
            (Analysis::Dc, "V1", "0", "5", "0.5")
        );
        assert_eq!(Fields::read(".op").unwrap().analysis, Analysis::Op);
        assert_eq!(Fields::read("  ").unwrap(), Fields::default());
        for other in [
            ".tran 0 10m startup",
            ".tran",
            ".tran 1 2 3 4 5",
            ".ac dec 10 1",
            ".ac log 10 1 1k",
            ".dc V1 0 5 1 V2 0 1 1",
            ".dc 0 5 1 2",
            ".op now",
            ".noise V(out) V1 dec 10 1 1k",
            "tran 1m",
        ] {
            assert_eq!(Fields::read(other), None, "{other}");
        }
    }

    #[test]
    fn fields_write_the_shortest_command() {
        let mut f = Fields {
            stop: "10m".into(),
            ..Fields::default()
        };
        assert_eq!(f.text(), ".tran 10m");
        f.max_step = "1u".into();
        assert_eq!(f.text(), ".tran 0 10m 0 1u");
        f.max_step.clear();
        f.start = "2m".into();
        f.uic = true;
        assert_eq!(f.text(), ".tran 0 10m 2m uic");
        f.analysis = Analysis::Ac;
        assert_eq!(f.text(), ".ac dec 20 1 1meg");
        f.analysis = Analysis::Dc;
        f.source = " V1 ".into();
        assert_eq!(f.text(), ".dc V1 0 5 0.1");
        f.analysis = Analysis::Op;
        assert_eq!(f.text(), ".op");
    }

    /// Every combination the dialog can make: its text reads back into fields that
    /// write the same text.
    #[test]
    fn what_the_dialog_writes_reads_back() {
        let values = ["", "0", "1u", "2.5m"];
        let mut count = 0;
        for step in values {
            for start in values {
                for max in values {
                    for uic in [false, true] {
                        let f = Fields {
                            step: step.into(),
                            start: start.into(),
                            max_step: max.into(),
                            uic,
                            ..Fields::default()
                        };
                        let text = f.text();
                        let back = Fields::read(&text).unwrap_or_else(|| panic!("{text}"));
                        assert_eq!(back.text(), text);
                        count += 1;
                    }
                }
            }
        }
        for spacing in Spacing::ALL {
            let f = Fields {
                analysis: Analysis::Ac,
                spacing,
                ..Fields::default()
            };
            assert_eq!(Fields::read(&f.text()).unwrap(), f);
        }
        let f = Fields {
            analysis: Analysis::Dc,
            source: "Vin".into(),
            ..Fields::default()
        };
        assert_eq!(Fields::read(&f.text()).unwrap(), f);
        assert!(count > 100);
    }

    #[test]
    fn problems_name_the_field() {
        let mut f = Fields {
            stop: "ten".into(),
            ..Fields::default()
        };
        assert_eq!(
            f.problems(),
            ["Stop time: `ten` is not a number (write 10m, 1meg, 2.5u…)"]
        );
        f.stop = " ".into();
        assert_eq!(f.problems(), ["Stop time: a value is needed"]);
        f.stop = "1m".into();
        assert!(f.problems().is_empty());
        f.analysis = Analysis::Ac;
        f.points = "2.5".into();
        assert_eq!(
            f.problems(),
            ["Points per decade: a whole number of at least 1"]
        );
        f.analysis = Analysis::Dc;
        assert_eq!(f.problems(), ["Source: pick the source to sweep"]);
        f.source = "5".into();
        assert_eq!(f.problems(), ["Source: `5` is not a part's name"]);
        f.analysis = Analysis::Op;
        assert!(f.problems().is_empty());
    }
}
