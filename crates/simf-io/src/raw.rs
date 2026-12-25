//! The SPICE `.raw` waveform format.
//!
//! A file holds one or more plots. Each plot has a text header (`Title:`, `Flags:`,
//! `Variables:`...) followed by data, either binary (`Binary:`) or text (`Values:`).
//! Data is stored point by point: all variables of point 0, then of point 1, and so on.
//!
//! Dialect details handled here:
//! - LTspice writes the header in UTF-16LE; ngspice uses ASCII.
//! - Binary values are f64, except in LTspice files without the `double` flag, where
//!   the first variable (the axis) is f64 and all others are f32.
//! - `complex` plots store every value as two f64: real, then imaginary.
//! - LTspice may store time values with the sign bit set, so the time axis is read as
//!   an absolute value.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::ops::Range;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use num_complex::Complex64;
use simf_core::{AnalysisKind, Dataset, SignalKind};

/// Why a raw file could not be read.
#[derive(Debug, thiserror::Error)]
pub enum RawError {
    /// Reading the file failed.
    #[error("cannot read raw file: {0}")]
    Io(#[from] io::Error),
    /// The file is damaged or not a raw file.
    #[error("invalid raw file: {0}")]
    Format(String),
    /// A valid variant of the format that is not implemented.
    #[error("unsupported raw file: {0}")]
    Unsupported(String),
}

fn format_error(message: impl Into<String>) -> RawError {
    RawError::Format(message.into())
}

/// One variable (column) of a plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawVariable {
    /// Name, such as `time`, `V(out)` or `I(R1)`.
    pub name: String,
    /// Type as written in the file, such as `time`, `voltage` or `device_current`.
    pub kind: String,
}

/// The values of a plot, one vector per variable.
#[derive(Debug, Clone, PartialEq)]
pub enum RawData {
    /// Real values (operating point, DC sweep, transient).
    Real(Vec<Vec<f64>>),
    /// Complex values (AC analysis).
    Complex(Vec<Vec<Complex64>>),
}

/// One plot of a raw file.
#[derive(Debug, Clone, PartialEq)]
pub struct RawPlot {
    /// `Title:` line.
    pub title: String,
    /// `Date:` line.
    pub date: String,
    /// `Plotname:` line, such as `Transient Analysis`.
    pub plotname: String,
    /// `Flags:` words, lowercased.
    pub flags: Vec<String>,
    /// `Command:` line (identifies the simulator that wrote the file).
    pub command: String,
    /// The variables. For sweeps and transients the first one is the axis.
    pub variables: Vec<RawVariable>,
    /// The values.
    pub data: RawData,
}

impl RawPlot {
    /// Number of points.
    pub fn points(&self) -> usize {
        match &self.data {
            RawData::Real(columns) => columns.first().map_or(0, Vec::len),
            RawData::Complex(columns) => columns.first().map_or(0, Vec::len),
        }
    }

    /// Whether the `Flags:` line contains `flag` (case-insensitive).
    pub fn has_flag(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }

    /// Index of a variable by name (case-insensitive).
    pub fn variable_index(&self, name: &str) -> Option<usize> {
        self.variables
            .iter()
            .position(|v| v.name.eq_ignore_ascii_case(name))
    }

    /// Values of a real variable by name.
    pub fn real(&self, name: &str) -> Option<&[f64]> {
        let index = self.variable_index(name)?;
        match &self.data {
            RawData::Real(columns) => Some(&columns[index]),
            RawData::Complex(_) => None,
        }
    }

    /// Values of a complex variable by name.
    pub fn complex(&self, name: &str) -> Option<&[Complex64]> {
        let index = self.variable_index(name)?;
        match &self.data {
            RawData::Complex(columns) => Some(&columns[index]),
            RawData::Real(_) => None,
        }
    }

