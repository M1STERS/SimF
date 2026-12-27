//! Writes small KiCad schematics for the tests. The symbols are the tests' own: only their
//! names and pin numbers are those of KiCad's.
#![allow(dead_code)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The place of a pin that sticks out of its symbol, in steps of 1.27 mm, y upward.
fn pin(number: &str, name: &str, x: i32, y: i32, more: &str) -> String {
    let kind = if more.contains("power") {
        "power_in"
    } else {
        "passive"
    };
    let hide = if more.contains("hide") {
        "(hide yes)"
    } else {
        ""
    };
    format!(
        "(pin {kind} line (at {} {} 0) (length 1.27) {hide} (name \"{name}\") (number \"{number}\"))",
        mm(x),
        mm(y)
    )
}

/// `steps` of 1.27 mm.
pub fn mm(steps: i32) -> String {
    format!("{:.2}", f64::from(steps) * 1.27)
}

fn library(more: &str) -> String {
    let two = |name: &str| {
        let own = name.split_once(':').unwrap().1;
        format!(
            "(symbol \"{name}\" (symbol \"{own}_1_1\" {} {}))",
            pin("1", "~", 0, 3, ""),
            pin("2", "~", 0, -3, "")
        )
    };
    let amplifier = |unit: i32, out: &str, minus: &str, plus: &str| {
        format!(
            "(symbol \"LM358_{unit}_1\" {} {} {})",
            pin(out, "~", 6, 0, ""),
            pin(minus, "-", -6, -2, ""),
            pin(plus, "+", -6, 2, "")
        )
    };
    [
        "(lib_symbols".to_string(),
        two("Device:R"),
        two("Device:C"),
        two("Simulation_SPICE:VDC"),
        two("Device:Crystal"),
        // One pin at its centre.
        format!(
            "(symbol \"T:P\" (symbol \"P_1_1\" {}))",
            pin("1", "A", 0, 0, "")
        ),
        // Pin 1 at the right, pin 2 above.
        format!(
            "(symbol \"T:TRI\" (symbol \"TRI_1_1\" {} {}))",
            pin("1", "A", 2, 0, ""),
            pin("2", "B", 0, 4, "")
        ),
        // A chip whose hidden supply pin joins VCC, and whose shown one does not.
        format!(
            "(symbol \"T:HID\" (symbol \"HID_1_1\" {} {} {}))",
            pin("1", "A", 2, 0, ""),
            pin("2", "VCC", 0, 4, "power hide"),
            pin("3", "VSS", 0, -4, "power")
        ),
        format!(
            "(symbol \"T:CHIP\" (symbol \"CHIP_1_1\" {} {} {}))",
            pin("1", "FOO", -4, 0, ""),
            pin("2", "gnd", 0, -4, ""),
            pin("3", "OUT", 4, 0, "")
        ),
        format!(
            "(symbol \"Amplifier_Operational:LM358\" {} {} (symbol \"LM358_3_1\" {} {}))",
            amplifier(1, "1", "2", "3"),
            amplifier(2, "7", "6", "5"),
            pin("8", "V+", 0, 6, "power"),
            pin("4", "V-", 0, -6, "power")
        ),
        format!(
            "(symbol \"power:VCC\" (power) (symbol \"VCC_1_1\" {}))",
            pin("1", "~", 0, 0, "power hide")
        ),
        format!(
            "(symbol \"T:MINE\" (power local) (symbol \"MINE_1_1\" {}))",
            pin("1", "~", 0, 0, "power hide")
        ),
        more.to_string(),
        ")".to_string(),
    ]
    .join("\n")
}

/// A sheet's file being written. Places are in steps of 1.27 mm, y downward.
pub struct File {
    uuid: String,
    paths: Vec<String>,
    count: u32,
    pub version: u32,
    symbols: String,
    body: String,
}

