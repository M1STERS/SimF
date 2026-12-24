//! What a component's lamp shows (`[[lamp]]`), from the voltage between its two pins:
//! lit while it is high (a board's power LED), or the colour an SK68XX addressable
//! LED's data sets (a board's RGB LED).
//!
//! **The SK68XX's data** (the DevKitM-1's LED is an SK68XXMINI-HS; Shenzhen Normand
//! Electronic, "SK68XXMINI-HS", SPC/SK68XX MINI-HS Rev. 04, p. 6, §12): each bit is a
//! high pulse, a 0 of 0.2 to 0.4 µs and a 1 of 0.62 to 1.0 µs, in a period of 1.20 µs or
//! more; 24 bits make a colour, green, red then blue, most significant bit first; a low
//! of more than 80 µs is the reset that ends a frame. The LED keeps the first 24 bits of
//! a frame (it passes the rest on to the next LED) and shows them at the reset.
//!
//! The decoder's rules (SimF's reading of those numbers): a high shorter than
//! [`ONE_FROM`] (0.51 µs, halfway between the longest 0 and the shortest 1, between which
//! the datasheet says nothing) is a 0, one up to [`ONE_UNTIL`] (1.0 µs) a 1; a longer high spoils the frame, which is then ignored
//! up to the next reset, unless it comes before the frame's first bit (the line idling
//! high, as the DevKit's pull-up holds IO8 until the program drives it). Edges are where
//! the voltage crosses the lamp's level, between the points of the run.

/// A high shorter than this is a 0, in seconds.
pub const ONE_FROM: f64 = 0.51e-6;
/// A high up to this is a 1; a longer one spoils the frame, in seconds.
pub const ONE_UNTIL: f64 = 1.0e-6;
/// A low at least this long is a reset, in seconds.
pub const RESET: f64 = 80e-6;

/// An SK68XX's colour, decoded from the points of the voltage on its data pin.
#[derive(Debug, Clone)]
pub struct Sk68 {
    level: f64,
    /// The last point.
    last: Option<(f64, f64)>,
    /// When the line last rose and fell.
    rose: Option<f64>,
    fell: Option<f64>,
    /// The frame's bits so far, the first in the highest place, and how many.
    bits: u32,
    count: u32,
    spoiled: bool,
    shown: Option<[u8; 3]>,
}

impl Sk68 {
    /// A decoder whose edges cross `level` volts.
    pub fn new(level: f64) -> Self {
        Sk68 {
            level,
            last: None,
            rose: None,
            fell: None,
            bits: 0,
            count: 0,
            spoiled: false,
            shown: None,
        }
    }

    /// Takes the next point, at time `t` (after the last) with voltage `v`.
    pub fn push(&mut self, t: f64, v: f64) {
        if let Some((t0, v0)) = self.last {
            let at = || {
                if v == v0 {
                    t
                } else {
                    t0 + (t - t0) * (self.level - v0) / (v - v0)
                }
            };
            if v0 < self.level && v >= self.level {
                let rise = at();
                if self.fell.is_some_and(|f| rise - f >= RESET) {
                    self.latch();
                }
                self.rose = Some(rise);
            } else if v0 >= self.level && v < self.level {
                let fall = at();
                if let Some(rose) = self.rose.take() {
                    let high = fall - rose;
                    if high > ONE_UNTIL {
                        // Within a frame it spoils it; before the first bit it is the
                        // idle line (a pull-up holding it high until the program
                        // drives it).
                        if self.count > 0 {
                            self.spoiled = true;
                        }
                    } else if self.count < 24 {
                        self.bits = (self.bits << 1) | u32::from(high >= ONE_FROM);
                        self.count += 1;
                    } else {
                        self.count += 1;
                    }
                }
                self.fell = Some(fall);
            }
        }
        // A low that has lasted a reset's time ends the frame now.
        if v < self.level && self.fell.is_some_and(|f| t - f >= RESET) {
            self.latch();
        }
        self.last = Some((t, v));
    }

