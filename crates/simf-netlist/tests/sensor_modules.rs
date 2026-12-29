//! The sensors, the clocks and the meters with a chip inside, in circuits, worked by sources as
//! a program would work them.

use simf_core::Dataset;
use simf_netlist::{ParseOptions, RunSettings, Simulation, parse, parse_with, prepare, simulate};

fn run(netlist: &str) -> Simulation {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"))
}

/// The value of `name` at `time`.
fn at(data: &Dataset, name: &str, time: f64) -> f64 {
    let t = &data.axis.as_ref().unwrap().values;
    let v = data.signal(name).unwrap_or_else(|| panic!("no {name}"));
    let k = t.partition_point(|&t| t < time).clamp(1, t.len() - 1);
    let (a, b) = (v.values[k - 1], v.values[k]);
    a + (b - a) * (time - t[k - 1]) / (t[k] - t[k - 1])
}

/// The times at which `name` crosses `level`, and whether upwards.
fn edges(data: &Dataset, name: &str, level: f64) -> Vec<(f64, bool)> {
    let t = &data.axis.as_ref().unwrap().values;
    let v = &data.signal(name).unwrap().values;
    let crosses = |k: &usize| (v[k - 1] < level) != (v[*k] < level);
    let ks = (1..v.len()).filter(crosses);
    ks.map(|k| (t[k], v[k] >= level)).collect()
}

/// A line that a program pulls low or lets go: the voltage of the gate of its switch.
struct Line {
    points: String,
    low: bool,
}

impl Line {
    fn new() -> Self {
        Self {
            points: "0 0".into(),
            low: false,
        }
    }

    fn set(&mut self, time: f64, low: bool) {
        if low != self.low {
            let volts = |low: bool| if low { 5 } else { 0 };
            let (from, to) = (time * 1e6, time * 1e6 + 0.01);
            self.points += &format!(" {from:.3}u {} {to:.3}u {}", volts(self.low), volts(low));
            self.low = low;
        }
    }

    /// The switch and its source, on the node `net`.
    fn elements(&self, net: &str) -> String {
        format!(
            "V{net} g{net} 0 PWL({})\nS{net} {net} 0 g{net} 0 pull\n",
            self.points
        )
    }
}

const PULL: &str = ".model pull SW(Vt=2.5 Vh=0 Ron=20 Roff=1G)\n";

/// An I2C master at 100 kHz, with open drains.
struct Master {
    scl: Line,
    sda: Line,
    now: f64,
    /// The middle of each clock pulse in which the chip has the line: the acknowledges, and the
    /// bits of what is read.
    acknowledges: Vec<f64>,
    reads: Vec<Vec<f64>>,
}

impl Master {
    fn new() -> Self {
        Self {
            scl: Line::new(),
            sda: Line::new(),
            now: 1e-3,
            acknowledges: Vec::new(),
            reads: Vec::new(),
        }
    }

    /// One clock with SDA low or let go. Returns its middle.
    fn bit(&mut self, low: bool) -> f64 {
        self.sda.set(self.now + 1e-6, low);
        self.scl.set(self.now + 5e-6, false);
        self.scl.set(self.now + 9e-6, true);
        self.now += 10e-6;
        self.now - 2.5e-6
    }

    fn byte(&mut self, byte: u8) {
        for bit in (0..8).rev() {
            self.bit(byte >> bit & 1 == 0);
        }
        let acknowledge = self.bit(false);
        self.acknowledges.push(acknowledge);
    }

    fn start(&mut self) {
        self.sda.set(self.now + 1e-6, false);
        self.scl.set(self.now + 5e-6, false);
        self.sda.set(self.now + 10e-6, true);
        self.scl.set(self.now + 15e-6, true);
        self.now += 16e-6;
    }

    fn stop(&mut self) {
        self.sda.set(self.now + 1e-6, true);
        self.scl.set(self.now + 5e-6, false);
        self.sda.set(self.now + 10e-6, false);
        self.now += 20e-6;
    }

    fn write(&mut self, address: u8, bytes: &[u8]) {
        self.start();
        self.byte(address << 1);
        for &byte in bytes {
            self.byte(byte);
        }
        self.stop();
    }

    /// Reads `count` bytes from `register` on.
    fn read(&mut self, address: u8, register: u8, count: usize) {
        self.start();
        self.byte(address << 1);
        self.byte(register);
        self.start();
        self.byte(address << 1 | 1);
        let mut bits = Vec::new();
        for byte in 1..=count {
            bits.extend((0..8).map(|_| self.bit(false)));
            self.bit(byte < count);
        }
        self.reads.push(bits);
        self.stop();
    }

