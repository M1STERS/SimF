//! Titles and notes on the sheet: text that connects nothing and is not in the netlist.

use crate::document::ItemId;
use crate::edit::{Area, float};
use crate::geometry::Point;

/// How large a text is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextSize {
    /// As the names of the parts.
    #[default]
    Normal,
    /// The name of a section.
    Heading,
    /// The title of the sheet.
    Title,
}

impl TextSize {
    /// Every size, the smallest first.
    pub const ALL: [TextSize; 3] = [TextSize::Normal, TextSize::Heading, TextSize::Title];

    /// Its word in a file.
    pub fn word(self) -> &'static str {
        match self {
            TextSize::Normal => "normal",
            TextSize::Heading => "heading",
            TextSize::Title => "title",
        }
    }

    /// The size whose word is `word`.
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.word() == word)
    }

    /// The font's size, in grid units.
    pub fn font(self) -> f32 {
        match self {
            TextSize::Normal => 0.8,
            TextSize::Heading => 1.3,
            TextSize::Title => 2.0,
        }
    }
}

/// How tall a line is taken to be, in font sizes: at least that of the drawn one (1.3125).
const LINE_HEIGHT: f32 = 1.32;

/// How wide a letter is taken to be, for clicks and boxes, in font sizes: at least about
/// that of the drawn one.
fn width(letter: char) -> f32 {
    match letter {
        'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | ' ' => 0.36,
        'm' | 'w' | 'M' | 'W' | '@' | '%' => 1.0,
        'A'..='Z' | '0'..='9' => 0.72,
        c if c.is_ascii() => 0.6,
        c if c < '\u{250}' => 0.72,
        _ => 1.0,
    }
}

/// A text on the sheet, always level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetText {
    /// Its identity while the schematic is open.
    pub id: ItemId,
    /// The upper left corner of its first letter.
    pub at: Point,
    /// What it says, in one line or several.
    pub text: String,
    /// How large it is.
    pub size: TextSize,
}

impl SheetText {
    /// About how much room it takes to the right and down, in whole grid units.
    pub(crate) fn room(&self) -> Point {
        let widths = (self.text.lines()).map(|l| l.chars().map(width).sum::<f32>());
        let lines = self.text.split('\n').count() as f32;
        let units = |sizes: f32| (sizes * self.size.font()).ceil() as i32;
        Point::new(
            units(widths.fold(0.0, f32::max)),
            units(lines * LINE_HEIGHT),
        )
    }

    /// Its lower right corner, by [`room`](Self::room).
    pub(crate) fn end(&self) -> Point {
        let room = self.room();
        Point::new(
            self.at.x.saturating_add(room.x),
            self.at.y.saturating_add(room.y),
        )
    }

    /// The upper left and lower right corners of the room it takes, an estimate.
    pub fn corners(&self) -> (Point, Point) {
        (self.at, self.end())
    }

    pub(crate) fn area(&self) -> Area {
        Area::new(float(self.at), float(self.end()))
    }
}
