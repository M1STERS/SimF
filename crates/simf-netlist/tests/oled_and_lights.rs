//! Modules with a chip inside, in circuits, worked by sources as a program would work them:
//! the OLED display and the lights of any colour.

use simf_core::{Dataset, Dots, Screen, ScreenEvent};
use simf_netlist::{ParseOptions, RunSettings, Simulation, parse, parse_with, prepare, simulate};

fn run(netlist: &str) -> Simulation {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"))
}

/// What the window would be told of the screens, as it takes it in pieces of 1 ms.
fn screens(netlist: &str) -> Vec<ScreenEvent> {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
    let spec = netlist.transient().unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut told = Vec::new();
    for piece in 1.. {
        sim.advance(&mut run, f64::from(piece) * 1e-3).unwrap();
        told.append(&mut run.take_screens());
        if run.is_finished() {
            break;
        }
    }
    told
}

/// The value of `name` at `time`.
fn at(data: &Dataset, name: &str, time: f64) -> f64 {
    let t = &data.axis.as_ref().unwrap().values;
    let v = data.signal(name).unwrap_or_else(|| panic!("no {name}"));
    let k = t.partition_point(|&t| t < time).clamp(1, t.len() - 1);
    let (a, b) = (v.values[k - 1], v.values[k]);
    a + (b - a) * (time - t[k - 1]) / (t[k] - t[k - 1])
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
            self.points += &format!(" {from:.4}u {} {to:.4}u {level}", self.level);
            self.level = level;
        }
    }
}

/// An I2C master at 400 kHz: SCL and SDA from sources of 3.3 V, each through 1 kΩ.
struct Master {
    scl: Line,
    sda: Line,
    now: f64,
    /// The middle of each acknowledge's clock.
    acknowledges: Vec<f64>,
}

impl Master {
    fn new() -> Self {
        Self {
            scl: Line::new(3.3),
            sda: Line::new(3.3),
            now: 1e-3,
            acknowledges: Vec::new(),
        }
    }

    /// A quarter of a clock's 2.5 µs.
    fn wait(&mut self) {
        self.now += 0.625e-6;
    }

    fn clock(&mut self) {
        self.wait();
        self.scl.set(self.now, 3.3);
        self.wait();
        self.wait();
        self.scl.set(self.now, 0.0);
        self.wait();
    }

    fn send(&mut self, bytes: &[u8]) {
        self.sda.set(self.now, 0.0);
        self.wait();
        self.scl.set(self.now, 0.0);
        self.wait();
        for &byte in bytes {
            for bit in (0..8).rev() {
                self.sda.set(self.now, f64::from(byte >> bit & 1) * 3.3);
                self.clock();
            }
            self.sda.set(self.now, 3.3);
            self.acknowledges.push(self.now + 1.25e-6);
            self.clock();
        }
        self.sda.set(self.now, 0.0);
        self.wait();
        self.scl.set(self.now, 3.3);
        self.wait();
        self.sda.set(self.now, 3.3);
        self.now += 5e-6;
    }

    /// The circuit with the display, for `more` seconds after the last byte.
    fn netlist(&self, vcc: f64, options: &str, more: f64) -> String {
        format!(
            "t\nVCC vcc 0 {vcc}\nVC c 0 PWL({})\nRC c scl 1k\nVD d 0 PWL({})\nRD d sda 1k\n\
             X1 0 vcc scl sda oled_128x64 {options}\n.tran 0 {}\n",
            self.scl.points,
            self.sda.points,
            self.now + more
        )
    }
}

fn lit(shown: &Dots) -> Vec<(usize, usize)> {
    let all = (0..shown.rows).flat_map(|y| (0..shown.columns).map(move |x| (x, y)));
    all.filter(|&(x, y)| shown.is_lit(x, y)).collect()
}

/// The start of a sketch's library: the pump, column 0 at the left and row 0 at the top, on.
const START: [u8; 7] = [0x78, 0x00, 0x8D, 0x14, 0xA1, 0xC8, 0xAF];

/// 8.1.5 and 10.1: what the bus brings is on the panel, upright, from 5 V and from 3.3 V, and
/// each byte is acknowledged.
#[test]
fn the_oled_shows_what_the_bus_brings() {
    let mut master = Master::new();
    master.send(&START);
    master.send(&[0x78, 0x40, 0x81, 0x02]);
    for vcc in [5.0, 3.3] {
        let netlist = master.netlist(vcc, "", 30e-3);
        let told = screens(&netlist);
        assert_eq!(told[0].part, "X1:oled");
        let last = told.last().unwrap();
        let shown = last.screen.dots().unwrap();
        assert_eq!((shown.columns, shown.rows), (128, 64));
        assert_eq!(lit(shown), [(0, 0), (1, 1), (0, 7)], "at {vcc} V");
        assert!((shown.brightness - 127.0 / 255.0).abs() < 1e-9);
        let out = run(&netlist);
        let data = &out.runs[0].datasets[0];
        for &time in &master.acknowledges {
            let sda = at(data, "V(sda)", time);
            assert!(sda < 0.2 * 3.3, "{sda} V at {time}");
        }
    }
}

