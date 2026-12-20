//! Probes: what one reads (a net's voltage, a pin's current) and where it is drawn.
//!
//! A probe is not in the netlist: it reads the results of a run. The signal it reads is
//! named here, once, so that the window's probes, its quick plots and its hover texts
//! agree.

use crate::connect::Connectivity;
use crate::document::{Element, Part, PartKind, Probe, ProbeKind, Schematic};
use crate::edit::{Area, float, part_area};
use crate::geometry::{Point, Rotation, strictly_inside};
use crate::symbol::{Catalog, SymbolPin};

/// How far a probe's tag stands from its tip, in grid units.
pub const PROBE_STEM: f32 = 1.0;

/// How tall a probe's tag is, in grid units.
pub const PROBE_TAG_HEIGHT: f32 = 1.0;

/// How wide a probe's tag is taken to be when it is clicked or boxed, in grid units
/// (it is drawn as wide as its text).
pub const PROBE_TAG_WIDTH: f32 = 3.0;

/// What a probe, or a click on a net or a pin, reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// A signal every run records: `V(out)`, `I(R1)`, `Ic(Q1)`.
    Signal(String),
    /// The ground net: 0 V, in every run.
    Ground,
    /// A component's or subcircuit's pin: its current is recorded only when it is asked
    /// for (`instance.pin`, for `ParseOptions::pin_currents`), as `signal`.
    Ammeter {
        /// The request, such as `X1.a`.
        request: String,
        /// The signal it gives, such as `I(X1:a)`.
        signal: String,
    },
    /// Nothing; why.
    Nothing(String),
}

impl Reading {
    /// The signal it reads, if any (`V(0)` for ground).
    pub fn signal(&self) -> Option<&str> {
        match self {
            Reading::Signal(s) | Reading::Ammeter { signal: s, .. } => Some(s),
            Reading::Ground => Some("V(0)"),
            Reading::Nothing(_) => None,
        }
    }
}

/// The current a probe (or a click) on pin `pin` (its index in the part's symbol) of
/// `part` reads.
///
/// - A two-pin element: its current, `I(R1)`, which flows into its first pin and out of
///   its second (the same signal for both pins).
/// - A transistor: the current into the pin, `Ic(Q1)`, `Ib(Q1)`, `Ie(Q1)`;
///   `Id(M1)`, `Ig(M1)`, `Is(M1)`, `Ib(M1)`.
/// - A four-pin controlled source or switch: its output current `I(E1)` at `p` and `n`;
///   its control pins draw none.
/// - A component: its pin's ammeter, `I(X1:a)`.
///
/// The signals name the part by its [netlist name](Part::netlist_name): `I(XLED1:a)` for
/// `LED1`.
pub fn pin_reading(part: &Part, pin: usize, pin_name: &str) -> Reading {
    // Signals name the part as the netlist does (`I(XLED1:a)`); messages as the window.
    let name = &part.name;
    let netlist = part.netlist_name();
    match &part.kind {
        PartKind::Component(_) => Reading::Ammeter {
            request: format!("{netlist}.{pin_name}"),
            signal: format!("I({netlist}:{pin_name})"),
        },
        PartKind::Element(Element::Bjt) => match ["Ic", "Ib", "Ie"].get(pin) {
            Some(i) => Reading::Signal(format!("{i}({netlist})")),
            None => Reading::Nothing(format!("`{name}` has no pin {}", pin + 1)),
        },
        PartKind::Element(Element::Mosfet) => match ["Id", "Ig", "Is", "Ib"].get(pin) {
            Some(i) => Reading::Signal(format!("{i}({netlist})")),
            None => Reading::Nothing(format!("`{name}` has no pin {}", pin + 1)),
        },
        PartKind::Element(e) if e.pins().len() == 4 && pin >= 2 => Reading::Nothing(format!(
            "`{name}`'s pin {pin_name} senses a voltage: no current flows into it"
        )),
        PartKind::Element(_) => Reading::Signal(format!("I({netlist})")),
    }
}