    /// Runs `circuit`, which has the nodes `scl` and `sda`, for `more` seconds after the last
    /// transfer.
    fn run(&self, circuit: &str, more: f64) -> Answers {
        let simulation = run(&self.netlist(circuit, more));
        let (acknowledged, read) = self.answers(&simulation.runs[0].datasets[0]);
        Answers {
            acknowledged,
            read,
            simulation,
        }
    }

    fn netlist(&self, circuit: &str, more: f64) -> String {
        let (scl, sda) = (self.scl.elements("scl"), self.sda.elements("sda"));
        let stop = self.now + more;
        format!("t\n{circuit}\n{scl}{sda}{PULL}.tran 0 {stop} 0 1m\n")
    }

    /// What was acknowledged, and the bytes of each read.
    fn answers(&self, data: &Dataset) -> (Vec<bool>, Vec<Vec<u8>>) {
        let high = |&time: &f64| at(data, "V(sda)", time) > 1.5;
        let bytes = |bits: &Vec<f64>| {
            let bits: Vec<bool> = bits.iter().map(high).collect();
            let byte = |b: &[bool]| b.iter().fold(0, |byte, &b| byte << 1 | u8::from(b));
            bits.chunks(8).map(byte).collect()
        };
        let acknowledged = self.acknowledges.iter().map(|t| !high(t)).collect();
        (acknowledged, self.reads.iter().map(bytes).collect())
    }
}

struct Answers {
    acknowledged: Vec<bool>,
    read: Vec<Vec<u8>>,
    simulation: Simulation,
}

impl Answers {
    fn data(&self) -> &Dataset {
        &self.simulation.runs[0].datasets[0]
    }

    /// Every address and every byte was acknowledged.
    fn heard(&self) -> &Self {
        assert!(self.acknowledged.iter().all(|&a| a), "not acknowledged");
        self
    }
}

/// DS1307, p. 4 and 5: the calendar goes over the end of the year, the registers are BCD, its
/// memory keeps what is written, and SQW gives 1 Hz that falls as the seconds go on.
#[test]
fn a_ds1307_keeps_the_time() {
    let mut master = Master::new();
    master.write(0x68, &[0x07, 0x10, 0xA5, 0x5A]);
    master.read(0x68, 0x00, 10);
    master.now = 1.6;
    master.read(0x68, 0x00, 7);
    let circuit = "VCC vcc 0 5\nR1 vcc sqw 10k\n\
                   X1 vcc 0 sda scl sqw ds1307 date=20271231 clock=235958";
    let answers = master.run(circuit, 1.0);
    answers.heard();
    // A Friday, 6 of the week from Sunday.
    let first = [0x58, 0x59, 0x23, 6, 0x31, 0x12, 0x27, 0x10, 0xA5, 0x5A];
    assert_eq!(answers.read[0], first);
    assert_eq!(answers.read[1], [0x59, 0x59, 0x23, 6, 0x31, 0x12, 0x27]);
    let edges = edges(answers.data(), "V(sqw)", 2.5);
    let expected = [(1.0, false), (1.5, true), (2.0, false), (2.5, true)];
    let last: Vec<_> = edges.into_iter().filter(|e| e.0 > 0.9).collect();
    assert_eq!(last.len(), expected.len(), "{last:?}");
    for (edge, expected) in last.iter().zip(expected) {
        assert!((edge.0 - expected.0).abs() < 1e-5 && edge.1 == expected.1);
    }
}

/// DS1307, p. 3: below 1.25 times its battery it is not to be reached.
#[test]
fn a_ds1307_does_not_answer_at_3_3_v() {
    let mut master = Master::new();
    master.write(0x68, &[0x00]);
    let answers = master.run("VCC vcc 0 3.3\nX1 vcc 0 sda scl sqw ds1307", 20e-3);
    assert_eq!(answers.acknowledged, [false, false]);
    let warnings = answers.simulation.warnings.join("\n");
    assert!(
        warnings.contains("3.75 V: it does not answer"),
        "{warnings}"
    );
}

