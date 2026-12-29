//! The lit shapes of the parts on the sheet (`[lights]`, a display's segments) during a
//! live run: each reads the currents of its own diodes from the run's points, and shines
//! as an LED does, by their average.

use std::collections::HashMap;

use simf_schematic::{ItemId, PartKind, Schematic};

use super::live_mode::{full_current, glow_color, series};
use super::values::Points;
use crate::run::Glow;

/// A lit shape during a live run.
#[derive(Debug)]
pub(super) struct LiveLight {
    part: ItemId,
    name: String,
    /// The signals of its diodes, each with its current so far: a component may have
    /// one or another of them, by its parameters.
    diodes: Vec<(String, Glow)>,
    full: f64,
    color: [u8; 3],
    /// The colour of each diode, when they have their own.
    colors: Vec<[u8; 3]>,
}

impl LiveLight {
    /// The signals it reads.
    pub(super) fn signals(&self) -> Vec<String> {
        self.diodes.iter().map(|d| d.0.clone()).collect()
    }

    /// Takes a live run's new points.
    pub(super) fn push(&mut self, points: &impl Points) {
        for (signal, glow) in &mut self.diodes {
            if let Some((t, i)) = series(points, signal) {
                for (&t, &i) in t.iter().zip(&*i) {
                    glow.push(t, i);
                }
            }
        }
    }

    /// How brightly it is lit, from 0 to 1.
    fn brightness(&self) -> f64 {
        let lit: f64 = self
            .diodes
            .iter()
            .map(|(_, glow)| glow.brightness(self.full))
            .sum();
        lit.min(1.0)
    }

    /// Its colour: the mix of what its diodes shine, for diodes of several colours.
    fn color(&self) -> [u8; 3] {
        let mut mix = [0.0; 3];
        for ((_, glow), color) in self.diodes.iter().zip(&self.colors) {
            for (sum, &part) in mix.iter_mut().zip(color) {
                *sum += glow.brightness(self.full) * f64::from(part);
            }
        }
        // As strong as it can be, and as an eye sees it: `brightness` says how bright it is.
        let most = mix.iter().copied().fold(0.0, f64::max);
        match most > 0.0 {
            true => mix.map(|part| (255.0 * (part / most).powf(1.0 / 2.2)).round() as u8),
            false => self.color,
        }
    }
}

/// The lit shapes of the parts of `schematic`, ready for a live run.
pub(super) fn live_lights(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
) -> Vec<LiveLight> {
    let mut lights = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        let Some(table) = &def.lights else {
            continue;
        };
        for light in &table.shapes {
            let diode = |d: &String| (format!("I({}:{d})", part.netlist_name()), Glow::new());
            lights.push(LiveLight {
                part: part.id,
                name: light.name.clone(),
                diodes: light.diodes.iter().map(diode).collect(),
                full: full_current(&table.full, &part.parameters, &def),
                color: glow_color(&table.color, &part.parameters, &def),
                colors: light.colors.clone(),
            });
        }
    }
    lights
}

impl super::SimfApp {
    /// How brightly the shape `light` of the part named `part` (as the window shows it)
    /// is lit in the live run (0 to 1), and its colour; `None` when there is no such
    /// shape in a live run (for scripts and tests).
    pub fn live_light(&self, part: &str, light: &str) -> Option<(f64, [u8; 3])> {
        let id = self.document.schematic().part_named(part)?.id;
        let live = self.live.as_ref()?;
        live.lights
            .iter()
            .find(|l| l.part == id && l.name.eq_ignore_ascii_case(light))
            .map(|l| (l.brightness(), l.color()))
    }
}

/// The shapes lit now, by part and name: how brightly, and in which colour.
pub(super) fn lit(lights: &[LiveLight]) -> HashMap<(ItemId, String), (f32, [u8; 3])> {
    lights
        .iter()
        .map(|l| (l, l.brightness() as f32))
        .filter(|(_, brightness)| *brightness > 0.0)
        .map(|(l, brightness)| ((l.part, l.name.clone()), (brightness, l.color())))
        .collect()
}
