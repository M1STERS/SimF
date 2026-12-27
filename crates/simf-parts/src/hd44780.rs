//! The HD44780U, the controller of character displays: its instructions, its memories and
//! what it shows.
//!
//! Source: Hitachi, "HD44780U (LCD-II)", ADE-207-272(Z), '99.9: Table 6 (instructions),
//! Tables 4 and 5 (characters), Figures 1 to 6 (addresses), pp. 22 to 31, 39 to 46.
//!
//! Where the sheet says nothing: clearing the display takes as long as returning home (its
//! time is missing from Table 6); an instruction sent while it is busy is lost, and counts as
//! a transfer of its half byte; 67H is followed by 00H, as 27H is by 40H; an address of no
//! memory takes no data. The address counter changes with the instruction, not 4 µs after
//! the busy flag falls. A 4-line display is a 2-line one whose lines go on two rows below.
//! Not modeled: the font of 5 by 10 dots (bit F of function set), which only a display of one
//! line with taller characters can show.

/// The oscillator the sheet's times are given for.
const OSCILLATOR: f64 = 270e3;
/// Clear display and return home.
const LONG: f64 = 1.52e-3;
/// Any other instruction.
const SHORT: f64 = 37e-6;
/// The internal reset, once the supply is up.
const RESET: f64 = 10e-3;
/// How long a blinking character stays one way: 409.6 ms at 250 kHz.
const BLINK: f64 = 0.4096 * 250e3 / OSCILLATOR;

/// Which of the blink's halves `time` is in. (A time point that is meant for the edge may be
/// a rounding before it.)
fn half_blink(time: f64) -> f64 {
    ((time + 1e-9) / BLINK).floor()
}

/// Whether a blinking character is all dots at `time`.
pub fn is_lit(time: f64) -> bool {
    half_blink(time) as i64 % 2 != 0
}

/// When a blinking character changes next after `time`.
pub fn next_blink(time: f64) -> f64 {
    (half_blink(time) + 1.0) * BLINK
}

/// The characters of a line of the memory, with two lines.
const LINE: usize = 40;

/// The logic of an HD44780U. Times are those of the run, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Hd44780 {
    /// The characters: 00H to 27H, then 40H to 67H (with one line, 00H to 4FH).
    characters: [u8; 2 * LINE],
    /// The dots of the characters of one's own.
    drawn: [u8; 64],
    /// The address counter, and whether it is one of `drawn`.
    address: u8,
    drawing: bool,
    increments: bool,
    shifts: bool,
    on: bool,
    cursor: bool,
    blinks: bool,
    eight_bits: bool,
    two_lines: bool,
    /// The character of the memory at the display's left.
    left: usize,
    busy_until: f64,
    /// With 4 bits: whether the next transfer is the second half, and the first one.
    second_half: bool,
    half: u8,
    /// What a read gives.
    data: u8,
    reading: u8,
}

/// An instruction or data lost because it came while the controller was busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lost;

impl Default for Hd44780 {
    /// As its internal reset leaves it (p. 23), long after it.
    fn default() -> Self {
        Self {
            characters: [b' '; 2 * LINE],
            drawn: [0; 64],
            address: 0,
            drawing: false,
            increments: true,
            shifts: false,
            on: false,
            cursor: false,
            blinks: false,
            eight_bits: true,
            two_lines: false,
            left: 0,
            busy_until: f64::NEG_INFINITY,
            second_half: false,
            half: 0,
            data: b' ',
            reading: 0,
        }
    }
}

impl Hd44780 {
    /// Its supply comes up at `time`: its internal reset.
    pub fn power_on(&mut self, time: f64) {
        *self = Self {
            busy_until: time + RESET,
            ..Self::default()
        };
    }

    /// Whether it is busy at `time`.
    pub fn is_busy(&self, time: f64) -> bool {
        time < self.busy_until
    }

    /// Whether it takes eight bits at a time.
    pub fn takes_eight_bits(&self) -> bool {
        self.eight_bits
    }