/// DS3231, p. 12 to 15: an alarm pulls INT low until its flag is cleared, the hours of 12, and
/// the temperature in quarters.
#[test]
fn a_ds3231_wakes_at_its_alarm() {
    let mut master = Master::new();
    // Alarm 1 when the seconds are 2, with its interrupt; and 2 PM, as hours of 12.
    master.write(0x68, &[0x07, 0x02, 0x80, 0x80, 0x80]);
    master.write(0x68, &[0x0E, 0x05]);
    master.write(0x68, &[0x02, 0x62]);
    master.write(0x68, &[0x00, 0x00]);
    let written = master.now - 20e-6;
    master.now = 2.5;
    master.read(0x68, 0x00, 3);
    master.read(0x68, 0x0E, 5);
    master.write(0x68, &[0x0F, 0x00]);
    let cleared = master.now;
    let circuit = "VCC vcc 0 3.3\nX1 vcc 0 sda scl sqw ds3231 temperature=25.3";
    let answers = master.run(circuit, 0.1);
    answers.heard();
    assert_eq!(answers.read[0], [0x02, 0x00, 0x62]);
    // Control, status with A1F, aging, and 25.25 °C as in the sheet's example (p. 15).
    assert_eq!(
        answers.read[1],
        [0x05, 0x09, 0x00, 0b0001_1001, 0b0100_0000]
    );
    let edges = edges(answers.data(), "V(sqw)", 1.65);
    let [falls, rises] = edges[edges.len() - 2..] else {
        panic!("{edges:?}")
    };
    // Two seconds after the seconds were written.
    assert!(
        !falls.1 && (falls.0 - written - 2.0).abs() < 30e-6,
        "{falls:?}"
    );
    assert!(rises.1 && (rises.0 - cleared).abs() < 40e-6, "{rises:?}");
}

/// Both clocks are set by hand while they run: the seconds go on from the new time, over the end
/// of a leap year's February, on a new day of the week.
#[test]
fn a_clock_is_set_during_a_run() {
    for (model, volts) in [("ds1307", 5.0), ("ds3231", 3.3)] {
        let mut master = Master::new();
        for time in [0.5, 0.8, 2.8] {
            master.now = time;
            master.read(0x68, 0x00, 7);
        }
        let circuit =
            format!("VCC vcc 0 {volts}\nX1 vcc 0 sda scl sqw {model} date=20261228 clock=183000");
        let options = ParseOptions {
            live: vec!["x1.date".into(), "x1.clock".into()],
            ..ParseOptions::default()
        };
        let text = master.netlist(&circuit, 10e-3);
        let netlist = parse_with(&text, std::path::Path::new("."), &options).unwrap();
        let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
        let mut run = sim.begin_transient(&netlist.transient().unwrap()).unwrap();
        sim.advance(&mut run, 0.65).unwrap();
        for (name, value) in [("x1.date", 20_280_229.0), ("x1.clock", 235_958.0)] {
            let parameter = netlist.live_parameter(name).unwrap();
            parameter.set(&mut sim, &mut run, value).unwrap();
        }
        sim.advance(&mut run, 10.0).unwrap();
        let (acknowledged, read) = master.answers(&run.take_points());
        assert!(acknowledged.iter().all(|&a| a), "{model}");
        // A Monday; then a Tuesday, and the Wednesday after it.
        assert_eq!(read[0], [0x00, 0x30, 0x18, 2, 0x28, 0x12, 0x26], "{model}");
        assert_eq!(read[1], [0x58, 0x59, 0x23, 3, 0x29, 0x02, 0x28], "{model}");
        assert_eq!(read[2], [0x00, 0x00, 0x00, 4, 0x01, 0x03, 0x28], "{model}");
    }
}

/// A clock is set while its supply is off, on its battery: the seconds go on from then. And the
/// same time once more (half a step) is set again.
#[test]
fn a_clock_is_set_on_its_battery() {
    let mut master = Master::new();
    for time in [2.5, 3.3] {
        master.now = time;
        master.read(0x68, 0x00, 3);
    }
    // Off from 0.3 s to 2.2 s; or without its supply until then.
    for supply in ["0 5 0.3 5 0.301 0 2.2 0 2.201 5", "0 0 2.2 0 2.201 5"] {
        let circuit = format!(
            "VCC vcc 0 PWL({supply})\nX1 vcc 0 sda scl sqw ds1307 date=20261228 clock=183000"
        );
        let options = ParseOptions {
            live: vec!["x1.clock".into()],
            ..ParseOptions::default()
        };
        let text = master.netlist(&circuit, 10e-3);
        let netlist = parse_with(&text, std::path::Path::new("."), &options).unwrap();
        let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
        let mut run = sim.begin_transient(&netlist.transient().unwrap()).unwrap();
        let parameter = netlist.live_parameter("x1.clock").unwrap();
        for (time, value) in [(1.2, 91_500.0), (3.0, 91_500.5)] {
            sim.advance(&mut run, time).unwrap();
            parameter.set(&mut sim, &mut run, value).unwrap();
        }
        sim.advance(&mut run, 10.0).unwrap();
        let (_, read) = master.answers(&run.take_points());
        // Set between 1.2 and 1.3 s, and read 1.2 s later; then set anew and read at once.
        assert_eq!(read[0], [0x01, 0x15, 0x09], "{supply}");
        assert_eq!(read[1], [0x00, 0x15, 0x09], "{supply}");
    }
}

