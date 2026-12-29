//! Displays with a driver on two or three wires, and the infrared receiver with its remote, in
//! circuits, worked by sources as a program would work them.

use simf_core::{Dataset, Screen, ScreenEvent};
use simf_netlist::{RunSettings, parse, prepare, simulate};

/// The points of a run, what the window would be told of the screens, and the warnings.
fn run(netlist: &str) -> (Dataset, Vec<ScreenEvent>, Vec<String>) {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
    let spec = netlist.transient().unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut told = Vec::new();
    while !run.is_finished() {
        let next = run.time() + 1e-3;
        sim.advance(&mut run, next).unwrap();
        told.append(&mut run.take_screens());
    }
    let mut out = simulate(&netlist).unwrap();
    let data = out.runs.remove(0).datasets.remove(0);
    (data, told, out.warnings)
}

/// The value of `name` at `time`.
fn at(data: &Dataset, name: &str, time: f64) -> f64 {
    let t = &data.axis.as_ref().unwrap().values;
    let v = data.signal(name).unwrap_or_else(|| panic!("no {name}"));
    let k = t.partition_point(|&t| t < time).clamp(1, t.len() - 1);
    let (a, b) = (v.values[k - 1], v.values[k]);
    a + (b - a) * (time - t[k - 1]) / (t[k] - t[k - 1])
}

/// The brightness (of 255) of each light told last.
fn lights(told: &[ScreenEvent], part: &str) -> Vec<u8> {
    let last = (told.iter().rev()).find(|e| e.part.eq_ignore_ascii_case(part));
    match &last.unwrap_or_else(|| panic!("{part} told nothing")).screen {
        Screen::Lights(lights) => lights.iter().map(|light| light[0]).collect(),
        other => panic!("{other:?}"),
    }
}

/// A line's voltage as the points of a PWL source, with edges of 10 ns.
struct Line {
    points: String,
    level: f64,
}

impl Line {
    fn new(level: f64) -> Self {
        Self {
            points: format!("0 {level}"),
            level,
        }
    }

    fn set(&mut self, time: f64, level: f64) {
        if level != self.level {
            let (from, to) = (time * 1e6, time * 1e6 + 0.01);
            self.points += &format!(" {from:.3}u {} {to:.3}u {level}", self.level);
            self.level = level;
        }
    }
}

/// Words of 16 bits for a chain of MAX7219, each group shifted in and then taken by CS, at 1 MHz.
fn matrix(groups: &[&[u16]], high: f64, parts: &str) -> String {
    let (mut din, mut clk, mut cs) = (Line::new(0.0), Line::new(0.0), Line::new(high));
    let mut now = 1e-4;
    for group in groups {
        cs.set(now, 0.0);
        for bit in group
            .iter()
            .flat_map(|w| (0..16).rev().map(move |b| w >> b & 1))
        {
            din.set(now + 0.2e-6, f64::from(bit) * high);
            clk.set(now + 0.5e-6, high);
            clk.set(now + 1.0e-6, 0.0);
            now += 1e-6;
        }
        cs.set(now + 0.5e-6, high);
        now += 2e-6;
    }
    format!(
        "matrix\nVcc vcc 0 5\nVdin din 0 PWL({})\nVclk clk 0 PWL({})\nVcs cs 0 PWL({})\n\
         {parts}\n.tran 0 {}\n",
        din.points,
        clk.points,
        cs.points,
        now + 0.12
    )
}

/// Maxim's sheet, Table 1 (D15 first; the address, then the data), Tables 2 to 8 for the
/// registers, and p. 6: what comes in at DIN goes out at DOUT 16.5 clocks later, so of the two
/// words the second is the first chip's.
#[test]
fn a_chain_of_max7219_shows_each_its_words() {
    let both = |word: u16| [word, word];
    let on = [0x0C01, 0x0900, 0x0B07, 0x0A0F].map(both);
    let mut groups: Vec<&[u16]> = on.iter().map(|g| &g[..]).collect();
    // Digit 0 of the far chip: its left light. Digit 7 of the near one: its two at the right.
    groups.push(&[0x0180, 0x0803]);
    let parts = "X1 vcc 0 din cs clk next max7219_matrix\nX2 vcc 0 next cs clk 0 max7219_matrix";
    let (_, told, warnings) = run(&matrix(&groups, 5.0, parts));
    assert!(warnings.is_empty(), "{warnings:?}");
    let lit = |part| -> Vec<usize> {
        let lights = lights(&told, part);
        assert_eq!(lights.len(), 64);
        (0..64).filter(|&k| lights[k] > 0).collect()
    };
    assert_eq!(lit("X2:driver"), [0]);
    assert_eq!(lit("X1:driver"), [62, 63]);
}

