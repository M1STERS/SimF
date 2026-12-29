//! The sensors that are a curve of a datasheet, against what the same datasheet says elsewhere.

use simf_netlist::{parse, simulate};

/// The value of `name` at the operating point.
fn at(lines: &str, name: &str) -> f64 {
    let netlist = format!("sensor\n{lines}\n.op\n");
    let parsed = parse(&netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let simulation = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let data = &simulation.runs[0].datasets[0];
    *data.signal(name).unwrap().values.last().unwrap()
}

/// The ohms of an LDR, by 1 µA through it.
fn ldr(parameters: &str) -> f64 {
    at(&format!("I1 0 a 1u\nX1 a 0 ldr {parameters}"), "V(a)") / 1e-6
}

/// Senba's manual, p. 2: 10 to 20 kΩ at 10 lux, gamma = lg(R10/R100) = 0.6, 1 MΩ in the dark.
#[test]
fn an_ldr_is_a_gl5528() {
    let r10 = ldr("lux=10");
    assert!((10e3..=20e3).contains(&r10), "{r10}");
    let gamma = (r10 / ldr("lux=100")).log10();
    assert!((gamma - 0.6).abs() < 1e-6, "{gamma}");
    for dark in ["lux=0", "lux=0.001"] {
        assert!((ldr(dark) - 1e6).abs() < 1.0, "{dark}");
    }
    // Another one, by its own figures: 20 kΩ · 10^-0.8 at 100 lux.
    let other = ldr("lux=100 r10=20k gamma=0.8");
    assert!((other - 20e3 * 10_f64.powf(-0.8)).abs() < 0.01, "{other}");
}

fn volts(kind: &str, distance: f64) -> f64 {
    let sensor = format!("VCC vcc 0 5\nX1 vcc vo 0 sharp_ir type={kind} distance={distance}");
    at(&sensor, "V(vo)")
}

/// The tables of the sheets (p. 2, 3 and 3): the voltage at the far end, and how much more it
/// is at the near end, are within their limits and near the typical ones.
#[test]
fn a_sharp_sensor_is_within_the_limits_of_its_table() {
    for (kind, far, near, difference) in [
        ("gp2d120", 30.0, 4.0, 2.25),
        ("gp2y0a41", 30.0, 4.0, 2.25),
        ("gp2y0a21", 80.0, 10.0, 1.9),
    ] {
        let end = volts(kind, far);
        assert!((end - 0.4).abs() < 0.05, "{kind}: {end}");
        let more = volts(kind, near) - end;
        assert!((more - difference).abs() < 0.06, "{kind}: {more}");
    }
}

/// The sheets of the short ones draw the voltage against 1/(L + 0.42) too, where it is nearly a
/// straight line through 0; that of the GP2Y0A21, against 1/L. A wrong point stands out.
#[test]
fn the_voltage_goes_as_one_over_the_distance() {
    for (kind, more, low, high, distances) in [
        (
            "gp2d120",
            0.42,
            12.4,
            13.7,
            [5.0, 7.0, 9.0, 12.0, 16.0, 20.0, 25.0, 30.0],
        ),
        (
            "gp2y0a41",
            0.42,
            12.4,
            13.7,
            [5.0, 7.0, 9.0, 12.0, 16.0, 20.0, 25.0, 30.0],
        ),
        (
            "gp2y0a21",
            0.0,
            23.0,
            33.0,
            [10.0, 12.0, 15.0, 20.0, 30.0, 40.0, 60.0, 80.0],
        ),
    ] {
        let mut before = f64::INFINITY;
        for distance in distances {
            let v = volts(kind, distance);
            let product = v * (distance + more);
            assert!(
                (low..high).contains(&product),
                "{kind} at {distance}: {product}"
            );
            assert!(v < before, "{kind} at {distance}");
            before = v;
        }
        // Too near, it falls again.
        assert!(volts(kind, 1.0) < volts(kind, 6.0), "{kind}");
    }
}

/// Typical supply currents (p. 2, 3 and 3), and no output without power.
#[test]
fn a_sharp_sensor_takes_its_current() {
    for (kind, current) in [("gp2d120", 33e-3), ("gp2y0a41", 12e-3), ("gp2y0a21", 30e-3)] {
        let i = at(
            &format!("VCC vcc 0 5\nX1 vcc vo 0 sharp_ir type={kind}"),
            "I(VCC)",
        );
        assert!((i + current).abs() < 1e-6, "{kind}: {i}");
    }
    let v = at("VCC vcc 0 0\nX1 vcc vo 0 sharp_ir", "V(vo)");
    assert!(v.abs() < 1e-6, "{v}");
}