/// What is no date or no time is refused where it is written.
#[test]
fn a_clock_needs_a_day_of_the_calendar() {
    for (given, wanted) in [
        (
            "date=20270229",
            "`date` of `ds1307` must be a day from 20000101",
        ),
        ("date=21000101", "must be a day from 20000101 to 20991231"),
        (
            "clock=126000",
            "`clock` of `ds1307` must be a time from 0 to 235959",
        ),
    ] {
        let error = parse(&format!("t\nX1 vcc 0 sda scl sqw ds1307 {given}\n.op\n")).unwrap_err();
        assert!(error.to_string().contains(wanted), "{error}");
    }
}

/// The values from a BME280's bytes, by the integer code of its sheet (p. 25 and 26), as a
/// program works them out: hundredths of a degree, 1/256 Pa and 1/1024 %.
fn compensate(low: &[u8], high: &[u8], data: &[u8]) -> (i32, u32, u32) {
    let word = |b: &[u8], k: usize| i16::from_le_bytes([b[k], b[k + 1]]);
    let (t1, p1) = (word(low, 0) as u16, word(low, 6) as u16);
    let t = |k: usize| i32::from(word(low, 2 * k - 2));
    let p = |k: usize| i64::from(word(low, 2 * k + 4));
    let twenty = |k: usize| {
        i32::from(data[k]) << 12 | i32::from(data[k + 1]) << 4 | i32::from(data[k + 2]) >> 4
    };
    let (adc_p, adc_t) = (twenty(0), twenty(3));
    let adc_h = i32::from(data[6]) << 8 | i32::from(data[7]);

    let t1 = i32::from(t1);
    let var1 = (((adc_t >> 3) - (t1 << 1)) * t(2)) >> 11;
    let var2 = (((((adc_t >> 4) - t1) * ((adc_t >> 4) - t1)) >> 12) * t(3)) >> 14;
    let fine = var1 + var2;
    let celsius = (fine * 5 + 128) >> 8;

    let var1 = i64::from(fine) - 128_000;
    let mut var2 = var1 * var1 * p(6);
    var2 += (var1 * p(5)) << 17;
    var2 += p(4) << 35;
    let var1 = ((var1 * var1 * p(3)) >> 8) + ((var1 * p(2)) << 12);
    let var1 = (((1_i64 << 47) + var1) * i64::from(p1)) >> 33;
    let mut q = i64::from(1_048_576 - adc_p);
    q = (((q << 31) - var2) * 3125) / var1;
    let var1 = (p(9) * (q >> 13) * (q >> 13)) >> 25;
    let var2 = (p(8) * q) >> 19;
    q = ((q + var1 + var2) >> 8) + (p(7) << 4);

    let h1 = i32::from(low[0xA1 - 0x88]);
    let h2 = i32::from(word(high, 0));
    let h3 = i32::from(high[2]);
    let h4 = i32::from(high[3] as i8) << 4 | i32::from(high[4] & 15);
    let h5 = i32::from(high[5] as i8) << 4 | i32::from(high[4] >> 4);
    let h6 = i32::from(high[6] as i8);
    let v = fine - 76_800;
    let left = (((adc_h << 14) - (h4 << 20) - (h5 * v)) + 16_384) >> 15;
    let right = (((((v * h6) >> 10) * (((v * h3) >> 11) + 32_768)) >> 10) + 2_097_152) * h2;
    let v = left * ((right + 8192) >> 14);
    let v = v - (((((v >> 15) * (v >> 15)) >> 7) * h1) >> 4);
    (celsius, q as u32, (v.clamp(0, 419_430_400) >> 12) as u32)
}

