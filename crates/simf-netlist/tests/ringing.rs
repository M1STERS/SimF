//! After an edge, a circuit at rest is drawn at rest: the trapezoidal rule's ringing (a
//! value that jumps up and down at every step) is damped out.

use simf_core::Dataset;

fn run(text: &str) -> Dataset {
    let netlist = simf_netlist::parse(text).unwrap();
    let simulation = simf_netlist::simulate(&netlist).unwrap();
    simulation.runs[0].datasets[0].clone()
}

/// The highest less the lowest value of `signal` from `from` to `to`.
fn spread(data: &Dataset, signal: &str, from: f64, to: f64) -> f64 {
    let times = &data.axis.as_ref().unwrap().values;
    let values: Vec<f64> = times
        .iter()
        .zip(&data.signal(signal).unwrap().values)
        .filter(|&(&t, _)| t >= from && t <= to)
        .map(|(_, &v)| v)
        .collect();
    assert!(values.len() > 10, "{} points", values.len());
    values.iter().fold(f64::MIN, |m, &v| m.max(v)) - values.iter().fold(f64::MAX, |m, &v| m.min(v))
}

#[test]
fn an_led_just_lit_stays_at_its_voltage() {
    // Its 50 pF through 245 Ω settle in some 10 ns; the steps grow to 80 µs.
    let data =
        run("led\nV1 in 0 PULSE(0 5 10u 1n 1n 5m 10m)\nR1 in a 245\nX1 a 0 led\n.tran 0 4m\n");
    let off = spread(&data, "V(a)", 100e-6, 4e-3);
    assert!(off < 1e-6, "V(a) moves by {off:e} V at rest");
    let off = spread(&data, "I(R1)", 100e-6, 4e-3);
    assert!(off < 1e-8, "I(R1) moves by {off:e} A at rest");
}

#[test]
fn an_oscillator_on_a_bias_still_starts() {
    // A tank at 1 MHz with 5 V and 1 A of bias and a negative resistance, moved by 1 mV.
    // Next to the bias it is so small that the steps are more than half a period long,
    // and it turns round at most points; it grows all the same.
    let data = run(
        "tank\nV1 vdd 0 PWL(0 5 1u 5 1.01u 5.001)\nL1 vdd a 1u\nC1 a 0 25.33n\n\
         B1 a 0 I=1-0.0159*(V(a)-5.001)+0.02*(V(a)-5.001)**3\n.tran 0 30u\n",
    );
    let early = spread(&data, "V(a)", 1e-6, 8e-6);
    let late = spread(&data, "V(a)", 22e-6, 30e-6);
    assert!(late > 3.0 * early, "from {early} V to {late} V");
}

#[test]
fn a_real_oscillation_is_not_damped() {
    // An LC tank with next to no loss, over 100 periods of 1 µs at the steps the
    // truncation error chooses: it keeps its height.
    let data = run("tank\nC1 a 0 159.155n ic=1\nL1 a 0 159.155n\n.tran 0 100u 0 50n uic\n");
    let first = spread(&data, "V(a)", 0.0, 2e-6);
    let last = spread(&data, "V(a)", 98e-6, 100e-6);
    assert!(
        (first - 2.0).abs() < 0.02 && (last - first).abs() < 0.02,
        "{first} {last}"
    );
}