    /// Converts SimF results into a plot, using LTspice's names and flags. The results
    /// of an AC analysis become a complex plot, in which the frequency is complex too
    /// (with no imaginary part), as LTspice writes it.
    pub fn from_dataset(dataset: &Dataset, title: impl Into<String>) -> Self {
        let complex = dataset.signals.iter().any(|s| s.is_complex());
        let mut flags = if complex {
            vec!["complex"]
        } else {
            vec!["real", "double"]
        };
        match dataset.analysis {
            AnalysisKind::OperatingPoint | AnalysisKind::TransferFunction => {}
            AnalysisKind::DcSweep => flags.extend(["forward", "linear"]),
            AnalysisKind::Transient => flags.push("forward"),
            // The flag tells a viewer which frequency axis to start with.
            AnalysisKind::Ac | AnalysisKind::Noise => {
                let linear = dataset
                    .axis
                    .as_ref()
                    .is_some_and(|axis| evenly_spaced(&axis.values));
                flags.extend(["forward", if linear { "linear" } else { "log" }]);
            }
        }
        flags.push("nocompression");

        let signals: Vec<_> = dataset.axis.iter().chain(&dataset.signals).collect();
        Self {
            title: title.into(),
            date: ctime_utc(SystemTime::now()),
            plotname: dataset.analysis.plot_name().to_string(),
            flags: flags.into_iter().map(String::from).collect(),
            command: format!("SimF {}", env!("CARGO_PKG_VERSION")),
            variables: signals
                .iter()
                .map(|s| RawVariable {
                    name: s.name.clone(),
                    kind: kind_name(s.kind).to_string(),
                })
                .collect(),
            data: if complex {
                RawData::Complex(
                    signals
                        .iter()
                        .map(|s| (0..s.values.len()).map(|p| s.complex(p)).collect())
                        .collect(),
                )
            } else {
                RawData::Real(signals.iter().map(|s| s.values.clone()).collect())
            },
        }
    }

    /// Joins the plots of the runs of a `.step` into one, as LTspice writes them: the
    /// runs one after another, and the flag `stepped` (even for a single run). The
    /// plots must have the same variables; the first one gives the title and flags.
    pub fn stepped(runs: Vec<RawPlot>) -> Result<Self, RawError> {
        let mismatch = || format_error("the runs of a stepped plot must have the same variables");
        let mut runs = runs.into_iter();
        let mut joined = runs
            .next()
            .ok_or_else(|| format_error("a stepped plot needs at least one run"))?;
        for run in runs {
            if run.variables != joined.variables {
                return Err(mismatch());
            }
            match (&mut joined.data, run.data) {
                (RawData::Real(columns), RawData::Real(more)) => {
                    for (column, more) in columns.iter_mut().zip(more) {
                        column.extend(more);
                    }
                }
                (RawData::Complex(columns), RawData::Complex(more)) => {
                    for (column, more) in columns.iter_mut().zip(more) {
                        column.extend(more);
                    }
                }
                _ => return Err(mismatch()),
            }
        }
        if !joined.has_flag("stepped") {
            let at = joined
                .flags
                .iter()
                .position(|f| f.eq_ignore_ascii_case("nocompression"))
                .unwrap_or(joined.flags.len());
            joined.flags.insert(at, "stepped".into());
        }
        Ok(joined)
    }

    /// Puts a real column before the others: LTspice puts the first stepped quantity
    /// there in a stepped operating point, whose plot has no axis of its own.
    pub fn with_first_column(mut self, variable: RawVariable, values: Vec<f64>) -> Self {
        self.variables.insert(0, variable);
        match &mut self.data {
            RawData::Real(columns) => columns.insert(0, values),
            RawData::Complex(columns) => columns.insert(
                0,
                values.into_iter().map(|v| Complex64::new(v, 0.0)).collect(),
            ),
        }
        self
    }

    /// The points of each run of a stepped plot, or all of them for a plot without
    /// steps. The file does not mark where a run starts; as in LTspice, a new one
    /// starts wherever the first variable comes back to its first value: the time to
    /// its start, a sweep to its first value.
    pub fn runs(&self) -> Vec<Range<usize>> {
        let points = self.points();
        if !self.has_flag("stepped") || points == 0 || self.variables.is_empty() {
            let one_run = 0..points;
            return vec![one_run];
        }
        let first: Vec<f64> = match &self.data {
            RawData::Real(columns) => columns[0].clone(),
            RawData::Complex(columns) => columns[0].iter().map(|z| z.re).collect(),
        };
        let mut starts: Vec<usize> = std::iter::once(0)
            .chain((1..points).filter(|&p| first[p] == first[0]))
            .collect();
        starts.push(points);
        starts.windows(2).map(|w| w[0]..w[1]).collect()
    }
}