/// Both of them: what a program works out is what the knobs say, at 0x76 and at 0x77, from 5 V
/// and from 3.3 V.
#[test]
fn a_bme280_tells_the_weather() {
    for (celsius, hectopascals, humidity) in [
        (25.0, 1013.25, 50.0),
        (-12.4, 312.0, 5.0),
        (61.7, 1099.0, 93.0),
    ] {
        let mut master = Master::new();
        master.read(0x77, 0xD0, 1);
        master.read(0x77, 0x88, 26);
        master.read(0x77, 0xE1, 7);
        // All sixteen times, once (forced): 98 ms typically (p. 51: 1 + 32 + 32.5 + 32.5).
        master.write(0x77, &[0xF2, 0x05, 0xF4, 0b1011_0101]);
        master.read(0x77, 0xF3, 1);
        master.now += 98e-3;
        master.read(0x77, 0xF3, 2);
        master.read(0x77, 0xF7, 8);
        let answers = master.run(
            &format!(
                "VCC vcc 0 5\nR1 sdo 0b 1\nV1 0b 0 3.3\nX1 vcc 0 scl sda sdo bme280 \
                 temperature={celsius} pressure={hectopascals} humidity={humidity}"
            ),
            1e-3,
        );
        answers.heard();
        let read = &answers.read;
        assert_eq!(read[0], [0x60]);
        // It measures, and then sleeps.
        assert_eq!((&read[3][..], &read[4][..]), (&[8][..], &[0, 0xB4][..]));
        let (t, p, h) = compensate(&read[1], &read[2], &read[5]);
        let near = |got: f64, wanted: f64, off: f64| (got - wanted).abs() <= off;
        assert!(near(f64::from(t) / 100.0, celsius, 0.011), "{t}");
        assert!(near(f64::from(p) / 25600.0, hectopascals, 0.02), "{p}");
        assert!(near(f64::from(h) / 1024.0, humidity, 0.05), "{h}");
    }
}

/// BMP280, p. 13 and 24: what is skipped reads 0x80000, and without a measurement so do both.
#[test]
fn a_bmp280_skips_what_it_is_not_asked_for() {
    let mut master = Master::new();
    master.read(0x76, 0xF7, 6);
    // The temperature once, and never the pressure; normal mode.
    master.write(0x76, &[0xF4, 0b0010_0011]);
    master.now += 5e-3;
    master.read(0x76, 0xF7, 6);
    master.read(0x76, 0xD0, 1);
    let answers = master.run("VCC vcc 0 3.3\nX1 vcc 0 scl sda sdo bmp280", 1e-3);
    answers.heard();
    assert_eq!(answers.read[0], [0x80, 0, 0, 0x80, 0, 0]);
    assert_eq!(answers.read[1][..3], [0x80, 0, 0]);
    assert_ne!(answers.read[1][3..], [0x80, 0, 0]);
    assert_eq!(answers.read[2], [0x58]);
}

/// R p. 14, 15 and 30 to 32: it sleeps at first; then the accelerations, the temperature and
/// the rotations are at the chosen scales.
#[test]
fn an_mpu6050_feels_how_it_moves() {
    let mut master = Master::new();
    master.read(0x68, 0x75, 1);
    master.read(0x68, 0x3B, 14);
    master.write(0x68, &[0x6B, 0x00]);
    master.read(0x68, 0x3B, 14);
    // ±1000 °/s and ±8 g.
    master.write(0x68, &[0x1B, 0x10, 0x10]);
    master.read(0x68, 0x3B, 14);
    let circuit = "VCC vcc 0 5\nX1 vcc 0 scl sda ad0 int mpu6050 accel_x=0.5 accel_y=-1.25 \
                   accel_z=3 temperature=36.53 gyro_x=100 gyro_y=-200 gyro_z=600";
    let answers = master.run(circuit, 1e-3);
    answers.heard();
    let words = |k: usize| -> Vec<i16> {
        let bytes = answers.read[k].chunks(2);
        bytes.map(|b| i16::from_be_bytes([b[0], b[1]])).collect()
    };
    assert_eq!(answers.read[0], [0x68]);
    assert_eq!(words(1), [0; 7]);
    // Beyond ±2 g and ±250 °/s: the largest code.
    let first = [8192, -20480, 32767, 0, 13100, -26200, 32767];
    assert_eq!(words(2), first);
    // (3 g at 4096 and 600 °/s at 32.8: 32.75 is 131 over 4.)
    assert_eq!(words(3), [2048, -5120, 12288, 0, 3275, -6550, 19650]);
}

