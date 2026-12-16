//! An LED's glow from a simulation: a 50 % PWM through 220 Ω lights the red LED at half
//! its on-current, which the LED's own equation gives.

use simf_gui::run::Glow;
use simf_gui::run::glow::WINDOW;
use simf_netlist::{ParseOptions, parse_with, simulate};

/// The current the shipped red LED (`led.toml`: IS, N, RS) takes from `v` through `r`,
/// solved from V = N·Vt·ln(I/IS + 1) + I·RS by bisection.
fn led_current(v: f64, r: f64) -> f64 {
    let (is, n, rs) = (6.66e-19, 1.747, 9.06);
    // kT/q at 27 °C, as SimF's devices.
    let vt = 1.380649e-23 * 300.15 / 1.602176634e-19;
    let (mut lo, mut hi) = (0.0, v / r);
    for _ in 0..200 {
        let i = 0.5 * (lo + hi);
        let drop = n * vt * (i / is + 1.0).ln() + i * (rs + r);
        if drop > v { hi = i } else { lo = i }
    }
    0.5 * (lo + hi)
}

#[test]
fn a_pwm_led_glows_at_its_average_current() {
    let text = "pwm led\nV1 in 0 PULSE(0 5 0 1u 1u 0.499m 1m)\nR1 in a 220\nX1 a 0 led\n\
                .tran 0 40m 0 10u\n";
    let options = ParseOptions {
        pin_currents: vec!["X1.a".into()],
        ..ParseOptions::default()
    };
    let netlist = parse_with(text, std::path::Path::new("."), &options).unwrap();
    let simulation = simulate(&netlist).unwrap();
    let data = &simulation.runs[0].datasets[0];
    let t = &data.axis.as_ref().unwrap().values;
    let i = &data.signal("I(X1:a)").unwrap().values;
    let mut glow = Glow::new();
    for (&t, &i) in t.iter().zip(i) {
        glow.push(t, i);
    }
    // On for 0.499 ms plus half of each 1 µs edge: 0.5 of the period.
    let on = led_current(5.0, 220.0);
    let want = 0.5 * on;
    let average = glow.average().unwrap();
    assert!(
        (average - want).abs() < 5e-3 * want,
        "{average} vs {want} (on {on})"
    );
    assert!(t.last().unwrap() - WINDOW > 0.0);
    // Fully lit at 20 mA: about a third.
    let brightness = glow.brightness(20e-3);
    assert!((brightness - want / 20e-3).abs() < 5e-3, "{brightness}");
}
