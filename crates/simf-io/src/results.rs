//! SimF's own results file (`.simr`): everything a simulation gave, in one file.
//!
//! A `.raw` file holds one analysis, loses the values of a `.step`, and has no place for
//! events, warnings or Fourier tables. This one holds every run and every analysis,
//! exactly: reading it gives the same numbers to the last bit.
//!
//! ## The format, version 1
//!
//! A text header in UTF-8, the numbers, and a checksum.
//!
//! Each header line is a word, its fields, and a text to the end of the line, in which
//! `\\`, `\n` and `\r` stand for a backslash and the ends of lines. Numbers in it are
//! decimal and read back exactly.
//!
//! ```text
//! SimF results 1
//! program SimF 0.1.0
//! title Low-pass filter
//! warning line 3: ...                         (any number)
//! run                                         (one for each run)
//! step 1000 r                                 (its value of each `.step`)
//! analysis ac 61                              (its analyses, with their points)
//! axis frequency frequency                    (none for an operating point)
//! signal complex voltage V(out)               (kind of number, quantity, name)
//! event 0.001 - X1:rise                       (time, swept value or `-`, what)
//! fourier 0 1000 2.5 100 V(out)               (analysis, frequency, mean, points per
//! harmonic 1.27 0                              cycle, signal; amplitude, phase)
//! data
//! ```
//!
//! After the line `data` come the values as 64-bit floating-point numbers, least
//! significant byte first: for each analysis in the order of the header, its axis, then
//! each signal; a complex signal's real parts, then its imaginary parts. The last 8
//! bytes are the 64-bit FNV-1a hash of all the bytes before them, least significant
//! byte first.

use std::io::{self, Write};
use std::path::Path;

use simf_core::{
    AnalysisKind, Dataset, Event, Fourier, FourierTable, Harmonic, Signal, SignalKind,
};

/// The first line of every results file, without its version.
const MAGIC: &str = "SimF results ";
/// The version this program writes, and the newest it reads.
const VERSION: u32 = 1;

/// The results of a simulation, as the file holds them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Results {
    /// The title: the name of the netlist or schematic.
    pub title: String,
    /// What the simulation warned of.
    pub warnings: Vec<String>,
    /// The runs of a `.step`, in order; one without `.step`.
    pub runs: Vec<ResultsRun>,
}

/// The results of one run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResultsRun {
    /// The name and value of each stepped quantity; none without `.step`.
    pub step: Vec<(String, f64)>,
    /// One dataset per analysis.
    pub datasets: Vec<Dataset>,
    /// The tables of its `.four` lines.
    pub fourier: Vec<FourierTable>,
}

/// Why a results file could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ResultsError {
    /// Reading the file failed.
    #[error("cannot read the results file: {0}")]
    Io(#[from] io::Error),
    /// The file is not a results file.
    #[error("this is not a SimF results file (it does not start with `SimF results`)")]
    NotResults,
    /// A later version of SimF wrote the file.
    #[error(
        "the results file has version {0}, and this SimF reads up to version {VERSION}; open it with a newer SimF"
    )]
    Newer(u32),
    /// The file is cut short or was changed.
    #[error("the results file is damaged: {0}; run the simulation again")]
    Damaged(String),
}

/// Whether `bytes` begin as a results file does.
pub fn is_results(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC.as_bytes())
}

/// The 64-bit FNV-1a hash, fed in pieces.
struct Hash(u64);