/// R p. 12, 27 and 28: INT is a pulse of 50 µs for each sample, at 3.3 V from a supply of 5 V;
/// latched, it stays until the status is read. AD0 high makes the address 0x69.
#[test]
fn an_mpu6050_tells_when_it_has_measured() {
    let mut master = Master::new();
    // 1 kHz over 1 + 9: 100 samples a second.
    master.write(0x69, &[0x19, 9, 1]);
    master.write(0x69, &[0x38, 1]);
    master.write(0x69, &[0x6B, 0]);
    let woken = master.now - 30e-6;
    master.now = woken + 35e-3;
    master.write(0x69, &[0x37, 0x20]);
    let latched = master.now;
    master.now = woken + 65e-3;
    master.read(0x69, 0x3A, 1);
    let read = master.now;
    let circuit = "VCC vcc 0 5\nV1 ad0 0 3.3\nX1 vcc 0 scl sda ad0 int mpu6050";
    let answers = master.run(circuit, 10e-3);
    answers.heard();
    assert_eq!(answers.read[0], [1]);
    let edges = edges(answers.data(), "V(int)", 1.65);
    let pulses: Vec<_> = edges.iter().filter(|e| e.0 < latched).collect();
    assert_eq!(pulses.len(), 6, "{edges:?}");
    for (k, pulse) in pulses.chunks(2).enumerate() {
        let expected = woken + 10e-3 * (k + 1) as f64;
        assert!((pulse[0].0 - expected).abs() < 60e-6, "{pulse:?}");
        assert!((pulse[1].0 - pulse[0].0 - 50e-6).abs() < 1e-6, "{pulse:?}");
    }
    assert!((at(answers.data(), "V(int)", woken + 10.03e-3) - 3.3).abs() < 0.01);
    // One rise at the next sample, and the fall as the status is read.
    let after: Vec<_> = edges.iter().filter(|e| e.0 > latched).collect();
    assert!(after[0].1 && !after[1].1, "{after:?}");
    assert!((after[0].0 - woken - 40e-3).abs() < 100e-6, "{after:?}");
    assert!((read - after[1].0).abs() < 200e-6, "{after:?}");
}

/// What it has not is said.
#[test]
fn an_mpu6050_warns_of_its_fifo() {
    let mut master = Master::new();
    master.write(0x68, &[0x6A, 0x40]);
    let circuit = "VCC vcc 0 3.3\nX1 vcc 0 scl sda ad0 int mpu6050";
    let answers = master.run(circuit, 1e-3);
    let warnings = answers.simulation.warnings.join("\n");
    assert!(
        warnings.contains("its FIFO, which is not modeled"),
        "{warnings}"
    );
}

/// The sheet's own example (p. 25 and 26, Table 8): 10 A from 12 V through 2 mΩ.
#[test]
fn an_ina219_measures_the_example_of_its_sheet() {
    let mut master = Master::new();
    master.write(0x44, &[0x05, 0x50, 0x00]);
    master.write(0x44, &[0x00, 0x01, 0x9F]);
    master.now += 1.1e-3;
    for register in [0, 1, 2, 5, 4, 3, 2] {
        master.read(0x44, register, 2);
    }
    let circuit = "VCC vcc 0 5\nV1 in 0 12\nI1 load 0 10\n\
                   X1 vcc 0 scl sda in load ina219 shunt=2m address=x44";
    let answers = master.run(circuit, 1e-3);
    answers.heard();
    let words: Vec<u16> = answers
        .read
        .iter()
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .collect();
    // (The bus voltage with CNVR, until the power has been read.)
    let expected = [0x019F, 0x07D0, 0x5D98 | 2, 0x5000, 0x2710, 0x1766, 0x5D98];
    assert_eq!(words[..6], expected[..6], "{words:04X?}");
    assert_eq!(words[6] & !2, expected[6]);
}

/// p. 20: beyond the range that PG chooses, the shunt's register stops; current the other way is
/// negative.
#[test]
fn an_ina219_stops_at_its_range() {
    let mut master = Master::new();
    master.now += 2e-3;
    master.read(0x40, 1, 2);
    // ±40 mV.
    master.write(0x40, &[0x00, 0x21, 0x9F]);
    master.now += 1.1e-3;
    master.read(0x40, 1, 2);
    let circuit = "VCC vcc 0 5\nV1 in 0 12\nI1 0 load 1\nX1 vcc 0 scl sda in load ina219";
    let answers = master.run(circuit, 1e-3);
    let word = |k: usize| i16::from_be_bytes([answers.read[k][0], answers.read[k][1]]);
    // 1 A through 0.1 Ω, less the inputs' 78 µA.
    assert!((word(0) + 10000).abs() <= 1, "{}", word(0));
    assert_eq!(word(1), -4000);
}

/// The clock of an HX711: `pulses` of 10 µs from `time` on. Returns when each bit is there.
fn clock(line: &mut String, time: f64, pulses: usize) -> Vec<f64> {
    let mut middles = Vec::new();
    for k in 0..pulses {
        let from = (time + 20e-6 * k as f64) * 1e6;
        *line += &format!(
            " {from:.2}u 0 {:.2}u 5 {:.2}u 5 {:.2}u 0",
            from + 0.1,
            from + 10.0,
            from + 10.1
        );
        middles.push((from + 5.0) * 1e-6);
    }
    middles
}