/// Table of p. 3: a high is at least 3.5 V, so 3.3 V does nothing here, and it is said why.
#[test]
fn a_max7219_does_not_read_3_3_v() {
    let groups: [&[u16]; 2] = [&[0x0C01], &[0x0F01]];
    let part = "X1 vcc 0 din cs clk 0 max7219_matrix";
    let (_, told, warnings) = run(&matrix(&groups, 5.0, part));
    assert!(lights(&told, "X1:driver").iter().all(|&l| l > 0));
    assert!(warnings.is_empty(), "{warnings:?}");
    let (_, told, warnings) = run(&matrix(&groups, 3.3, part));
    assert!(told.iter().all(|e| match &e.screen {
        Screen::Lights(l) => l.iter().all(|l| *l == [0; 3]),
        _ => false,
    }));
    assert!(
        warnings.len() == 1 && warnings[0].contains("3.5 V"),
        "{warnings:?}"
    );
}

/// A program on two open-drain wires: CLK and DIO by switches to ground, a bit in 10 µs.
struct Wires {
    clk: Line,
    dio: Line,
    now: f64,
    acknowledges: Vec<f64>,
}

impl Wires {
    fn transfer(&mut self, bytes: &[u8]) {
        // (The levels are of the switches' gates: 5 pulls the wire low.)
        self.dio.set(self.now, 5.0);
        self.now += 5e-6;
        for byte in bytes {
            for bit in 0..9 {
                self.clk.set(self.now, 5.0);
                let low = bit < 8 && byte >> bit & 1 == 0;
                self.dio.set(self.now + 2e-6, if low { 5.0 } else { 0.0 });
                self.clk.set(self.now + 5e-6, 0.0);
                self.now += 10e-6;
            }
            self.acknowledges.push(self.now - 2e-6);
        }
        self.clk.set(self.now, 5.0);
        self.dio.set(self.now + 2e-6, 5.0);
        self.clk.set(self.now + 5e-6, 0.0);
        self.dio.set(self.now + 8e-6, 0.0);
        self.now += 20e-6;
    }
}

/// Titan's sheet: p. 3 and 4 for the transfers (lowest bit first, an acknowledge in the ninth
/// clock), p. 5 for the commands. "12:34" on a clock's display: the colon is the second digit's
/// point.
#[test]
fn a_tm1637_shows_its_digits_and_answers() {
    let mut wires = Wires {
        clk: Line::new(0.0),
        dio: Line::new(0.0),
        now: 1e-3,
        acknowledges: Vec::new(),
    };
    wires.transfer(&[0x40]);
    wires.transfer(&[0xC0, 0x06, 0x5B | 0x80, 0x4F, 0x66]);
    wires.transfer(&[0x8F]);
    let (data, told, _) = run(&format!(
        "clock\nVcc vcc 0 5\n.model pull SW(ron=20 roff=1T vt=2.5)\nVc c 0 PWL({})\nVd d 0 PWL({})\n\
         S1 clk 0 c 0 pull\nS2 dio 0 d 0 pull\nX1 clk dio vcc 0 tm1637_display\n.tran 0 0.13 0 0.1m\n",
        wires.clk.points, wires.dio.points
    ));
    let lights = lights(&told, "X1:driver");
    let segments = |digit: usize| {
        (0..8)
            .filter(|k| lights[8 * digit + k] > 0)
            .collect::<Vec<_>>()
    };
    // Segments a to g and the point: 1 is b c, 2 is a b d e g, 3 is a b c d g, 4 is b c f g.
    assert_eq!(segments(0), [1, 2]);
    assert_eq!(segments(1), [0, 1, 3, 4, 6, 7]);
    assert_eq!(segments(2), [0, 1, 2, 3, 6]);
    assert_eq!(segments(3), [1, 2, 5, 6]);
    assert_eq!(wires.acknowledges.len(), 7);
    for &time in &wires.acknowledges {
        let v = at(&data, "V(dio)", time);
        assert!(v < 0.6, "no acknowledge at {time}: {v} V");
    }
}

