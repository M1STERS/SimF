//! A whole KiCad design: its sheets, the sheets inside them, and what is connected to what.
//!
//! The rules were read from what KiCad 10 itself connects in small sheets drawn for it:
//!
//! - Ends of wires, pins, labels and sheet pins at one point connect.
//! - A junction or a label in the middle of a wire connects to it. A pin or the end of another
//!   wire there does not, and two wires that cross do not.
//! - A local or hierarchical label joins the labels of the same name on its sheet, of any kind;
//!   a global label and a power symbol join their name on every sheet. Names keep their case.
//! - A sheet's pin joins the hierarchical label of its name inside.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};

use crate::KicadError;
use crate::sheet::{At, LabelKind, LibPin, Sheet};

/// How many sheets, counting one used twice as two. Far more than a real design has.
const MOST_SHEETS: usize = 500;

/// How many symbols, wires, labels, junctions and pins of sheets in all the sheets. A large real
/// design has some thousands.
const MOST_ITEMS: usize = 50_000;

/// How many pins of symbols.
const MOST_PINS: usize = 200_000;

/// The largest sheet's file that is read: 100 MB.
const LARGEST: u64 = 100 * 1024 * 1024;

/// One use of a sheet's file.
#[derive(Debug, Clone)]
pub(crate) struct Instance {
    /// Which of [`Design::files`].
    pub file: usize,
    /// KiCad's own path to it: `/root/inner`, by their identifiers.
    pub path: String,
    /// The sheet it is in, and which of that sheet's sheets it is.
    pub parent: Option<(usize, usize)>,
}

/// A design: the files of its sheets and how they are used.
#[derive(Debug)]
pub(crate) struct Design {
    pub files: Vec<(PathBuf, Sheet)>,
    pub instances: Vec<Instance>,
}

/// A pin of a placed symbol.
#[derive(Debug, Clone)]
pub(crate) struct PlacedPin {
    pub instance: usize,
    /// Which of its sheet's symbols.
    pub symbol: usize,
    pub name: String,
    pub number: String,
    pub at: At,
    /// Which of [`Nets::nets`].
    pub net: usize,
}

/// What names a net. The best comes first.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NetName {
    Power(String),
    /// A power symbol whose name is only its sheet's.
    LocalPower(usize, String),
    Global(String),
    /// With the sheet it is on.
    Local(usize, String),
}

impl NetName {
    pub fn text(&self) -> &str {
        match self {
            NetName::Power(n)
            | NetName::LocalPower(_, n)
            | NetName::Global(n)
            | NetName::Local(_, n) => n,
        }
    }

