//! The turning parts of the symbols on the sheet (`[shaft]`, a motor's shaft or a servo's
//! arm) during a live run: each reads its speed or its angle from the run's points.

use std::collections::HashMap;

use simf_components::TurnedBy;
use simf_schematic::{ItemId, PartKind, Schematic};

use super::live_mode::series;
use super::values::Points;
use crate::canvas::ShaftFace;

/// The fastest a shaft is drawn turning, in turns a minute: faster, a screen's pictures
/// would show it standing or turning back. Its reading says the real speed.
const DRAWN_RPM: f64 = 300.0;

/// A shaft during a live run.
#[derive(Debug)]
pub(super) struct LiveShaft {
    part: ItemId,
    /// The signal that turns it, and whether that is its speed (else its angle).
    signal: String,
    by_speed: bool,
    /// The newest time and value of the signal.
    last: Option<(f64, f64)>,
    /// Where it is drawn, in degrees.
    degrees: f64,
}

impl LiveShaft {
    /// The signals it reads.
    pub(super) fn signals(&self) -> Vec<String> {
        vec![self.signal.clone()]
    }

    /// Takes a live run's new points.
    pub(super) fn push(&mut self, points: &impl Points) {
        let Some((t, values)) = series(points, &self.signal) else {
            return;
        };
        for (&t, &value) in t.iter().zip(&*values) {
            if self.by_speed {
                let drawn = |rpm: f64| rpm.clamp(-DRAWN_RPM, DRAWN_RPM);
                if let Some((t0, v0)) = self.last {
                    // A turn a minute is 6 degrees a second.
                    self.degrees += 6.0 * (t - t0) * (drawn(v0) + drawn(value)) / 2.0;
                }
                self.degrees %= 360.0;
            } else {
                self.degrees = value;
            }
            self.last = Some((t, value));
        }
    }

    /// What it says beside it, `None` before the first point.
    fn text(&self) -> Option<String> {
        let (_, value) = self.last?;
        let digits = usize::from(!self.by_speed || value.abs() < 9.95);
        let unit = if self.by_speed { " rpm" } else { "°" };
        let number = format!("{value:.digits$}");
        // Not `-0.0`.
        let number = match number.trim_start_matches('-') {
            zero if zero.chars().all(|c| c == '0' || c == '.') => zero.to_string(),
            _ => number,
        };
        Some(format!("{number}{unit}"))
    }
}

/// The shafts of the parts of `schematic`, ready for a live run.
pub(super) fn live_shafts(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
) -> Vec<LiveShaft> {
    let mut shafts = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        let Some(shaft) = &def.shaft else {
            continue;
        };
        let (TurnedBy::Speed(node) | TurnedBy::Angle(node)) = &shaft.turned;
        shafts.push(LiveShaft {
            part: part.id,
            signal: format!("V({}:{node})", part.netlist_name()),
            by_speed: matches!(shaft.turned, TurnedBy::Speed(_)),
            last: None,
            degrees: 0.0,
        });
    }
    shafts
}

impl super::SimfApp {
    /// How the shaft of the part named `part` (as the window shows it) is drawn in the live
    /// run: turned by how many degrees, and what is written beside it; `None` when it has
    /// no shaft or there is no live run (for scripts and tests).
    pub fn live_shaft(&self, part: &str) -> Option<ShaftFace> {
        let id = self.document.schematic().part_named(part)?.id;
        faces(&self.live.as_ref()?.shafts).remove(&id)
    }
}

/// How each shaft is drawn now.
pub(super) fn faces(shafts: &[LiveShaft]) -> HashMap<ItemId, ShaftFace> {
    shafts
        .iter()
        .filter_map(|s| {
            let face = ShaftFace {
                degrees: s.degrees as f32,
                text: s.text()?,
            };
            Some((s.part, face))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use simf_core::{AnalysisKind, Dataset, Signal, SignalKind};

    fn shaft(by_speed: bool) -> LiveShaft {
        LiveShaft {
            part: ItemId(1),
            signal: "V(M1:n)".into(),
            by_speed,
            last: None,
            degrees: 0.0,
        }
    }

    fn points(times: &[f64], values: &[f64]) -> Dataset {
        let signal = |name: &str, kind, values: &[f64]| {
            let mut s = Signal::new(name.to_string(), kind);
            s.values = values.to_vec();
            s
        };
        Dataset {
            analysis: AnalysisKind::Transient,
            axis: Some(signal("time", SignalKind::Time, times)),
            signals: vec![signal("V(m1:n)", SignalKind::Voltage, values)],
            events: Vec::new(),
        }
    }

    #[test]
    fn a_speed_turns_the_shaft_from_point_to_point() {
        let mut s = shaft(true);
        assert_eq!(s.text(), None);
        // From 0 to 60 rpm in 1 s: half a turn. Then a quarter of a second at 60: 90 more.
        s.push(&points(&[0.0, 1.0], &[0.0, 60.0]));
        assert!((s.degrees - 180.0).abs() < 1e-9, "{}", s.degrees);
        s.push(&points(&[1.25], &[60.0]));
        assert!((s.degrees - 270.0).abs() < 1e-9, "{}", s.degrees);
        assert_eq!(s.text().unwrap(), "60 rpm");
        // Drawn at 300 rpm at most; what it says is the speed.
        let mut fast = shaft(true);
        fast.push(&points(&[0.0, 0.05], &[-12_000.0, -12_000.0]));
        assert!((fast.degrees + 90.0).abs() < 1e-9, "{}", fast.degrees);
        assert_eq!(fast.text().unwrap(), "-12000 rpm");
        fast.push(&points(&[0.06], &[-1.25e-3]));
        assert_eq!(fast.text().unwrap(), "0.0 rpm");
    }

    #[test]
    fn an_angle_is_where_the_shaft_stands() {
        let mut s = shaft(false);
        s.push(&points(&[0.0, 1.0], &[90.0, 45.26]));
        assert!((s.degrees - 45.26).abs() < 1e-9);
        assert_eq!(s.text().unwrap(), "45.3°");
    }
}