/// The transfers in V(out): each the bytes it says, or `None` for a repeat, and when it begins.
fn nec(data: &Dataset) -> Vec<(f64, Option<Vec<u8>>)> {
    let t = &data.axis.as_ref().unwrap().values;
    let v = &data.signal("V(out)").unwrap().values;
    let falls: Vec<f64> = (1..v.len())
        .filter(|&k| v[k - 1] > 2.5 && v[k] <= 2.5)
        .map(|k| t[k])
        .collect();
    let mut found: Vec<(f64, Option<Vec<u8>>)> = Vec::new();
    let mut bits = Vec::new();
    for pair in falls.windows(2) {
        match (pair[1] - pair[0]) * 1e3 {
            gap if (gap - 13.5).abs() < 0.1 => {
                bits.clear();
                found.push((pair[0], None));
            }
            gap if (gap - 11.25).abs() < 0.1 => found.push((pair[0], None)),
            gap if (gap - 1.125).abs() < 0.05 => bits.push(0),
            gap if (gap - 2.25).abs() < 0.05 => bits.push(1),
            gap => assert!(gap > 30.0, "{gap} ms between two bursts"),
        }
        if bits.len() == 32 {
            let byte = |b: &[u8]| b.iter().rev().fold(0, |byte, bit| byte << 1 | bit);
            found.last_mut().unwrap().1 = Some(bits.chunks(8).map(byte).collect());
            bits.clear();
        }
    }
    found
}

/// Vishay 80071, p. 2: a burst of 9 ms and 4.5 ms of pause; the address, its inverse, the command
/// and its inverse; 1.125 ms for a 0 and 2.25 ms for a 1; a transfer each 108 ms. The commands are
/// those of IRremote's `IRCommandMapping.h` for the KEYES remote.
#[test]
fn each_key_of_the_remote_sends_its_code() {
    let keys = [
        ("up", 0x46),
        ("down", 0x15),
        ("right", 0x43),
        ("left", 0x44),
        ("ok", 0x40),
        ("k1", 0x16),
        ("k2", 0x19),
        ("k3", 0x0D),
        ("k4", 0x0C),
        ("k5", 0x18),
        ("k6", 0x5E),
        ("k7", 0x08),
        ("k8", 0x1C),
        ("k9", 0x5A),
        ("k0", 0x52),
        ("star", 0x42),
        ("hash", 0x4A),
    ];
    for (key, command) in keys {
        let (data, ..) = run(&format!(
            "remote\nVcc vcc 0 5\nX1 out 0 vcc ir_receiver {key}=1\n.tran 0 0.09 0 0.1m\n"
        ));
        let found = nec(&data);
        assert_eq!(found.len(), 1, "{key}: {found:?}");
        let wanted = vec![0x00, 0xFF, command, !command];
        assert_eq!(found[0].1.as_ref(), Some(&wanted), "{key}");
    }
}

/// A held key goes on with NEC's repeat, and another address is sent as it is.
#[test]
fn a_held_key_repeats_every_108_ms() {
    let (data, ..) =
        run("remote\nVcc vcc 0 5\nX1 out 0 vcc ir_receiver k5=1 address=90\n.tran 0 0.35 0 0.1m\n");
    let found = nec(&data);
    assert_eq!(found.len(), 4, "{found:?}");
    assert_eq!(found[0].1.as_deref(), Some(&[90, !90, 0x18, !0x18][..]));
    for (k, (time, bytes)) in found.iter().enumerate().skip(1) {
        assert_eq!(bytes, &None);
        let late = time - found[0].0 - 0.108 * k as f64;
        assert!(late.abs() < 1e-5, "{late}");
    }
    // It idles high through its 30 kΩ, and is low in a burst.
    assert!(at(&data, "V(out)", 0.09) > 4.9);
    assert!(at(&data, "V(out)", found[0].0 + 4e-3) < 0.2);
}