impl Hash {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

const ANALYSES: [(AnalysisKind, &str); 6] = [
    (AnalysisKind::OperatingPoint, "op"),
    (AnalysisKind::DcSweep, "dc"),
    (AnalysisKind::Transient, "tran"),
    (AnalysisKind::Ac, "ac"),
    (AnalysisKind::Noise, "noise"),
    (AnalysisKind::TransferFunction, "tf"),
];

const KINDS: [(SignalKind, &str); 9] = [
    (SignalKind::Time, "time"),
    (SignalKind::Frequency, "frequency"),
    (SignalKind::Voltage, "voltage"),
    (SignalKind::Current, "current"),
    (SignalKind::Ratio, "ratio"),
    (SignalKind::Resistance, "resistance"),
    (SignalKind::Conductance, "conductance"),
    (SignalKind::VoltageNoise, "voltage_noise"),
    (SignalKind::CurrentNoise, "current_noise"),
];

fn word<T: PartialEq + Copy>(table: &[(T, &'static str)], value: T) -> &'static str {
    table
        .iter()
        .find(|(v, _)| *v == value)
        .map_or("?", |(_, word)| word)
}

fn meaning<T: Copy>(table: &[(T, &str)], word: &str) -> Option<T> {
    table.iter().find(|(_, w)| *w == word).map(|(v, _)| *v)
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next()? {
                '\\' => '\\',
                'n' => '\n',
                'r' => '\r',
                _ => return None,
            },
            c => c,
        });
    }
    Some(out)
}

fn header(results: &Results) -> String {
    let mut text = format!(
        "{MAGIC}{VERSION}\nprogram SimF {}\ntitle {}\n",
        env!("CARGO_PKG_VERSION"),
        escape(&results.title)
    );
    let mut line = |words: &[&str], last: &str| {
        for word in words {
            text.push_str(word);
            text.push(' ');
        }
        text.push_str(&escape(last));
        text.push('\n');
    };
    for warning in &results.warnings {
        line(&["warning"], warning);
    }
    for run in &results.runs {
        line(&[], "run");
        for (name, value) in &run.step {
            line(&["step", &format!("{value:e}")], name);
        }
        for dataset in &run.datasets {
            line(
                &["analysis", word(&ANALYSES, dataset.analysis)],
                &dataset.len().to_string(),
            );
            if let Some(axis) = &dataset.axis {
                line(&["axis", word(&KINDS, axis.kind)], &axis.name);
            }
            for signal in &dataset.signals {
                let number = if signal.is_complex() {
                    "complex"
                } else {
                    "real"
                };
                line(&["signal", number, word(&KINDS, signal.kind)], &signal.name);
            }
            for event in &dataset.events {
                let sweep = event.sweep.map_or("-".to_string(), |v| format!("{v:e}"));
                line(
                    &["event", &format!("{:e}", event.time), &sweep],
                    &event.what,
                );
            }
        }
        for table in &run.fourier {
            let f = &table.fourier;
            line(
                &[
                    "fourier",
                    &table.analysis.to_string(),
                    &format!("{:e}", f.frequency),
                    &format!("{:e}", f.dc),
                    &format!("{:e}", f.points_per_cycle),
                ],
                &table.signal,
            );
            for h in &f.harmonics {
                line(
                    &["harmonic", &format!("{:e}", h.amplitude)],
                    &format!("{:e}", h.phase),
                );
            }
        }
    }
    line(&[], "data");
    text
}

/// Writes `results` to `out`.
///
/// # Errors
/// If writing fails, or if a signal does not have as many points as its analysis.
pub fn write_results(results: &Results, out: &mut impl Write) -> io::Result<()> {
    let mut hash = Hash::new();
    let mut put = |bytes: &[u8]| {
        hash.update(bytes);
        out.write_all(bytes)
    };
    put(header(results).as_bytes())?;
    let mut buffer = Vec::new();
    for dataset in results.runs.iter().flat_map(|run| &run.datasets) {
        for signal in dataset.axis.iter().chain(&dataset.signals) {
            for values in std::iter::once(&signal.values).chain(&signal.imaginary) {
                if values.len() != dataset.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "`{}` has {} points and its analysis {}",
                            signal.name,
                            values.len(),
                            dataset.len()
                        ),
                    ));
                }
                buffer.clear();
                buffer.extend(values.iter().flat_map(|v| v.to_le_bytes()));
                put(&buffer)?;
            }
        }
    }
    out.write_all(&hash.0.to_le_bytes())
}

/// Writes `results` to the file `path`.
pub fn write_results_file(results: &Results, path: impl AsRef<Path>) -> io::Result<()> {
    let mut out = io::BufWriter::new(std::fs::File::create(path)?);
    write_results(results, &mut out)?;
    out.flush()
}

/// Reads the results file `path`.
pub fn read_results_file(path: impl AsRef<Path>) -> Result<Results, ResultsError> {
    read_results(&std::fs::read(path)?)
}