/// The other address is not its own, until it is chosen.
#[test]
fn the_oled_answers_to_its_address() {
    let mut master = Master::new();
    master.send(&[0x7A, 0x00, 0xE3]);
    for (options, answers) in [("", false), ("address=x3D", true)] {
        let out = run(&master.netlist(5.0, options, 1e-3));
        let sda = at(&out.runs[0].datasets[0], "V(sda)", master.acknowledges[0]);
        assert_eq!(sda < 0.66, answers, "{options}: {sda} V");
    }
}

/// Told once a frame at most (54 clocks of 64 rows at 370 kHz, 9.34 ms) however many bytes
/// come; and the supply gives the current of what is lit: with every dot, the 128 segments'
/// 100 µA at the contrast's 127/255, twice for the pump, and the chip's own 0.91 mA.
#[test]
fn the_oled_shows_and_draws_current_frame_by_frame() {
    let mut master = Master::new();
    master.send(&START);
    master.send(&[0x78, 0x00, 0x20, 0x00]);
    for _ in 0..8 {
        master.send(&[&[0x78, 0x40][..], &[0xFF; 128]].concat());
    }
    master.send(&[0x78, 0x00, 0xA5]);
    let netlist = master.netlist(5.0, "", 30e-3);
    let told = screens(&netlist);
    let frame = 54.0 * 64.0 / 370e3;
    for pair in told[1..].windows(2) {
        let frames = (pair[1].time - pair[0].time) / frame;
        assert!(
            (frames - frames.round()).abs() < 1e-3 && frames > 0.5,
            "{frames}"
        );
    }
    assert!(told.len() > 3, "the picture comes in several frames");
    assert_eq!(lit(told.last().unwrap().screen.dots().unwrap()).len(), 8192);
    let out = run(&netlist);
    let data = &out.runs[0].datasets[0];
    let amps = -at(data, "I(VCC)", master.now + 25e-3);
    let expected = 0.91e-3 + 2.0 * 128.0 * 100e-6 * 127.0 / 255.0;
    assert!((amps - expected).abs() < 1e-5, "{amps} A, not {expected}");
    assert!(-at(data, "I(VCC)", 0.5e-3) < 1e-6, "off at first");
}

/// Switched on with nothing lit it takes the current of its logic and its drivers.
#[test]
fn a_dark_oled_that_is_on_draws_its_own_current() {
    let mut master = Master::new();
    master.send(&START);
    let out = run(&master.netlist(5.0, "", 30e-3));
    let amps = -at(&out.runs[0].datasets[0], "I(VCC)", master.now + 25e-3);
    assert!((amps - 0.91e-3).abs() < 1e-5, "{amps}");
}

/// Without its supply it goes dark, and comes back with nothing set.
#[test]
fn the_oled_forgets_without_its_supply() {
    let mut master = Master::new();
    master.send(&START);
    master.send(&[0x78, 0x00, 0xA5]);
    let end = master.now;
    let netlist = master.netlist(5.0, "", 60e-3).replace(
        "VCC vcc 0 5",
        &format!(
            "VCC vcc 0 PWL(0 5 {} 5 {} 0 {} 0 {} 5)",
            end + 20e-3,
            end + 21e-3,
            end + 30e-3,
            end + 31e-3
        ),
    );
    let told = screens(&netlist);
    let lit_at = |time: f64| {
        let last = told.iter().rfind(|e| e.time <= time).unwrap();
        lit(last.screen.dots().unwrap()).len()
    };
    assert_eq!(lit_at(end + 19e-3), 8192);
    assert_eq!(lit_at(end + 21e-3), 0);
    assert_eq!(lit_at(end + 60e-3), 0);
}

/// The data line of lights: each colour's 24 bits with the sheet's times (p. 3), from 1 ms.
fn data(colours: &[[u8; 3]], high: f64) -> (String, f64) {
    let (mut line, mut now) = (Line::new(0.0), 1e-3);
    for &[r, g, b] in colours {
        for byte in [g, r, b] {
            for bit in (0..8).rev() {
                let one = byte >> bit & 1 == 1;
                line.set(now, high);
                line.set(now + if one { 0.8e-6 } else { 0.4e-6 }, 0.0);
                now += 1.25e-6;
            }
        }
    }
    (line.points, now)
}