/// Whether three or more values are evenly spaced, as the frequencies of a linear
/// sweep are (and those of a logarithmic sweep are not).
fn evenly_spaced(values: &[f64]) -> bool {
    let [first, second, ..] = values else {
        return false;
    };
    let step = second - first;
    values.len() >= 3
        && values
            .windows(2)
            .all(|pair| ((pair[1] - pair[0]) - step).abs() <= 1e-9 * step.abs())
}

fn kind_name(kind: SignalKind) -> &'static str {
    match kind {
        SignalKind::Time => "time",
        SignalKind::Frequency => "frequency",
        SignalKind::Voltage => "voltage",
        SignalKind::Current => "device_current",
        // The names ngspice uses.
        SignalKind::Ratio => "notype",
        SignalKind::Resistance => "impedance",
        SignalKind::Conductance => "admittance",
        SignalKind::VoltageNoise => "voltage-density",
        SignalKind::CurrentNoise => "current-density",
    }
}

/// Reads every plot in a raw file.
pub fn read_raw_file(path: impl AsRef<Path>) -> Result<Vec<RawPlot>, RawError> {
    read_raw(&std::fs::read(path)?)
}

/// Reads every plot in the bytes of a raw file.
pub fn read_raw(bytes: &[u8]) -> Result<Vec<RawPlot>, RawError> {
    let mut plots = Vec::new();
    let mut pos = 0;
    loop {
        // Skip padding between plots.
        while pos < bytes.len() && matches!(bytes[pos], b'\n' | b'\r' | b' ' | b'\t' | 0) {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let (plot, end) = read_plot(bytes, pos)?;
        plots.push(plot);
        pos = end;
    }
    if plots.is_empty() {
        return Err(format_error("the file is empty"));
    }
    Ok(plots)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16Le,
}

/// Reads text lines in either encoding while tracking the byte position.
struct LineReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    encoding: Encoding,
}

impl LineReader<'_> {
    fn next_line(&mut self) -> Option<String> {
        if self.pos >= self.bytes.len() {
            return None;
        }
        let line = match self.encoding {
            Encoding::Utf8 => {
                let rest = &self.bytes[self.pos..];
                let len = rest.iter().position(|&b| b == b'\n');
                let text = &rest[..len.unwrap_or(rest.len())];
                self.pos += len.map_or(rest.len(), |l| l + 1);
                String::from_utf8_lossy(text).into_owned()
            }
            Encoding::Utf16Le => {
                let mut units = Vec::new();
                while self.pos + 1 < self.bytes.len() {
                    let unit = u16::from_le_bytes([self.bytes[self.pos], self.bytes[self.pos + 1]]);
                    self.pos += 2;
                    if unit == u16::from(b'\n') {
                        break;
                    }
                    units.push(unit);
                }
                if self.pos + 1 == self.bytes.len() {
                    self.pos += 1;
                }
                String::from_utf16_lossy(&units)
            }
        };
        Some(line.trim_end_matches('\r').to_string())
    }
}

#[derive(PartialEq, Eq)]
enum DataFormat {
    Binary,
    Ascii,
}

