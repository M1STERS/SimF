//! SPI2 (HSPI) and SPI3 (VSPI) as masters, from their registers W0 to W15 (TRM v5.9,
//! chapter 20): what Arduino's `SPI` uses.
//!
//! **The times** are a real chip's, its own pins read by its processor at 100 kHz to 40 MHz
//! in the four modes. With T a clock period: the chip select falls T/2 after USR is set; the
//! first bit begins then too, or T later with CS_SETUP; each bit lasts T, the clock active
//! in its second half (first half with CPHA 1); the chip select rises at the last one's end,
//! and USR clears T later. A command, an address, dummy cycles, what is sent and what is read
//! follow one another; with DOUTDIN (full duplex) the first two are not sent, and what is
//! read comes with what is sent.
//!
//! Not modeled: DMA, the controllers as slaves, and two or four data lines.

use crate::chip::{TICK_HZ, Ticks};

const APB: Ticks = TICK_HZ / 80_000_000;

const USR: u32 = 1 << 18;
const TRANS_DONE: u32 = 1 << 4;

/// A transfer: its bits' times and what is on each.
#[derive(Debug, Clone)]
struct Transfer {
    start: Ticks,
    /// A clock period, and the part of it before the clock's edge in its middle.
    period: Ticks,
    half: Ticks,
    /// When the first bit begins, after `start`.
    lead: Ticks,
    /// What MOSI carries, bit by bit, then zeros to the last bit.
    out: Vec<bool>,
    bits: u64,
    /// Which bits are read.
    read: std::ops::Range<u64>,
    /// How many bits have been sampled.
    sampled: u64,
}

impl Transfer {
    fn end(&self) -> Ticks {
        self.start + self.lead + self.bits * self.period
    }

    fn sample_at(&self) -> Option<Ticks> {
        (self.sampled < self.bits)
            .then(|| self.start + self.lead + self.sampled * self.period + self.half)
    }

    /// The bit under way at `now` and how far into it.
    fn place(&self, now: Ticks) -> Option<(u64, Ticks)> {
        let t = now.checked_sub(self.start + self.lead)?;
        (t < self.bits * self.period).then(|| (t / self.period, t % self.period))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Spi {
    regs: [u32; 64],
    now: Option<Transfer>,
    /// MISO's level.
    pub(crate) miso: bool,
    pub(crate) warnings: Vec<String>,
}

impl Default for Spi {
    fn default() -> Self {
        let mut regs = [0; 64];
        // The registers' reset values: CTRL, CLOCK, USER, USER1, USER2, PIN.
        for (offset, value) in [
            (0x08, 0x0020_8000),
            (0x18, 0x8000_3043),
            (0x1c, 0x8000_0000),
            (0x20, 0x5c00_0007),
            (0x24, 0x7000_0000),
            (0x34, 0x0000_0006),
        ] {
            regs[offset / 4] = value;
        }
        Spi {
            regs,
            now: None,
            miso: false,
            warnings: Vec::new(),
        }
    }
}

/// The pins' levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lines {
    pub(crate) clock: bool,
    pub(crate) mosi: bool,
    pub(crate) select: [bool; 3],
}

impl Spi {
    fn reg(&self, offset: usize) -> u32 {
        self.regs[offset / 4]
    }

    /// The bit `k` of the registers' data: where it is, from W0's (or W8's) lowest bit.
    fn position(k: u64, lsb_first: bool, big_endian: bool, high_part: bool) -> usize {
        let (mut byte, bit) = (k as usize / 8, k as usize % 8);
        if big_endian {
            byte ^= 3;
        }
        let bit = if lsb_first { bit } else { 7 - bit };
        (byte * 8 + bit + if high_part { 256 } else { 0 }) % 512
    }

    pub(crate) fn load(&self, offset: u32) -> u32 {
        match offset {
            0x00 if self.now.is_some() => USR,
            0x00 => 0,
            _ => self.regs.get(offset as usize / 4).copied().unwrap_or(0),
        }
    }

    pub(crate) fn store(&mut self, offset: u32, value: u32, now: Ticks) {
        match offset {
            0x00 => {
                if value & USR != 0 && self.now.is_none() {
                    self.start(now);
                }
            }
            0x104 | 0x108 if value & 3 << 29 != 0 => {
                self.warn("with DMA, which SimF does not model: it sends its registers' data");
            }
            _ => {
                if let Some(r) = self.regs.get_mut(offset as usize / 4) {
                    *r = value;
                }
            }
        }
    }

