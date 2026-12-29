//! The SSD1306, the controller of small OLED displays of 128 by 64 dots, on its I2C bus.
//!
//! Source: Solomon Systech, "SSD1306", Rev 1.1, April 2008; sections, tables and pages are
//! that sheet's. The charge pump is from the "Application Note" Rev 0.4, January 2009, that is
//! bound with it (section 2.1).
//!
//! What the sheet does not give, and what is done here:
//!
//! - The memory after a reset: dark.
//! - A command that the table does not have ("unexpected results can occur"): nothing.
//! - What a read gives on I2C (8.1.5 has one, and 9.1 says there is none): the status byte.
//! - How scrolling works inside: a step sideways moves what is in the memory, and one upwards
//!   moves what is shown, until the scroll is stopped.
//! - A command of one way of addressing while another is on (00h to 1Fh and B0h to B7h are for
//!   page addressing, 21h and 22h for the other two): it is done all the same.
//! - The oscillator at other settings than the reset's: 370 kHz (its typical one) at all.

use simf_core::{Dots, NodeId, Screen, Watch};

use crate::i2c::Target;
use crate::module::{Chip, Drive, Io, ModuleSystem, Wiring};

pub(crate) const COLUMNS: usize = 128;
pub(crate) const ROWS: usize = 64;
const PAGES: usize = ROWS / 8;
/// Its oscillator, typical (Table 13-1's `Fosc`, p. 49).
const OSCILLATOR: f64 = 370e3;

/// How the memory's address moves after each byte (command 20h, 10.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Addressing {
    Horizontal,
    Vertical,
    Page,
}

/// What the next byte written on the bus is (8.1.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Control,
    /// A command's byte (or data, for the memory). With `last`, all that follow are the same;
    /// without, a control byte follows it.
    Byte {
        data: bool,
        last: bool,
    },
}

/// A scroll that was set up (10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Scroll {
    /// Towards higher columns.
    right: bool,
    first_page: usize,
    last_page: usize,
    /// The frames of each step.
    frames: u32,
    /// The rows it goes up at each step.
    up: usize,
}

/// The logic of an SSD1306, without its delays or its supply.
#[derive(Debug, Clone)]
pub(crate) struct Ssd1306 {
    address: u8,
    bus: Target,
    next: Next,
    /// A command that still waits for parameters. They may come in other transfers.
    command: Vec<u8>,
    /// Its memory, page by page, by the display's own columns (SEG0 first); bit 0 is the
    /// page's first row.
    memory: Vec<u8>,
    addressing: Addressing,
    column: usize,
    page: usize,
    /// Where page addressing starts its columns.
    column_start: usize,
    columns: (usize, usize),
    pages: (usize, usize),
    start_line: usize,
    segments_remapped: bool,
    scans_down: bool,
    multiplex: usize,
    offset: usize,
    com_pins: u8,
    contrast: u8,
    all_on: bool,
    inverted: bool,
    on: bool,
    pump: bool,
    /// The clock's divider, and the clocks of a row.
    divider: u32,
    precharge: u32,
    fixed_rows: usize,
    scroll_rows: usize,
    scroll: Option<Scroll>,
    scrolling: bool,
    /// The frames since the last step, and the rows gone up.
    frames: u32,
    raised: usize,
}

impl Ssd1306 {
    /// As after its reset (8.5, and the reset values of Table 9-1). `address` is of seven
    /// bits: 3Ch, or 3Dh with SA0 high.
    pub(crate) fn new(address: u8) -> Self {
        Self {
            address,
            bus: Target::new(true, true),
            next: Next::Control,
            command: Vec::new(),
            memory: vec![0; COLUMNS * PAGES],
            addressing: Addressing::Page,
            column: 0,
            page: 0,
            column_start: 0,
            columns: (0, COLUMNS - 1),
            pages: (0, PAGES - 1),
            start_line: 0,
            segments_remapped: false,
            scans_down: false,
            multiplex: 64,
            offset: 0,
            com_pins: 0x12,
            contrast: 0x7F,
            all_on: false,
            inverted: false,
            on: false,
            pump: false,
            divider: 1,
            precharge: 4,
            fixed_rows: 0,
            scroll_rows: 64,
            scroll: None,
            scrolling: false,
            frames: 0,
            raised: 0,
        }
    }