fn read_plot(bytes: &[u8], start: usize) -> Result<(RawPlot, usize), RawError> {
    let mut start = start;
    // A UTF-16LE byte-order mark is optional.
    if bytes[start..].starts_with(&[0xFF, 0xFE]) {
        start += 2;
    }
    let encoding = if bytes.len() > start + 1 && bytes[start] != 0 && bytes[start + 1] == 0 {
        Encoding::Utf16Le
    } else {
        Encoding::Utf8
    };
    let mut reader = LineReader {
        bytes,
        pos: start,
        encoding,
    };

    let mut plot = RawPlot {
        title: String::new(),
        date: String::new(),
        plotname: String::new(),
        flags: Vec::new(),
        command: String::new(),
        variables: Vec::new(),
        data: RawData::Real(Vec::new()),
    };
    let mut variable_count: Option<usize> = None;
    let mut offset = 0.0;
    let mut point_count: Option<usize> = None;

    let format = loop {
        let line = reader
            .next_line()
            .ok_or_else(|| format_error("the header ends before `Binary:` or `Values:`"))?;
        let Some((key, value)) = line.split_once(':') else {
            if line.trim().is_empty() {
                continue;
            }
            return Err(format_error(format!("unexpected header line `{line}`")));
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "title" => plot.title = value.to_string(),
            "date" => plot.date = value.to_string(),
            "plotname" => plot.plotname = value.to_string(),
            "command" => plot.command = value.to_string(),
            "flags" => {
                plot.flags = value
                    .split_whitespace()
                    .map(str::to_ascii_lowercase)
                    .collect();
            }
            "no. variables" => variable_count = Some(parse_count(value, "No. Variables")?),
            "no. points" => point_count = Some(parse_count(value, "No. Points")?),
            "offset" => {
                offset = value
                    .parse()
                    .map_err(|_| format_error(format!("`Offset` is not a number: `{value}`")))?;
            }
            "variables" => {
                let count = variable_count
                    .ok_or_else(|| format_error("`Variables:` comes before `No. Variables:`"))?;
                let mut first = (!value.is_empty()).then(|| value.to_string());
                for i in 0..count {
                    let line = match first.take() {
                        Some(line) => line,
                        None => reader
                            .next_line()
                            .ok_or_else(|| format_error("the variable list is cut short"))?,
                    };
                    let fields: Vec<&str> = line.split_whitespace().collect();
                    let [_, name, kind, ..] = fields[..] else {
                        return Err(format_error(format!("variable {i} is malformed: `{line}`")));
                    };
                    plot.variables.push(RawVariable {
                        name: name.to_string(),
                        kind: kind.to_string(),
                    });
                }
            }
            "binary" => break DataFormat::Binary,
            "values" => break DataFormat::Ascii,
            // Backannotation and other informational lines.
            _ => {}
        }
    };

    let variables = variable_count.ok_or_else(|| format_error("missing `No. Variables:`"))?;
    let points = point_count.ok_or_else(|| format_error("missing `No. Points:`"))?;
    if plot.variables.len() != variables {
        return Err(format_error("missing `Variables:` list"));
    }
    if plot.has_flag("fastaccess") {
        return Err(RawError::Unsupported(
            "LTspice fast-access layout; save the file without the fastaccess option".into(),
        ));
    }

    let complex = plot.has_flag("complex");
    let end = match format {
        DataFormat::Binary => {
            let (data, end) = read_binary(&plot, bytes, reader.pos, variables, points)?;
            plot.data = data;
            end
        }
        DataFormat::Ascii => {
            plot.data = read_ascii(&mut reader, variables, points, complex)?;
            reader.pos
        }
    };

    // LTspice uses the sign bit of time values as a flag; the time itself is positive.
    // With a `tstart`, LTspice stores times relative to it and puts `tstart` in the
    // `Offset:` line; times are returned absolute here.
    if let RawData::Real(columns) = &mut plot.data
        && plot
            .variables
            .first()
            .is_some_and(|v| v.kind.eq_ignore_ascii_case("time"))
    {
        for t in &mut columns[0] {
            *t = t.abs() + offset;
        }
    }
    Ok((plot, end))
}

fn parse_count(value: &str, field: &str) -> Result<usize, RawError> {
    value
        .parse()
        .map_err(|_| format_error(format!("`{field}` is not a number: `{value}`")))
}

