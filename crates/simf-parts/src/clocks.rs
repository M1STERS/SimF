//! The DS1307 and the DS3231, clocks with a calendar on an I2C bus.
//!
//! Sources: Dallas Semiconductor, "DS1307 64 x 8 Serial Real-Time Clock" (footer 100101), and
//! Maxim, "DS3231", 19-5170, Rev 10, 3/15; pages, tables and figures are theirs.
//!
//! They are on a module with a battery that was set before, and can be set again by hand during a
//! run, which a real one cannot: they start at the date and the time
//! they are given, running, and keep the time without their supply. A real one that was never
//! set starts at an undefined time (DS1307, p. 4) or with its flag OSF up (DS3231, p. 14).
//!
//! What the sheets do not give, and what is done here:
//!
//! - DS1307: writing the seconds starts the second anew, as p. 12 has it for the DS3231; its
//!   square wave is low in the first half of each period; the control register starts at 0 but
//!   for RS1 and RS0, and its memory at 0.
//! - The day of the week at the start: 1 is Sunday, as the libraries for them have it.
//! - DS3231: the alarms start at 0; BSY is up during a conversion; the aging offset is kept, and
//!   changes nothing (0.1 ppm a step, p. 14).
//! - Setting one by hand does not start a DS1307 that its program stopped (CH): that is the
//!   program's to do.
//! - DS3231: the pin 32kHz is not here, nor RST.

use simf_core::NodeId;

use crate::ModuleSystem;
use crate::device::{Device, I2cNodes, Levels, OWN_OUTPUT, system};
use crate::module::{Drive, Io};

/// Both answer at this address (DS1307 p. 7, DS3231 p. 17).
const ADDRESS: u8 = 0x68;
/// 0.4 V at 5 mA (DS1307, p. 9), and at 3 mA (DS3231, p. 2): at most, for SDA and SQW.
const DS1307_SIEMENS: f64 = 5e-3 / 0.4;
const DS3231_SIEMENS: f64 = 3e-3 / 0.4;
/// How often the DS3231 measures its temperature, and how long it takes (p. 13 and 4, typical).
const MEASURES_EVERY: f64 = 64.0;
const MEASURES_FOR: f64 = 0.125;
/// BSY comes up this long after a program asks for a conversion (p. 13).
const BUSY_AFTER: f64 = 2e-3;

/// How often it is looked at whether someone set the clock.
const LOOKS_EVERY: f64 = 0.1;

/// Whether the numbers YYYYMMDD and HHMMSS are a date and a time.
fn is_date(date: u32) -> bool {
    let (month, day) = ((date / 100 % 100) as u8, (date % 100) as u8);
    let year = date / 10_000;
    (2000..=2099).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days(month, (year % 100) as u8)).contains(&day)
}

fn is_time(time: u32) -> bool {
    time < 240_000 && time / 100 % 100 < 60 && time % 100 < 60
}

/// The date and the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Now {
    second: u8,
    minute: u8,
    /// From 0 to 23.
    hour: u8,
    /// Whether the hours are told as 1 to 12.
    twelve: bool,
    /// The day of the week, 1 to 7.
    day: u8,
    date: u8,
    month: u8,
    year: u8,
    /// The DS3231's century bit.
    century: bool,
}