    /// Whether a power symbol or a supply pin gives it.
    pub fn is_supply(&self) -> bool {
        matches!(self, NetName::Power(_) | NetName::LocalPower(..))
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Net {
    /// Its names, best first.
    pub names: Vec<NetName>,
    /// Its wires: the instance, and which of the sheet's wires.
    pub wires: Vec<(usize, usize)>,
}

/// A point that names its net: a label, a supply symbol or a sheet's pin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    pub instance: usize,
    pub at: At,
    pub net: usize,
}

#[derive(Debug, Default)]
pub(crate) struct Nets {
    pub nets: Vec<Net>,
    pub pins: Vec<PlacedPin>,
    pub marks: Vec<Mark>,
}

impl Nets {
    /// How many symbols each net joins: with one, its pins go nowhere.
    pub fn symbols(&self) -> Vec<usize> {
        let mut on = vec![BTreeSet::new(); self.nets.len()];
        for pin in &self.pins {
            on[pin.net].insert((pin.instance, pin.symbol));
        }
        on.iter().map(BTreeSet::len).collect()
    }
}

fn file_error(path: &Path, error: KicadError) -> KicadError {
    error.in_file(path.file_name().unwrap_or_default().to_string_lossy())
}

fn text_of(file: &Path) -> Result<String, KicadError> {
    let cannot = |e: std::io::Error| KicadError::at(0, format!("it cannot be read: {e}"));
    if std::fs::metadata(file).map_err(cannot)?.len() > LARGEST {
        return Err(KicadError::at(0, "it is larger than any schematic"));
    }
    let bytes = std::fs::read(file).map_err(cannot)?;
    String::from_utf8(bytes).map_err(|_| KicadError::at(0, "it is not a text file"))
}

/// Where the file that a sheet names is.
pub(crate) fn beside(folder: &Path, name: &str) -> Option<PathBuf> {
    let name = name.replace("${KIPRJMOD}", ".").replace('\\', "/");
    // A name such as `//server/share` would make this computer log in there.
    if name.is_empty() || name.starts_with("//") {
        return None;
    }
    let path = Path::new(&name);
    let plain = path
        .components()
        .all(|c| !matches!(c, Component::Prefix(_) | Component::RootDir));
    Some(if plain {
        folder.join(path)
    } else {
        path.to_path_buf()
    })
}

impl Design {
    /// Reads a schematic and every sheet inside it.
    pub fn read(path: &Path) -> Result<Design, KicadError> {
        let mut design = Design {
            files: Vec::new(),
            instances: Vec::new(),
        };
        let mut index: HashMap<PathBuf, usize> = HashMap::new();
        let (mut items, mut pins) = (0, 0);
        // Each sheet still to read: its file, its place and KiCad's path to it.
        let mut todo = VecDeque::from([(path.to_path_buf(), None, String::new())]);
        while let Some((file, parent, above)) = todo.pop_front() {
            if design.instances.len() == MOST_SHEETS {
                let message = format!("it has more than {MOST_SHEETS} sheets");
                return Err(file_error(path, KicadError::at(0, message)));
            }
            let known = match index.get(&file) {
                Some(&k) => k,
                None => {
                    let sheet = text_of(&file)
                        .and_then(|text| Sheet::read(&text))
                        .map_err(|e| file_error(&file, e))?;
                    design.files.push((file.clone(), sheet));
                    index.insert(file.clone(), design.files.len() - 1);
                    design.files.len() - 1
                }
            };
            // A sheet that is inside itself has no end.
            let mut up: Option<(usize, usize)> = parent;
            while let Some((p, _)) = up {
                if design.instances[p].file == known {
                    let error = KicadError::at(0, "this sheet is inside itself");
                    return Err(file_error(&file, error));
                }
                up = design.instances[p].parent;
            }
            let me = design.instances.len();
            let sheet = &design.files[known].1;
            items += sheet.symbols.len()
                + sheet.wires.len()
                + sheet.labels.len()
                + sheet.junctions.len()
                + sheet.sheets.iter().map(|s| s.pins.len()).sum::<usize>();
            pins += sheet
                .symbols
                .iter()
                .filter_map(|s| sheet.library.get(&s.key))
                .map(|l| l.pins.len())
                .sum::<usize>();
            for (count, most, what) in [
                (items, MOST_ITEMS, "symbols, wires and labels"),
                (pins, MOST_PINS, "pins"),
            ] {
                if count > most {
                    let message = format!("it has more than {most} {what}");
                    return Err(file_error(path, KicadError::at(0, message)));
                }
            }
            let own_path = match parent {
                None => format!("/{}", sheet.uuid),
                Some(_) => above,
            };
            for (k, inner) in sheet.sheets.iter().enumerate() {
                let folder = file.parent().unwrap_or(Path::new(""));
                let Some(inner_file) = beside(folder, &inner.file) else {
                    let message = format!(
                        "the sheet `{}` names no file on this computer: `{}`",
                        inner.name, inner.file
                    );
                    return Err(file_error(&file, KicadError::at(inner.line, message)));
                };
                let inner_path = format!("{own_path}/{}", inner.uuid);
                todo.push_back((inner_file, Some((me, k)), inner_path));
            }
            design.instances.push(Instance {
                file: known,
                path: own_path,
                parent,
            });
        }
        design.refuse_buses()?;
        Ok(design)
    }

    /// Buses are not read: the wires of one would be missing without a word.
    fn refuse_buses(&self) -> Result<(), KicadError> {
        for (path, sheet) in &self.files {
            let label = sheet
                .labels
                .iter()
                .find(|l| is_bus_name(&l.name))
                .map(|l| (l.line, l.name.as_str()));
            let pin = sheet.sheets.iter().find_map(|s| {
                let (name, _) = s.pins.iter().find(|(n, _)| is_bus_name(n))?;
                Some((s.line, name.as_str()))
            });
            if let Some((line, name)) = label.or(pin) {
                return Err(file_error(
                    path,
                    KicadError::at(
                        line,
                        format!("it has the bus `{name}`, and SimF does not read buses yet"),
                    ),
                ));
            }
            if !sheet.buses.is_empty() {
                return Err(file_error(
                    path,
                    KicadError::at(0, "it has a bus, and SimF does not read buses yet"),
                ));
            }
        }
        Ok(())
    }