/// p. 4 and 5: 400 ms after power-on it has a reading of 24 bits; the pulses choose the next
/// gain, which takes 400 ms again; and PD_SCK high switches it off.
#[test]
fn an_hx711_weighs() {
    let mut sck = String::from("0 0");
    let first = clock(&mut sck, 0.41, 27);
    let second = clock(&mut sck, 0.86, 27);
    sck += " 0.9 0 0.9001 5";
    let circuit = format!(
        "t\nVCC vcc 0 5\nVS sck 0 PWL({sck})\nX1 ep 0 an ap 0 0 0 dt sck vcc hx711\n\
         X2 ep 0 an ap load_cell load=2.5\n.tran 0 1.6 0 1m\n"
    );
    let simulation = run(&circuit);
    let data = &simulation.runs[0].datasets[0];
    // 4.3 V from 1.25 V, 20 kΩ and 8.2 kΩ.
    assert!((at(data, "V(ep)", 0.1) - 4.3).abs() < 1e-3);
    let read = |times: &[f64]| {
        let high = |&t: &f64| at(data, "V(dt)", t) > 2.5;
        let code = times[..24]
            .iter()
            .fold(0, |c, t| c << 1 | i64::from(high(t)));
        assert!(high(&times[24]), "after the 25th pulse");
        code
    };
    // Half of 1 mV/V, of a full scale of half the supply over the gain; the cell's 500 ohm on each
    // side feed the 100 Mohm of the module's inputs.
    let loaded = 100e6 / (100e6 + 500.0);
    let expected = |gain: f64| (8_388_608.0 * gain * 0.5e-3 * loaded / 0.5).round() as i64;
    assert!(
        (read(&first) - expected(128.0)).abs() <= 2,
        "{}",
        read(&first)
    );
    assert!(
        (read(&second) - expected(64.0)).abs() <= 2,
        "{}",
        read(&second)
    );
    // DOUT falls when a reading is ready: at 400 ms, and 400 ms after the 27th pulse.
    let ready = |t: f64| {
        edges(data, "V(dt)", 2.5)
            .iter()
            .any(|e| !e.1 && (e.0 - t).abs() < 1e-5)
    };
    assert!(ready(0.4) && ready(0.41 + 26.0 * 20e-6 + 10e-6 + 0.4));
    assert!(at(data, "I(VCC)", 0.1) < -5e-3);
    // Switched off, it says nothing, does not feed the cell, and takes next to nothing.
    assert!(at(data, "V(dt)", 1.5) > 4.9);
    assert!(at(data, "V(ep)", 1.5).abs() < 1e-6);
    let amps = -at(data, "I(VCC)", 1.5);
    assert!((0.4e-6..1e-6).contains(&amps), "{amps}");
}

/// The answers of a DHT to starts at these times, of `low` seconds each.
fn ask(model: &str, starts: &[f64], low: f64) -> (Simulation, Vec<Vec<u8>>) {
    let mut line = Line::new();
    for &start in starts {
        line.set(start, true);
        line.set(start + low, false);
    }
    let stop = starts.last().unwrap() + low + 10e-3;
    let simulation = run(&format!(
        "t\nVCC vcc 0 5\nX1 vcc data 0 {model}\n{}{PULL}.tran 0 {stop} 0 1m\n",
        line.elements("data")
    ));
    let edges = edges(&simulation.runs[0].datasets[0], "V(data)", 2.0);
    let answers = starts.iter().map(|start| {
        let from = start + low + 5e-6;
        let high = edges
            .windows(2)
            .filter(|e| e[0].0 > from && e[0].0 < from + 8e-3 && e[0].1);
        let high: Vec<f64> = high.map(|e| e[1].0 - e[0].0).collect();
        // The first is the answer's own 80 µs, and then a high for each bit.
        let bits: Vec<bool> = high.iter().skip(1).map(|&t| t > 50e-6).collect();
        let byte = |b: &[bool]| b.iter().fold(0, |byte, &b| byte << 1 | u8::from(b));
        bits.chunks(8).take(5).map(byte).collect()
    });
    let answers = answers.collect();
    (simulation, answers)
}

/// The sheet's examples (p. 3): 65.2 % and 35.1 °C, and 10.1 °C below 0.
#[test]
fn a_dht22_sends_the_examples_of_its_sheet() {
    let (_, answers) = ask("dht22 humidity=65.2 temperature=35.1", &[1.5], 1.1e-3);
    assert_eq!(answers, [[0x02, 0x8C, 0x01, 0x5F, 0xEE]]);
    let (_, answers) = ask("dht22 humidity=65.2 temperature=-10.1", &[1.5], 1.1e-3);
    assert_eq!(answers[0][2..4], [0b1000_0000, 0b0110_0101]);
}