    /// Its reset as the supply comes up, with the bus at these levels.
    pub(crate) fn power_on(&mut self, sda: bool, scl: bool) {
        *self = Self::new(self.address);
        self.bus.set_bus(sda, scl);
    }

    /// Whether it pulls SDA low.
    pub(crate) fn pulls_sda(&self) -> bool {
        self.bus.pulls_sda()
    }

    /// SDA changes.
    pub(crate) fn sda(&mut self, high: bool) {
        if self.bus.sda(high) {
            self.next = Next::Control;
        }
    }

    /// SCL changes. Returns whether what it shows may have changed.
    pub(crate) fn scl(&mut self, high: bool) -> bool {
        // Bit 6 of the status: the display is off (Table 9-2, p. 33).
        let status = if self.on { 0 } else { 0x40 };
        let address = self.address;
        match self.bus.scl(high, |a| a == address, || status) {
            Some(byte) => self.write(byte),
            None => false,
        }
    }

    /// A byte of a transfer, after the address.
    fn write(&mut self, byte: u8) -> bool {
        match self.next {
            Next::Control => {
                self.next = Next::Byte {
                    data: byte & 0x40 != 0,
                    last: byte & 0x80 == 0,
                };
                false
            }
            Next::Byte { data, last } => {
                if !last {
                    self.next = Next::Control;
                }
                self.take(data, byte);
                true
            }
        }
    }

    fn take(&mut self, data: bool, byte: u8) {
        if data {
            self.store(byte);
            return;
        }
        self.command.push(byte);
        if self.command.len() > parameters(self.command[0]) {
            let command = std::mem::take(&mut self.command);
            self.run(command[0], &command[1..]);
        }
    }

    /// A byte for the memory (10.1.3).
    fn store(&mut self, byte: u8) {
        let segment = if self.segments_remapped {
            COLUMNS - 1 - self.column
        } else {
            self.column
        };
        self.memory[self.page * COLUMNS + segment] = byte;
        let next = |at: usize, (first, last): (usize, usize), size: usize| {
            if at == last {
                (first, true)
            } else {
                ((at + 1) % size, false)
            }
        };
        match self.addressing {
            Addressing::Page => {
                let columns = (self.column_start, COLUMNS - 1);
                self.column = next(self.column, columns, COLUMNS).0;
            }
            Addressing::Horizontal => {
                let (column, wrapped) = next(self.column, self.columns, COLUMNS);
                self.column = column;
                if wrapped {
                    self.page = next(self.page, self.pages, PAGES).0;
                }
            }
            Addressing::Vertical => {
                let (page, wrapped) = next(self.page, self.pages, PAGES);
                self.page = page;
                if wrapped {
                    self.column = next(self.column, self.columns, COLUMNS).0;
                }
            }
        }
    }