    /// Whether a sheet and those it is in are fitted, and are in the simulation.
    pub fn counts(&self, mut instance: usize) -> (bool, bool) {
        let (mut fitted, mut in_simulation) = (true, true);
        while let Some((parent, k)) = self.instances[instance].parent {
            let sheet = &self.sheet(parent).sheets[k];
            fitted &= sheet.fitted;
            in_simulation &= sheet.in_simulation;
            instance = parent;
        }
        (fitted, in_simulation)
    }

    pub fn sheet(&self, instance: usize) -> &Sheet {
        &self.files[self.instances[instance].file].1
    }

    /// The reference and the unit of a symbol in one use of its sheet.
    pub fn reference(&self, instance: usize, symbol: usize) -> (&str, i64) {
        let s = &self.sheet(instance).symbols[symbol];
        let path = &self.instances[instance].path;
        s.instances
            .iter()
            .find(|(p, _, _)| p == path)
            .map_or((s.field("Reference"), s.unit), |(_, r, u)| (r, *u))
    }

    /// The pins of a symbol in one use of its sheet, with where they are.
    pub fn pins_of(&self, instance: usize, symbol: usize) -> Vec<(&LibPin, At)> {
        let sheet = self.sheet(instance);
        let s = &sheet.symbols[symbol];
        let (_, unit) = self.reference(instance, symbol);
        sheet.library.get(&s.key).map_or(Vec::new(), |lib| {
            lib.pins
                .iter()
                .filter(|p| (p.unit == 0 || p.unit == unit) && (p.style == 0 || p.style == s.style))
                .map(|p| (p, s.place(p.at)))
                .collect()
        })
    }

