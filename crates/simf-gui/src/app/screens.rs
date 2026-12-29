//! The screens and the lights of the parts on the sheet (`[screen]`, a display; `[pixels]`,
//! lights of any colour) during a live run: each shows what its chip last told of.

use std::collections::HashMap;

use simf_core::{Screen, ScreenEvent};
use simf_schematic::{ItemId, PartKind, Schematic};

use super::live_mode::glow_color;
use crate::canvas::ScreenFace;

/// A screen during a live run.
#[derive(Debug)]
pub(super) struct LiveScreen {
    part: ItemId,
    /// Its chip, as the run names it.
    chip: String,
    color: [u8; 3],
    shows: Option<Screen>,
}

/// The screens of the parts of `schematic`, ready for a live run.
pub(super) fn live_screens(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
) -> Vec<LiveScreen> {
    let mut screens = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        let (chip, color) = match (&def.screen, &def.pixels) {
            (Some(place), _) => (
                &place.chip,
                glow_color(&place.color, &part.parameters, &def),
            ),
            // (Lights of any colour bring their own.)
            (None, Some(pixels)) => (
                &pixels.chip,
                (pixels.color.as_ref())
                    .map_or([255; 3], |color| glow_color(color, &part.parameters, &def)),
            ),
            (None, None) => continue,
        };
        screens.push(LiveScreen {
            part: part.id,
            chip: format!("{}:{chip}", part.netlist_name()),
            color,
            shows: None,
        });
    }
    screens
}

/// Takes what the chips told, in time order.
pub(super) fn push(screens: &mut [LiveScreen], told: Vec<ScreenEvent>) {
    for event in told {
        for screen in screens.iter_mut() {
            if screen.chip.eq_ignore_ascii_case(&event.part) {
                screen.shows = Some(event.screen.clone());
            }
        }
    }
}

/// How each screen is drawn now.
pub(super) fn faces(screens: &[LiveScreen]) -> HashMap<ItemId, ScreenFace> {
    screens
        .iter()
        .filter_map(|s| {
            let face = ScreenFace {
                screen: s.shows.clone()?,
                color: s.color,
            };
            Some((s.part, face))
        })
        .collect()
}

impl super::SimfApp {
    /// What the screen of the part named `part` (as the window shows it) shows in the live
    /// run; `None` when it has none, or has shown nothing yet (for scripts and tests).
    pub fn live_display(&self, part: &str) -> Option<&Screen> {
        let id = self.document.schematic().part_named(part)?.id;
        let screens = &self.live.as_ref()?.screens;
        screens.iter().find(|s| s.part == id)?.shows.as_ref()
    }
}
