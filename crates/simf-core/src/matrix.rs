use std::collections::HashMap;

use crate::{Slot, Stamper};

/// Collects the matrix entries devices reserve during setup and numbers them.
#[derive(Debug, Default)]
pub(crate) struct PatternBuilder {
    entries: Vec<(usize, usize)>,
    lookup: HashMap<(usize, usize), Slot>,
}

impl PatternBuilder {
    pub(crate) fn slot(&mut self, row: Option<usize>, col: Option<usize>) -> Slot {
        let (Some(row), Some(col)) = (row, col) else {
            return Slot::NONE;
        };
        let entries = &mut self.entries;
        *self.lookup.entry((row, col)).or_insert_with(|| {
            entries.push((row, col));
            Slot::from_index(entries.len() - 1)
        })
    }

    pub(crate) fn into_entries(self) -> Vec<(usize, usize)> {
        self.entries
    }
}

/// The MNA system `A·x = b` in slot form: one value per reserved entry.
#[derive(Debug)]
pub(crate) struct MnaSystem {
    pub(crate) size: usize,
    pub(crate) pattern: Vec<(usize, usize)>,
    pub(crate) values: Vec<f64>,
    pub(crate) rhs: Vec<f64>,
}

impl MnaSystem {
    pub(crate) fn new(size: usize, pattern: Vec<(usize, usize)>) -> Self {
        Self {
            size,
            values: vec![0.0; pattern.len()],
            rhs: vec![0.0; size],
            pattern,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.values.fill(0.0);
        self.rhs.fill(0.0);
    }

    pub(crate) fn stamper(&mut self) -> Stamper<'_> {
        Stamper::new(&mut self.values, &mut self.rhs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_shared_and_ground_is_discarded() {
        let mut p = PatternBuilder::default();
        let a = p.slot(Some(0), Some(1));
        let b = p.slot(Some(1), Some(1));
        assert_eq!(p.slot(Some(0), Some(1)), a);
        assert_ne!(a, b);
        assert_eq!(p.slot(None, Some(1)), Slot::NONE);
        assert_eq!(p.slot(Some(1), None), Slot::NONE);
        assert_eq!(p.into_entries(), vec![(0, 1), (1, 1)]);
    }
}