    /// What is connected to what.
    pub fn nets(&self) -> Nets {
        let mut join = Join::default();
        let mut names: Vec<(NetName, usize)> = Vec::new();
        let mut pins = Vec::new();
        let mut marks = Vec::new();
        for (i, instance) in self.instances.iter().enumerate() {
            let sheet = self.sheet(i);
            for &(a, b) in &sheet.wires {
                let (a, b) = (join.point(i, a), join.point(i, b));
                join.unite(a, b);
            }
            let through = |join: &mut Join, at: At| {
                let node = join.point(i, at);
                for &(a, b) in sheet.wires.iter().filter(|&&(a, b)| on(at, a, b)) {
                    let wire = join.point(i, a);
                    debug_assert_eq!(join.find(wire), {
                        let b = join.point(i, b);
                        join.find(b)
                    });
                    join.unite(node, wire);
                }
                node
            };
            for &at in &sheet.junctions {
                through(&mut join, at);
            }
            for label in &sheet.labels {
                let node = through(&mut join, label.at);
                marks.push(Mark {
                    instance: i,
                    at: label.at,
                    net: node,
                });
                names.push((NetName::Local(i, plain_name(&label.name)), node));
                if label.kind == LabelKind::Global {
                    names.push((NetName::Global(plain_name(&label.name)), node));
                }
            }
            for (k, symbol) in sheet.symbols.iter().enumerate() {
                let power = sheet.library.get(&symbol.key).filter(|l| l.power);
                for (pin, at) in self.pins_of(i, k) {
                    let node = join.point(i, at);
                    pins.push(PlacedPin {
                        instance: i,
                        symbol: k,
                        name: pin.name.clone(),
                        number: pin.number.clone(),
                        at,
                        net: node,
                    });
                    // A hidden supply pin of any symbol joins the net of its name.
                    let name = match power {
                        _ if !pin.power_in => continue,
                        Some(_) => symbol.field("Value"),
                        None if pin.hidden => &pin.name,
                        None => continue,
                    };
                    let name = plain_name(name);
                    if power.is_some() {
                        marks.push(Mark {
                            instance: i,
                            at,
                            net: node,
                        });
                    }
                    names.push((NetName::Local(i, name.clone()), node));
                    let name = if power.is_some_and(|p| p.local_power) {
                        NetName::LocalPower(i, name)
                    } else {
                        NetName::Power(name)
                    };
                    names.push((name, node));
                }
            }
            if let Some((parent, k)) = instance.parent {
                for (name, at) in &self.sheet(parent).sheets[k].pins {
                    let node = join.point(parent, *at);
                    marks.push(Mark {
                        instance: parent,
                        at: *at,
                        net: node,
                    });
                    names.push((NetName::Local(i, plain_name(name)), node));
                }
            }
        }
        // A power symbol and a global label of one name are one net.
        let mut first: BTreeMap<(Option<usize>, &str), usize> = BTreeMap::new();
        for (name, node) in &names {
            let sheet = match name {
                NetName::Local(i, _) | NetName::LocalPower(i, _) => Some(*i),
                _ => None,
            };
            let known = *first.entry((sheet, name.text())).or_insert(*node);
            join.unite(known, *node);
        }

        let mut numbers: HashMap<usize, usize> = HashMap::new();
        let mut nets: Vec<Net> = Vec::new();
        let mut number = |join: &mut Join, nets: &mut Vec<Net>, node: usize| {
            *numbers.entry(join.find(node)).or_insert_with(|| {
                nets.push(Net::default());
                nets.len() - 1
            })
        };
        for pin in &mut pins {
            pin.net = number(&mut join, &mut nets, pin.net);
        }
        for mark in &mut marks {
            mark.net = number(&mut join, &mut nets, mark.net);
        }
        for i in 0..self.instances.len() {
            for (w, &(a, _)) in self.sheet(i).wires.iter().enumerate() {
                let node = join.point(i, a);
                let net = number(&mut join, &mut nets, node);
                nets[net].wires.push((i, w));
            }
        }
        for (name, node) in names {
            let net = number(&mut join, &mut nets, node);
            nets[net].names.push(name);
        }
        for net in &mut nets {
            net.names.sort();
            net.names.dedup();
        }
        Nets { nets, pins, marks }
    }
}

/// Whether a label names several wires: `D[0..7]`, `USB{DP DM}`. (`~{RESET}` is one, overlined.)
fn is_bus_name(name: &str) -> bool {
    let range = name
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .and_then(|(inside, _)| inside.split_once(".."))
        .is_some_and(|(a, b)| a.trim().parse::<u32>().is_ok() && b.trim().parse::<u32>().is_ok());
    let plain = plain_name(name).replace("{brace}", "");
    let group = plain
        .match_indices('{')
        .any(|(k, _)| !matches!(plain[..k].chars().last(), Some('~' | '^' | '_' | '$')));
    range || group
}

/// A name as people write it: KiCad's files have `VPP{slash}MCLR` for `VPP/MCLR`.
///
/// `{brace}` stays, so that a brace of a name is not taken for a bus's.
pub(crate) fn plain_name(name: &str) -> String {
    let mut plain = name.to_string();
    for (word, character) in [
        ("{slash}", "/"),
        ("{backslash}", "\\"),
        ("{lt}", "<"),
        ("{gt}", ">"),
        ("{colon}", ":"),
        ("{dblquote}", "\""),
        ("{space}", " "),
        ("{bar}", "|"),
        ("{tab}", " "),
        ("{return}", " "),
    ] {
        if plain.contains('{') {
            plain = plain.replace(word, character);
        }
    }
    plain
}

/// Whether `p` is on the wire from `a` to `b`, its ends included.
pub(crate) fn on(p: At, a: At, b: At) -> bool {
    let cross = i128::from(b.x - a.x) * i128::from(p.y - a.y)
        - i128::from(b.y - a.y) * i128::from(p.x - a.x);
    cross == 0
        && p.x >= a.x.min(b.x)
        && p.x <= a.x.max(b.x)
        && p.y >= a.y.min(b.y)
        && p.y <= a.y.max(b.y)
}

/// Points joined into nets.
#[derive(Default)]
struct Join {
    points: HashMap<(usize, At), usize>,
    up: Vec<usize>,
}

impl Join {
    fn point(&mut self, instance: usize, at: At) -> usize {
        *self.points.entry((instance, at)).or_insert_with(|| {
            self.up.push(self.up.len());
            self.up.len() - 1
        })
    }

    fn find(&mut self, mut k: usize) -> usize {
        while self.up[k] != k {
            self.up[k] = self.up[self.up[k]];
            k = self.up[k];
        }
        k
    }

    fn unite(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.up[a.max(b)] = a.min(b);
    }
}