/// Reads the bytes of a results file.
pub fn read_results(bytes: &[u8]) -> Result<Results, ResultsError> {
    let damaged = |what: &str| ResultsError::Damaged(what.to_string());
    if !is_results(bytes) {
        return Err(ResultsError::NotResults);
    }
    let first = bytes[MAGIC.len()..].split(|&b| b == b'\n').next();
    let version: u32 = first
        .and_then(|v| std::str::from_utf8(v).ok()?.parse().ok())
        .ok_or_else(|| damaged("its version is not a number"))?;
    // Said before the checksum is looked at: a later version may not have it there.
    if version > VERSION {
        return Err(ResultsError::Newer(version));
    }
    let (content, sum) = bytes
        .split_last_chunk::<8>()
        .ok_or_else(|| damaged("it is cut short"))?;
    let mut hash = Hash::new();
    hash.update(content);
    if hash.0 != u64::from_le_bytes(*sum) {
        return Err(damaged("it is cut short or its bytes were changed"));
    }

    let mut lines = Lines { content, number: 0 };
    let mut results = read_header(&mut lines)?;
    let mut data = lines.content;
    for dataset in results.runs.iter_mut().flat_map(|run| &mut run.datasets) {
        let points = dataset.points;
        for signal in dataset.axis.iter_mut().chain(&mut dataset.signals) {
            for values in std::iter::once(&mut signal.values).chain(&mut signal.imaginary) {
                let size = points
                    .checked_mul(8)
                    .filter(|&size| size <= data.len())
                    .ok_or_else(|| damaged("it has fewer values than its header says"))?;
                let (these, rest) = data.split_at(size);
                *values = these
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|&v| f64::from_le_bytes(v))
                    .collect();
                data = rest;
            }
        }
    }
    if !data.is_empty() {
        return Err(damaged("it has more values than its header says"));
    }
    Ok(Results {
        title: results.title,
        warnings: results.warnings,
        runs: results
            .runs
            .into_iter()
            .map(|run| ResultsRun {
                step: run.step,
                datasets: run.datasets.into_iter().map(Described::dataset).collect(),
                fourier: run.fourier,
            })
            .collect(),
    })
}

/// The header of an analysis, before its values are read.
struct Described {
    analysis: AnalysisKind,
    points: usize,
    axis: Option<Signal>,
    signals: Vec<Signal>,
    events: Vec<Event>,
}

impl Described {
    fn dataset(self) -> Dataset {
        Dataset {
            analysis: self.analysis,
            axis: self.axis,
            signals: self.signals,
            events: self.events,
        }
    }
}

#[derive(Default)]
struct DescribedRun {
    step: Vec<(String, f64)>,
    datasets: Vec<Described>,
    fourier: Vec<FourierTable>,
}

#[derive(Default)]
struct Header {
    title: String,
    warnings: Vec<String>,
    runs: Vec<DescribedRun>,
}

/// The header's lines, and then what follows them.
struct Lines<'a> {
    content: &'a [u8],
    number: usize,
}

impl<'a> Lines<'a> {
    fn next(&mut self) -> Result<&'a str, ResultsError> {
        self.number += 1;
        let end = self
            .content
            .iter()
            .position(|&b| b == b'\n')
            .ok_or_else(|| self.wrong("the header does not end"))?;
        let line =
            std::str::from_utf8(&self.content[..end]).map_err(|_| self.wrong("it is not text"))?;
        self.content = &self.content[end + 1..];
        Ok(line)
    }

    fn wrong(&self, what: &str) -> ResultsError {
        ResultsError::Damaged(format!("line {} of its header: {what}", self.number))
    }
}

fn read_header(lines: &mut Lines<'_>) -> Result<Header, ResultsError> {
    let mut header = Header::default();
    lines.next()?;
    loop {
        let line = lines.next()?;
        read_line(line, &mut header).map_err(|what| lines.wrong(what))?;
        if line == "data" {
            return Ok(header);
        }
    }
}