    /// Whether it shows anything: the display is on.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether what it shows changes by itself.
    pub fn is_blinking(&self) -> bool {
        self.on && self.blinks
    }

    /// E rises with RW high: what it drives on DB7 to DB0 (with 4 bits, DB7 to DB4).
    pub fn read(&mut self, rs: bool, time: f64) -> u8 {
        if self.eight_bits || !self.second_half {
            self.reading = if rs {
                self.data
            } else {
                u8::from(self.is_busy(time)) << 7 | self.address
            };
        }
        if !self.eight_bits && self.second_half {
            self.reading << 4
        } else {
            self.reading
        }
    }

    /// E falls at the end of a read.
    pub fn read_ends(&mut self, rs: bool, time: f64) -> Result<(), Lost> {
        if !self.whole() || !rs {
            return Ok(());
        }
        if self.is_busy(time) {
            return Err(Lost);
        }
        self.step();
        self.fetch();
        self.busy_until = time + SHORT;
        Ok(())
    }

    /// E falls with RW low: `db` is taken.
    pub fn write(&mut self, rs: bool, db: u8, time: f64) -> Result<(), Lost> {
        let mut byte = db;
        if !self.eight_bits {
            if !self.second_half {
                self.half = db & 0xF0;
            }
            byte = self.half | db >> 4;
        }
        if !self.whole() {
            return Ok(());
        }
        if self.is_busy(time) {
            return Err(Lost);
        }
        let mut takes = SHORT;
        if rs {
            self.store(byte);
        } else if (0x01..=0x03).contains(&byte) {
            takes = LONG;
            self.home(byte == 0x01);
        } else {
            self.instruction(byte);
        }
        self.busy_until = time + takes;
        Ok(())
    }

    /// Counts a transfer; whether it completes a byte.
    fn whole(&mut self) -> bool {
        if self.eight_bits {
            return true;
        }
        self.second_half = !self.second_half;
        !self.second_half
    }

    fn home(&mut self, clear: bool) {
        self.address = 0;
        self.drawing = false;
        self.left = 0;
        if clear {
            self.characters = [b' '; 2 * LINE];
            self.increments = true;
        }
        self.fetch();
    }

    fn instruction(&mut self, byte: u8) {
        let bit = |k: u8| byte >> k & 1 == 1;
        match byte.leading_zeros() {
            0 => {
                self.address = byte & 0x7F;
                self.drawing = false;
                self.fetch();
            }
            1 => {
                self.address = byte & 0x3F;
                self.drawing = true;
                self.fetch();
            }
            2 => {
                self.eight_bits = bit(4);
                self.two_lines = bit(3);
            }
            3 if bit(3) => self.shift_display(bit(2)),
            3 => {
                self.move_address(bit(2));
                self.fetch();
            }
            // No instruction at all.
            8 => {}
            4 => (self.on, self.cursor, self.blinks) = (bit(2), bit(1), bit(0)),
            _ => (self.increments, self.shifts) = (bit(1), bit(0)),
        }
    }

    fn store(&mut self, byte: u8) {
        if self.drawing {
            self.drawn[usize::from(self.address)] = byte;
        } else {
            if let Some(place) = self.place(self.address) {
                self.characters[place] = byte;
            }
            if self.shifts {
                self.shift_display(!self.increments);
            }
        }
        self.step();
    }

    /// Where an address of the characters is in them.
    fn place(&self, address: u8) -> Option<usize> {
        let address = usize::from(address);
        if !self.two_lines {
            return (address < 2 * LINE).then_some(address);
        }
        let column = address & 0x3F;
        (column < LINE).then_some(column + if address & 0x40 == 0 { 0 } else { LINE })
    }

    /// What the next read of data gives.
    fn fetch(&mut self) {
        self.data = if self.drawing {
            self.drawn[usize::from(self.address)]
        } else {
            self.place(self.address).map_or(0, |k| self.characters[k])
        };
    }

