//! What a part with a screen or with lights shows, for a program that draws it
//! ([`Subsystem::take_screens`](crate::Subsystem::take_screens)). The engine only carries it.

/// What a part shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    /// Characters of 5 by 8 dots.
    Characters(Characters),
    /// Dots of one colour.
    Dots(Dots),
    /// Lights in a row, the first the nearest to the data: red, green and blue, each as
    /// strong as the part drives it (0 to 255, in proportion to its light).
    Lights(Vec<[u8; 3]>),
}

impl Screen {
    /// Its characters, if it shows them.
    pub fn characters(&self) -> Option<&Characters> {
        match self {
            Self::Characters(shown) => Some(shown),
            _ => None,
        }
    }

    /// Its dots, if it shows them.
    pub fn dots(&self) -> Option<&Dots> {
        match self {
            Self::Dots(shown) => Some(shown),
            _ => None,
        }
    }

    /// Its lights, if it shows them.
    pub fn lights(&self) -> Option<&[[u8; 3]]> {
        match self {
            Self::Lights(shown) => Some(shown),
            _ => None,
        }
    }
}

/// What a display of characters shows, dot by dot.
#[derive(Debug, Clone, PartialEq)]
pub struct Characters {
    /// The characters of a row.
    pub columns: usize,
    /// The rows.
    pub rows: usize,
    /// Each character, row by row: its eight rows of five dots, the leftmost in bit 4.
    pub cells: Vec<[u8; 8]>,
    /// How dark the dots are, from 0 (nothing is seen) to 1.
    pub contrast: f64,
}

/// What a display of dots shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Dots {
    /// The dots of a row.
    pub columns: usize,
    /// The rows.
    pub rows: usize,
    /// The dots, row by row from the top: each row from the left, eight to a byte, the first
    /// in bit 7; a row starts a new byte.
    pub lit: Vec<u8>,
    /// How strong the light of the lit ones is, from 0 to 1.
    pub brightness: f64,
}

impl Dots {
    /// Whether the dot in `column` of `row` is lit, both from 0.
    pub fn is_lit(&self, column: usize, row: usize) -> bool {
        let byte = self.lit[row * self.columns.div_ceil(8) + column / 8];
        byte >> (7 - column % 8) & 1 == 1
    }
}
