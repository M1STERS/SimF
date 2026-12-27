//! What a part with a screen shows, for a program that draws it
//! ([`Subsystem::take_screens`](crate::Subsystem::take_screens)). The engine only carries it.

/// What a display of characters shows, dot by dot.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    /// The characters of a row.
    pub columns: usize,
    /// The rows.
    pub rows: usize,
    /// Each character, row by row: its eight rows of five dots, the leftmost in bit 4.
    pub cells: Vec<[u8; 8]>,
    /// How dark the dots are, from 0 (nothing is seen) to 1.
    pub contrast: f64,
}