    fn warn(&mut self, how: &str) {
        self.warnings
            .push(format!("the program uses an SPI controller {how}"));
    }

    fn start(&mut self, now: Ticks) {
        let user = self.reg(0x1c);
        if self.reg(0x38) & 1 << 30 != 0 {
            self.warn("as a slave, which SimF does not model: it transfers nothing");
            return;
        }
        // FWRITE_DUAL, FWRITE_QUAD and the two with the address; CTRL's FREAD ones.
        if user & 0xf << 12 != 0 || self.reg(0x08) & (0x3 << 23 | 1 << 20 | 1 << 14) != 0 {
            self.warn("with two or four data lines, which SimF does not model: it uses one");
        }
        let full = user & 1 != 0;
        let sends = user & 1 << 27 != 0;
        let reads = user & 1 << 28 != 0;
        let mut out = Vec::new();
        if !full {
            if user & 1 << 31 != 0 {
                let c = self.reg(0x24);
                // The low byte first, each from its highest bit.
                out.extend(
                    (0..=u64::from(c >> 28))
                        .map(|k| c >> Self::position(k, false, false, false) & 1 != 0),
                );
            }
            if user & 1 << 30 != 0 {
                let bits = (self.reg(0x20) >> 26) + 1;
                // The address's highest bit first (its next word is SLV_WR_STATUS).
                let address = u64::from(self.reg(0x04)) << 32 | u64::from(self.reg(0x30));
                out.extend((0..bits).map(|k| address >> (63 - k) & 1 != 0));
            }
            if user & 1 << 29 != 0 {
                out.extend((0..=self.reg(0x20) & 0xff).map(|_| false));
            }
        }
        let first = out.len() as u64;
        if sends {
            let (lsb, big) = (self.reg(0x08) & 1 << 26 != 0, user & 1 << 11 != 0);
            let bits = u64::from(self.reg(0x28) & 0xff_ffff) + 1;
            for k in 0..bits.min(512) {
                let at = Self::position(k, lsb, big, user & 1 << 25 != 0);
                out.push(self.reg(0x80 + at / 32 * 4) >> (at % 32) & 1 != 0);
            }
        }
        let read = if !reads {
            0..0
        } else {
            // (In full duplex the length is what is sent; the chip was not asked with two.)
            let bits = u64::from(self.reg(if full && sends { 0x28 } else { 0x2c }) & 0xff_ffff) + 1;
            let from = if full { first } else { out.len() as u64 };
            from..from + bits.min(512)
        };
        let clock = self.reg(0x18);
        let (period, half) = if clock >> 31 != 0 {
            (APB, APB / 2)
        } else {
            // CLKDIV_PRE + 1 times CLKCNT_N + 1, active for CLKCNT_H + 1 of them.
            let pre = Ticks::from(clock >> 18 & 0x1fff) + 1;
            let n = Ticks::from(clock >> 12 & 63) + 1;
            let h = (Ticks::from(clock >> 6 & 63) + 1).min(n);
            if n == 1 {
                (pre * APB, pre * APB / 2)
            } else {
                (pre * n * APB, pre * (n - h).max(1) * APB)
            }
        };
        self.now = Some(Transfer {
            start: now,
            period,
            half,
            lead: period / 2 + if user & 1 << 5 != 0 { period } else { 0 },
            bits: (out.len() as u64).max(read.end),
            out,
            read,
            sampled: 0,
        });
    }

    /// The levels of its pins at `now`.
    pub(crate) fn lines(&self, now: Ticks) -> Lines {
        let pin = self.reg(0x34);
        let idle = pin & 1 << 29 != 0;
        // CPHA is CK_OUT_EDGE, the other way round where the clock idles high.
        let late = (self.reg(0x1c) & 1 << 7 != 0) != idle;
        let (mut clock, mut mosi, mut selected) = (idle, false, false);
        if let Some(t) = &self.now {
            selected = now >= t.start + t.period / 2 && now < t.end();
            if let Some((k, within)) = t.place(now) {
                clock = idle != ((within >= t.half) != late);
                mosi = t.out.get(k as usize).copied().unwrap_or(false);
            }
        }
        Lines {
            clock,
            mosi,
            // CSn_DIS, and MASTER_CS_POL, which makes one active high.
            select: std::array::from_fn(|n| {
                let active = selected && pin >> n & 1 == 0;
                active == (pin >> (6 + n) & 1 != 0)
            }),
        }
    }

