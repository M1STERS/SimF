//! The lamps of the parts on the sheet (`[[lamp]]`) during a live run: each reads the
//! voltage between two of its part's pins from the run's points, and is lit in its
//! colour while that is above its level, or shows the colour its SK68XX data sets.

use std::borrow::Cow;
use std::collections::HashMap;

use simf_components::LampShows;
use simf_schematic::{Connectivity, ItemId, PartKind, Schematic};

use super::values::Points;
use crate::run::lamp::Sk68;

/// A lamp during a live run.
#[derive(Debug)]
pub(super) struct LiveLamp {
    part: ItemId,
    name: String,
    /// The nets of its two pins, `None` for ground.
    between: [Option<String>; 2],
    above: f64,
    shows: Shown,
}

#[derive(Debug)]
enum Shown {
    /// Its colour, and whether it is lit now.
    Level([u8; 3], bool),
    Sk68(Sk68),
}

impl LiveLamp {
    /// The signals it reads.
    pub(super) fn signals(&self) -> Vec<String> {
        let nets = self.between.iter().flatten();
        nets.map(|net| format!("V({net})")).collect()
    }

    /// Takes a live run's new points. A net the points lack reads 0 V.
    pub(super) fn push(&mut self, points: &impl Points) {
        let Some(times) = points.times() else {
            return;
        };
        let find = |net: &Option<String>| points.values_of(&format!("V({})", net.as_ref()?));
        let (plus, minus) = (find(&self.between[0]), find(&self.between[1]));
        let at = |s: &Option<Cow<'_, [f64]>>, k: usize| {
            s.as_ref().and_then(|s| s.get(k)).copied().unwrap_or(0.0)
        };
        for (k, &t) in times.iter().enumerate() {
            let v = at(&plus, k) - at(&minus, k);
            match &mut self.shows {
                Shown::Level(_, lit) => *lit = v > self.above,
                Shown::Sk68(decoder) => decoder.push(t, v),
            }
        }
    }

    /// Its colour now, `None` while it is dark.
    fn color(&self) -> Option<[u8; 3]> {
        match &self.shows {
            Shown::Level(color, lit) => lit.then_some(*color),
            Shown::Sk68(decoder) => decoder.color().and_then(shown),
        }
    }
}

/// How an SK68XX's colour is drawn: its hue at full brightness, as the eye sees even a
/// dim LED lit (firmware often sets 10 of 255, which drawn as it is would look dark);
/// `None` for black, which is dark.
fn shown(color: [u8; 3]) -> Option<[u8; 3]> {
    let top = u16::from(*color.iter().max().expect("three"));
    (top > 0).then(|| color.map(|c| (u16::from(c) * 255 / top) as u8))
}

/// The lamps of the parts of `schematic`, ready for a live run whose nets are
/// `connectivity`.
pub(super) fn live_lamps(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
    connectivity: &Connectivity,
) -> Vec<LiveLamp> {
    let mut lamps = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let (Ok(def), Ok(pins)) = (catalog.component(name), catalog.pins(part)) else {
            continue;
        };
        for lamp in &def.lamps {
            let net = |pin: &str| -> Option<String> {
                let k = pins.iter().position(|p| p.name.eq_ignore_ascii_case(pin))?;
                let net = connectivity.pin_net((part.id, k))?;
                (net.name != "0").then(|| net.name.clone())
            };
            lamps.push(LiveLamp {
                part: part.id,
                name: lamp.name.clone(),
                between: [net(&lamp.between[0]), net(&lamp.between[1])],
                above: lamp.above,
                shows: match lamp.shows {
                    LampShows::Level(color) => Shown::Level(color, false),
                    LampShows::Sk68xx => Shown::Sk68(Sk68::new(lamp.above)),
                },
            });
        }
    }
    lamps
}

impl super::SimfApp {
    /// The colour lamp `lamp` of the part named `part` (as the window shows it) is lit
    /// in during the live run, `None` while it is dark or when there is no such lamp
    /// in a live run (for scripts and tests).
    pub fn live_lamp(&self, part: &str, lamp: &str) -> Option<[u8; 3]> {
        let id = self.document.schematic().part_named(part)?.id;
        let live = self.live.as_ref()?;
        live.lamps
            .iter()
            .find(|l| l.part == id && l.name.eq_ignore_ascii_case(lamp))?
            .color()
    }
}

/// The lamps lit now, by part and lamp name, with their colours.
pub(super) fn lit(lamps: &[LiveLamp]) -> HashMap<(ItemId, String), [u8; 3]> {
    lamps
        .iter()
        .filter_map(|l| Some(((l.part, l.name.clone()), l.color()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use simf_core::{AnalysisKind, Dataset, Signal, SignalKind};

    fn signal(name: String, kind: SignalKind, values: &[f64]) -> Signal {
        let mut s = Signal::new(name, kind);
        s.values = values.to_vec();
        s
    }

    fn points(times: &[f64], nets: &[(&str, &[f64])]) -> Dataset {
        Dataset {
            analysis: AnalysisKind::Transient,
            axis: Some(signal("time".into(), SignalKind::Time, times)),
            signals: nets
                .iter()
                .map(|(net, values)| signal(format!("V({net})"), SignalKind::Voltage, values))
                .collect(),
            events: Vec::new(),
        }
    }

    fn lamp(between: [Option<&str>; 2], shows: Shown) -> LiveLamp {
        LiveLamp {
            part: ItemId(1),
            name: "power".into(),
            between: between.map(|n| n.map(String::from)),
            above: 1.65,
            shows,
        }
    }

    #[test]
    fn a_level_lamp_is_lit_while_its_pins_differ_by_more_than_its_level() {
        let mut l = lamp([Some("a"), Some("b")], Shown::Level([1, 2, 3], false));
        l.push(&points(
            &[0.0, 1.0],
            &[("a", &[5.0, 5.0]), ("b", &[0.0, 0.0])],
        ));
        assert_eq!(l.color(), Some([1, 2, 3]));
        // The last point decides: 5 − 4 = 1 V is below 1.65 V.
        l.push(&points(
            &[2.0, 3.0],
            &[("a", &[5.0, 5.0]), ("b", &[0.0, 4.0])],
        ));
        assert_eq!(l.color(), None);
        // Ground reads 0 V; so does a net the points lack.
        let mut g = lamp([Some("a"), None], Shown::Level([9, 9, 9], false));
        g.push(&points(&[0.0], &[("A", &[2.0])]));
        assert_eq!(g.color(), Some([9, 9, 9]));
        let mut m = lamp([Some("gone"), None], Shown::Level([9, 9, 9], false));
        m.push(&points(&[0.0], &[("a", &[2.0])]));
        assert_eq!(m.color(), None);
    }

    #[test]
    fn an_sk68_colour_is_drawn_at_full_brightness_and_black_is_dark() {
        assert_eq!(shown([0, 10, 5]), Some([0, 255, 127]));
        assert_eq!(shown([255, 255, 255]), Some([255, 255, 255]));
        assert_eq!(shown([0, 0, 0]), None);
    }
}