fn lights(event: &ScreenEvent) -> &[[u8; 3]] {
    event.screen.lights().unwrap()
}

/// Nine colours for a strip of eight: the ninth goes on to the light after it. All change
/// 50 µs after the last bit.
#[test]
fn lights_take_their_colours_and_pass_on_the_rest() {
    let colours: Vec<[u8; 3]> = (0..9).map(|k| [k * 20, 255 - k * 20, 0x55 ^ k]).collect();
    let (points, end) = data(&colours, 5.0);
    let netlist = format!(
        "t\nVCC vcc 0 5\nVD din 0 PWL({points})\nX1 vcc din 0 next ws2812_strip_8\n\
         X2 vcc next 0 open ws2812\n.tran 0 2m\n"
    );
    let told = screens(&netlist);
    let last = |part: &str| told.iter().rfind(|e| e.part == part).unwrap();
    assert_eq!(lights(last("X1:leds")), &colours[..8]);
    assert_eq!(lights(last("X2:leds")), &colours[8..]);
    let changes: Vec<_> = told.iter().filter(|e| e.part == "X1:leds").collect();
    assert_eq!(changes.len(), 2, "dark, then all at once");
    // The ninth's bits are not the strip's, but its line stays busy with them. The last bit
    // ends with its low: it fell 0.45 µs or 0.85 µs before `end`.
    let reset = changes[1].time - end;
    assert!((49e-6..50.1e-6).contains(&reset), "{reset}");
}