/// Whether a positive [`pin_reading`] of pin `pin` of `part` flows into the part
/// there. It does everywhere but at the second pin of an element whose current is
/// one signal through two pins (`I(R1)` leaves a resistor at its second pin).
pub fn flows_in(part: &Part, pin: usize) -> bool {
    match &part.kind {
        PartKind::Element(Element::Bjt | Element::Mosfet) | PartKind::Component(_) => true,
        PartKind::Element(_) => pin != 1,
    }
}

/// The names of the nets at the grid point `at`: of the wires that end there or pass
/// through it, the pins there, and the labels and grounds there. Sorted, each once.
/// Nets with no pin have no name and are left out.
pub fn nets_at(
    schematic: &Schematic,
    catalog: &Catalog,
    connectivity: &Connectivity,
    at: Point,
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for w in &schematic.wires {
        if (w.from == at || w.to == at || strictly_inside(at, w.from, w.to))
            && let Some(net) = connectivity.wire_net(w.id)
        {
            names.push(net.name.clone());
        }
    }
    for part in &schematic.parts {
        let Ok(pins) = catalog.pins(part) else {
            continue;
        };
        for (k, pin) in pins.iter().enumerate() {
            if pin.at == at
                && let Some(net) = connectivity.pin_net((part.id, k))
            {
                names.push(net.name.clone());
            }
        }
    }
    for l in schematic.labels.iter().filter(|l| l.at == at) {
        if let Some(net) = connectivity
            .nets
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(&l.name))
        {
            names.push(net.name.clone());
        }
    }
    if schematic.grounds.iter().any(|g| g.at == at) {
        names.push("0".into());
    }
    names.sort();
    names.dedup();
    names
}

/// What `probe` reads in `schematic`. `connectivity` is the schematic's nets, `None`
/// when its netlist cannot be written (it has mistakes).
pub fn probe_reading(
    schematic: &Schematic,
    catalog: &Catalog,
    connectivity: Option<&Connectivity>,
    probe: &Probe,
) -> Reading {
    match &probe.kind {
        ProbeKind::Voltage { at, .. } => {
            let Some(connectivity) = connectivity else {
                return Reading::Nothing("The schematic has mistakes: fix them first".into());
            };
            let names = nets_at(schematic, catalog, connectivity, *at);
            match names.as_slice() {
                [] => Reading::Nothing("This probe is on no wire or pin of a part".into()),
                [net] if net == "0" => Reading::Ground,
                [net] => Reading::Signal(format!("V({net})")),
                _ => Reading::Nothing(format!(
                    "This probe is where nets {} cross without a junction: move it onto one",
                    names.join(" and ")
                )),
            }
        }
        ProbeKind::Current { part, pin } => {
            let Some(part) = schematic.part(*part) else {
                return Reading::Nothing("Its part is gone".into());
            };
            let pins = match catalog.pins(part) {
                Ok(pins) => pins,
                Err(e) => return Reading::Nothing(e),
            };
            match pin_index(&pins, pin) {
                Some(k) => pin_reading(part, k, &pins[k].name),
                None => Reading::Nothing(format!("`{}` has no pin `{pin}`", part.name)),
            }
        }
    }
}

/// The index of the pin named `name` (in any case) among `pins`.
fn pin_index(pins: &[SymbolPin], name: &str) -> Option<usize> {
    pins.iter().position(|p| p.name.eq_ignore_ascii_case(name))
}

/// Where a probe is drawn, in grid units of the sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbePlace {
    /// Its tip: the voltage probe's point, the current probe's pin end.
    pub tip: [f32; 2],
    /// The way from the tip to its tag (one of the four directions, length 1).
    pub out: [f32; 2],
    /// For a current probe, the way a positive reading flows at the tip (along the
    /// pin, length 1).
    pub arrow: Option<[f32; 2]>,
}

impl ProbePlace {
    /// Where the stem ends and the tag starts.
    pub fn anchor(&self) -> [f32; 2] {
        [
            self.tip[0] + PROBE_STEM * self.out[0],
            self.tip[1] + PROBE_STEM * self.out[1],
        ]
    }