/// The days of a month of the years 2000 to 2099.
fn days(month: u8, year: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Now {
    /// `date` is YYYYMMDD and `clock` HHMMSS, as decimal numbers.
    fn new(date: u32, clock: u32) -> Self {
        let two = |number: u32, place: u32| (number / place % 100) as u8;
        let mut now = Self {
            second: two(clock, 1),
            minute: two(clock, 100),
            hour: two(clock, 10_000),
            twelve: false,
            day: 1,
            date: two(date, 1),
            month: two(date, 100),
            year: two(date, 10_000),
            century: false,
        };
        // The 1st of January 2000 was a Saturday, 7.
        let years = u32::from(now.year);
        let months = (1..now.month).map(|m| u32::from(days(m, now.year)));
        let since = 365 * years + years.div_ceil(4) + months.sum::<u32>() + u32::from(now.date) - 1;
        now.day = ((6 + since) % 7) as u8 + 1;
        now
    }

    /// The next second.
    fn tick(&mut self) {
        let next = |value: &mut u8, last: u8, first: u8| {
            let over = *value >= last;
            *value = if over { first } else { *value + 1 };
            over
        };
        if next(&mut self.second, 59, 0)
            && next(&mut self.minute, 59, 0)
            && next(&mut self.hour, 23, 0)
        {
            next(&mut self.day, 7, 1);
            if next(&mut self.date, days(self.month, self.year), 1)
                && next(&mut self.month, 12, 1)
                && next(&mut self.year, 99, 0)
            {
                self.century = !self.century;
            }
        }
    }

    /// Its register `at`, 0 to 6 (the same in both, but for the century).
    fn register(&self, at: u8) -> u8 {
        match at {
            0 => bcd(self.second),
            1 => bcd(self.minute),
            2 => hours(self.hour, self.twelve),
            3 => self.day,
            4 => bcd(self.date),
            5 => bcd(self.month) | u8::from(self.century) << 7,
            _ => bcd(self.year),
        }
    }

    fn set_register(&mut self, at: u8, byte: u8) {
        match at {
            0 => self.second = number(byte & 0x7F),
            1 => self.minute = number(byte & 0x7F),
            2 => (self.hour, self.twelve) = read_hours(byte),
            3 => self.day = byte & 7,
            4 => self.date = number(byte & 0x3F),
            5 => {
                self.month = number(byte & 0x1F);
                self.century = byte & 0x80 != 0;
            }
            _ => self.year = number(byte),
        }
    }
}

fn bcd(value: u8) -> u8 {
    ((value / 10) << 4) | (value % 10)
}

fn number(bcd: u8) -> u8 {
    (bcd >> 4) * 10 + (bcd & 15)
}

/// The hours' register: bit 6 for 1 to 12, bit 5 for PM (or for 20).
fn hours(hour: u8, twelve: bool) -> u8 {
    if !twelve {
        return bcd(hour);
    }
    let shown = if hour.is_multiple_of(12) {
        12
    } else {
        hour % 12
    };
    0x40 | u8::from(hour >= 12) << 5 | bcd(shown)
}

fn read_hours(byte: u8) -> (u8, bool) {
    if byte & 0x40 == 0 {
        (number(byte & 0x3F), false)
    } else {
        let pm = byte >> 5 & 1;
        (number(byte & 0x1F) % 12 + 12 * pm, true)
    }
}

/// Which of the two, with what only it has.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Ds1307 {
        control: u8,
        memory: [u8; 56],
    },
    Ds3231 {
        /// The two alarms, 07h to 0Dh.
        alarms: [u8; 7],
        control: u8,
        /// The status's flags, A1F and A2F, with EN32kHz.
        status: u8,
        aging: u8,
        /// In quarters of a degree.
        temperature: i16,
        /// When the next conversion of its own ends.
        measured: f64,
        /// When the one ends that was asked for with CONV.
        asked: Option<f64>,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Clock {
    kind: Kind,
    now: Now,
    /// The time as it was at the last start, which is what is read.
    copy: Now,
    /// The oscillator runs (the DS1307's CH is low).
    runs: bool,
    /// When this second began.
    began: f64,
    pointer: u8,
    /// The next byte written is the pointer.
    points: bool,
    /// The time it has counted up to.
    at: f64,
    /// The voltages that stand for the date and the time it was set to, in half steps; `None`
    /// until it has seen them.
    told: Option<[f64; 2]>,
    looks: f64,
}

impl Clock {
    fn new(kind: Kind, date: u32, clock: u32) -> Self {
        let now = Now::new(date, clock);
        Self {
            kind,
            now,
            copy: now,
            runs: true,
            began: 0.0,
            pointer: 0,
            points: true,
            at: 0.0,
            told: None,
            looks: 0.0,
        }
    }

    /// Someone may have set the date or the time, at `volts`: 1 µV for each step of YYYYMMDD and
    /// of HHMMSS. (Half a step more is the same one, set once more.)
    fn look(&mut self, volts: &[f64], time: f64) {
        self.looks = time + LOOKS_EVERY;
        let told = [volts[0], volts[1]].map(|v| (2e6 * v).round());
        let [date, clock] = told.map(|t| (t / 2.0) as u32);
        let (date_is_set, time_is_set) = match self.told {
            Some(before) => (told[0] != before[0], told[1] != before[1]),
            // It was set before the start, and has been running since then.
            None => (true, true),
        };
        let set = Now::new(date, clock);
        if date_is_set && is_date(date) {
            (self.now.year, self.now.month) = (set.year, set.month);
            (self.now.date, self.now.day) = (set.date, set.day);
            self.now.century = false;
        }
        if time_is_set && is_time(clock) {
            (self.now.hour, self.now.minute, self.now.second) = (set.hour, set.minute, set.second);
            if self.told.is_some() {
                self.began = time;
            }
        }
        self.told = Some(told);
    }

    /// Counts the seconds up to `time`.
    fn catch_up(&mut self, time: f64) {
        self.at = time;
        while self.runs && time >= self.began + 1.0 {
            self.began += 1.0;
            self.now.tick();
            if let Kind::Ds3231 { alarms, status, .. } = &mut self.kind {
                *status |= matches(alarms, &self.now);
            }
        }
    }

    /// The registers it has: the pointer goes back to 0 after the last one.
    fn last(&self) -> u8 {
        match self.kind {
            Kind::Ds1307 { .. } => 0x3F,
            Kind::Ds3231 { .. } => 0x12,
        }
    }

    fn step_pointer(&mut self) {
        self.pointer = if self.pointer >= self.last() {
            0
        } else {
            self.pointer + 1
        };
        // (The DS3231's p. 11; the DS1307's sheet has only the start.)
        if self.pointer == 0 && matches!(self.kind, Kind::Ds3231 { .. }) {
            self.copy = self.now;
        }
    }

    fn register(&self, time: f64) -> u8 {
        let at = self.pointer;
        match (&self.kind, at) {
            (Kind::Ds1307 { .. }, 0) => self.copy.register(0) | u8::from(!self.runs) << 7,
            (Kind::Ds1307 { .. }, 5) => self.copy.register(5) & 0x1F,
            (_, 0..=6) => self.copy.register(at),
            (Kind::Ds1307 { control, .. }, 7) => *control,
            (Kind::Ds1307 { memory, .. }, _) => memory[usize::from(at) - 8],
            (Kind::Ds3231 { alarms, .. }, 7..=0x0D) => alarms[usize::from(at) - 7],
            (Kind::Ds3231 { control, asked, .. }, 0x0E) => control | u8::from(asked.is_some()) << 5,
            (
                Kind::Ds3231 {
                    status,
                    measured,
                    asked,
                    ..
                },
                0x0F,
            ) => {
                let own = time >= measured - MEASURES_FOR;
                let busy = asked.is_some_and(|end| time >= end - MEASURES_FOR + BUSY_AFTER);
                status | u8::from(own || busy) << 2
            }
            (Kind::Ds3231 { aging, .. }, 0x10) => *aging,
            (Kind::Ds3231 { temperature, .. }, 0x11) => (temperature >> 2) as u8,
            (Kind::Ds3231 { temperature, .. }, _) => (temperature << 6) as u8,
        }
    }

    fn set_register(&mut self, byte: u8, time: f64) {
        let at = self.pointer;
        if at <= 6 {
            self.now.set_register(at, byte);
            if at == 0 {
                // The countdown chain starts anew (DS3231, p. 12).
                self.began = time;
                if matches!(self.kind, Kind::Ds1307 { .. }) {
                    self.runs = byte & 0x80 == 0;
                }
            }
            return;
        }
        match (&mut self.kind, at) {
            (Kind::Ds1307 { control, .. }, 7) => *control = byte & 0x93,
            (Kind::Ds1307 { memory, .. }, _) => memory[usize::from(at) - 8] = byte,
            (Kind::Ds3231 { alarms, .. }, 7..=0x0D) => alarms[usize::from(at) - 7] = byte,
            (
                Kind::Ds3231 {
                    control,
                    asked,
                    measured,
                    ..
                },
                0x0E,
            ) => {
                *control = byte & 0xDF;
                if byte & 0x20 != 0 && asked.is_none() && time < *measured - MEASURES_FOR {
                    *asked = Some(time + MEASURES_FOR);
                }
            }
            // The flags are only cleared by a write (p. 14); OSF is one of them.
            (Kind::Ds3231 { status, .. }, 0x0F) => {
                *status = *status & byte & 0x83 | byte & 0x08;
            }
            (Kind::Ds3231 { aging, .. }, 0x10) => *aging = byte,
            _ => {}
        }
    }

    /// The square wave's half period, if there is one on SQW.
    fn half(&self) -> Option<f64> {
        let rate = |bits: u8, rates: [f64; 4]| rates[usize::from(bits & 3)];
        let hertz = match self.kind {
            Kind::Ds1307 { control, .. } => (control & 0x10 != 0 && self.runs)
                .then(|| rate(control, [1.0, 4096.0, 8192.0, 32768.0])),
            Kind::Ds3231 { control, .. } => {
                (control & 4 == 0).then(|| rate(control >> 3, [1.0, 1024.0, 4096.0, 8192.0]))
            }
        };
        hertz.map(|hertz| 0.5 / hertz)
    }

    /// The halves of the square wave since this second began.
    fn halves(&self, half: f64, time: f64) -> f64 {
        ((time - self.began) / half + 1e-6).floor()
    }

    /// Whether SQW is pulled low at `time`.
    fn pulls(&self, time: f64) -> bool {
        if let Some(half) = self.half() {
            // (It falls as the seconds go on: DS1307 p. 5; DS3231 p. 12 has it rise 500 ms
            // after a write.)
            return self.halves(half, time) % 2.0 == 0.0;
        }
        match self.kind {
            Kind::Ds1307 { control, .. } => control & 0x80 == 0,
            Kind::Ds3231 {
                control, status, ..
            } => control & status & 3 != 0,
        }
    }
}

/// The alarms' flags (A1F and A2F) that come up as the time becomes `now` (DS3231, Table 2).
fn matches(alarms: &[u8; 7], now: &Now) -> u8 {
    let masked = |byte: u8| byte & 0x80 != 0;
    let hour = |byte: u8| masked(byte) || read_hours(byte & 0x7F).0 == now.hour;
    let day = |byte: u8| {
        masked(byte)
            || if byte & 0x40 != 0 {
                byte & 15 == now.day
            } else {
                number(byte & 0x3F) == now.date
            }
    };
    let same = |byte: u8, value: u8| masked(byte) || number(byte) == value;
    let [s1, m1, h1, d1, m2, h2, d2] = *alarms;
    let first = same(s1, now.second) && same(m1, now.minute) && hour(h1) && day(d1);
    let second = now.second == 0 && same(m2, now.minute) && hour(h2) && day(d2);
    u8::from(first) | u8::from(second) << 1
}

impl Device for Clock {
    fn power(&mut self, _: bool, _: &[bool], volts: &[f64], time: f64) {
        if self.told.is_none() {
            self.look(&volts[1..], 0.0);
        }
        self.catch_up(time);
        // (The pointer goes back to 0: DS1307, p. 3.)
        self.pointer = 0;
        self.points = true;
        if let Kind::Ds3231 {
            temperature,
            measured,
            asked,
            ..
        } = &mut self.kind
        {
            // It has been running on its battery, so it has a temperature already.
            *temperature = quarters(volts[3]);
            *measured = time + MEASURES_EVERY;
            *asked = None;
        }
    }

    fn address(&self, _: &[bool]) -> u8 {
        ADDRESS
    }

    fn start(&mut self, time: f64) {
        self.catch_up(time);
        self.copy = self.now;
        self.points = true;
    }

    fn write(&mut self, byte: u8, time: f64) {
        self.catch_up(time);
        if std::mem::take(&mut self.points) {
            self.pointer = byte;
            if byte > self.last() {
                self.pointer = 0;
            }
            return;
        }
        self.set_register(byte, time);
        self.step_pointer();
    }

    fn read(&mut self, time: f64) -> u8 {
        self.catch_up(time);
        let byte = self.register(time);
        self.step_pointer();
        byte
    }

    /// DS1307: 200 µA at most with no transfer (p. 9), 1.5 mA in one. DS3231: 110 µA at most
    /// at 3.3 V (p. 2); 575 µA in a conversion that is asked for. (Its own, 125 ms in
    /// every 64 s, are left out.)
    fn amps(&self) -> f64 {
        match self.kind {
            Kind::Ds1307 { .. } => 200e-6,
            Kind::Ds3231 { asked: Some(_), .. } => 575e-6,
            Kind::Ds3231 { .. } => 110e-6,
        }
    }

    fn next_event(&self) -> Option<f64> {
        if let Some(half) = self.half() {
            return Some(self.began + half * (self.halves(half, self.at) + 1.0));
        }
        match self.kind {
            // An alarm may come with the next second.
            Kind::Ds3231 { control, .. } if control & 3 != 0 => Some(self.began + 1.0),
            _ => None,
        }
    }

    fn next_look(&self) -> Option<f64> {
        let conversion = match self.kind {
            Kind::Ds3231 {
                measured, asked, ..
            } => asked.map_or(measured, |end| end.min(measured)),
            Kind::Ds1307 { .. } => f64::INFINITY,
        };
        Some(self.looks.min(conversion))
    }

    /// (On its battery it can be set too.)
    fn next_rest(&self) -> Option<f64> {
        Some(self.looks)
    }

    fn rest(&mut self, time: f64, volts: &[f64]) {
        self.catch_up(time);
        self.look(&volts[1..], time);
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        self.catch_up(time);
        if self.looks <= time {
            self.look(&volts[1..], time);
        }
        if let Kind::Ds3231 {
            temperature,
            measured,
            asked,
            ..
        } = &mut self.kind
        {
            // (What is asked for does not move its own: p. 13.)
            if asked.is_some_and(|end| end <= time) {
                *temperature = quarters(volts[3]);
                *asked = None;
            }
            if *measured <= time {
                *temperature = quarters(volts[3]);
                *measured += MEASURES_EVERY;
            }
        }
        let siemens = match self.kind {
            Kind::Ds1307 { .. } => DS1307_SIEMENS,
            Kind::Ds3231 { .. } => DS3231_SIEMENS,
        };
        let drive = if self.pulls(time) {
            Drive::Low(siemens)
        } else {
            Drive::Off
        };
        io.drive(OWN_OUTPUT, drive, time);
    }
}

/// Quarters of a degree from the voltage that stands for a temperature: 10 mV each degree.
fn quarters(volts: f64) -> i16 {
    (400.0 * volts).round().clamp(-512.0, 511.0) as i16
}

/// A DS1307 named `name`. `sqw` is its SQW/OUT. The voltages of `date` and `clock` to its ground
/// are what it is set to: 1 µV for each step of the numbers YYYYMMDD and HHMMSS. When one changes,
/// it is set to that, and the other goes on.
/// It works from 1.25 times its battery (p. 3), 3 V here.
pub fn ds1307(
    name: impl Into<String>,
    nodes: &I2cNodes,
    sqw: NodeId,
    (date, clock): (NodeId, NodeId),
) -> ModuleSystem {
    let kind = Kind::Ds1307 {
        control: 0x03,
        memory: [0; 56],
    };
    let levels = Levels {
        works: (3.75, 3.74),
        high: 2.2,
        low: 0.8,
        of_supply: false,
        siemens: DS1307_SIEMENS,
    };
    let own: (&[_], &[_], &[_]) = (&[], &[sqw], &[(date, nodes.gnd), (clock, nodes.gnd)]);
    let clock = Clock::new(kind, 20_000_101, 0);
    system(name.into(), nodes, &levels, own, clock)
}

/// A DS3231 named `name`, set by `date` and `clock` as a [`ds1307`]. `sqw` is its INT/SQW,
/// and the voltage of `temperature` to its ground is the temperature, 10 mV each °C.
pub fn ds3231(
    name: impl Into<String>,
    nodes: &I2cNodes,
    (sqw, temperature): (NodeId, NodeId),
    (date, clock): (NodeId, NodeId),
) -> ModuleSystem {
    let kind = Kind::Ds3231 {
        alarms: [0; 7],
        control: 0x1C,
        status: 0x08,
        aging: 0,
        temperature: 0,
        measured: MEASURES_EVERY,
        asked: None,
    };
    let levels = Levels {
        works: (2.3, 2.29),
        high: 0.7,
        low: 0.3,
        of_supply: true,
        siemens: DS3231_SIEMENS,
    };
    let volts = [date, clock, temperature].map(|node| (node, nodes.gnd));
    let own: (&[_], &[_], &[_]) = (&[], &[sqw], &volts);
    let clock = Clock::new(kind, 20_000_101, 0);
    system(name.into(), nodes, &levels, own, clock)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The days of the week of known dates: 1 is Sunday.
    #[test]
    fn it_knows_the_day_of_the_week() {
        for (date, day) in [
            (20000101, 7), // Saturday
            (20000301, 4), // Wednesday
            (20240229, 5), // Thursday
            (20250101, 4), // Wednesday
            (20261228, 2), // Monday
        ] {
            assert_eq!(Now::new(date, 0).day, day, "{date}");
        }
    }

    /// The second after `date` and `clock`.
    fn after(date: u32, clock: u32) -> Now {
        let mut now = Now::new(date, clock);
        now.tick();
        now
    }

    #[test]
    fn the_calendar_knows_its_months() {
        for (date, next) in [
            (20240228, 20240229),
            (20240229, 20240301),
            (20250228, 20250301),
            (20250430, 20250501),
            (20250731, 20250801),
            (20251231, 20260101),
        ] {
            assert_eq!(after(date, 235959), Now::new(next, 0), "{date}");
        }
        assert_eq!(after(20250601, 95959), Now::new(20250601, 100000));
        // DS3231, p. 12: the century bit turns as the years go from 99 to 00.
        let now = after(20991231, 235959);
        assert_eq!((now.year, now.month, now.date), (0, 1, 1));
        assert_eq!(now.register(5), 0x81);
    }

    /// DS1307 p. 4, DS3231 p. 12: bit 6 for 12 hours, bit 5 for PM.
    #[test]
    fn it_tells_the_hours_of_12() {
        for (hour, byte) in [
            (0, 0x52),
            (1, 0x41),
            (11, 0x51),
            (12, 0x72),
            (13, 0x61),
            (23, 0x71),
        ] {
            assert_eq!(hours(hour, true), byte);
            assert_eq!(read_hours(byte), (hour, true));
        }
        assert_eq!(hours(23, false), 0x23);
        assert_eq!(read_hours(0x23), (23, false));
    }

    /// DS3231, Table 2: the masks are the highest bits; bit 6 of the last byte asks for the day
    /// of the week.
    #[test]
    fn the_alarms_match_what_is_not_masked() {
        // A Monday, 28.
        let now = |clock| Now::new(20261228, clock);
        let masked = 0x80;
        // The first: each second, at these seconds, minutes, hours, on this date and day.
        let first = |alarm: [u8; 4], clock| {
            let [s, m, h, d] = alarm;
            matches(&[s, m, h, d, 0x59, 0x23, 0x01], &now(clock)) & 1 == 1
        };
        assert!(first([masked; 4], 1));
        assert!(first([0x30, masked, masked, masked], 123430));
        assert!(!first([0x30, masked, masked, masked], 123431));
        assert!(first([0x30, 0x34, masked, masked], 123430));
        assert!(!first([0x30, 0x34, masked, masked], 123530));
        assert!(first([0x30, 0x34, 0x12, masked], 123430));
        // 12 as 12 PM.
        assert!(first([0x30, 0x34, 0x72, masked], 123430));
        assert!(!first([0x30, 0x34, 0x12, masked], 133430));
        assert!(first([0x30, 0x34, 0x12, 0x28], 123430));
        assert!(!first([0x30, 0x34, 0x12, 0x27], 123430));
        assert!(first([0x30, 0x34, 0x12, 0x42], 123430));
        assert!(!first([0x30, 0x34, 0x12, 0x43], 123430));
        // The second has no seconds: it comes at 00.
        let second = |alarm: [u8; 3], clock| {
            let [m, h, d] = alarm;
            matches(&[0x59, 0x59, 0x23, 0x01, m, h, d], &now(clock)) == 2
        };
        assert!(second([masked; 3], 700));
        assert!(!second([masked; 3], 701));
        assert!(second([0x07, masked, masked], 700));
        assert!(!second([0x08, masked, masked], 700));
        assert!(second([0x34, 0x12, 0x42], 123400));
        assert!(!second([0x34, 0x12, 0x43], 123400));
    }

    /// DS1307, p. 4 and 6: CH stops it, and its memory goes round from 3Fh to 00h.
    #[test]
    fn a_ds1307_can_be_stopped() {
        let kind = Kind::Ds1307 {
            control: 3,
            memory: [0; 56],
        };
        let mut chip = Clock::new(kind, 20261228, 100000);
        chip.start(5.5);
        for byte in [0, 0x80 | 0x20] {
            chip.write(byte, 5.5);
        }
        chip.start(9.0);
        chip.write(0, 9.0);
        assert_eq!(chip.read(9.0), 0xA0);
        chip.start(9.0);
        for byte in [0x3F, 0xAB, 0x15] {
            chip.write(byte, 9.0);
        }
        chip.start(11.1);
        chip.write(0x3F, 11.1);
        // Two seconds later than the 15 that were written.
        assert_eq!([chip.read(11.1), chip.read(11.1)], [0xAB, 0x17]);
    }

    fn a_ds3231() -> Clock {
        let kind = Kind::Ds3231 {
            alarms: [0; 7],
            control: 0x1C,
            status: 0x08,
            aging: 0,
            temperature: 100,
            measured: MEASURES_EVERY,
            asked: None,
        };
        Clock::new(kind, 20261228, 100000)
    }

    /// Register `at`, after writing `byte` to it if there is one.
    fn at(chip: &mut Clock, at: u8, byte: Option<u8>, time: f64) -> u8 {
        chip.start(time);
        chip.write(at, time);
        if let Some(byte) = byte {
            chip.write(byte, time);
            chip.start(time);
            chip.write(at, time);
        }
        chip.read(time)
    }

    /// DS3231, p. 14: a write clears a flag and never sets one.
    #[test]
    fn a_write_does_not_set_a_flag() {
        let mut chip = a_ds3231();
        assert_eq!(at(&mut chip, 0x0F, Some(0x8B), 0.5), 0x08);
        if let Kind::Ds3231 { status, .. } = &mut chip.kind {
            *status = 0x8B;
        }
        assert_eq!(at(&mut chip, 0x0F, Some(0x89), 0.5), 0x89);
        assert_eq!(at(&mut chip, 0x0F, Some(0x03), 0.5), 0x01);
    }

    /// DS3231, p. 13: CONV measures at once, and is up until that is done.
    #[test]
    fn it_measures_when_it_is_asked() {
        let mut chip = a_ds3231();
        let mut io = Io::new(3);
        chip.looks = 1e3;
        assert_eq!(chip.next_look(), Some(64.0));
        assert_eq!(at(&mut chip, 0x0E, Some(0x3C), 2.0), 0x3C);
        // BSY, 2 ms later.
        assert_eq!(at(&mut chip, 0x0F, None, 2.001), 0x08);
        assert_eq!(at(&mut chip, 0x0F, None, 2.003), 0x0C);
        assert_eq!(chip.next_look(), Some(2.125));
        chip.advance(2.125, &[3.3, 0.0, 0.0, 0.4075], &mut io);
        assert_eq!(at(&mut chip, 0x0E, None, 2.2), 0x1C);
        assert_eq!(at(&mut chip, 0x0F, None, 2.2), 0x08);
        // 40.75 °C.
        assert_eq!(
            [0x11, 0x12].map(|r| at(&mut chip, r, None, 2.2)),
            [40, 0xC0]
        );
        // Its own come every 64 s all the same.
        assert_eq!(chip.next_look(), Some(64.0));
        chip.advance(64.0, &[3.3, 0.0, 0.0, 0.1], &mut io);
        assert_eq!(at(&mut chip, 0x11, None, 64.1), 10);
        assert_eq!(chip.next_look(), Some(128.0));
    }

    /// Setting the date leaves the time as it goes on, and the other way round; what is no date
    /// is not taken; and half a step more sets the same again.
    #[test]
    fn it_can_be_set_while_it_runs() {
        let mut chip = a_ds3231();
        let mut io = Io::new(3);
        let mut look = |chip: &mut Clock, date: f64, clock: f64, time: f64| {
            assert!(chip.next_look() <= Some(time));
            let volts = [3.3, date * 1e-6, clock * 1e-6, 0.25];
            chip.advance(time, &volts, &mut io);
            let now = chip.now;
            let date = [now.year, now.month, now.date, now.day];
            (date, [now.hour, now.minute, now.second])
        };
        // It has run since 0, though it is first looked at now. (A Monday.)
        chip.told = None;
        chip.now.century = true;
        chip.power(true, &[], &[3.3, 20.261228, 0.183000, 0.25], 2.5);
        assert_eq!(
            look(&mut chip, 20261228.0, 183000.0, 2.5),
            ([26, 12, 28, 2], [18, 30, 2])
        );
        // The 29th of February 2028 is a Tuesday.
        assert!(!chip.now.century);
        chip.now.century = true;
        assert_eq!(
            look(&mut chip, 20280229.0, 183000.0, 3.2),
            ([28, 2, 29, 3], [18, 30, 3])
        );
        // The date clears the century bit, and the time leaves it.
        assert!(!chip.now.century);
        chip.now.century = true;
        assert_eq!(
            look(&mut chip, 20280229.0, 235958.0, 4.6),
            ([28, 2, 29, 3], [23, 59, 58])
        );
        assert!(chip.now.century);
        // The seconds go on from there: into the 1st of March.
        assert_eq!(
            look(&mut chip, 20280229.0, 235958.0, 6.5),
            ([28, 2, 29, 3], [23, 59, 59])
        );
        assert_eq!(
            look(&mut chip, 20280229.0, 235958.0, 6.7),
            ([28, 3, 1, 4], [0, 0, 0])
        );
        assert_eq!(
            look(&mut chip, 20280230.0, 246000.0, 7.0),
            ([28, 3, 1, 4], [0, 0, 0])
        );
        assert_eq!(
            look(&mut chip, 20280229.0, 235958.0, 8.0),
            ([28, 2, 29, 3], [23, 59, 58])
        );
        assert_eq!(
            look(&mut chip, 20280229.0, 235958.0, 9.5),
            ([28, 2, 29, 3], [23, 59, 59])
        );
        assert_eq!(
            look(&mut chip, 20280229.0, 235958.5, 9.7),
            ([28, 2, 29, 3], [23, 59, 58])
        );
    }
}