    pub(crate) fn next_event(&self, now: Ticks) -> Option<Ticks> {
        let t = self.now.as_ref()?;
        let first = t.start + t.lead;
        let edge = [t.start + t.period / 2, first, t.end()]
            .into_iter()
            .filter(|&e| e > now)
            .min();
        let within = t.place(now).map(|(k, within)| {
            let bit = first + k * t.period;
            bit + if within < t.half { t.half } else { t.period }
        });
        [edge, within, t.sample_at(), Some(t.end() + t.period)]
            .into_iter()
            .flatten()
            .min()
    }

    pub(crate) fn advance(&mut self, now: Ticks) {
        let Some(mut t) = self.now.take() else {
            return;
        };
        let user = self.reg(0x1c);
        let (lsb, big) = (self.reg(0x08) & 1 << 25 != 0, user & 1 << 10 != 0);
        while t.sample_at().is_some_and(|at| at <= now) {
            if t.read.contains(&t.sampled) {
                let k = t.sampled - t.read.start;
                let at = Self::position(k, lsb, big, user & 1 << 24 != 0);
                let word = &mut self.regs[(0x80 + at / 32 * 4) / 4];
                *word = *word & !(1 << (at % 32)) | u32::from(self.miso) << (at % 32);
            }
            t.sampled += 1;
        }
        if now >= t.end() + t.period {
            self.regs[0x38 / 4] |= TRANS_DONE;
        } else {
            self.now = Some(t);
        }
    }