fn read_binary(
    plot: &RawPlot,
    bytes: &[u8],
    start: usize,
    variables: usize,
    points: usize,
) -> Result<(RawData, usize), RawError> {
    let complex = plot.has_flag("complex");
    // LTspice saves space by storing everything but the axis as f32 unless told to use
    // double precision. Other simulators always write f64.
    let mixed = !complex
        && !plot.has_flag("double")
        && plot.command.to_ascii_lowercase().contains("ltspice");
    let point_size = if complex {
        variables * 16
    } else if mixed {
        8 + variables.saturating_sub(1) * 4
    } else {
        variables * 8
    };
    let size = point_size
        .checked_mul(points)
        .ok_or_else(|| format_error("the declared data size overflows"))?;
    let data = bytes.get(start..start + size).ok_or_else(|| {
        format_error(format!(
            "expected {size} bytes of data for {points} points, found {}",
            bytes.len().saturating_sub(start)
        ))
    })?;

    let f64_at = |at: usize| f64::from_le_bytes(data[at..at + 8].try_into().expect("8 bytes"));
    let f32_at = |at: usize| f32::from_le_bytes(data[at..at + 4].try_into().expect("4 bytes"));

    let result = if complex {
        let mut columns = vec![Vec::with_capacity(points); variables];
        for p in 0..points {
            for (v, column) in columns.iter_mut().enumerate() {
                let at = p * point_size + v * 16;
                column.push(Complex64::new(f64_at(at), f64_at(at + 8)));
            }
        }
        RawData::Complex(columns)
    } else {
        let mut columns = vec![Vec::with_capacity(points); variables];
        for p in 0..points {
            let base = p * point_size;
            for (v, column) in columns.iter_mut().enumerate() {
                column.push(match (mixed, v) {
                    (false, _) => f64_at(base + v * 8),
                    (true, 0) => f64_at(base),
                    (true, _) => f64::from(f32_at(base + 8 + (v - 1) * 4)),
                });
            }
        }
        RawData::Real(columns)
    };
    Ok((result, start + size))
}

fn read_ascii(
    reader: &mut LineReader<'_>,
    variables: usize,
    points: usize,
    complex: bool,
) -> Result<RawData, RawError> {
    let mut real = vec![Vec::with_capacity(points); if complex { 0 } else { variables }];
    let mut cplx = vec![Vec::with_capacity(points); if complex { variables } else { 0 }];
    // Each point is its index followed by one value per variable.
    let per_point = variables + 1;
    let mut token_index = 0;
    while token_index < points * per_point {
        let line = reader
            .next_line()
            .ok_or_else(|| format_error("the values section is cut short"))?;
        for token in line.split_whitespace() {
            if token_index >= points * per_point {
                return Err(format_error(format!("unexpected extra value `{token}`")));
            }
            let field = token_index % per_point;
            token_index += 1;
            if field == 0 {
                continue; // point index
            }
            let parse = |s: &str| {
                s.parse::<f64>()
                    .map_err(|_| format_error(format!("`{s}` is not a number")))
            };
            if complex {
                let (re, im) = token
                    .split_once(',')
                    .ok_or_else(|| format_error(format!("`{token}` is not a complex value")))?;
                cplx[field - 1].push(Complex64::new(parse(re)?, parse(im)?));
            } else {
                real[field - 1].push(parse(token)?);
            }
        }
    }
    Ok(if complex {
        RawData::Complex(cplx)
    } else {
        RawData::Real(real)
    })
}

/// Writes a plot in the LTspice dialect: UTF-16LE header and binary f64 data.
pub fn write_raw(plot: &RawPlot, mut out: impl Write) -> io::Result<()> {
    let mut flags: Vec<&str> = plot
        .flags
        .iter()
        .map(String::as_str)
        .filter(|f| !f.eq_ignore_ascii_case("fastaccess") && !f.eq_ignore_ascii_case("double"))
        .collect();
    // Real data is always written as f64, which needs the `double` flag.
    if matches!(plot.data, RawData::Real(_)) {
        let position = flags
            .iter()
            .position(|f| f.eq_ignore_ascii_case("real"))
            .map_or(0, |i| i + 1);
        flags.insert(position, "double");
    }

    let mut header = String::new();
    let _ = writeln!(header, "Title: {}", plot.title);
    let _ = writeln!(header, "Date: {}", plot.date);
    let _ = writeln!(header, "Plotname: {}", plot.plotname);
    let _ = writeln!(header, "Flags: {}", flags.join(" "));
    let _ = writeln!(header, "No. Variables: {}", plot.variables.len());
    let _ = writeln!(header, "No. Points: {}", plot.points());
    let _ = writeln!(header, "Offset:   0.0000000000000000e+00");
    let _ = writeln!(header, "Command: {}", plot.command);
    let _ = writeln!(header, "Variables:");
    for (i, v) in plot.variables.iter().enumerate() {
        let _ = writeln!(header, "\t{i}\t{}\t{}", v.name, v.kind);
    }
    let _ = writeln!(header, "Binary:");
    let encoded: Vec<u8> = header.encode_utf16().flat_map(u16::to_le_bytes).collect();
    out.write_all(&encoded)?;

    let mut buffer = Vec::new();
    for p in 0..plot.points() {
        match &plot.data {
            RawData::Real(columns) => {
                for column in columns {
                    buffer.extend_from_slice(&column[p].to_le_bytes());
                }
            }
            RawData::Complex(columns) => {
                for column in columns {
                    buffer.extend_from_slice(&column[p].re.to_le_bytes());
                    buffer.extend_from_slice(&column[p].im.to_le_bytes());
                }
            }
        }
    }
    out.write_all(&buffer)
}