/// How a part is turned: its angle, then its mirror.
pub type Turn = (i32, &'static str);

pub const UP: Turn = (0, "");

impl File {
    /// The root sheet.
    pub fn new() -> Self {
        Self {
            uuid: "root".into(),
            paths: vec!["/root".into()],
            count: 0,
            version: 20_231_120,
            symbols: String::new(),
            body: String::new(),
        }
    }

    /// A sheet that is used at `paths`.
    pub fn inner(uuid: &str, paths: &[&str]) -> Self {
        Self {
            uuid: uuid.into(),
            paths: paths.iter().map(ToString::to_string).collect(),
            ..Self::new()
        }
    }

    pub fn add(&mut self, text: &str) -> &mut Self {
        self.body.push_str(text);
        self.body.push('\n');
        self
    }

    /// One more symbol for the file's library: pin `k` is `4 * k` steps under its place.
    pub fn symbol(&mut self, id: &str, about: &str, pins: &[(&str, &str)]) -> &mut Self {
        let own = id.split_once(':').unwrap().1;
        let list: String = pins
            .iter()
            .enumerate()
            .map(|(k, (number, name))| pin(number, name, 0, -4 * k as i32, ""))
            .collect();
        writeln!(
            self.symbols,
            "(symbol \"{id}\" (property \"Description\" \"{about}\") \
             (symbol \"{own}_1_1\" {list}))"
        )
        .unwrap();
        self
    }

    /// A symbol: its references, one for each use of the sheet, separated by commas; `more`
    /// is what else KiCad writes in it.
    pub fn unit(
        &mut self,
        id: &str,
        references: &str,
        value: &str,
        unit: u32,
        ((x, y), (angle, mirror)): ((i32, i32), Turn),
        more: &str,
    ) -> &mut Self {
        self.count += 1;
        let mirror = match mirror {
            "" => String::new(),
            m => format!("(mirror {m})"),
        };
        let mut instances = String::new();
        for (path, reference) in self.paths.iter().zip(references.split(',')) {
            write!(
                instances,
                "(path \"{path}\" (reference \"{reference}\") (unit {unit}))"
            )
            .unwrap();
        }
        let first = references.split(',').next().unwrap();
        let text = format!(
            "(symbol (lib_id \"{id}\") (at {} {} {angle}) {mirror} (unit {unit}) \
             (uuid \"{}-s{}\") (property \"Reference\" \"{first}\") \
             (property \"Value\" \"{value}\") {more} (instances (project \"t\" {instances})))",
            mm(x),
            mm(y),
            self.uuid,
            self.count
        );
        self.add(&text)
    }

    pub fn part(&mut self, id: &str, references: &str, value: &str, x: i32, y: i32) -> &mut Self {
        self.unit(id, references, value, 1, ((x, y), UP), "")
    }

    /// The part of one pin, at that pin's place.
    pub fn p(&mut self, reference: &str, x: i32, y: i32) -> &mut Self {
        self.part("T:P", reference, "P", x, y)
    }

    /// A supply symbol.
    pub fn power(&mut self, name: &str, x: i32, y: i32) -> &mut Self {
        let reference = format!("#PWR{}", self.count);
        let all = vec![reference; self.paths.len()].join(",");
        self.part("power:VCC", &all, name, x, y)
    }

    /// A voltage source of the simulation.
    pub fn source(
        &mut self,
        reference: &str,
        x: i32,
        y: i32,
        fields: &[(&str, &str)],
    ) -> &mut Self {
        let more: String = fields
            .iter()
            .map(|(n, v)| format!("(property \"{n}\" \"{v}\")"))
            .collect();
        self.unit(
            "Simulation_SPICE:VDC",
            reference,
            "1",
            1,
            ((x, y), UP),
            &more,
        )
    }

    pub fn wire(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) -> &mut Self {
        let text = format!(
            "(wire (pts (xy {} {}) (xy {} {})))",
            mm(x1),
            mm(y1),
            mm(x2),
            mm(y2)
        );
        self.add(&text)
    }

    /// `label`, `global_label` or `hierarchical_label`.
    pub fn label(&mut self, kind: &str, name: &str, x: i32, y: i32) -> &mut Self {
        let text = format!("({kind} \"{name}\" (at {} {} 0))", mm(x), mm(y));
        self.add(&text)
    }

    pub fn junction(&mut self, x: i32, y: i32) -> &mut Self {
        let text = format!("(junction (at {} {}))", mm(x), mm(y));
        self.add(&text)
    }

    /// A sheet inside this one, with its pins.
    pub fn sheet(&mut self, uuid: &str, file: &str, pins: &[(&str, i32, i32)]) -> &mut Self {
        let pins: String = pins
            .iter()
            .map(|(name, x, y)| format!("(pin \"{name}\" input (at {} {} 0))", mm(*x), mm(*y)))
            .collect();
        let text = format!(
            "(sheet (at 0 0) (size 10 10) (uuid \"{uuid}\") (property \"Sheetname\" \"{uuid}\") \
             (property \"Sheetfile\" \"{file}\") {pins})"
        );
        self.add(&text)
    }

    pub fn text(&self) -> String {
        format!(
            "(kicad_sch (version {}) (generator \"test\") (uuid \"{}\") (paper \"A4\")\n{}\n{})\n",
            self.version,
            self.uuid,
            library(&self.symbols),
            self.body
        )
    }

    pub fn write(&self, folder: &Path, name: &str) -> PathBuf {
        let path = folder.join(name);
        std::fs::write(&path, self.text()).unwrap();
        path
    }
}

/// An empty folder of the test's own.
pub fn folder(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("kicad-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