    /// The tag's box, `width` grid units wide, against the stem's end: above it, below
    /// it (centred), or beside it (centred), by the stem's way. Its two corners, lowest
    /// first.
    pub fn tag_box(&self, width: f32) -> ([f32; 2], [f32; 2]) {
        let [x, y] = self.anchor();
        let (h, w) = (PROBE_TAG_HEIGHT, width);
        let (low, high) = match self.out {
            [0.0, dy] if dy < 0.0 => ([x - w / 2.0, y - h], [x + w / 2.0, y]),
            [0.0, _] => ([x - w / 2.0, y], [x + w / 2.0, y + h]),
            [dx, _] if dx > 0.0 => ([x, y - h / 2.0], [x + w, y + h / 2.0]),
            _ => ([x - w, y - h / 2.0], [x, y + h / 2.0]),
        };
        (low, high)
    }

    /// The box clicks and boxes take it by: its tag at [`PROBE_TAG_WIDTH`], and its tip.
    pub(crate) fn area(&self) -> Area {
        let (low, high) = self.tag_box(PROBE_TAG_WIDTH);
        Area::new(
            [low[0].min(self.tip[0]), low[1].min(self.tip[1])],
            [high[0].max(self.tip[0]), high[1].max(self.tip[1])],
        )
    }
}

/// The way a tag turned by `rotation` points: up as drawn, turned clockwise as the
/// sheet shows it (right is +x, down is +y).
fn out_of(rotation: Rotation) -> [f32; 2] {
    match rotation {
        Rotation::R0 => [0.0, -1.0],
        Rotation::R90 => [1.0, 0.0],
        Rotation::R180 => [0.0, 1.0],
        Rotation::R270 => [-1.0, 0.0],
    }
}

/// The way into `part`'s body from its pin end `pin`: along the axis on which the pin
/// lies outside the body; for a pin on or inside the body's edge, towards it from the
/// nearest edge.
fn inward(catalog: &Catalog, part: &Part, pin: Point) -> [f32; 2] {
    let body = part_area(catalog, part);
    let [x, y] = float(pin);
    let below = [body.low[0] - x, body.low[1] - y];
    let above = [x - body.high[0], y - body.high[1]];
    // How far outside the body the pin is on each side, and the way in from there.
    let outside = [
        (below[0], [1.0, 0.0]),
        (above[0], [-1.0, 0.0]),
        (below[1], [0.0, 1.0]),
        (above[1], [0.0, -1.0]),
    ];
    // Outside, the side it is furthest out on; inside (every distance negative), the
    // nearest edge.
    outside
        .iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .expect("four sides")
        .1
}

/// Where `probe` is drawn, or `None` for a current probe whose part or pin is gone (it
/// is then drawn at its part, if any: see [`probe_fallback`]).
pub fn probe_place(schematic: &Schematic, catalog: &Catalog, probe: &Probe) -> Option<ProbePlace> {
    match &probe.kind {
        ProbeKind::Voltage { at, rotation } => Some(ProbePlace {
            tip: float(*at),
            out: out_of(*rotation),
            arrow: None,
        }),
        ProbeKind::Current { part, pin } => {
            let part = schematic.part(*part)?;
            let pins = catalog.pins(part).ok()?;
            let k = pin_index(&pins, pin)?;
            let at = pins[k].at;
            let d = inward(catalog, part, at);
            let sign = if flows_in(part, k) { 1.0 } else { -1.0 };
            // The tag stands off the pin's side: above a pin across, left of one
            // upright.
            let out = if d[1] == 0.0 {
                [0.0, -1.0]
            } else {
                [-1.0, 0.0]
            };
            Some(ProbePlace {
                tip: float(at),
                out,
                arrow: Some([d[0] * sign, d[1] * sign]),
            })
        }
    }
}

/// Where a current probe whose pin is gone is drawn: at its part's position, with no
/// arrow. `None` when its part is gone too (a schematic never keeps such a probe).
pub fn probe_fallback(schematic: &Schematic, probe: &Probe) -> Option<ProbePlace> {
    match &probe.kind {
        ProbeKind::Voltage { .. } => None,
        ProbeKind::Current { part, .. } => {
            let part = schematic.part(*part)?;
            Some(ProbePlace {
                tip: float(part.at),
                out: [0.0, -1.0],
                arrow: None,
            })
        }
    }
}