/// Writes a plot to a file with [`write_raw`].
pub fn write_raw_file(plot: &RawPlot, path: impl AsRef<Path>) -> Result<(), RawError> {
    let file = std::fs::File::create(path)?;
    let mut writer = io::BufWriter::new(file);
    write_raw(plot, &mut writer)?;
    writer.flush()?;
    Ok(())
}

/// Replaces the `Title:` line of a raw file (its first line) and leaves every other byte
/// untouched. LTspice writes the absolute path of the netlist there, which should not
/// end up in committed reference files.
pub fn replace_title(bytes: &[u8], title: &str) -> Result<Vec<u8>, RawError> {
    let utf16 = bytes.len() > 1 && bytes[0] != 0 && bytes[1] == 0;
    let (line_end, encoded) = if utf16 {
        let end = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .position(|unit| *unit == [b'\n', 0])
            .map(|units| units * 2 + 2);
        let text = format!("Title: {title}\n");
        (
            end,
            text.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>(),
        )
    } else {
        let end = bytes.iter().position(|&b| b == b'\n').map(|i| i + 1);
        (end, format!("Title: {title}\n").into_bytes())
    };
    let line_end = line_end.ok_or_else(|| format_error("no header line found"))?;
    let first_line = if utf16 {
        let units: Vec<u16> = bytes[..line_end]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| u16::from_le_bytes(unit))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes[..line_end]).into_owned()
    };
    if !first_line.starts_with("Title:") {
        return Err(format_error("the file does not start with a `Title:` line"));
    }
    let mut out = encoded;
    out.extend_from_slice(&bytes[line_end..]);
    Ok(out)
}