/// V1.3, p. 7: 53 % and 24 °C are 35 00 18 00 4D. Before its first second it says nothing, and
/// a start of 1 ms, a DHT22's, is too short for it.
#[test]
fn a_dht11_sends_the_example_of_its_sheet() {
    let model = "dht11 humidity=53 temperature=24";
    let (_, answers) = ask(model, &[0.5, 1.5, 3.6], 20e-3);
    let example = vec![0x35, 0, 0x18, 0, 0x4D];
    assert_eq!(answers, [vec![], example.clone(), example]);
    let (_, answers) = ask(model, &[1.5], 1.1e-3);
    assert_eq!(answers, [vec![0_u8; 0]]);
}

/// A 1-Wire master (DS18B20, p. 15 to 17).
struct OneWire {
    line: Line,
    now: f64,
    /// When each bit is read, 13 µs into its slot.
    reads: Vec<f64>,
}

impl OneWire {
    /// A slot whose low lasts so many microseconds.
    fn slot(&mut self, low: f64) {
        self.line.set(self.now, true);
        self.line.set(self.now + low * 1e-6, false);
        self.now += 70e-6;
    }

    fn reset(&mut self) {
        self.line.set(self.now, true);
        self.line.set(self.now + 480e-6, false);
        self.reads.push(self.now + 550e-6);
        self.now += 960e-6;
    }

    fn write(&mut self, bytes: &[u8]) {
        for bit in bytes.iter().flat_map(|b| (0..8).map(move |k| b >> k & 1)) {
            self.slot(if bit == 1 { 6.0 } else { 60.0 });
        }
    }

    fn read(&mut self, bits: usize) {
        for _ in 0..bits {
            self.reads.push(self.now + 13e-6);
            self.slot(3.0);
        }
    }
}

/// p. 8 to 12: its presence, its code, a resolution of 9 bits, whose conversion takes 93.75 ms,
/// and the temperature with its check. Of two on the bus, only the one that is called answers.
#[test]
fn a_ds18b20_is_called_by_its_code() {
    let wire = || OneWire {
        line: Line::new(),
        now: 1e-3,
        reads: Vec::new(),
    };
    let run = |wire: &OneWire, sensors: &str| {
        let simulation = run(&format!(
            "t\nVCC vcc 0 5\nR1 vcc dq 4.7k\n{sensors}{}{PULL}.tran 0 {} 0 1m\n",
            wire.line.elements("dq"),
            wire.now
        ));
        let data = &simulation.runs[0].datasets[0];
        let high = wire.reads.iter().map(|&t| at(data, "V(dq)", t) > 1.5);
        high.collect::<Vec<bool>>()
    };
    let bytes = |bits: &[bool]| -> Vec<u8> {
        let byte = |b: &[bool]| b.iter().rev().fold(0, |byte, &b| byte << 1 | u8::from(b));
        bits.chunks(8).map(byte).collect()
    };

    let mut bus = wire();
    bus.reset();
    bus.write(&[0x33]);
    bus.read(64);
    let bits = run(&bus, "X1 0 dq vcc ds18b20 serial=258\n");
    assert!(!bits[0], "its presence");
    let code = bytes(&bits[1..]);
    // (The check worked out apart: 28 02 01 00 00 00 00 with X8 + X5 + X4 + 1.)
    assert_eq!(code[..7], [0x28, 2, 1, 0, 0, 0, 0]);

    let mut bus = wire();
    bus.reset();
    bus.write(&[0xCC, 0x4E, 0x20, 0x10, 0x1F]);
    bus.reset();
    bus.write(&[0xCC, 0x44]);
    bus.read(1);
    bus.now += 94e-3;
    bus.read(1);
    bus.reset();
    bus.write(&[0x55]);
    bus.write(&code);
    bus.write(&[0xBE]);
    bus.read(72);
    let bits = run(
        &bus,
        "X1 0 dq vcc ds18b20 serial=258 temperature=-10.2\n\
         X2 0 dq vcc ds18b20 serial=259 temperature=99\n",
    );
    // Present, present, converting, done, present.
    assert_eq!(bits[..5], [false, false, false, true, false]);
    // -10.2 is -10.5 or -10 in halves of a degree.
    let read = bytes(&bits[5..]);
    let half = i16::from_le_bytes([read[0], read[1]]);
    assert!(half == -168 || half == -160, "{half}");
    assert_eq!(read[2..8], [0x20, 0x10, 0x1F, 0xFF, 0x0C, 0x10]);
    // What ends with its own check gives 0 (p. 9).
    let left = read.iter().fold(0_u8, |crc, byte| {
        (0..8).fold(
            crc ^ byte,
            |c, _| if c & 1 == 1 { c >> 1 ^ 0x8C } else { c >> 1 },
        )
    });
    assert_eq!(left, 0);
}