/// [`probe_place`], or its [`probe_fallback`].
pub(crate) fn drawn_place(
    schematic: &Schematic,
    catalog: &Catalog,
    probe: &Probe,
) -> Option<ProbePlace> {
    probe_place(schematic, catalog, probe).or_else(|| probe_fallback(schematic, probe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Point;

    fn part(kind: PartKind, name: &str) -> Part {
        Part::new(name, kind, Point::new(0, 0))
    }

    #[test]
    fn a_pin_reads_the_current_into_it() {
        let q = part(PartKind::Element(Element::Bjt), "Q1");
        let signal = |s: &str| Reading::Signal(s.to_string());
        for (k, want) in ["Ic(Q1)", "Ib(Q1)", "Ie(Q1)"].into_iter().enumerate() {
            assert_eq!(pin_reading(&q, k, "x"), signal(want));
            assert!(flows_in(&q, k));
        }
        assert!(matches!(pin_reading(&q, 3, "x"), Reading::Nothing(_)));
        let m = part(PartKind::Element(Element::Mosfet), "M1");
        for (k, want) in ["Id(M1)", "Ig(M1)", "Is(M1)", "Ib(M1)"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(pin_reading(&m, k, "x"), signal(want));
            assert!(flows_in(&m, k));
        }
        let e = part(PartKind::Element(Element::Vcvs), "E1");
        assert_eq!(pin_reading(&e, 0, "p"), signal("I(E1)"));
        assert_eq!(pin_reading(&e, 1, "n"), signal("I(E1)"));
        assert!((flows_in(&e, 0), flows_in(&e, 1)) == (true, false));
        assert!(matches!(pin_reading(&e, 2, "cp"), Reading::Nothing(_)));
        assert!(matches!(pin_reading(&e, 3, "cn"), Reading::Nothing(_)));
        let r = part(PartKind::Element(Element::Resistor), "R1");
        assert_eq!(pin_reading(&r, 0, "1"), signal("I(R1)"));
        assert_eq!(pin_reading(&r, 1, "2"), signal("I(R1)"));
        assert!((flows_in(&r, 0), flows_in(&r, 1)) == (true, false));
        let x = part(PartKind::Component("pot".into()), "X1");
        assert_eq!(
            pin_reading(&x, 0, "a"),
            Reading::Ammeter {
                request: "X1.a".into(),
                signal: "I(X1:a)".into()
            }
        );
        assert!(flows_in(&x, 1));
    }

    #[test]
    fn signals_of_readings() {
        assert_eq!(Reading::Signal("V(a)".into()).signal(), Some("V(a)"));
        assert_eq!(Reading::Ground.signal(), Some("V(0)"));
        assert_eq!(Reading::Nothing("no".into()).signal(), None);
        let ammeter = Reading::Ammeter {
            request: "X1.a".into(),
            signal: "I(X1:a)".into(),
        };
        assert_eq!(ammeter.signal(), Some("I(X1:a)"));
    }

    #[test]
    fn tags_stand_off_their_tip_by_rotation() {
        let place = |rotation| ProbePlace {
            tip: [10.0, 10.0],
            out: out_of(rotation),
            arrow: None,
        };
        let up = place(Rotation::R0);
        assert_eq!(up.anchor(), [10.0, 9.0]);
        assert_eq!(up.tag_box(2.0), ([9.0, 8.0], [11.0, 9.0]));
        let right = place(Rotation::R90);
        assert_eq!(right.anchor(), [11.0, 10.0]);
        assert_eq!(right.tag_box(2.0), ([11.0, 9.5], [13.0, 10.5]));
        let down = place(Rotation::R180);
        assert_eq!(down.tag_box(2.0), ([9.0, 11.0], [11.0, 12.0]));
        let left = place(Rotation::R270);
        assert_eq!(left.tag_box(2.0), ([7.0, 9.5], [9.0, 10.5]));
        // The box clicks take: the tag at its nominal width, and the tip.
        let area = up.area();
        assert_eq!((area.low, area.high), ([8.5, 8.0], [11.5, 10.0]));
    }
}