    /// A whole command, of Table 9-1.
    fn run(&mut self, command: u8, p: &[u8]) {
        let low = |byte: u8, bits: u32| usize::from(byte) & ((1 << bits) - 1);
        match command {
            0x00..=0x0F => self.start_column(self.column_start & 0x70 | low(command, 4)),
            0x10..=0x1F => self.start_column(self.column_start & 0x0F | low(command, 3) << 4),
            0x20 => {
                self.addressing = match p[0] & 3 {
                    0 => Addressing::Horizontal,
                    1 => Addressing::Vertical,
                    2 => Addressing::Page,
                    _ => self.addressing,
                }
            }
            0x21 => {
                self.columns = (low(p[0], 7), low(p[1], 7));
                self.column = self.columns.0;
            }
            0x22 => {
                self.pages = (low(p[0], 3), low(p[1], 3));
                self.page = self.pages.0;
            }
            0x26 | 0x27 | 0x29 | 0x2A => {
                let vertical = command >= 0x29;
                self.scroll = Some(Scroll {
                    right: matches!(command, 0x26 | 0x29),
                    first_page: low(p[1], 3),
                    last_page: low(p[3], 3),
                    frames: [5, 64, 128, 256, 3, 4, 25, 2][low(p[2], 3)],
                    up: if vertical { low(p[4], 6) } else { 0 },
                });
            }
            0x2E => {
                self.scrolling = false;
                self.raised = 0;
            }
            0x2F => {
                self.scrolling = self.scroll.is_some();
                self.frames = 0;
            }
            0x40..=0x7F => self.start_line = low(command, 6),
            0x81 => self.contrast = p[0],
            0x8D => self.pump = p[0] & 4 != 0,
            0xA0 | 0xA1 => self.segments_remapped = command == 0xA1,
            0xA3 => {
                self.fixed_rows = low(p[0], 6);
                self.scroll_rows = low(p[1], 7);
            }
            0xA4 | 0xA5 => self.all_on = command == 0xA5,
            0xA6 | 0xA7 => self.inverted = command == 0xA7,
            // (0 to 14 are invalid.)
            0xA8 if low(p[0], 6) >= 15 => self.multiplex = low(p[0], 6) + 1,
            0xAE | 0xAF => self.on = command == 0xAF,
            0xB0..=0xB7 => self.page = low(command, 3),
            0xC0 | 0xC8 => self.scans_down = command == 0xC8,
            0xD3 => self.offset = low(p[0], 6),
            0xD5 => self.divider = u32::from(p[0] & 15) + 1,
            0xD9 => self.precharge = u32::from(p[0] & 15) + u32::from(p[0] >> 4),
            0xDA => self.com_pins = p[0],
            _ => {}
        }
    }

    fn start_column(&mut self, column: usize) {
        self.column_start = column;
        self.column = column;
    }

    /// How long a frame takes (8.3, p. 22): the 50 clocks are of the row itself.
    pub(crate) fn frame(&self) -> f64 {
        let clocks = self.divider * (self.precharge + 50) * self.multiplex as u32;
        f64::from(clocks) / OSCILLATOR
    }

    /// Whether what it shows moves by itself.
    pub(crate) fn is_scrolling(&self) -> bool {
        self.scrolling && self.on
    }

    /// A frame has passed. Returns whether what it shows changed.
    pub(crate) fn next_frame(&mut self) -> bool {
        let (true, Some(scroll)) = (self.is_scrolling(), self.scroll) else {
            return false;
        };
        self.frames += 1;
        if self.frames < scroll.frames {
            return false;
        }
        self.frames = 0;
        for page in scroll.first_page..=scroll.last_page.min(PAGES - 1) {
            let row = &mut self.memory[page * COLUMNS..][..COLUMNS];
            // (Fig. 10-7 moves SEG0 to SEG1, without the remap: with it, column 0 is at
            // SEG127, and right is taken as towards higher columns all the same.)
            if scroll.right == self.segments_remapped {
                row.rotate_left(1);
            } else {
                row.rotate_right(1);
            }
        }
        if self.scroll_rows > 0 {
            self.raised = (self.raised + scroll.up) % self.scroll_rows;
        }
        true
    }

    /// The memory's row that the display's line `line` shows, by Tables 10-1 and 10-2.
    fn row(&self, line: usize) -> Option<usize> {
        let scan = if self.scans_down {
            self.multiplex + ROWS - 1 - line
        } else {
            line
        };
        let row = (scan + self.offset) % ROWS;
        if row >= self.multiplex {
            return None;
        }
        let area = self.fixed_rows..self.fixed_rows + self.scroll_rows;
        let row = if self.raised > 0 && area.contains(&row) {
            self.fixed_rows + (row - self.fixed_rows + self.raised) % self.scroll_rows
        } else {
            row
        };
        Some((row + self.start_line) % ROWS)
    }

    /// The line that the pin of a panel's row carries (Table 10-3, p. 40), for a panel whose
    /// even rows are on COM0 to COM31 and whose odd rows are on COM32 to COM63: with the
    /// reset's setting, each its own.
    fn line(&self, row: usize) -> usize {
        let (k, odd) = (row / 2, row % 2);
        let swapped = usize::from(self.com_pins >> 5 & 1);
        if self.com_pins & 0x10 != 0 {
            2 * k + (odd ^ swapped)
        } else {
            k + 32 * (odd ^ swapped)
        }
    }

