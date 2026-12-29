//! The lights that a display's driver shows, all of one colour, for the window and for the run's
//! events.

use simf_core::Screen;

use crate::module::Io;

/// How long they must stay the same for the run's events to tell them.
const SETTLED: f64 = 0.1;

/// What was told of a display's lights.
#[derive(Debug, Clone, Default)]
pub(crate) struct Lamps {
    told: Option<Vec<u8>>,
    /// When they changed, and what they show in words, until the events tell it.
    changed: Option<(f64, String)>,
}

impl Lamps {
    /// The lights are now this strong, 0 to 255 each; `words` is what that shows.
    pub(crate) fn tell(
        &mut self,
        lights: Vec<u8>,
        words: impl FnOnce() -> String,
        time: f64,
        io: &mut Io,
    ) {
        if self.told.as_ref() == Some(&lights) {
            return;
        }
        let shown = lights.iter().map(|&l| [l; 3]).collect();
        io.screens.push((time, Screen::Lights(shown)));
        // (That they are dark at first is no news.)
        self.changed = self.told.is_some().then(|| (time, words()));
        self.told = Some(lights);
    }

    /// The time is now `time`: tells the events what has stayed.
    pub(crate) fn settle(&mut self, time: f64, io: &mut Io) {
        if let Some((at, words)) = self.changed.take_if(|(at, _)| time - *at >= SETTLED) {
            io.events.push((at, format!("shows {words}")));
        }
    }

    /// When [`settle`](Self::settle) has something to tell.
    pub(crate) fn next(&self) -> Option<f64> {
        self.changed.as_ref().map(|(at, _)| at + SETTLED)
    }
}