    fn step(&mut self) {
        self.move_address(self.increments);
    }

    fn move_address(&mut self, up: bool) {
        let a = self.address;
        self.address = if self.drawing {
            (if up {
                a.wrapping_add(1)
            } else {
                a.wrapping_sub(1)
            }) & 0x3F
        } else {
            match (up, self.two_lines, a) {
                (true, true, 0x27) => 0x40,
                (true, true, 0x67) | (true, false, 0x4F) => 0,
                (false, true, 0x40) => 0x27,
                (false, true, 0) => 0x67,
                (false, false, 0) => 0x4F,
                (true, ..) => (a + 1) & 0x7F,
                (false, ..) => a - 1,
            }
        };
    }

    fn shift_display(&mut self, right: bool) {
        let length = if self.two_lines { LINE } else { 2 * LINE };
        self.left = (self.left + if right { length - 1 } else { 1 }) % length;
    }

    /// The address shown at `row` and `column` of a display with `columns` columns.
    fn shown(&self, row: usize, column: usize, columns: usize) -> Option<usize> {
        // The third row goes on after the first, and the fourth after the second.
        let column = column + row / 2 * columns;
        if self.two_lines {
            Some((column + self.left) % LINE + row % 2 * LINE)
        } else {
            row.is_multiple_of(2)
                .then_some((column + self.left) % (2 * LINE))
        }
    }

    /// The codes a display of `columns` by `rows` shows, row by row; spaces when off.
    pub fn codes(&self, columns: usize, rows: usize) -> Vec<u8> {
        let cells = (0..rows).flat_map(|r| (0..columns).map(move |c| (r, c)));
        cells
            .map(|(r, c)| match self.shown(r, c, columns) {
                Some(k) if self.on => self.characters[k],
                _ => b' ',
            })
            .collect()
    }