/// 20 mA for each colour at its strongest, and 1 mA for each light (assumptions of the
/// component, in its notes).
#[test]
fn lights_draw_the_current_of_their_colours() {
    let (points, end) = data(&[[255, 255, 255], [0, 51, 0]], 5.0);
    let out = run(&format!(
        "t\nVCC vcc 0 5\nVD din 0 PWL({points})\nX1 vcc din 0 out ws2812_strip_8\n.tran 0 120m\n"
    ));
    let data = &out.runs[0].datasets[0];
    let amps = |time: f64| -at(data, "I(VCC)", time);
    assert!((amps(0.5e-3) - 8e-3).abs() < 1e-5, "{}", amps(0.5e-3));
    let lit = amps(end + 1e-3);
    assert!((lit - (8e-3 + 60e-3 + 4e-3)).abs() < 1e-5, "{lit}");
    // And the run's events tell the colours, once they stay.
    let events: Vec<&str> = data.events.iter().map(|e| e.what.as_str()).collect();
    assert_eq!(events, ["X1:leds shows #FFFFFF, #003300, 6 x #000000"]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

/// p. 3: DIN is high from 0.7 of the supply. 3.3 V is not, at 5 V; nor does it work from a
/// supply of 3.3 V. Each is told once.
#[test]
fn lights_say_why_they_stay_dark() {
    let cases = [
        (5.0, 3.3, "needs a level converter"),
        (3.3, 3.3, "it works from 3.5 V"),
    ];
    // One frame, as a sketch that sets its colours once sends.
    let white = |high: f64| data(&[[255; 3]; 8], high).0;
    for (vcc, high, needle) in cases {
        let netlist = format!(
            "t\nVCC vcc 0 {vcc}\nVD din 0 PWL({})\n\
             X1 vcc din 0 out ws2812_strip_8\n.tran 0 100m\n",
            white(high)
        );
        let out = run(&netlist);
        let told = out.warnings.iter().filter(|w| w.contains(needle)).count();
        assert_eq!((told, out.warnings.len()), (1, 1), "{:?}", out.warnings);
        let dark = |e: &ScreenEvent| matches!(&e.screen, Screen::Lights(l) if **l == [[0; 3]; 8]);
        assert!(screens(&netlist).iter().all(dark));
    }
}

/// `[pixels]` is of a chip that is lights, with a place for each.
#[test]
fn places_for_other_than_the_lights_are_refused() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("pixels");
    std::fs::create_dir_all(&dir).unwrap();
    let lights = "model = \"ws2812\"\nconnect = { vdd = \"a\", gnd = \"a\", din = \"a\", \
                  dout = \"a\" }\nparameters = { count = 2 }";
    let oled = "model = \"ssd1306\"\nconnect = { vcc = \"a\", gnd = \"a\", scl = \"a\", \
                sda = \"a\" }\nparameters = { address = 60 }";
    for (name, chip, places, needle) in [
        ("right", lights, "[1, 1], [2, 1]", None),
        (
            "few",
            lights,
            "[1, 1]",
            Some("is 2 lights, and [pixels] has 1 places"),
        ),
        (
            "oled",
            oled,
            "[1, 1]",
            Some("is a ssd1306, which has no lights"),
        ),
    ] {
        let text = format!(
            "format = 1\n[component]\nname = \"p_{name}\"\npins = [\"a\"]\n\
             [[chip]]\nname = \"it\"\n{chip}\n\
             [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}]\n\
             [pixels]\nchip = \"it\"\nsize = 1\nplaces = [{places}]\n"
        );
        std::fs::write(dir.join(format!("p_{name}.toml")), text).unwrap();
        let netlist = format!("t\nX1 a p_{name}\nR1 a 0 1k\n.op\n");
        let found = parse_with(&netlist, &dir, &ParseOptions::default());
        match needle {
            None => assert!(found.is_ok(), "{}", found.unwrap_err()),
            Some(needle) => {
                let error = found.unwrap_err().to_string();
                assert!(error.contains(needle), "{error}");
            }
        }
    }
}

/// A supply lost in the middle of an acknowledge lets SDA go.
#[test]
fn the_oled_lets_go_of_the_bus_without_its_supply() {
    // The address, and the clock left low after its eighth bit.
    let mut master = Master::new();
    master.sda.set(master.now, 0.0);
    master.wait();
    master.scl.set(master.now, 0.0);
    master.wait();
    for bit in (0..8).rev() {
        master
            .sda
            .set(master.now, f64::from(0x78u8 >> bit & 1) * 3.3);
        master.clock();
    }
    master.sda.set(master.now, 3.3);
    let end = master.now;
    let netlist = master.netlist(5.0, "", 3e-3).replace(
        "VCC vcc 0 5",
        &format!("VCC vcc 0 PWL(0 5 {} 5 {} 0)", end + 1e-3, end + 1.1e-3),
    );
    let out = run(&netlist);
    let data = &out.runs[0].datasets[0];
    let held = at(data, "V(sda)", end + 0.5e-3);
    assert!(held < 0.66, "{held}");
    // 1 kΩ up against the pull-up's 4.7 kΩ, whose supply is gone: 2.7 V.
    let free = at(data, "V(sda)", end + 2.5e-3);
    assert!((free - 3.3 * 4.7 / 5.7).abs() < 0.01, "{free}");
}

/// The dark lights' 1 mA each is there at an operating point too, and stays 1 mA after a supply
/// that comes up slowly, which gives no warning.
#[test]
fn lights_draw_the_same_however_the_supply_came() {
    let op = run("t\nVCC vcc 0 5\nVD din 0 0\nX1 vcc din 0 out ws2812_strip_8\n.op\n");
    let signal = op.runs[0].datasets[0].signal("I(VCC)").unwrap();
    assert!(
        (signal.values[0] + 8e-3).abs() < 1e-5,
        "{}",
        signal.values[0]
    );
    // And through a resistance, where the voltage follows the current: 5 V less 8 mA of 10 Ω.
    let op = run("t\nVCC s 0 5\nR1 s vcc 10\nVD din 0 0\nX1 vcc din 0 out ws2812_strip_8\n.op\n");
    let volts = op.runs[0].datasets[0].signal("V(vcc)").unwrap().values[0];
    assert!((volts - 4.92).abs() < 0.08 * 0.021, "{volts}");
    for rise in ["10m", "50m"] {
        let out = run(&format!(
            "t\nVCC vcc 0 PWL(0 0 {rise} 5)\nVD din 0 0\nX1 vcc din 0 out ws2812_strip_8\n\
             .tran 0 200m\n"
        ));
        let amps = -at(&out.runs[0].datasets[0], "I(VCC)", 0.19);
        assert!((amps / 8e-3 - 1.0).abs() < 0.021, "{rise}: {amps}");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }
}

/// A scroll goes on by itself: here a column every two frames, though nothing else happens.
#[test]
fn the_oled_scrolls_by_itself() {
    let mut master = Master::new();
    master.send(&START);
    master.send(&[0x78, 0x40, 0x01]);
    master.send(&[0x78, 0x00, 0x26, 0, 0, 7, 0, 0, 0xFF, 0x2F]);
    let told = screens(&master.netlist(5.0, "", 0.2));
    let moves: Vec<_> = told.iter().filter(|e| e.time > master.now).collect();
    let step = 2.0 * 54.0 * 64.0 / 370e3;
    assert!(moves.len() >= 9, "{}", moves.len());
    for pair in moves[1..].windows(2) {
        assert!((pair[1].time - pair[0].time - step).abs() < 1e-6);
        let place = |k: usize| lit(pair[k].screen.dots().unwrap())[0];
        assert_eq!(place(1), (place(0).0 + 1, 0));
    }
}