/// Adds what a header line says to `header`.
fn read_line(line: &str, header: &mut Header) -> Result<(), &'static str> {
    const FIELDS: &str = "a field is missing";
    let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
    let text = |text: &str| unescape(text).ok_or("a `\\` stands for nothing");
    let number = |field: &str| field.parse::<f64>().map_err(|_| "a number is missing");
    // The `N` fields before the text at the line's end.
    fn fields<const N: usize>(rest: &str) -> Result<[&str; N], &'static str> {
        let mut parts = rest.splitn(N, ' ');
        let mut out = [""; N];
        for field in &mut out {
            *field = parts.next().ok_or(FIELDS)?;
        }
        Ok(out)
    }
    match key {
        "data" => return Ok(()),
        "program" => return Ok(()),
        "title" => {
            header.title = text(rest)?;
            return Ok(());
        }
        "warning" => {
            header.warnings.push(text(rest)?);
            return Ok(());
        }
        "run" => {
            header.runs.push(DescribedRun::default());
            return Ok(());
        }
        _ => {}
    }
    let run = header
        .runs
        .last_mut()
        .ok_or("it comes before the first run")?;
    match key {
        "step" => {
            let [value, name] = fields(rest)?;
            run.step.push((text(name)?, number(value)?));
            return Ok(());
        }
        "analysis" => {
            let [kind, points] = fields(rest)?;
            run.datasets.push(Described {
                analysis: meaning(&ANALYSES, kind).ok_or("the analysis is unknown")?,
                points: points.parse().map_err(|_| "the points are not a number")?,
                axis: None,
                signals: Vec::new(),
                events: Vec::new(),
            });
            return Ok(());
        }
        "fourier" => {
            let [analysis, frequency, dc, points, signal] = fields(rest)?;
            let analysis = analysis
                .parse()
                .map_err(|_| "the analysis is not a number")?;
            if analysis >= run.datasets.len() {
                return Err("there is no such analysis");
            }
            run.fourier.push(FourierTable {
                analysis,
                signal: text(signal)?,
                fourier: Fourier {
                    frequency: number(frequency)?,
                    dc: number(dc)?,
                    harmonics: Vec::new(),
                    points_per_cycle: number(points)?,
                },
            });
            return Ok(());
        }
        "harmonic" => {
            let [amplitude, phase] = fields(rest)?;
            let table = run.fourier.last_mut().ok_or("it has no `fourier` line")?;
            table.fourier.harmonics.push(Harmonic {
                amplitude: number(amplitude)?,
                phase: number(phase)?,
            });
            return Ok(());
        }
        _ => {}
    }
    let dataset = run
        .datasets
        .last_mut()
        .ok_or("it comes before the run's first analysis")?;
    let kind = |word: &str| meaning(&KINDS, word).ok_or("the quantity is unknown");
    match key {
        "axis" => {
            let [quantity, name] = fields(rest)?;
            dataset.axis = Some(Signal::new(text(name)?, kind(quantity)?));
        }
        "signal" => {
            let [form, quantity, name] = fields(rest)?;
            let (name, quantity) = (text(name)?, kind(quantity)?);
            dataset.signals.push(match form {
                "real" => Signal::new(name, quantity),
                "complex" => Signal::new_complex(name, quantity),
                _ => return Err("the signal is neither real nor complex"),
            });
        }
        "event" => {
            let [time, sweep, what] = fields(rest)?;
            dataset.events.push(Event {
                time: number(time)?,
                sweep: match sweep {
                    "-" => None,
                    value => Some(number(value)?),
                },
                what: text(what)?,
            });
        }
        _ => return Err("its first word is unknown"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_complex::Complex64;

    /// Results with one of everything, and numbers that a text would not keep.
    fn sample() -> Results {
        let real = |name: &str, kind, values: &[f64]| {
            let mut signal = Signal::new(name, kind);
            signal.values = values.to_vec();
            signal
        };
        let mut phasor = Signal::new_complex("V(out)", SignalKind::Voltage);
        phasor.push_complex(Complex64::new(0.1, -0.0));
        phasor.push_complex(Complex64::new(1.0 / 3.0, 5e-324));
        let run = |r: f64| ResultsRun {
            step: vec![("r".into(), r), ("QN(BF)".into(), 0.1 + 0.2)],
            datasets: vec![
                Dataset {
                    analysis: AnalysisKind::Transient,
                    axis: Some(real("time", SignalKind::Time, &[0.0, 1e-9, 0.3])),
                    signals: vec![
                        real("V(a b)", SignalKind::Voltage, &[1.0, f64::MAX, -0.0]),
                        real("I(R1)", SignalKind::Current, &[r, f64::MIN_POSITIVE, 0.7]),
                    ],
                    events: vec![Event {
                        time: 0.1 + 0.2,
                        sweep: None,
                        what: "X1:rise and more".into(),
                    }],
                },
                Dataset {
                    analysis: AnalysisKind::DcSweep,
                    axis: Some(real("V1", SignalKind::Voltage, &[])),
                    signals: vec![real("V(a)", SignalKind::Voltage, &[])],
                    events: vec![Event {
                        time: 0.0,
                        sweep: Some(-1.5),
                        what: "back\\slash\nand\rends".into(),
                    }],
                },
                Dataset {
                    analysis: AnalysisKind::Ac,
                    axis: Some(real("frequency", SignalKind::Frequency, &[1.0, 1e3])),
                    signals: vec![phasor.clone()],
                    events: Vec::new(),
                },
                Dataset {
                    analysis: AnalysisKind::Noise,
                    axis: Some(real("frequency", SignalKind::Frequency, &[1.0])),
                    signals: vec![
                        real("V(onoise)", SignalKind::VoltageNoise, &[4e-9]),
                        real("I(inoise)", SignalKind::CurrentNoise, &[f64::INFINITY]),
                    ],
                    events: Vec::new(),
                },
                Dataset {
                    analysis: AnalysisKind::TransferFunction,
                    axis: None,
                    signals: vec![
                        real("Transfer_function", SignalKind::Ratio, &[-2.0]),
                        real("in", SignalKind::Resistance, &[1e3]),
                        real("g", SignalKind::Conductance, &[1e-3]),
                    ],
                    events: Vec::new(),
                },
                Dataset {
                    analysis: AnalysisKind::OperatingPoint,
                    axis: None,
                    signals: vec![real("", SignalKind::Voltage, &[2.0])],
                    events: Vec::new(),
                },
            ],
            fourier: vec![FourierTable {
                analysis: 0,
                signal: "V(a,b)".into(),
                fourier: Fourier {
                    frequency: 1e3,
                    dc: 1.0 / 3.0,
                    harmonics: vec![
                        Harmonic {
                            amplitude: 4.0 / std::f64::consts::PI,
                            phase: -179.99999999999997,
                        },
                        Harmonic {
                            amplitude: 0.0,
                            phase: 0.0,
                        },
                    ],
                    points_per_cycle: 100.5,
                },
            }],
        };
        Results {
            title: "Señal Ω: a\\b".into(),
            warnings: vec!["line 3: one".into(), String::new()],
            runs: vec![run(1e3), run(1.0 / 7.0)],
        }
    }

    fn bytes(results: &Results) -> Vec<u8> {
        let mut out = Vec::new();
        write_results(results, &mut out).unwrap();
        out
    }

    /// The bytes with a checksum that fits them.
    fn summed(content: &[u8]) -> Vec<u8> {
        let mut hash = Hash::new();
        hash.update(content);
        [content, &hash.0.to_le_bytes()].concat()
    }

    #[test]
    fn what_is_written_reads_back_to_the_last_bit() {
        let results = sample();
        let written = bytes(&results);
        assert!(is_results(&written));
        let read = read_results(&written).unwrap();
        assert_eq!(read, results);
        // `==` takes -0.0 for 0.0; the bytes do not.
        assert_eq!(bytes(&read), written);
        let empty = Results::default();
        assert_eq!(read_results(&bytes(&empty)).unwrap(), empty);
    }

    #[test]
    fn a_file_on_the_disk() {
        let path = std::env::temp_dir().join(format!("simf-results-{}.simr", std::process::id()));
        write_results_file(&sample(), &path).unwrap();
        let read = read_results_file(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read.unwrap(), sample());
        assert!(matches!(read_results_file(&path), Err(ResultsError::Io(_))));
    }

    /// The values of the hash's own authors:
    /// <http://www.isthe.com/chongo/tech/comp/fnv/> (test vectors of FNV-1a, 64 bits).
    #[test]
    fn the_checksum_is_fnv_1a() {
        for (text, expected) in [
            ("", 0xcbf2_9ce4_8422_2325),
            ("a", 0xaf63_dc4c_8601_ec8c),
            ("foobar", 0x8594_4171_f739_67e8_u64),
        ] {
            let mut hash = Hash::new();
            hash.update(text.as_bytes());
            assert_eq!(hash.0, expected, "{text}");
        }
    }

    /// The layout the module's documentation gives, byte by byte: another program could
    /// write it.
    #[test]
    fn the_layout_is_the_documented_one() {
        let mut content = b"SimF results 1\nprogram other\ntitle T\nrun\nstep 1000 r\nanalysis dc 2\naxis voltage V1\nsignal real current I(R1)\nevent 0 1.5 X1:on\ndata\n".to_vec();
        for value in [1.0f64, 2.0, 0.25, 0.5] {
            content.extend(value.to_le_bytes());
        }
        let results = read_results(&summed(&content)).unwrap();
        assert_eq!(results.title, "T");
        let run = &results.runs[0];
        assert_eq!(run.step, [("r".to_string(), 1000.0)]);
        let dataset = &run.datasets[0];
        assert_eq!(dataset.analysis, AnalysisKind::DcSweep);
        assert_eq!(dataset.axis.as_ref().unwrap().values, [1.0, 2.0]);
        assert_eq!(dataset.signal("I(R1)").unwrap().values, [0.25, 0.5]);
        assert_eq!(dataset.events[0].sweep, Some(1.5));
    }

    #[test]
    fn a_damaged_file_is_an_error_and_never_wrong_results() {
        let written = bytes(&sample());
        for length in 0..written.len() {
            assert!(
                read_results(&written[..length]).is_err(),
                "cut to {length} bytes"
            );
        }
        let mut changed = written.clone();
        for k in 0..written.len() {
            changed[k] ^= 1;
            assert!(read_results(&changed).is_err(), "byte {k} changed");
            changed[k] = written[k];
        }
        let longer = [&written[..], b"x"].concat();
        assert!(read_results(&longer).is_err());
    }

    /// A file whose checksum fits and whose content does not make sense: an error that
    /// says where, and no panic or huge allocation.
    #[test]
    fn a_wrong_header_is_an_error() {
        for (lines, expected) in [
            (
                "analysis op 1\ndata\n",
                "line 2 of its header: it comes before the first run",
            ),
            (
                "run\nsignal real voltage a\ndata\n",
                "before the run's first analysis",
            ),
            ("run\nanalysis op\ndata\n", "a field is missing"),
            ("run\nanalysis op x\ndata\n", "the points are not a number"),
            ("run\nanalysis magic 1\ndata\n", "the analysis is unknown"),
            (
                "run\nanalysis op 1\nsignal real mass a\ndata\n",
                "quantity is unknown",
            ),
            (
                "run\nanalysis op 1\nsignal odd voltage a\ndata\n",
                "neither real nor complex",
            ),
            (
                "run\nanalysis op 1\nsignal real voltage a\ndata\n",
                "fewer values",
            ),
            (
                "run\nanalysis op 18446744073709551615\nsignal real voltage a\ndata\n",
                "fewer values",
            ),
            ("run\nanalysis op 1\ndata\n12345678", "more values"),
            ("run\nstep x r\ndata\n", "a number is missing"),
            ("run\nfourier 0 1 0 1 V(a)\ndata\n", "no such analysis"),
            ("run\nharmonic 1 0\ndata\n", "no `fourier` line"),
            ("title a\\q\ndata\n", "stands for nothing"),
            (
                "run\nanalysis op 1\nwhat is this\ndata\n",
                "first word is unknown",
            ),
            ("run\n", "the header does not end"),
        ] {
            let content = format!("SimF results 1\n{lines}");
            let error = read_results(&summed(content.as_bytes()))
                .expect_err(lines)
                .to_string();
            assert!(error.contains(expected), "{lines:?}: {error}");
        }
    }

    #[test]
    fn other_files_and_later_versions_are_errors() {
        let error = |bytes: &[u8]| read_results(bytes).unwrap_err().to_string();
        assert!(error(b"Title: x\n").contains("not a SimF results file"));
        assert!(error(b"").contains("not a SimF results file"));
        assert!(error(b"SimF results 2\nanything").contains("open it with a newer SimF"));
        assert!(error(b"SimF results x\nanything").contains("not a number"));
    }

    #[test]
    fn signals_of_different_lengths_cannot_be_written() {
        let mut results = sample();
        results.runs[1].datasets[0].signals[1].values.pop();
        let error = write_results(&results, &mut Vec::new()).unwrap_err();
        assert!(
            error.to_string().contains("`I(R1)` has 2 points"),
            "{error}"
        );
    }
}