/// Formats a time like C's `ctime` (as LTspice does), in UTC: `Mon Nov  9 20:52:02 2026`.
fn ctime_utc(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{} {} {:>2} {:02}:{:02}:{:02} {}",
        WEEKDAYS[days.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize],
        day,
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60,
        year
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn ctime_formatting() {
        assert_eq!(ctime_utc(UNIX_EPOCH), "Thu Jan  1 00:00:00 1970");
        // 2026-11-09 20:52:02 UTC
        let t = UNIX_EPOCH + Duration::from_secs(1_794_257_522);
        assert_eq!(ctime_utc(t), "Mon Nov  9 20:52:02 2026");
        // Leap day.
        let t = UNIX_EPOCH + Duration::from_secs(951_782_400);
        assert_eq!(ctime_utc(t), "Tue Feb 29 00:00:00 2000");
    }

    #[test]
    fn roundtrip_through_our_writer() {
        let plot = RawPlot {
            title: "roundtrip".into(),
            date: "today".into(),
            plotname: "DC transfer characteristic".into(),
            flags: vec!["real".into(), "forward".into()],
            command: "SimF test".into(),
            variables: vec![
                RawVariable {
                    name: "V1".into(),
                    kind: "voltage".into(),
                },
                RawVariable {
                    name: "V(out)".into(),
                    kind: "voltage".into(),
                },
            ],
            data: RawData::Real(vec![vec![0.0, 1.0, 2.0], vec![0.1, 1.0 / 3.0, -2e-300]]),
        };
        let mut bytes = Vec::new();
        write_raw(&plot, &mut bytes).unwrap();
        let back = read_raw(&bytes).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].data, plot.data);
        assert_eq!(back[0].flags, vec!["real", "double", "forward"]);
        assert_eq!(back[0].variables, plot.variables);
    }

    #[test]
    fn ac_datasets_become_complex_plots() {
        use simf_core::{Signal, SignalKind};

        let dataset = |frequencies: &[f64]| {
            let mut axis = Signal::new("frequency", SignalKind::Frequency);
            axis.values = frequencies.to_vec();
            let mut out = Signal::new_complex("V(out)", SignalKind::Voltage);
            let mut current = Signal::new_complex("I(R1)", SignalKind::Current);
            for &f in frequencies {
                out.push_complex(Complex64::new(1.0 / f, -0.5));
                current.push_complex(Complex64::new(0.0, f * 1e-6));
            }
            Dataset {
                analysis: AnalysisKind::Ac,
                axis: Some(axis),
                signals: vec![out, current],
                events: Vec::new(),
            }
        };
        let plot = RawPlot::from_dataset(&dataset(&[1.0, 10.0, 100.0]), "ac");
        assert_eq!(plot.plotname, "AC Analysis");
        assert_eq!(
            plot.flags,
            vec!["complex", "forward", "log", "nocompression"]
        );
        let kinds: Vec<_> = plot.variables.iter().map(|v| v.kind.as_str()).collect();
        assert_eq!(kinds, vec!["frequency", "voltage", "device_current"]);

        // Written and read back, nothing changes: the frequency is complex too.
        let mut bytes = Vec::new();
        write_raw(&plot, &mut bytes).unwrap();
        let back = read_raw(&bytes).unwrap().remove(0);
        assert_eq!(back.flags, plot.flags);
        assert_eq!(back.data, plot.data);
        assert_eq!(
            back.complex("frequency").unwrap(),
            &[1.0, 10.0, 100.0].map(|f| Complex64::new(f, 0.0))
        );
        assert_eq!(
            back.complex("V(out)").unwrap()[1],
            Complex64::new(0.1, -0.5)
        );
        assert!(back.real("V(out)").is_none());

        // Evenly spaced frequencies are a linear sweep.
        let plot = RawPlot::from_dataset(&dataset(&[100.0, 200.0, 300.0, 400.0]), "ac");
        assert_eq!(
            plot.flags,
            vec!["complex", "forward", "linear", "nocompression"]
        );
        // One or two points say nothing about the spacing.
        let plot = RawPlot::from_dataset(&dataset(&[100.0, 200.0]), "ac");
        assert!(plot.has_flag("log"));
    }

    #[test]
    fn ltspice_mixed_precision_layout() {
        // Without `double`, LTspice stores the axis as f64 and the rest as f32.
        let mut bytes = utf16(
            "Title: t\nDate: d\nPlotname: Transient Analysis\nFlags: real forward\n\
             No. Variables: 2\nNo. Points: 2\nOffset: 0\n\
             Command: Linear Technology Corporation LTspice\n\
             Variables:\n\t0\ttime\ttime\n\t1\tV(out)\tvoltage\nBinary:\n",
        );
        for (t, v) in [(0.0f64, 0.5f32), (-1e-3, 0.25)] {
            bytes.extend_from_slice(&t.to_le_bytes());
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let plot = read_raw(&bytes).unwrap().remove(0);
        assert_eq!(plot.real("time").unwrap(), &[0.0, 1e-3]); // sign bit cleared
        assert_eq!(plot.real("v(OUT)").unwrap(), &[0.5, 0.25]);
    }

    #[test]
    fn time_offset_is_added_back() {
        // With `.tran ... tstart`, LTspice stores times relative to tstart.
        let mut bytes = utf16(
            "Title: t
Plotname: Transient Analysis
Flags: real double forward
             No. Variables: 2
No. Points: 2
Offset:    2.0000000000000000e-03
             Command: Linear Technology Corporation LTspice
             Variables:
	0	time	time
	1	V(out)	voltage
Binary:
",
        );
        for x in [0.0f64, 0.5, 1e-3, 0.25] {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        let plot = read_raw(&bytes).unwrap().remove(0);
        assert_eq!(plot.real("time").unwrap(), &[2e-3, 3e-3]);
    }

    #[test]
    fn complex_binary() {
        let mut bytes = utf16(
            "Title: t\nPlotname: AC Analysis\nFlags: complex forward log\n\
             No. Variables: 2\nNo. Points: 1\nCommand: LTspice\n\
             Variables:\n\t0\tfrequency\tfrequency\n\t1\tV(out)\tvoltage\nBinary:\n",
        );
        for x in [10.0f64, 0.0, 0.5, -0.5] {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        let plot = read_raw(&bytes).unwrap().remove(0);
        assert_eq!(
            plot.complex("V(out)").unwrap(),
            &[Complex64::new(0.5, -0.5)]
        );
        assert!(plot.real("V(out)").is_none());
    }

    #[test]
    fn ascii_values_with_two_plots() {
        let text = "Title: a\nPlotname: Operating Point\nFlags: real\nNo. Variables: 2\n\
                    No. Points: 1\nVariables:\n\t0\tv(1)\tvoltage\n\t1\ti(v1)\tcurrent\nValues:\n\
                    0\t1.5\n\t-2e-3\n\n\
                    Title: b\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 1\n\
                    No. Points: 2\nVariables:\n\t0\tfrequency\tfrequency\nValues:\n\
                    0\t1.0,0.0\n1\t10.0,0.0\n";
        let plots = read_raw(text.as_bytes()).unwrap();
        assert_eq!(plots.len(), 2);
        assert_eq!(plots[0].real("i(v1)").unwrap(), &[-2e-3]);
        assert_eq!(plots[1].points(), 2);
        assert_eq!(
            plots[1].complex("frequency").unwrap()[1],
            Complex64::new(10.0, 0.0)
        );
    }

    #[test]
    fn truncated_data_is_an_error() {
        let mut bytes = utf16(
            "Title: t\nFlags: real double\nNo. Variables: 1\nNo. Points: 2\n\
             Variables:\n\t0\tV(a)\tvoltage\nBinary:\n",
        );
        bytes.extend_from_slice(&1.0f64.to_le_bytes());
        let err = read_raw(&bytes).unwrap_err();
        assert!(
            matches!(err, RawError::Format(ref m) if m.contains("expected 16 bytes")),
            "{err}"
        );
    }

    #[test]
    fn fast_access_is_unsupported() {
        let bytes = utf16(
            "Title: t\nFlags: real fastaccess\nNo. Variables: 1\nNo. Points: 1\n\
             Variables:\n\t0\tV(a)\tvoltage\nBinary:\n",
        );
        assert!(matches!(read_raw(&bytes), Err(RawError::Unsupported(_))));
    }

    #[test]
    fn replacing_the_title_keeps_the_data() {
        let plot = RawPlot {
            title: r"C:\Users\someone\secret\circuit.cir".into(),
            date: "d".into(),
            plotname: "Operating Point".into(),
            flags: vec!["real".into()],
            command: "x".into(),
            variables: vec![RawVariable {
                name: "V(a)".into(),
                kind: "voltage".into(),
            }],
            data: RawData::Real(vec![vec![1.25]]),
        };
        let mut bytes = Vec::new();
        write_raw(&plot, &mut bytes).unwrap();
        let replaced = replace_title(&bytes, "case/circuit.cir").unwrap();
        let back = read_raw(&replaced).unwrap().remove(0);
        assert_eq!(back.title, "case/circuit.cir");
        assert_eq!(back.data, plot.data);

        let ascii = replace_title(b"Title: old\nrest", "new").unwrap();
        assert_eq!(ascii, b"Title: new\nrest");
        assert!(replace_title(b"Plotname: x\n", "new").is_err());
    }

    #[test]
    fn empty_input_is_an_error() {
        assert!(read_raw(b"").is_err());
        assert!(read_raw(b"Title: x\n").is_err());
    }
}