    pub(crate) fn requests(&self) -> bool {
        // SLAVE's TRANS_DONE and its enable.
        self.reg(0x38) & (TRANS_DONE | TRANS_DONE << 5) == TRANS_DONE | TRANS_DONE << 5
    }
}

impl super::unit::Timed for Spi {
    fn due(&self, now: Ticks) -> Option<Ticks> {
        self.next_event(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 200 kHz: 5 us a bit.
    const T: Ticks = TICK_HZ / 200_000;

    fn controller(user: u32, pin: u32) -> Spi {
        let mut s = Spi::default();
        for (offset, value) in [
            (0x08, 0),
            (0x18, 0x031c_1001),
            (0x1c, user),
            (0x20, 5 << 26 | 2),
            (0x24, 3 << 28 | 0xca),
            (0x04, 0xb400_0000),
            (0x28, 7),
            (0x2c, 7),
            (0x34, pin),
            (0x80, 0xffff_ff55),
        ] {
            s.store(offset, value, 0);
        }
        s
    }

    /// Each change of the clock, MOSI and CS0, in half periods, until USR clears, with
    /// MISO wired to MOSI.
    fn run(mut s: Spi) -> (Vec<(Ticks, String)>, Ticks, u32) {
        let show = |s: &Spi, at| {
            let l = s.lines(at);
            [l.clock, l.mosi, l.select[0]].map(|b| if b { '1' } else { '0' })
        };
        let mut last = show(&s, 0);
        s.store(0, USR, 0);
        let (mut edges, mut now) = (Vec::new(), 0);
        while let Some(at) = s.next_event(now) {
            now = at;
            // MISO is sampled as it was before this edge's changes.
            s.advance(now);
            let l = show(&s, now);
            s.miso = l[1] == '1';
            if l != last {
                edges.push((now * 2 / T, l.iter().collect()));
                last = l;
            }
        }
        (edges, now * 2 / T, s.load(0x80))
    }

    fn list(edges: &str) -> Vec<(Ticks, String)> {
        let one = |e: &str| {
            let (at, levels) = e.split_once(':').unwrap();
            (at.parse().unwrap(), levels.to_string())
        };
        edges.split(' ').map(one).collect()
    }

    /// 0x55 in the four modes (USER and PIN as Arduino's `SPI` sets them, with the chip
    /// select's setup), as a real ESP32 made it: its times, 2.5 us apart, as counts of half
    /// periods. In mode 0 it showed 2720 ns, 10283, 12745, 15208..., and USR clear at 52662.
    #[test]
    fn the_four_modes_make_a_real_chip_s_edges() {
        let mode = |user, pin| {
            let (edges, end, read) = run(controller(user, pin));
            assert_eq!(read, 0xffff_ff55, "what it sent comes back");
            assert_eq!(end, 21);
            edges
        };
        let zero = "1:000 4:100 5:010 6:110 7:000 8:100 9:010 10:110 11:000 12:100 13:010 14:110 \
                    15:000 16:100 17:010 18:110 19:001";
        assert_eq!(mode(0x1800_0031, 6), list(zero));
        let one = "1:000 3:100 4:000 5:110 6:010 7:100 8:000 9:110 10:010 11:100 12:000 13:110 \
                   14:010 15:100 16:000 17:110 18:010 19:001";
        assert_eq!(mode(0x1800_00b1, 6), list(one));
        let two = "1:100 4:000 5:110 6:010 7:100 8:000 9:110 10:010 11:100 12:000 13:110 14:010 \
                   15:100 16:000 17:110 18:010 19:101";
        assert_eq!(mode(0x1800_00b1, 1 << 29 | 6), list(two));
        let three = "1:100 3:000 4:100 5:010 6:110 7:000 8:100 9:010 10:110 11:000 12:100 13:010 \
                     14:110 15:000 16:100 17:010 18:110 19:101";
        assert_eq!(mode(0x1800_0031, 1 << 29 | 6), list(three));
    }

    /// Without CS_SETUP the bits begin with the chip select, and all ends a period sooner.
    #[test]
    fn without_a_setup_time_the_first_bit_comes_sooner() {
        let (edges, end, _) = run(controller(0x1800_0001, 6));
        assert_eq!(edges[..3], list("1:000 2:100 3:010"));
        assert_eq!((edges.last().unwrap().0, end), (17, 19));
    }

    /// One way at a time: a command (4 bits of 0xca), an address (6 of 0xb4000000), three
    /// dummy cycles, 0x55 sent, then 8 bits read: what MOSI had at each rise of the clock on
    /// the real chip. In full duplex the command is not sent.
    #[test]
    fn the_phases_follow_one_another() {
        let bits = |user| {
            let (edges, end, _) = run(controller(user, 6));
            let high = edges.iter().filter(|e| e.1.starts_with('1'));
            let bits: String = high.map(|e| &e.1[1..2]).collect();
            (bits, end)
        };
        let sent = "1100".to_string() + "101101" + "000" + "01010101";
        assert_eq!(bits(0xe800_0030), (sent.clone(), 2 * 21 + 5));
        assert_eq!(bits(0xf800_0030), (sent + "00000000", 2 * 29 + 5));
        assert_eq!(bits(0x9800_0031), ("01010101".into(), 21));
    }

    /// CTRL's WR_BIT_ORDER and USER's WR_BYTE_ORDER: the
    /// lowest bit first, and the word's highest byte first.
    #[test]
    fn the_orders_of_bits_and_bytes() {
        let sent = |ctrl, user: u32| {
            let mut s = controller(0x0800_0001 | user, 6);
            s.store(0x08, ctrl, 0);
            s.store(0x28, 31, 0);
            s.store(0x80, 0x1234_56a7, 0);
            let (edges, ..) = run(s);
            let high = edges.iter().filter(|e| e.1.starts_with('1'));
            let bits: String = high.map(|e| &e.1[1..2]).collect();
            u32::from_str_radix(&bits, 2).unwrap()
        };
        assert_eq!(sent(0, 0), 0xa756_3412);
        assert_eq!(sent(0, 1 << 11), 0x1234_56a7);
        assert_eq!(sent(1 << 26, 0), 0x1234_56a7_u32.reverse_bits());
    }

    /// TRANS_DONE comes with the transfer's end, and interrupts where TRANS_INTEN lets it.
    #[test]
    fn a_transfer_s_end_interrupts() {
        let mut s = controller(0x1800_0001, 6);
        s.store(0x38, 1 << 9, 0);
        s.store(0, USR, 0);
        let mut now = 0;
        while let Some(at) = s.next_event(now) {
            assert!(!s.requests());
            now = at;
            s.advance(now);
        }
        assert!(s.requests());
        s.store(0x38, 1 << 9, now);
        assert!(!s.requests());
    }
}
