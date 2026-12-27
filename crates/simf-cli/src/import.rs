//! `simf import`: a SimF schematic from one drawn in KiCad.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Args;
use simf_kicad::{Choice, Choices, ImportError, KicadSchematic, Questions};

#[derive(Debug, Args)]
pub(crate) struct ImportArgs {
    /// KiCad's schematic (`.kicad_sch`, of KiCad 8 or later); the sheets inside it are read
    /// too.
    schematic: PathBuf,
    /// The schematic to write; by default beside KiCad's, with its name.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// The SimF component for a part SimF does not know: `U3=lm358`, or `U3,U4=lm358` for
    /// several. Can be given several times.
    #[arg(long = "part", value_name = "REFERENCE=COMPONENT")]
    parts: Vec<String>,
    /// Which of KiCad's pin numbers is which of the component's pins: `U3:1=out,2=inn`, with
    /// `-` for one that stays unconnected. Only for pins whose names differ.
    #[arg(long = "pins", value_name = "REFERENCE:NUMBER=PIN,…")]
    pins: Vec<String>,
    /// Parts to leave out: `U4` or `U4,Y1`. Can be given several times.
    #[arg(long = "leave-out", value_name = "REFERENCE")]
    leave_out: Vec<String>,
    /// The voltage of a supply: `VCC=5`; `VCC=none` if the circuit makes it itself. Without
    /// it, the voltage in the supply's name is taken (`+3V3` is 3.3 V).
    #[arg(long = "supply", value_name = "NAME=VOLTS")]
    supplies: Vec<String>,
    /// Replace the schematic if it exists.
    #[arg(long)]
    replace: bool,
    /// A folder to look in for components, as with `simf run --lib`. Can be given several
    /// times.
    #[arg(long = "lib", value_name = "DIR")]
    pub(crate) libraries: Vec<PathBuf>,
}

fn pair<'a>(text: &'a str, what: &str, example: &str) -> Result<(&'a str, &'a str)> {
    match text.rsplit_once('=') {
        Some((a, b)) if !a.trim().is_empty() && !b.trim().is_empty() => Ok((a.trim(), b.trim())),
        _ => bail!("{what} `{text}`: write it as `{example}`"),
    }
}

fn choices(args: &ImportArgs) -> Result<Choices> {
    let mut choices = Choices {
        accept_supplies: true,
        ..Choices::default()
    };
    for text in &args.parts {
        let (references, name) = pair(text, "--part", "U3=lm358")?;
        for r in references.split(',') {
            let choice = Choice::Component {
                name: name.to_string(),
                pins: BTreeMap::new(),
            };
            choices.parts.insert(r.trim().to_string(), choice);
        }
    }
    for text in &args.pins {
        let Some((references, list)) = text.split_once(':') else {
            bail!("--pins `{text}`: write it as `U3:1=out,2=inn`");
        };
        for r in references.split(',').map(str::trim) {
            let Some(Choice::Component { pins, .. }) = choices.parts.get_mut(r) else {
                bail!("--pins `{text}`: give the component of {r} too, as `--part {r}=…`");
            };
            for item in list.split(',') {
                let (number, pin) = pair(item, "--pins", "U3:1=out,2=inn")?;
                let pin = (pin != "-").then(|| pin.to_string());
                pins.insert(number.to_string(), pin);
            }
        }
    }
    for r in args.leave_out.iter().flat_map(|t| t.split(',')) {
        choices.parts.insert(r.trim().to_string(), Choice::LeaveOut);
    }
    for text in &args.supplies {
        let (name, volts) = pair(text, "--supply", "VCC=5")?;
        let volts = if volts.eq_ignore_ascii_case("none") {
            None
        } else {
            let number = volts.trim_end_matches(['V', 'v']);
            match number.parse::<f64>() {
                Ok(v) if v.is_finite() => Some(v),
                _ => bail!("--supply `{text}`: `{volts}` is not a voltage"),
            }
        };
        choices.supplies.insert(name.to_string(), volts);
    }
    Ok(choices)
}

/// The names of `pins`, or their numbers.
fn pin_list(pins: &[simf_kicad::UnknownPin]) -> String {
    const MOST: usize = 12;
    let mut list: Vec<String> = pins
        .iter()
        .take(MOST)
        .map(|p| match p.name.as_str() {
            "" | "~" => p.number.clone(),
            name if name == p.number => p.number.clone(),
            name => format!("{} {name}", p.number),
        })
        .collect();
    if pins.len() > MOST {
        list.push(format!("and {} more", pins.len() - MOST));
    }
    list.join(", ")
}

/// What is still to be answered, with the option that answers each.
fn ask(questions: &Questions) -> String {
    let mut text = String::from("some answers are needed first:");
    for u in &questions.unknown {
        let all = u.references.join(",");
        text.push_str(&format!("\n\n{all}: {} ({})", u.value, u.symbol));
        if !u.pins.is_empty() {
            text.push_str(&format!("\n  pins: {}", pin_list(&u.pins)));
        }
        if !u.hint.is_empty() {
            text.push_str(&format!("\n  {}", u.hint));
        }
        text.push_str(&format!(
            "\n  SimF does not know this part: --part {all}=COMPONENT or --leave-out {all}"
        ));
    }
    for s in questions.supplies.iter().filter(|s| !s.settled) {
        text.push_str(&format!(
            "\n\n{0}: the file does not say its voltage: --supply {0}=VOLTS, or {0}=none if the \
             circuit makes it",
            s.name
        ));
    }
    text.push_str("\n\n`simf components` lists SimF's components.");
    text
}

pub(crate) fn run(args: &ImportArgs) -> Result<()> {
    let choices = choices(args)?;
    let output = args
        .output
        .clone()
        .unwrap_or_else(|| args.schematic.with_extension(simf_schematic::EXTENSION));
    if output.exists() && !args.replace {
        bail!(
            "{} exists already: give another name with `-o`, or `--replace`",
            output.display()
        );
    }
    let kicad = KicadSchematic::read(&args.schematic).map_err(|e| anyhow::anyhow!("{e}"))?;
    let folder = output
        .parent()
        .filter(|f| !f.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let catalog = simf_schematic::Catalog::for_folder(&folder, &args.libraries);
    let import = kicad.import(&catalog, &choices).map_err(|e| match e {
        ImportError::Questions(q) => anyhow::anyhow!("{}", ask(&q)),
        ImportError::Refused(e) => anyhow::anyhow!("{e}"),
    })?;
    import
        .schematic
        .save(&output)
        .with_context(|| format!("cannot write {}", output.display()))?;
    for line in &import.left_out {
        eprintln!("left out: {line}");
    }
    for (name, volts) in &import.sources {
        eprintln!("supply: a source of {volts} V feeds {name}");
    }
    for note in &import.notes {
        eprintln!("note: {note}");
    }
    println!(
        "{}: {} parts, wired as in KiCad's file",
        output.display(),
        import.schematic.parts.len()
    );
    Ok(())
}