    /// What it shows on a panel of 128 by 64 that is seen with SEG127 at its left and COM63 at
    /// its top, as the usual module's is. The panel needs the charge pump.
    pub(crate) fn shown(&self) -> Dots {
        let mut lit = vec![0; COLUMNS / 8 * ROWS];
        if self.on && self.pump {
            for (y, dots) in lit.chunks_mut(COLUMNS / 8).enumerate() {
                let Some(row) = self.row(self.line(ROWS - 1 - y)) else {
                    continue;
                };
                let page = &self.memory[row / 8 * COLUMNS..][..COLUMNS];
                for (x, &byte) in page.iter().rev().enumerate() {
                    let set = self.all_on || (byte >> (row % 8) & 1 == 1) != self.inverted;
                    dots[x / 8] |= u8::from(set) << (7 - x % 8);
                }
            }
        }
        Dots {
            columns: COLUMNS,
            rows: ROWS,
            lit,
            brightness: self.strength(),
        }
    }

    /// The current of a segment, as a part of the one at the highest contrast (p. 24).
    pub(crate) fn strength(&self) -> f64 {
        f64::from(self.contrast) / 255.0
    }
}

/// How many bytes follow a command's first (Table 9-1).
fn parameters(command: u8) -> usize {
    match command {
        0x20 | 0x81 | 0x8D | 0xA8 | 0xD3 | 0xD5 | 0xD9 | 0xDA | 0xDB => 1,
        0x21 | 0x22 | 0xA3 => 2,
        0x26 | 0x27 => 6,
        0x29 | 0x2A => 5,
        _ => 0,
    }
}

/// Where an SSD1306 is in a circuit.
#[derive(Debug, Clone)]
pub struct Ssd1306Nodes {
    /// The supply of its module, before the 3.3 V regulator on it.
    pub vcc: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The bus's clock.
    pub scl: NodeId,
    /// The bus's data.
    pub sda: NodeId,
}

/// The supply that its logic has: the module's regulator gives it 3.3 V.
const LOGIC: f64 = 3.3;
/// Table 12-1 (p. 48): high from 0.8 of its supply and low to 0.2.
const HIGH: f64 = 0.8 * LOGIC;
const LOW: f64 = 0.2 * LOGIC;
/// The module works from here (an assumption: the chip does from 1.65 V, but the pump's sheet
/// gives 3.3 V at least).
const WORKS: (f64, f64) = (2.7, 2.5);
/// SDA pulls down through 100 Ω: the sheet gives no strength (an assumption, by which the
/// I2C bus's 3 mA leave it at 0.3 V).
const SDA_SIEMENS: f64 = 0.01;
/// From SCL's fall to SDA (an assumption: Table 13-6 gives only a hold of 0 at least).
const SDA_DELAY: f64 = 0.3e-6;
/// A segment's current at the highest contrast (p. 48, typical).
const SEGMENT_AMPS: f64 = 100e-6;
/// Its logic and its drivers with the display on (p. 48, typical, the drivers' as the pump
/// takes it).
const LOGIC_AMPS: f64 = 50e-6;
const DRIVER_AMPS: f64 = 2.0 * 430e-6;

const SDA_OUTPUT: usize = 0;
const SUPPLY_OUTPUT: usize = 1;
// The clock comes before the data, so that when both fall at once it is no start.
const SCL: usize = 0;
const SDA: usize = 1;

/// The module's chip: it tells what the panel shows once a frame, as the panel does.
#[derive(Debug, Clone)]
struct Module {
    chip: Ssd1306,
    powered: bool,
    /// When the last frame began.
    frame: f64,
    /// Whether something came since that may change what is shown.
    touched: bool,
    told: Option<Dots>,
    /// What it takes from the supply.
    amps: f64,
}