    /// The dots a display of `columns` by `rows` characters shows at `time`: for each
    /// character, row by row, its eight rows of five dots, the leftmost in bit 4.
    pub fn dots(&self, columns: usize, rows: usize, time: f64) -> Vec<[u8; 8]> {
        let here = if self.drawing {
            None
        } else {
            self.place(self.address)
        };
        let lit = self.blinks && is_lit(time);
        let mut cells = Vec::with_capacity(columns * rows);
        for row in 0..rows {
            for column in 0..columns {
                let Some(place) = self.shown(row, column, columns).filter(|_| self.on) else {
                    cells.push([0; 8]);
                    continue;
                };
                let code = self.characters[place];
                let mut cell = match code {
                    0x00..=0x0F => {
                        let first = usize::from(code & 7) * 8;
                        std::array::from_fn(|k| self.drawn[first + k] & 0x1F)
                    }
                    _ => crate::font::glyph(code),
                };
                if here == Some(place) {
                    if self.cursor {
                        cell[7] = 0x1F;
                    }
                    if lit {
                        cell = [0x1F; 8];
                    }
                }
                cells.push(cell);
            }
        }
        cells
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that waits long enough before each transfer.
    struct Program {
        lcd: Hd44780,
        time: f64,
    }

    impl Program {
        fn new() -> Self {
            let mut lcd = Hd44780::default();
            lcd.power_on(0.0);
            Self { lcd, time: 0.015 }
        }
        fn write(&mut self, rs: bool, db: u8) {
            self.time += 5e-3;
            self.lcd.write(rs, db, self.time).unwrap();
        }
        fn halves(&mut self, rs: bool, byte: u8) {
            self.write(rs, byte & 0xF0);
            self.write(rs, byte << 4);
        }
        /// By 8 bits: Figure 23, with two lines; then display on.
        fn begin(&mut self) {
            for byte in [0x30, 0x30, 0x30, 0x38, 0x08, 0x01, 0x06, 0x0C] {
                self.write(false, byte);
            }
        }
        fn say(&mut self, text: &str) {
            for byte in text.bytes() {
                self.write(true, byte);
            }
        }
        fn read(&mut self, rs: bool) -> u8 {
            self.time += 5e-3;
            let byte = self.lcd.read(rs, self.time);
            self.lcd.read_ends(rs, self.time).unwrap();
            byte
        }
        fn rows(&self, columns: usize, rows: usize) -> Vec<String> {
            let codes = self.lcd.codes(columns, rows);
            codes
                .chunks(columns)
                .map(|row| row.iter().map(|&c| crate::font::text(c)).collect())
                .collect()
        }
    }

    /// Table 6: clearing also sets the entry mode back to going up.
    #[test]
    fn clearing_writes_from_left_to_right_again() {
        let mut p = Program::new();
        p.begin();
        p.write(false, 0x04);
        p.write(false, 0x01);
        p.say("AB");
        assert_eq!(&p.lcd.codes(16, 2)[..3], b"AB ");
    }

    /// Table 13 (p. 43): 8 bits, 8 characters, 2 lines.
    #[test]
    fn two_lines_as_the_sheet_s_example_writes_them() {
        let mut p = Program::new();
        for byte in [0x38, 0x0E, 0x06] {
            p.write(false, byte);
        }
        p.say("HITACHI");
        p.write(false, 0xC0);
        p.say("MICROCO");
        assert_eq!(p.rows(8, 2), ["HITACHI ", "MICROCO "]);
        // The cursor is under the next place: line 8 of its dots.
        let dots = p.lcd.dots(8, 2, 0.0);
        assert_eq!((dots[15][7], dots[14][7]), (0x1F, 0));
    }

    /// Figure 24 (p. 46): 4 bits. The first four transfers are of 8 bits.
    #[test]
    fn four_bits_by_instruction() {
        let mut p = Program::new();
        for half in [0x3F, 0x3F, 0x3F, 0x2F] {
            p.write(false, half);
        }
        assert!(!p.lcd.takes_eight_bits());
        for byte in [0x28, 0x08, 0x01, 0x06, 0x0C] {
            p.halves(false, byte);
        }
        for byte in "Hi".bytes() {
            p.halves(true, byte);
        }
        assert_eq!(p.rows(16, 2)[0].trim_end(), "Hi");
        // The busy flag and the address, by halves: 02H.
        let read = [p.read(false), p.read(false)];
        assert_eq!(read, [0x02, 0x20]);
    }

    #[test]
    fn it_is_busy_as_long_as_the_sheet_says() {
        let mut lcd = Hd44780::default();
        lcd.power_on(1.0);
        assert!(lcd.is_busy(1.00999) && !lcd.is_busy(1.01001));
        for (rs, byte, takes) in [
            (false, 0x01, 1.52e-3),
            (false, 0x02, 1.52e-3),
            (false, 0x06, 37e-6),
            (true, 0x41, 37e-6),
        ] {
            lcd.write(rs, byte, 2.0).unwrap();
            assert_eq!(lcd.write(true, 0x42, 2.0 + 0.99 * takes), Err(Lost));
            assert_eq!(lcd.read(false, 2.0 + 0.99 * takes) >> 7, 1);
            assert_eq!(lcd.read(false, 2.0 + 1.01 * takes) >> 7, 0);
            lcd.busy_until = 0.0;
        }
        // What was lost left nothing.
        assert!(!lcd.characters.contains(&0x42));
    }

    /// p. 39: from the 40th place of the first line to the second.
    #[test]
    fn the_address_goes_from_line_to_line() {
        let mut p = Program::new();
        p.begin();
        for (from, up, to) in [
            (0x27, true, 0x40),
            (0x67, true, 0x00),
            (0x40, false, 0x27),
            (0x00, false, 0x67),
            (0x12, true, 0x13),
            (0x12, false, 0x11),
        ] {
            p.write(false, 0x80 | from);
            p.write(false, 0x10 | u8::from(up) << 2);
            assert_eq!(p.read(false), to, "{from:#x}");
            // And by writing.
            p.write(false, 0x04 | u8::from(up) << 1);
            p.write(false, 0x80 | from);
            p.write(true, b'x');
            assert_eq!(p.read(false), to, "{from:#x}");
        }
        // One line of 80.
        p.write(false, 0x30);
        p.write(false, 0x06);
        p.write(false, 0x80 | 0x4F);
        p.write(true, b'x');
        assert_eq!(p.read(false), 0);
    }

    /// Figure 6 (p. 12): a 16 by 2 display, and after a shift each way.
    #[test]
    fn a_shift_moves_both_lines_within_themselves() {
        let mut p = Program::new();
        p.begin();
        for (address, code) in [
            (0x00, b'a'),
            (0x10, b'b'),
            (0x27, b'c'),
            (0x40, b'd'),
            (0x50, b'e'),
            (0x67, b'f'),
        ] {
            p.write(false, 0x80 | address);
            p.write(true, code);
        }
        let ends = |p: &Program| {
            let rows = p.rows(16, 2).concat();
            let at = |k: usize| rows.chars().nth(k).unwrap();
            [at(0), at(1), at(15), at(16), at(17), at(31)]
                .iter()
                .collect::<String>()
        };
        assert_eq!(ends(&p), "a  d  ");
        p.write(false, 0x18);
        assert_eq!(ends(&p), "  b  e");
        p.write(false, 0x02);
        p.write(false, 0x1C);
        assert_eq!(ends(&p), "ca fd ");
        // Entry mode with S: the display moves instead of the text (p. 26).
        p.write(false, 0x01);
        p.write(false, 0x07);
        p.write(false, 0x80 | 0x10);
        p.say("123");
        assert_eq!(p.rows(16, 2)[0], "             123");
    }

    #[test]
    fn a_character_of_one_s_own_is_drawn_dot_by_dot() {
        let mut p = Program::new();
        p.begin();
        let heart = [0x00, 0x0A, 0x1F, 0x1F, 0x0E, 0x04, 0x00, 0x00];
        p.write(false, 0x40 | 3 << 3);
        for row in heart {
            // The three high bits are not shown.
            p.write(true, 0xE0 | row);
        }
        p.write(false, 0x80);
        p.write(true, 0x03);
        p.write(true, 0x0B);
        let dots = p.lcd.dots(16, 2, 0.0);
        assert_eq!((dots[0], dots[1]), (heart, heart));
        // Read back, all eight bits.
        p.write(false, 0x40 | 3 << 3 | 1);
        assert_eq!([p.read(true), p.read(true)], [0xEA, 0xFF]);
    }

    #[test]
    fn a_four_line_display_is_a_two_line_one_folded() {
        let mut p = Program::new();
        p.begin();
        for (address, text) in [
            (0x00, "one"),
            (0x40, "two"),
            (0x14, "three"),
            (0x54, "four"),
        ] {
            p.write(false, 0x80 | address);
            p.say(text);
        }
        let rows = p.rows(20, 4);
        let rows: Vec<&str> = rows.iter().map(|r| r.trim_end()).collect();
        assert_eq!(rows, ["one", "two", "three", "four"]);
    }

    #[test]
    fn off_is_blank_and_a_blink_lights_every_dot() {
        let mut p = Program::new();
        p.begin();
        p.say("A");
        p.write(false, 0x80);
        p.write(false, 0x0D);
        assert_eq!(p.lcd.dots(16, 2, 0.5 * BLINK)[0], crate::font::glyph(b'A'));
        assert_eq!(p.lcd.dots(16, 2, 1.5 * BLINK)[0], [0x1F; 8]);
        p.write(false, 0x08);
        assert!(p.lcd.dots(16, 2, 1.5 * BLINK).iter().all(|c| *c == [0; 8]));
        // The characters are still there.
        p.write(false, 0x0C);
        assert_eq!(p.rows(16, 2)[0].trim_end(), "A");
    }
}
