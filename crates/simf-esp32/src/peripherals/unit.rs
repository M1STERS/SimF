//! A peripheral with what the chip has last seen of it, so that one nothing touches costs
//! nothing: not at the cores' turns, and not in the chip's copies.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use crate::chip::Ticks;

/// What a peripheral does by itself.
pub(crate) trait Timed {
    /// The first time after `now` at which it does something, or changes an output; or a time
    /// before, if that is not done yet.
    fn due(&self, now: Ticks) -> Option<Ticks>;
}

/// A peripheral. Whoever may change it goes through `DerefMut`, which takes note of that:
/// what was seen of it is then not to be trusted. (Copies of the chip share it until then.)
#[derive(Debug, Clone)]
pub(crate) struct Unit<T> {
    it: Arc<T>,
    /// Its next event, [`Ticks::MAX`] for none, unless it was touched since.
    next: Ticks,
    touched: bool,
    /// The time from which its outputs may not be as the chip last saw them, and whether it
    /// was touched since.
    changes: Ticks,
    unseen: bool,
}

impl<T: Default> Default for Unit<T> {
    fn default() -> Self {
        Unit::new(T::default())
    }
}

impl<T> Unit<T> {
    pub(crate) fn new(it: T) -> Self {
        Unit {
            it: Arc::new(it),
            next: 0,
            touched: true,
            changes: 0,
            unseen: true,
        }
    }

    /// Whether it was touched since this was last asked, for one that does nothing by itself.
    pub(crate) fn was_touched(&mut self) -> bool {
        std::mem::take(&mut self.unseen)
    }
}

impl<T: Timed> Unit<T> {
    /// Its next event as of `now`, [`Ticks::MAX`] for none.
    #[inline(always)]
    pub(crate) fn next(&self, now: Ticks) -> Ticks {
        // (From its time on, some events are over, and the one after them is next.)
        if self.touched || self.next <= now {
            self.it.due(now).unwrap_or(Ticks::MAX)
        } else {
            debug_assert_eq!(self.next, self.it.due(now).unwrap_or(Ticks::MAX));
            self.next
        }
    }

    /// Keeps its next event as of `now`.
    #[inline(always)]
    pub(crate) fn plan(&mut self, now: Ticks) -> Ticks {
        self.next = self.next(now);
        self.touched = false;
        self.next
    }

    /// Whether its outputs and interrupts may be other than when this was last asked. (They
    /// change by themselves only at its events.)
    #[inline(always)]
    pub(crate) fn news(&mut self, now: Ticks) -> bool {
        let news = self.unseen || self.changes <= now;
        if news {
            self.unseen = false;
            self.changes = self.next(now);
        }
        news
    }

    /// Whether it has something to do by `now`, or may have.
    pub(crate) fn acts(&self, now: Ticks) -> bool {
        self.touched || self.next <= now
    }
}

impl<T> Deref for Unit<T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        &self.it
    }
}

impl<T: Clone> DerefMut for Unit<T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        self.touched = true;
        self.unseen = true;
        Arc::make_mut(&mut self.it)
    }
}