    /// Ends the frame: its first 24 bits are shown if it had them and was not spoiled.
    fn latch(&mut self) {
        if self.count >= 24 && !self.spoiled {
            let [_, g, r, b] = self.bits.to_be_bytes();
            self.shown = Some([r, g, b]);
        }
        self.bits = 0;
        self.count = 0;
        self.spoiled = false;
    }

    /// The colour shown (red, green, blue), `None` before the first frame ends.
    pub fn color(&self) -> Option<[u8; 3]> {
        self.shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The points of a line driven with `bits` (each `true` a 1) from `t0`, at 3.3 V,
    /// with straight edges of 10 ns, then low until `end`.
    fn frame(t0: f64, bits: &[bool], end: f64) -> Vec<(f64, f64)> {
        let mut points = vec![(t0, 0.0)];
        let mut t = t0;
        for &one in bits {
            let high = if one { 0.6e-6 } else { 0.3e-6 };
            points.push((t + 10e-9, 3.3));
            points.push((t + high, 3.3));
            points.push((t + high + 10e-9, 0.0));
            t += 1.25e-6;
            points.push((t, 0.0));
        }
        points.push((end, 0.0));
        points
    }

    fn bits_of(g: u8, r: u8, b: u8) -> Vec<bool> {
        let word = (u32::from(g) << 16) | (u32::from(r) << 8) | u32::from(b);
        (0..24).rev().map(|k| word >> k & 1 == 1).collect()
    }

    fn decoded(points: &[(f64, f64)]) -> Option<[u8; 3]> {
        let mut d = Sk68::new(1.65);
        for &(t, v) in points {
            d.push(t, v);
        }
        d.color()
    }

    #[test]
    fn a_frame_shows_its_colour_at_the_reset() {
        let bits = bits_of(0x10, 0xA0, 0x05);
        // 24 bits end at 30 µs; the reset needs 80 µs of low after the last fall.
        let mut d = Sk68::new(1.65);
        for (t, v) in frame(0.0, &bits, 100e-6) {
            d.push(t, v);
        }
        assert_eq!(d.color(), None, "before the reset");
        d.push(110e-6, 0.0);
        // Green, red, blue on the line; red, green, blue shown.
        assert_eq!(d.color(), Some([0xA0, 0x10, 0x05]));
        // A second frame replaces it at its own reset.
        for (t, v) in frame(200e-6, &bits_of(0, 0, 0xFF), 400e-6) {
            d.push(t, v);
        }
        assert_eq!(d.color(), Some([0, 0, 0xFF]));
    }

    #[test]
    fn only_the_first_24_bits_are_kept_and_a_short_frame_is_dropped() {
        let mut bits = bits_of(0x01, 0x02, 0x03);
        bits.extend(bits_of(0xFF, 0xFF, 0xFF));
        assert_eq!(
            decoded(&frame(0.0, &bits, 200e-6)),
            Some([0x02, 0x01, 0x03])
        );
        assert_eq!(decoded(&frame(0.0, &bits[..23], 200e-6)), None);
    }

    #[test]
    fn a_high_too_long_spoils_the_frame_until_the_next_reset() {
        let mut points = frame(0.0, &bits_of(1, 2, 3), 20e-6);
        // A 2 µs high, then the rest of a frame: all ignored.
        points.retain(|p| p.0 < 15e-6);
        points.push((15e-6, 3.3));
        points.push((17e-6, 3.3));
        points.push((17.01e-6, 0.0));
        points.extend(frame(18e-6, &bits_of(9, 9, 9), 200e-6));
        assert_eq!(decoded(&points), None);
        // After that reset, a good frame shows.
        points.extend(frame(300e-6, &bits_of(4, 5, 6), 500e-6));
        assert_eq!(decoded(&points), Some([5, 4, 6]));
    }

    #[test]
    fn the_boundaries_of_a_bit_and_of_a_reset() {
        // The datasheet's longest 0 and its shortest and longest 1; then the decoder's
        // own boundary, and a high past the longest 1, which spoils.
        let pulse = |high: f64| {
            let mut points = Vec::new();
            for k in 0..24 {
                let t = k as f64 * 1.25e-6;
                points.extend([(t, 0.0), (t, 3.3), (t + high, 3.3), (t + high, 0.0)]);
            }
            points.push((200e-6, 0.0));
            decoded(&points)
        };
        for zero in [0.2e-6, 0.4e-6, 0.50e-6] {
            assert_eq!(pulse(zero), Some([0, 0, 0]), "{zero}");
        }
        for one in [0.52e-6, 0.62e-6, 0.99e-6] {
            assert_eq!(pulse(one), Some([0xFF, 0xFF, 0xFF]), "{one}");
        }
        assert_eq!(pulse(1.01e-6), None);
        // A low of 79 µs between two halves is no reset: the 48 bits are one frame.
        let mut points = frame(0.0, &bits_of(1, 1, 1)[..12], 15e-6 + 79e-6);
        points.extend(frame(15e-6 + 79e-6, &bits_of(1, 1, 1)[12..], 0.0));
        points.retain(|p| p.0 > 0.0 || p.1 == 0.0);
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points.push((400e-6, 0.0));
        assert_eq!(decoded(&points), Some([1, 1, 1]));
    }

    #[test]
    fn the_edges_are_where_the_line_crosses_the_level() {
        // Slow edges: 0.3 µs between points from 0 to 3.3 V; crossing 1.65 V halfway.
        // Each high is 0.6 µs between the crossings: a 1.
        let mut points = Vec::new();
        for k in 0..24 {
            let t = k as f64 * 1.25e-6;
            points.extend([
                (t, 0.0),
                (t + 0.3e-6, 3.3),
                (t + 0.6e-6, 3.3),
                (t + 0.9e-6, 0.0),
            ]);
        }
        points.push((200e-6, 0.0));
        assert_eq!(decoded(&points), Some([0xFF, 0xFF, 0xFF]));
    }

    #[test]
    fn a_crossing_is_read_between_the_points_whatever_the_slopes() {
        // Each bit rises in 10 ns and falls over 0.8 µs: high from 5 ns to 0.7 µs
        // between the crossings, 0.695 µs, a 1 (from point to point it would be
        // 0.29 µs, a 0, or 1.09 µs, spoiling the frame).
        let mut points = Vec::new();
        for k in 0..24 {
            let t = k as f64 * 1.25e-6;
            points.extend([
                (t, 0.0),
                (t + 10e-9, 3.3),
                (t + 0.3e-6, 3.3),
                (t + 1.1e-6, 0.0),
            ]);
        }
        points.push((200e-6, 0.0));
        assert_eq!(decoded(&points), Some([0xFF, 0xFF, 0xFF]));
    }

    #[test]
    fn a_reset_is_seen_at_the_next_rise_when_no_point_lies_in_the_low() {
        // The frame's last fall, then no point until the line is high again 170 µs
        // later: the low before that rise was a reset, and the frame shows.
        let mut points = frame(0.0, &bits_of(7, 8, 9), 30e-6);
        points.pop();
        points.push((200e-6, 3.3));
        assert_eq!(decoded(&points), Some([8, 7, 9]));
    }

    #[test]
    fn an_idle_high_line_before_the_first_frame_spoils_nothing() {
        // As on the DevKit: IO8 rises with its pull-up at power-up and stays high 5 ms,
        // until the program drives it low, and the first frame follows at once.
        let mut points = vec![(0.0, 0.0), (1e-6, 3.3), (5e-3, 3.3)];
        points.extend(frame(5e-3 + 10e-9, &bits_of(0x20, 0x40, 0x60), 6e-3));
        assert_eq!(decoded(&points), Some([0x40, 0x20, 0x60]));
    }
}
