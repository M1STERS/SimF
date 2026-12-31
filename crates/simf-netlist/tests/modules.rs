//! The HC-SR04 and the level converter, against their sheets.

use simf_core::Dataset;
use simf_netlist::{parse, simulate};

fn run(netlist: &str) -> Dataset {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let simulation = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulation.runs[0].datasets[0].clone()
}

fn values<'a>(data: &'a Dataset, name: &str) -> &'a [f64] {
    &data
        .signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

fn op(data: &Dataset, name: &str) -> f64 {
    values(data, name)[0]
}

fn near(what: &str, found: f64, wanted: f64, relative: f64) {
    assert!(
        (found - wanted).abs() <= relative * wanted.abs(),
        "{what}: {found}, expected {wanted} within {relative}"
    );
}

/// When `name` crosses `level` on its way up and down, in turn.
fn crossings(data: &Dataset, name: &str, level: f64) -> Vec<f64> {
    let (t, v) = (&data.axis.as_ref().unwrap().values, values(data, name));
    (1..t.len())
        .filter(|&k| (v[k - 1] > level) != (v[k] > level))
        .map(|k| {
            let part = (level - v[k - 1]) / (v[k] - v[k - 1]);
            t[k - 1] + (t[k] - t[k - 1]) * part
        })
        .collect()
}

/// The sensor with a trigger of `width` every 60 ms (the sheet's advice), from 1 ms on.
fn sensed(parameters: &str, supply: f64, width: &str, end: &str) -> Dataset {
    run(&format!(
        "u\nVCC vcc 0 {supply}\nVT trig 0 PULSE(0 3.3 1m 10n 10n {width} 60m)\n\
         X1 vcc trig echo 0 hc_sr04 {parameters}\nR1 echo 0 100k\n.tran 0 {end}\n"
    ))
}

/// The edges of that sensor's echo.
fn sensor(parameters: &str, supply: f64, width: &str, end: &str) -> Vec<f64> {
    crossings(&sensed(parameters, supply, width, end), "V(echo)", 2.5)
}

/// Elecfreaks' sheet: the echo begins after the eight cycles of 40 kHz and lasts twice the
/// distance over the speed of sound; with its 340 m/s, half a metre is 2.94 ms.
#[test]
fn an_hc_sr04_s_echo_is_the_sound_s_way_there_and_back() {
    for (cm, sound) in [(2.0, 343.0), (50.0, 340.0), (400.0, 343.0)] {
        let data = sensed(&format!("distance={cm} sound={sound}"), 5.0, "10u", "110m");
        let edges = crossings(&data, "V(echo)", 2.5);
        assert_eq!(edges.len(), 4, "one echo for each trigger: {edges:?}");
        // The rules' own times, and then the waveform's: an output without capacitance showed
        // its edges up to 7.5 mm late, at the run's next point.
        let rules: Vec<f64> = data
            .events
            .iter()
            .filter(|e| e.what.contains("echo_"))
            .map(|e| e.time)
            .collect();
        assert_eq!(rules.len(), 4, "{rules:?}");
        near("begins", rules[0] - 1.01e-3, 200e-6, 1e-3);
        let way = 2.0 * cm / 100.0 / sound;
        for (rule, edge) in rules.chunks(2).zip(edges.chunks(2)) {
            near("lasts", rule[1] - rule[0], way, 1e-3);
            // What a sketch sees: within the 3 mm the sheet promises.
            let off = (edge[1] - edge[0] - way).abs() * sound / 2.0;
            assert!(off < 3e-3, "{off} m");
            assert!(
                (edge[0] - rule[0]) * sound / 2.0 < 3e-3,
                "{edge:?} {rule:?}"
            );
        }
    }
    // The core's `delayMicroseconds(10)` on an ESP32 waits for the tenth change of a clock of whole
    // microseconds (esp32-hal-misc.c, 3.3.12): 9 to 10 µs, in the usual sketch for this sensor.
    assert_eq!(sensor("distance=50", 5.0, "9.05u", "50m").len(), 2);
    // Nothing in its reach.
    let edges = sensor("distance=450", 5.0, "10u", "50m");
    near("nothing", edges[1] - edges[0], 38e-3, 1e-3);
}