/// An SSD1306 named `name` with the address `address` (3Ch or 3Dh), on the usual module with
/// a panel of 128 by 64 dots.
pub fn ssd1306(name: impl Into<String>, nodes: &Ssd1306Nodes, address: u8) -> ModuleSystem {
    let input = |p| Watch {
        p,
        n: nodes.gnd,
        supply: None,
        rising: HIGH,
        falling: LOW,
    };
    let wiring = Wiring {
        vdd: nodes.vcc,
        gnd: nodes.gnd,
        works: WORKS,
        inputs: vec![input(nodes.scl), input(nodes.sda)],
        // (The bus's capacitance: an assumption, the sheet gives none.)
        outputs: vec![(nodes.sda, 10e-12), (nodes.vcc, 0.0)],
        volts: vec![(nodes.vcc, nodes.gnd)],
        resolution: 50e-9,
        too_low: None,
    };
    let chip = Module {
        chip: Ssd1306::new(address),
        powered: false,
        frame: 0.0,
        touched: true,
        told: None,
        amps: 0.0,
    };
    ModuleSystem::new(name.into(), wiring, Box::new(chip))
}

impl Module {
    fn next_frame(&self) -> f64 {
        self.frame + self.chip.frame()
    }

    /// Finds the supply's current for what is shown, and tells it if it changed.
    fn tell(&mut self, time: f64, io: &mut Io) {
        self.touched = false;
        let shown = self.chip.shown();
        // Each row is lit for its part of a frame, and the pump doubles the voltage, so it
        // takes twice the current (its losses are not in the sheet).
        let lit: u32 = shown.lit.iter().map(|byte| byte.count_ones()).sum();
        let row = f64::from(lit) / ROWS as f64;
        self.amps = match (self.powered && self.chip.on, self.chip.pump) {
            (false, _) => 0.0,
            (true, false) => LOGIC_AMPS,
            (true, true) => {
                let segments = 2.0 * row * SEGMENT_AMPS * self.chip.strength();
                LOGIC_AMPS + DRIVER_AMPS + segments
            }
        };
        if self.told.as_ref() != Some(&shown) {
            io.screens.push((time, Screen::Dots(shown.clone())));
            self.told = Some(shown);
        }
    }
}

