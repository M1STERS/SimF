//! The parts that sound during a live run (`[sound]`, a buzzer): each reads its frequency from
//! the run's points, and the sheet writes it. Nothing is heard.

use std::collections::HashMap;

use simf_schematic::{ItemId, PartKind, Schematic};

use super::live_mode::series;
use super::values::Points;

/// A part that can sound, during a live run.
#[derive(Debug)]
pub(super) struct LiveSound {
    part: ItemId,
    /// The signal whose volts are its hertz.
    signal: String,
    hertz: f64,
}

impl LiveSound {
    /// The signals it reads.
    pub(super) fn signals(&self) -> Vec<String> {
        vec![self.signal.clone()]
    }

    /// Takes a live run's new points.
    pub(super) fn push(&mut self, points: &impl Points) {
        if let Some(last) = series(points, &self.signal).and_then(|(_, v)| v.last().copied()) {
            self.hertz = last;
        }
    }
}

/// The parts of `schematic` that can sound, ready for a live run.
pub(super) fn live_sounds(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
) -> Vec<LiveSound> {
    let sound = |part: &simf_schematic::Part| {
        let PartKind::Component(name) = &part.kind else {
            return None;
        };
        let def = catalog.component(name).ok()?;
        Some(LiveSound {
            part: part.id,
            signal: format!(
                "V({}:{})",
                part.netlist_name(),
                def.sound.as_ref()?.frequency
            ),
            hertz: 0.0,
        })
    };
    schematic.parts.iter().filter_map(sound).collect()
}

impl super::SimfApp {
    /// The frequency (Hz) at which the part named `part` (as the window shows it) sounds in the
    /// live run, 0 when it is silent; `None` when it cannot sound or there is no live run (for
    /// scripts and tests).
    pub fn live_sound(&self, part: &str) -> Option<f64> {
        let id = self.document.schematic().part_named(part)?.id;
        let sounds = &self.live.as_ref()?.sounds;
        sounds.iter().find(|s| s.part == id).map(|s| s.hertz)
    }
}

/// A frequency as it is written: `440 Hz`, `2.05 kHz`.
fn text(hertz: f64) -> String {
    match hertz < 999.5 {
        true => format!("{hertz:.0} Hz"),
        false => format!("{:.2} kHz", hertz / 1e3),
    }
}

/// What is written beside each part that sounds now.
pub(super) fn faces(sounds: &[LiveSound]) -> HashMap<ItemId, String> {
    // (Below 1 Hz there is no sound: a click now and then.)
    let heard = sounds.iter().filter(|s| s.hertz >= 1.0);
    heard.map(|s| (s.part, text(s.hertz))).collect()
}