/// Too short a trigger, no supply, or a trigger while it listens: no echo of its own.
#[test]
fn an_hc_sr04_ignores_what_is_no_trigger() {
    assert!(sensor("", 5.0, "5u", "50m").is_empty());
    assert!(sensor("", 5.0, "8.7u", "50m").is_empty());
    assert!(sensor("", 3.3, "10u", "50m").is_empty());
    let data = run("u\nVCC vcc 0 5\nVT trig 0 PULSE(0 5 1m 10n 10n 20u 5m)\n\
         X1 vcc trig echo 0 hc_sr04 distance=200\n.tran 0 14m\n");
    // 200 cm take 11.7 ms: the triggers at 6 and 11 ms come too soon.
    let edges = crossings(&data, "V(echo)", 2.5);
    assert_eq!(edges.len(), 2, "{edges:?}");
    near("lasts", edges[1] - edges[0], 4.0 / 343.0, 1e-3);
}

/// The converter with 3.3 V and 5 V, and these lines about its first channel, `a` and `b`.
fn converter(lines: &str) -> Dataset {
    run(&format!(
        "c\nVL lv 0 3.3\nVH hv 0 5\n\
         X1 lv a a2 a3 a4 a5 a6 a7 a8 0 hv b b2 b3 b4 b5 b6 b7 b8 level_converter\n{lines}\n"
    ))
}

/// Either side pulls the other low, and left alone each is at its own supply; the other
/// channels do not notice.
#[test]
fn a_level_converter_works_both_ways() {
    let free = converter(".op");
    near("low side", op(&free, "V(a)"), 3.3, 1e-3);
    near("high side", op(&free, "V(b)"), 5.0, 1e-3);
    for (pulled, follows, current) in [("a", "b", 5.0 / 10e3), ("b", "a", 3.3 / 10e3)] {
        let data = converter(&format!("V1 {pulled} 0 0\n.op"));
        let v = op(&data, &format!("V({follows})"));
        assert!((0.0..0.01).contains(&v), "{pulled}: {v}");
        let own = if pulled == "a" { 3.3 } else { 5.0 } / 10e3;
        near("current", op(&data, "I(V1)"), own + current, 5e-3);
        near("another", op(&data, "V(b2)"), 5.0, 1e-3);
    }
}

/// BSS138/D Rev. 7, typical: 1.0 Ω at VGS = 4.5 V and 0.7 Ω at 10 V, at 0.22 A; 1 mA at
/// VGS = VDS = 1.3 V; 0.5 S at 0.22 A; its diode 0.8 V at 0.44 A.
#[test]
fn its_transistors_are_the_datasheet_s() {
    let fet = |gate: f64, lines: &str| {
        run(&format!(
            "m\nVL lv 0 {gate}\nX1 lv s a2 a3 a4 a5 a6 a7 a8 0 hv d b2 b3 b4 b5 b6 b7 b8 level_converter r=1g\n{lines}\n.op\n"
        ))
    };
    for (gate, ohms) in [(4.5, 1.0), (10.0, 0.7)] {
        let data = fet(gate, "VS s 0 0\nI1 0 d 0.22");
        near("RDS(on)", op(&data, "V(d)") / 0.22, ohms, 0.02);
    }
    let amperes = |gate: f64, drain: f64| {
        let data = fet(gate, &format!("VS s 0 0\nVD d 0 {drain}"));
        -op(&data, "I(VD)")
    };
    near("threshold", amperes(1.3, 1.3), 1e-3, 0.05);
    // About the gate voltage that gives 0.22 A at VDS = 10 V.
    let (mut low, mut high) = (1.3, 4.0);
    for _ in 0..40 {
        let middle = (low + high) / 2.0;
        if amperes(middle, 10.0) < 0.22 {
            low = middle
        } else {
            high = middle
        }
    }
    let gfs = (amperes(low + 1e-3, 10.0) - amperes(low - 1e-3, 10.0)) / 2e-3;
    near("gFS", gfs, 0.5, 0.1);
    let data = fet(0.0, "VD d 0 0\nI1 0 s 0.44");
    near("diode", op(&data, "V(s)"), 0.8, 0.02);
}

/// Let go, a side rises as its 10 kΩ charge its capacitance: 100 pF of wires here, beside
/// which the transistor's 13 pF or so are few. (From 10 % to 90 %, 2.2 times R·C.)
#[test]
fn a_level_converter_rises_as_its_resistors_let_it() {
    let data = converter(
        "S1 b 0 g 0 sw\nVG g 0 PWL(0 1 5u 1 5.001u 0)\n.model sw SW(RON=1 ROFF=1g VT=0.5)\nC1 b 0 100p\n.tran 0 25u 0 20n",
    );
    let up = |level: f64| crossings(&data, "V(b)", level)[0];
    let time = up(4.5) - up(0.5);
    let least = 2.197 * 10e3 * 100e-12;
    assert!((least..1.35 * least).contains(&time), "{time}, {least}");
}