impl Chip for Module {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, inputs: &[bool], _: &[f64], time: f64, _: &mut Io) {
        self.powered = on;
        self.chip.power_on(inputs[SDA], inputs[SCL]);
        self.frame = time;
        self.touched = true;
        // (Its sleep takes 10 µA at most, p. 48: none here.)
        self.amps = 0.0;
    }

    fn changed(&mut self, input: usize, inputs: &[bool], time: f64, io: &mut Io) {
        if input == SCL {
            self.touched |= self.chip.scl(inputs[SCL]);
        } else {
            self.chip.sda(inputs[SDA]);
        }
        let drive = if self.chip.pulls_sda() {
            Drive::Low(SDA_SIEMENS)
        } else {
            Drive::Off
        };
        io.drive(SDA_OUTPUT, drive, time + SDA_DELAY);
    }

    fn next_look(&self) -> Option<f64> {
        (self.touched || self.chip.is_scrolling()).then(|| self.next_frame())
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        let ended = self.next_frame() <= time;
        if self.chip.is_scrolling() {
            while self.next_frame() <= time {
                self.frame = self.next_frame();
                self.touched |= self.chip.next_frame();
            }
        } else if ended {
            // (At least one, whatever the rounding.)
            let frames = (time - self.frame) / self.chip.frame();
            self.frame += (frames + 1e-6).floor() * self.chip.frame();
        }
        // (Without its supply it goes dark at once.)
        if self.touched && (ended || self.told.is_none() || !self.powered) {
            self.tell(time, io);
        }
        if self.powered {
            io.draw(SUPPLY_OUTPUT, self.amps, volts[0], time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chip that is on, with its pump, set as a module's: column 0 at the left and row 0
    /// at the top.
    fn upright() -> Ssd1306 {
        let mut chip = Ssd1306::new(0x3C);
        commands(&mut chip, &[0x8D, 0x14, 0xA1, 0xC8, 0xAF]);
        chip
    }

    fn commands(chip: &mut Ssd1306, bytes: &[u8]) {
        for &byte in bytes {
            chip.take(false, byte);
        }
    }

    fn data(chip: &mut Ssd1306, bytes: &[u8]) {
        for &byte in bytes {
            chip.take(true, byte);
        }
    }

    /// The dots that are lit, as (column, row).
    fn lit(chip: &Ssd1306) -> Vec<(usize, usize)> {
        let shown = chip.shown();
        let all = (0..ROWS).flat_map(|y| (0..COLUMNS).map(move |x| (x, y)));
        all.filter(|&(x, y)| shown.is_lit(x, y)).collect()
    }

    /// Bytes on the bus as a master sends them; the acknowledges.
    fn transfer(chip: &mut Ssd1306, bytes: &[u8]) -> Vec<bool> {
        chip.sda(false);
        chip.scl(false);
        let mut acknowledges = Vec::new();
        for &byte in bytes {
            for bit in (0..8).rev() {
                chip.sda(byte >> bit & 1 == 1);
                chip.scl(true);
                chip.scl(false);
            }
            acknowledges.push(chip.pulls_sda());
            chip.sda(!chip.pulls_sda());
            chip.scl(true);
            chip.scl(false);
        }
        chip.sda(false);
        chip.scl(true);
        chip.sda(true);
        acknowledges
    }

    /// 8.1.5: with Co = 0 all that follows is of one kind; with Co = 1 one byte is, and
    /// another control byte follows. A command's parameters may come in another transfer.
    #[test]
    fn control_bytes_part_commands_from_data() {
        let mut chip = Ssd1306::new(0x3C);
        assert_eq!(transfer(&mut chip, &[0x7A, 0x00]), [false, false]);
        assert_eq!(transfer(&mut chip, &[0x78, 0x00, 0x8D]), [true; 3]);
        transfer(&mut chip, &[0x78, 0x00, 0x14, 0xA1, 0xC8]);
        transfer(&mut chip, &[0x78, 0x80, 0xAF, 0xC0, 0x01, 0x40, 0x02, 0xAE]);
        assert!(chip.on, "AEh after 40h is data");
        // Three bytes of data: 01h, 02h, AEh.
        let expected = [(0, 0), (1, 1), (2, 1), (2, 2), (2, 3), (2, 5), (2, 7)];
        let mut lit = lit(&chip);
        lit.sort_unstable();
        assert_eq!(lit, expected);
    }

    /// Fig. 10-1, 10-3 and 10-4 with the examples of 10.1.3: the address after each byte.
    #[test]
    fn the_address_moves_as_each_mode_says() {
        // Page: B2h, 03h, 10h is column 3 of page 2; it stays on the page, and starts again
        // at column 3.
        let mut chip = upright();
        commands(&mut chip, &[0xB2, 0x03, 0x10]);
        data(&mut chip, &[0; 125]);
        assert_eq!((chip.page, chip.column), (2, 3));
        // Horizontal, columns 2 to 125 and pages 1 to 6 (Fig. 10-5's).
        commands(&mut chip, &[0x20, 0x00, 0x21, 2, 125, 0x22, 1, 6]);
        assert_eq!((chip.page, chip.column), (1, 2));
        data(&mut chip, &[0; 124]);
        assert_eq!((chip.page, chip.column), (2, 2));
        data(&mut chip, &[0; 124 * 5]);
        assert_eq!((chip.page, chip.column), (1, 2));
        // Vertical.
        commands(&mut chip, &[0x20, 0x01]);
        data(&mut chip, &[0; 6]);
        assert_eq!((chip.page, chip.column), (1, 3));
        data(&mut chip, &[0; 6 * 123]);
        assert_eq!((chip.page, chip.column), (1, 2));
    }

    /// Tables 10-1 and 10-2 (pp. 38 and 39): the memory's row at each COM, for the scan, the
    /// multiplex ratio, the offset and the start line. `None` is a blank one.
    #[test]
    fn rows_come_out_as_in_tables_10_1_and_10_2() {
        type Case = (u8, u8, u8, u8, &'static [(usize, Option<usize>)]);
        #[rustfmt::skip]
        let cases: [Case; 12] = [
            (0xC0, 64, 8, 0, &[(0, Some(8)), (55, Some(63)), (56, Some(0)), (63, Some(7))]),
            (0xC0, 64, 0, 8, &[(0, Some(8)), (55, Some(63)), (56, Some(0)), (63, Some(7))]),
            (0xC0, 56, 0, 0, &[(0, Some(0)), (55, Some(55)), (56, None)]),
            (0xC0, 56, 8, 0, &[(0, Some(8)), (47, Some(55)), (48, None), (55, None), (56, Some(0)), (63, Some(7))]),
            (0xC0, 56, 0, 8, &[(0, Some(8)), (55, Some(63)), (56, None)]),
            (0xC8, 64, 0, 0, &[(0, Some(63)), (63, Some(0))]),
            (0xC8, 64, 8, 0, &[(0, Some(7)), (7, Some(0)), (8, Some(63)), (63, Some(8))]),
            (0xC8, 64, 0, 8, &[(0, Some(7)), (8, Some(63)), (63, Some(8))]),
            (0xC8, 48, 0, 0, &[(0, Some(47)), (47, Some(0)), (48, None)]),
            (0xC8, 48, 8, 0, &[(0, None), (7, None), (8, Some(47)), (55, Some(0)), (56, None)]),
            (0xC8, 48, 0, 8, &[(0, Some(55)), (47, Some(8)), (48, None)]),
            (0xC8, 48, 8, 16, &[(0, None), (8, Some(63)), (55, Some(16)), (56, None)]),
        ];
        for (scan, multiplex, offset, start, rows) in cases {
            let mut chip = Ssd1306::new(0x3C);
            commands(
                &mut chip,
                &[scan, 0xA8, multiplex - 1, 0xD3, offset, 0x40 | start],
            );
            for &(com, row) in rows {
                let what = format!("{scan:X} N={multiplex} O={offset} S={start} COM{com}");
                assert_eq!(chip.row(com), row, "{what}");
            }
        }
    }

    /// A1h turns only what is written after it (10.1.8), and C8h the picture at once
    /// (10.1.14).
    #[test]
    fn the_remap_is_of_the_data_and_the_scan_of_the_picture() {
        let mut chip = upright();
        data(&mut chip, &[1]);
        assert_eq!(lit(&chip), [(0, 0)]);
        commands(&mut chip, &[0xA0]);
        assert_eq!(lit(&chip), [(0, 0)]);
        data(&mut chip, &[1]);
        assert_eq!(lit(&chip), [(0, 0), (126, 0)]);
        commands(&mut chip, &[0xC0]);
        assert_eq!(lit(&chip), [(0, 63), (126, 63)]);
    }

    /// Table 10-3: with DAh 02h (sequential) this panel's lines come in the wrong order.
    #[test]
    fn a_wrong_com_setting_mixes_the_rows() {
        let mut chip = Ssd1306::new(0x3C);
        let order = |chip: &Ssd1306| [0, 1, 2, 3, 62, 63].map(|row| chip.line(row));
        assert_eq!(order(&chip), [0, 1, 2, 3, 62, 63]);
        commands(&mut chip, &[0xDA, 0x02]);
        assert_eq!(order(&chip), [0, 32, 1, 33, 31, 63]);
        commands(&mut chip, &[0xDA, 0x22]);
        assert_eq!(order(&chip), [32, 0, 33, 1, 63, 31]);
        commands(&mut chip, &[0xDA, 0x32]);
        assert_eq!(order(&chip), [1, 0, 3, 2, 63, 62]);
    }

    #[test]
    fn it_is_dark_without_its_pump_or_switched_off() {
        let mut chip = upright();
        commands(&mut chip, &[0xA5]);
        assert_eq!(lit(&chip).len(), COLUMNS * ROWS);
        for (off, on) in [([0x8D, 0x10], [0x8D, 0x14]), ([0xE3, 0xAE], [0xE3, 0xAF])] {
            commands(&mut chip, &off);
            assert!(lit(&chip).is_empty(), "{off:X?}");
            commands(&mut chip, &on);
            assert_eq!(lit(&chip).len(), COLUMNS * ROWS, "{on:X?}");
        }
        commands(&mut chip, &[0xA4]);
        assert!(lit(&chip).is_empty());
        commands(&mut chip, &[0xA7, 0x81, 0xFF]);
        assert_eq!(lit(&chip).len(), COLUMNS * ROWS);
        assert!((chip.shown().brightness - 1.0).abs() < 1e-12);
    }

    /// p. 22: a frame at the reset's settings is 54 clocks of 64 rows.
    #[test]
    fn a_frame_takes_what_its_clock_says() {
        let mut chip = Ssd1306::new(0x3C);
        assert!((chip.frame() - 54.0 * 64.0 / 370e3).abs() < 1e-12);
        commands(&mut chip, &[0xD5, 0x81, 0xD9, 0xF1, 0xA8, 31]);
        assert!((chip.frame() - 2.0 * 66.0 * 32.0 / 370e3).abs() < 1e-12);
    }

    /// Table 9-1 (p. 28): the frames of each interval.
    #[test]
    fn a_scroll_s_intervals_are_the_sheet_s() {
        for (code, frames) in [5, 64, 128, 256, 3, 4, 25, 2].into_iter().enumerate() {
            let mut chip = upright();
            commands(&mut chip, &[0x26, 0, 0, code as u8, 7, 0, 0xFF, 0x2F]);
            let first = (1..=300).find(|_| chip.next_frame());
            assert_eq!(first, Some(frames), "{code}");
        }
    }

    /// A3h: the rows above the area stay, and its first row comes back as its last; 2Ah is to the
    /// left, on its pages.
    #[test]
    fn a_scroll_upwards_keeps_the_fixed_rows() {
        let mut chip = upright();
        commands(&mut chip, &[0x20, 0x01]);
        data(&mut chip, &[1, 1]);
        assert_eq!(lit(&chip), [(0, 0), (0, 8)]);
        commands(&mut chip, &[0xA3, 8, 56, 0x2A, 0, 1, 7, 7, 1, 0x2F]);
        assert!(!chip.next_frame() && chip.next_frame());
        assert_eq!(lit(&chip), [(0, 0), (127, 63)]);
    }

    /// Table 9-2 (p. 33): D6 of the status is 1 with the display off.
    #[test]
    fn a_read_gives_whether_it_is_on() {
        for (command, status) in [(0xAE, 0x40), (0xAF, 0x00)] {
            let mut chip = Ssd1306::new(0x3C);
            commands(&mut chip, &[command]);
            transfer(&mut chip, &[]);
            chip.sda(false);
            chip.scl(false);
            for bit in (0..8).rev() {
                chip.sda(0x79 >> bit & 1 == 1);
                chip.scl(true);
                chip.scl(false);
            }
            chip.scl(true);
            chip.scl(false);
            let mut read = 0;
            for _ in 0..8 {
                read = read << 1 | u8::from(!chip.pulls_sda());
                chip.scl(true);
                chip.scl(false);
            }
            assert_eq!(read, status, "{command:X}");
        }
    }

    /// 10.2: one column at every step, around the edge, on its pages only.
    #[test]
    fn a_scroll_moves_a_column_at_each_step() {
        let mut chip = upright();
        commands(&mut chip, &[0x20, 0x00, 0x21, 0, 127, 0x22, 0, 7]);
        data(&mut chip, &[1]);
        commands(&mut chip, &[0xB1, 0x00]);
        data(&mut chip, &[1]);
        assert_eq!(lit(&chip), [(0, 0), (0, 8)]);
        // To the left, page 1, each 2 frames.
        commands(&mut chip, &[0x27, 0, 1, 7, 1, 0, 0xFF, 0x2F]);
        assert!(!chip.next_frame());
        assert!(chip.next_frame());
        assert_eq!(lit(&chip), [(0, 0), (127, 8)]);
        commands(&mut chip, &[0x2E]);
        assert!(!chip.next_frame() && !chip.next_frame());
        // To the right, and one row up, all of it.
        commands(&mut chip, &[0xA3, 0, 64, 0x29, 0, 0, 7, 7, 1, 0x2F]);
        assert!(!chip.next_frame());
        assert!(chip.next_frame());
        assert_eq!(lit(&chip), [(0, 7), (1, 63)]);
    }
}
