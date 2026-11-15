//! The event-driven engine: delays, ramps, flip-flops, settling and loops. The gates
//! follow the rules of LTspice's `A` devices.

use simf_digital::Logic::{One, X, Z, Zero};
use simf_digital::{DigitalError, Engine, Function, Gate, Logic, NetId, Part, Timing, TruthTable};

const NS: f64 = 1e-9;

/// Equal times, to rounding.
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-15 * a.abs().max(b.abs()).max(1e-9)
}

/// Equal levels (volts). A level within a ramp comes from a difference of two times, so
/// it carries the rounding of the larger one.
fn same_level(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-12
}

/// The changes a net went through after the operating point: (start, value).
fn changes(e: &Engine, net: NetId) -> Vec<(f64, Logic)> {
    e.transitions(net)
        .iter()
        .skip(1)
        .map(|t| (t.start, t.value))
        .collect()
}

fn assert_changes(e: &Engine, net: NetId, expected: &[(f64, Logic)]) {
    let got = changes(e, net);
    let same = got.len() == expected.len()
        && got
            .iter()
            .zip(expected)
            .all(|(g, x)| close(g.0, x.0) && g.1 == x.1);
    assert!(same, "got {got:?}, expected {expected:?}");
}

/// A 0–5 V buffer from `input` to `output` with delay `td`.
fn buffer(name: &str, input: NetId, output: NetId, td: f64) -> Part {
    Part::new(name, Function::Gate(Gate::Buf))
        .inputs(&[input])
        .q(output)
        .levels(0.0, 5.0)
        .delay(td)
}

/// A 0–5 V inverter: a buffer through its complementary output.
fn inverter(name: &str, input: NetId, output: NetId, td: f64) -> Part {
    Part::new(name, Function::Gate(Gate::Buf))
        .inputs(&[input])
        .q_bar(output)
        .levels(0.0, 5.0)
        .delay(td)
}

#[test]
fn an_output_changes_td_after_its_input_and_its_complement_with_it() {
    let mut e = Engine::new();
    let (a, b, y, yb) = (e.net("a"), e.net("b"), e.net("y"), e.net("yb"));
    e.add(
        Part::new("A1", Function::Gate(Gate::And))
            .inputs(&[a, b])
            .q(y)
            .q_bar(yb)
            .levels(0.0, 5.0)
            .delay(10.0 * NS),
    )
    .unwrap();
    e.drive(a, Zero, 0.0);
    e.drive(b, One, 0.0);
    e.settle().unwrap();
    assert_eq!((e.value(y), e.value(yb)), (Zero, One));

    e.drive(a, One, 100.0 * NS);
    assert_eq!(e.next_event(), Some(100.0 * NS));
    e.advance(100.0 * NS).unwrap();
    // The change is scheduled, not made.
    assert!(close(e.next_event().unwrap(), 110.0 * NS));
    e.advance(109.0 * NS).unwrap();
    assert_eq!(e.value(y), Zero);
    e.advance(110.0 * NS).unwrap();
    assert_eq!((e.value(y), e.value(yb)), (One, Zero));
    assert_changes(&e, y, &[(110.0 * NS, One)]);
    assert_changes(&e, yb, &[(110.0 * NS, Zero)]);
    assert_eq!(e.level(y, 120.0 * NS), 5.0);
    assert_eq!(e.level(yb, 120.0 * NS), 0.0);
    // Before the change, the level was the old one.
    assert_eq!(e.level(y, 105.0 * NS), 0.0);
    assert_eq!(e.next_event(), None);
}

#[test]
fn pulses_shorter_than_the_delay_are_swallowed() {
    // A gate's input must hold for Td: pulses of 5 ns and 9 ns vanish
    // at Td = 10 ns, and one of 15 ns passes.
    let mut e = Engine::new();
    let (a, y) = (e.net("a"), e.net("y"));
    e.add(buffer("A1", a, y, 10.0 * NS)).unwrap();
    e.drive(a, Zero, 0.0);
    e.settle().unwrap();
    for (start, width) in [(100.0, 5.0), (300.0, 9.0), (200.0, 15.0)] {
        e.drive(a, One, start * NS);
        e.drive(a, Zero, (start + width) * NS);
    }
    e.advance(400.0 * NS).unwrap();
    assert_changes(&e, y, &[(210.0 * NS, One), (225.0 * NS, Zero)]);
}

#[test]
fn inputs_that_change_at_the_same_instant_make_no_glitch() {
    for order in [[0, 1], [1, 0]] {
        let mut e = Engine::new();
        let (a, b, y) = (e.net("a"), e.net("b"), e.net("y"));
        e.add(
            Part::new("A1", Function::Gate(Gate::And))
                .inputs(&[a, b])
                .q(y)
                .delay(10.0 * NS),
        )
        .unwrap();
        e.drive(a, One, 0.0);
        e.drive(b, Zero, 0.0);
        e.settle().unwrap();
        let changes_at_100 = [(a, Zero), (b, One)];
        for k in order {
            let (net, value) = changes_at_100[k];
            e.drive(net, value, 100.0 * NS);
        }
        e.advance(200.0 * NS).unwrap();
        assert_changes(&e, y, &[]);
    }
}

#[test]
fn a_load_sees_a_ramp_when_it_crosses_its_threshold() {
    // A driver with Trise = 4 ns and Tfall = 8 ns, from 0 to 5 V. A buffer at the
    // default threshold, 2.5 V; a Schmitt trigger at 3 V rising and 2 V falling; and a
    // buffer whose threshold, 6 V, the ramp never reaches.
    let mut e = Engine::new();
    let (a, n) = (e.net("a"), e.net("n"));
    let (o1, o2, o3) = (e.net("o1"), e.net("o2"), e.net("o3"));
    e.add(buffer("A1", a, n, 0.0).ramps(4.0 * NS, 8.0 * NS))
        .unwrap();
    e.add(buffer("L1", n, o1, 0.0)).unwrap();
    e.add(
        Part::new("L2", Function::Schmitt)
            .inputs(&[n])
            .q(o2)
            .levels(0.0, 5.0)
            .thresholds(3.0, 2.0),
    )
    .unwrap();
    e.add(buffer("L3", n, o3, 0.0).thresholds(6.0, 6.0))
        .unwrap();
    e.drive(a, Zero, 0.0);
    e.settle().unwrap();
    e.drive(a, One, 100.0 * NS);
    e.drive(a, Zero, 200.0 * NS);
    e.advance(300.0 * NS).unwrap();

    assert!(same_level(e.level(n, 101.0 * NS), 1.25));
    assert!(same_level(e.level(n, 202.0 * NS), 3.75));
    assert_changes(&e, o1, &[(102.0 * NS, One), (204.0 * NS, Zero)]);
    assert_changes(&e, o2, &[(102.4 * NS, One), (204.8 * NS, Zero)]);
    assert_changes(&e, o3, &[]);
}

#[test]
fn a_ramp_turned_back_midway_never_reaches_the_load() {
    // Td = 1 ns and 10 ns ramps: a 3 ns input pulse starts the ramp at 11 ns and turns
    // it back at 14 ns, at 1.5 V, with the same slope; the load at 2.5 V never sees it.
    let mut e = Engine::new();
    let (a, n, o) = (e.net("a"), e.net("n"), e.net("o"));
    e.add(buffer("A1", a, n, 1.0 * NS).ramps(10.0 * NS, 10.0 * NS))
        .unwrap();
    e.add(buffer("L1", n, o, 0.0)).unwrap();
    e.drive(a, Zero, 0.0);
    e.settle().unwrap();
    e.drive(a, One, 10.0 * NS);
    e.drive(a, Zero, 13.0 * NS);
    e.advance(100.0 * NS).unwrap();
    assert_changes(&e, o, &[]);
    let back = &e.transitions(n)[2];
    assert!(close(back.start, 14.0 * NS));
    assert!(same_level(back.from, 1.5));
    assert!(close(back.duration, 3.0 * NS));
    assert!(same_level(e.level(n, 15.5 * NS), 0.75));
}

/// A D flip-flop with Td = 5 ns: the clock rises every
/// 200 ns from 100 ns; D is high from 150 to 450 ns and from 750 ns on; PRE is high
/// from 600 to 650 ns and 1040 to 1120 ns; CLR from 950 to 1000 ns and 1080 to 1110 ns.
#[test]
fn a_d_flip_flop_samples_on_rising_edges_and_presets_and_clears_at_once() {
    let mut e = Engine::new();
    let [d, clk, pre, clr, q, qb] = ["d", "clk", "pre", "clr", "q", "qb"].map(|n| e.net(n));
    e.add(
        Part::new("A1", Function::DFlop)
            .pins(vec![Some(d), Some(clk), Some(pre), Some(clr)])
            .q(q)
            .q_bar(qb)
            .levels(0.0, 5.0)
            .delay(5.0 * NS),
    )
    .unwrap();
    for net in [d, clk, pre, clr] {
        e.drive(net, Zero, 0.0);
    }
    e.settle().unwrap();
    // It powers up with Q low.
    assert_eq!((e.value(q), e.value(qb)), (Zero, One));
    for k in 0..6 {
        let rise = (100.0 + 200.0 * f64::from(k)) * NS;
        e.drive(clk, One, rise);
        e.drive(clk, Zero, rise + 100.0 * NS);
    }
    for (net, high, low) in [
        (d, 150.0, 450.0),
        (pre, 600.0, 650.0),
        (clr, 950.0, 1000.0),
        (pre, 1040.0, 1120.0),
        (clr, 1080.0, 1110.0),
    ] {
        e.drive(net, One, high * NS);
        e.drive(net, Zero, low * NS);
    }
    e.drive(d, One, 750.0 * NS);
    // Q at each time.
    for (time, expected) in [
        (90.0, Zero),
        (200.0, Zero),
        (310.0, One),
        (400.0, One),
        (520.0, Zero),
        (620.0, One),
        (690.0, One),
        (720.0, Zero),
        (920.0, One),
        (960.0, Zero),
        (1030.0, Zero),
        (1060.0, One),
        (1090.0, One),
        (1115.0, One),
        (1130.0, One),
    ] {
        e.advance(time * NS).unwrap();
        assert_eq!(e.value(q), expected, "Q at {time} ns");
        assert_eq!(e.value(qb), !expected, "/Q at {time} ns");
    }
}

/// PRE and CLR have no fixed priority: while both are high the flip-flop
/// holds, so whichever came first wins, and releasing one lets the other act.
#[test]
fn a_d_flip_flop_holds_while_preset_and_clear_are_both_high() {
    let mut e = Engine::new();
    let [d, clk, pre, clr, q] = ["d", "clk", "pre", "clr", "q"].map(|n| e.net(n));
    e.add(
        Part::new("A1", Function::DFlop)
            .pins(vec![Some(d), Some(clk), Some(pre), Some(clr)])
            .q(q)
            .delay(5.0 * NS),
    )
    .unwrap();
    for net in [d, clk, pre, clr] {
        e.drive(net, Zero, 0.0);
    }
    e.settle().unwrap();
    // CLR from 10 to 50 ns, PRE from 30 to 70 ns; then PRE from 110 to 150 ns and CLR
    // from 130 to 170 ns.
    for (net, high, low) in [
        (clr, 10.0, 50.0),
        (pre, 30.0, 70.0),
        (pre, 110.0, 150.0),
        (clr, 130.0, 170.0),
    ] {
        e.drive(net, One, high * NS);
        e.drive(net, Zero, low * NS);
    }
    for (time, expected) in [
        (25.0, Zero),
        (45.0, Zero),
        (60.0, One),
        (90.0, One),
        (125.0, One),
        (145.0, One),
        (160.0, Zero),
        (190.0, Zero),
    ] {
        e.advance(time * NS).unwrap();
        assert_eq!(e.value(q), expected, "Q at {time} ns");
    }
}

#[test]
fn unknown_asynchronous_inputs_make_q_unknown_only_when_they_matter() {
    let mut e = Engine::new();
    let [d, clk, pre, clr, s, r, q, qs] =
        ["d", "clk", "pre", "clr", "s", "r", "q", "qs"].map(|n| e.net(n));
    e.add(
        Part::new("A1", Function::DFlop)
            .pins(vec![Some(d), Some(clk), Some(pre), Some(clr)])
            .q(q)
            .start_high(true),
    )
    .unwrap();
    e.add(
        Part::new("A2", Function::SrFlop)
            .pins(vec![Some(s), Some(r)])
            .q(qs),
    )
    .unwrap();
    for net in [d, clk, clr, r] {
        e.drive(net, Zero, 0.0);
    }
    // PRE unknown and Q already high: high either way.
    e.drive(pre, X, 0.0);
    e.drive(s, One, 0.0);
    e.settle().unwrap();
    assert_eq!((e.value(q), e.value(qs)), (One, One));
    // CLR unknown too: Q could be cleared or held, so it is unknown. R unknown with S
    // high: set or reset, unknown.
    e.drive(clr, X, 10.0 * NS);
    e.drive(r, X, 10.0 * NS);
    e.advance(20.0 * NS).unwrap();
    assert_eq!((e.value(q), e.value(qs)), (X, X));
}

#[test]
fn settling_again_after_new_inputs_keeps_the_flip_flops_state() {
    // DC sweeps settle at each point from the last one: gates follow their inputs, and
    // flip-flops keep their state, since no edge happens at DC.
    let mut e = Engine::new();
    let [a, y, d, clk, q] = ["a", "y", "d", "clk", "q"].map(|n| e.net(n));
    e.add(buffer("A1", a, y, 10.0 * NS)).unwrap();
    e.add(
        Part::new("A2", Function::DFlop)
            .pins(vec![Some(d), Some(clk), None, None])
            .q(q)
            .delay(10.0 * NS),
    )
    .unwrap();
    for net in [a, d, clk] {
        e.set(net, Zero);
    }
    e.settle().unwrap();
    assert_eq!((e.value(y), e.value(q)), (Zero, Zero));
    // A transient clocks the flip-flop high.
    e.drive(d, One, 10.0 * NS);
    e.drive(clk, One, 20.0 * NS);
    e.advance(100.0 * NS).unwrap();
    assert_eq!(e.value(q), One);
    // Settling again, as at the next point of a DC sweep: what is pending is dropped,
    // the gate follows its input at once, and the flip-flop keeps its state.
    e.drive(a, One, 150.0 * NS);
    e.set(clk, Zero);
    e.settle().unwrap();
    assert_eq!((e.value(y), e.value(q)), (Zero, One));
    assert_eq!(e.next_event(), None);
    e.set(a, One);
    e.settle().unwrap();
    assert_eq!(e.value(y), One);
    // Every net is constant from time 0 again.
    assert_eq!(e.transitions(y).len(), 1);
    assert_eq!((e.time(), e.level(y, 0.0)), (0.0, 5.0));

    // Reset: as after the parts were added, before anything was set.
    e.reset();
    for net in [a, d, clk] {
        e.set(net, Zero);
    }
    e.settle().unwrap();
    assert_eq!((e.value(y), e.value(q)), (Zero, Zero));
}

/// A D flip-flop from `d` and `clk` to `q` and `q_bar`.
fn d_flop(name: &str, d: NetId, clk: NetId, q: NetId, q_bar: NetId) -> Part {
    Part::new(name, Function::DFlop)
        .pins(vec![Some(d), Some(clk), None, None])
        .q(q)
        .q_bar(q_bar)
        .levels(0.0, 5.0)
        .delay(10.0 * NS)
}

#[test]
fn settling_a_sweep_point_clocks_a_flip_flop_whose_clock_rose_since_the_last_one() {
    // A1 reads d; A2 and A3 divide the clock, each with D from its own /Q, and A4
    // buffers A3's Q. A3 comes first, so its clock rises only after A2 is clocked.
    let mut e = Engine::new();
    let [d, clk, q, nq, q2, nq2, q3, nq3, y] =
        ["d", "clk", "q", "nq", "q2", "nq2", "q3", "nq3", "y"].map(|n| e.net(n));
    e.add(d_flop("A3", nq3, q2, q3, nq3)).unwrap();
    e.add(d_flop("A1", d, clk, q, nq)).unwrap();
    e.add(d_flop("A2", nq2, clk, q2, nq2)).unwrap();
    e.add(buffer("A4", q3, y, 10.0 * NS)).unwrap();
    let outputs = |e: &Engine| [e.value(q), e.value(q2), e.value(q3), e.value(y)];
    // An operating point: a clock that is high already is no edge.
    e.set(d, One);
    e.set(clk, One);
    e.settle().unwrap();
    assert_eq!(outputs(&e), [Zero, Zero, Zero, Zero]);
    // The clock falls, then rises: D is clocked in, and A2's edge clocks A3.
    e.set(clk, Zero);
    e.settle_sweep_point().unwrap();
    assert_eq!(outputs(&e), [Zero, Zero, Zero, Zero]);
    e.set(clk, One);
    e.settle_sweep_point().unwrap();
    assert_eq!(outputs(&e), [One, One, One, One]);
    assert_eq!((e.value(nq2), e.value(nq3)), (Zero, Zero));
    // Still high: no new edge. A clock that stays high while D changes clocks nothing.
    e.set(d, Zero);
    e.settle_sweep_point().unwrap();
    assert_eq!(outputs(&e), [One, One, One, One]);
    // The next rise toggles A2 back; its falling Q is no edge for A3.
    e.set(clk, Zero);
    e.settle_sweep_point().unwrap();
    e.set(clk, One);
    e.settle_sweep_point().unwrap();
    assert_eq!(outputs(&e), [Zero, Zero, One, One]);
    assert_eq!(e.next_event(), None);
    assert_eq!(e.transitions(q2).len(), 1);
    // Plain settling never clocks.
    e.set(clk, Zero);
    e.settle().unwrap();
    e.set(clk, One);
    e.settle().unwrap();
    assert_eq!(outputs(&e), [Zero, Zero, One, One]);
}

#[test]
fn starting_without_an_operating_point_switches_each_part_after_its_delay() {
    // As with uic: every net starts low, and each part changes what disagrees with its
    // inputs Td later. A ring of three inverters has no operating point; started this
    // way, all three switch together.
    let mut e = Engine::new();
    let [n1, n2, n3, a, y, clk, q, nq] =
        ["n1", "n2", "n3", "a", "y", "clk", "q", "nq"].map(|n| e.net(n));
    e.add(inverter("A1", n1, n2, 10.0 * NS)).unwrap();
    e.add(inverter("A2", n2, n3, 10.0 * NS)).unwrap();
    e.add(inverter("A3", n3, n1, 10.0 * NS)).unwrap();
    // A net set from outside is read at once, and a flip-flop's /Q starts low too.
    e.add(buffer("A4", a, y, 0.0)).unwrap();
    e.add(d_flop("A5", a, clk, q, nq)).unwrap();
    e.set(a, One);
    e.set(clk, Zero);
    e.start();
    for net in [n1, n2, n3, y, q, nq] {
        assert_eq!(e.transitions(net).len(), 1);
        assert_eq!(e.level(net, 0.0), 0.0);
    }
    e.advance(35.0 * NS).unwrap();
    for net in [n1, n2, n3] {
        assert_changes(
            &e,
            net,
            &[(10.0 * NS, One), (20.0 * NS, Zero), (30.0 * NS, One)],
        );
    }
    assert_changes(&e, y, &[(0.0, One)]);
    assert_changes(&e, nq, &[(10.0 * NS, One)]);
    assert_changes(&e, q, &[]);
}

#[test]
fn the_engine_tells_when_a_net_that_parts_drive_jumped() {
    // A step is a jump; a ramp, or a net set from outside, is not.
    let mut e = Engine::new();
    let [a, y, r] = ["a", "y", "r"].map(|n| e.net(n));
    e.add(buffer("A1", a, y, 10.0 * NS)).unwrap();
    e.add(buffer("A2", a, r, 20.0 * NS).ramps(4.0 * NS, 4.0 * NS))
        .unwrap();
    e.drive(a, Zero, 0.0);
    e.settle().unwrap();
    e.drive(a, One, 100.0 * NS);
    e.advance(100.0 * NS).unwrap();
    assert!(!e.take_jumped());
    e.advance(110.0 * NS).unwrap();
    assert!(e.take_jumped());
    assert!(!e.take_jumped());
    e.advance(130.0 * NS).unwrap();
    assert!(!e.take_jumped());
}

#[test]
fn an_output_with_tau_approaches_its_level_exponentially() {
    // LTspice's Tau: the level itself follows an RC, 63 % of the way at Tau.
    let mut e = Engine::new();
    let [a, n, o] = ["a", "n", "o"].map(|n| e.net(n));
    e.add(buffer("A1", a, n, 0.0).tau(10.0 * NS)).unwrap();
    e.add(buffer("L1", n, o, 0.0)).unwrap();
    e.drive(a, Zero, 0.0);
    e.settle().unwrap();
    e.drive(a, One, 100.0 * NS);
    e.advance(300.0 * NS).unwrap();
    let expected = 5.0 * (1.0 - (-1.0f64).exp());
    assert!(same_level(e.level(n, 110.0 * NS), expected));
    // The load reads it at 2.5 V: after Tau·ln 2.
    assert_changes(&e, o, &[(100.0 * NS + 10.0 * NS * 2f64.ln(), One)]);
}

#[test]
fn the_ends_of_ramps_are_corners() {
    let mut e = Engine::new();
    let (a, n) = (e.net("a"), e.net("n"));
    e.add(buffer("A1", a, n, 1.0 * NS).ramps(4.0 * NS, 8.0 * NS))
        .unwrap();
    e.drive(a, Zero, 0.0);
    e.settle().unwrap();
    assert_eq!(e.next_corner(0.0), None);
    e.drive(a, One, 10.0 * NS);
    e.advance(11.0 * NS).unwrap();
    // The ramp started at 11 ns and ends at 15 ns.
    assert!(close(e.next_corner(11.0 * NS).unwrap(), 15.0 * NS));
    e.advance(16.0 * NS).unwrap();
    assert_eq!(e.next_corner(16.0 * NS), None);
}

#[test]
fn a_d_flip_flop_whose_d_reads_its_own_complement_toggles() {
    // At the operating point D reads /Q, which is high: the first edge sets Q.
    let mut e = Engine::new();
    let [clk, q, qb] = ["clk", "q", "qb"].map(|n| e.net(n));
    e.add(
        Part::new("A1", Function::DFlop)
            .pins(vec![Some(qb), Some(clk), None, None])
            .q(q)
            .q_bar(qb)
            .delay(5.0 * NS),
    )
    .unwrap();
    e.drive(clk, Zero, 0.0);
    e.settle().unwrap();
    for edge in [100.0, 300.0, 500.0] {
        e.drive(clk, One, edge * NS);
        e.drive(clk, Zero, (edge + 100.0) * NS);
    }
    e.advance(600.0 * NS).unwrap();
    assert_changes(
        &e,
        q,
        &[(105.0 * NS, One), (305.0 * NS, Zero), (505.0 * NS, One)],
    );
}

#[test]
fn a_d_flip_flop_can_power_up_high() {
    let mut e = Engine::new();
    let [d, clk, q] = ["d", "clk", "q"].map(|n| e.net(n));
    e.add(
        Part::new("A1", Function::DFlop)
            .pins(vec![Some(d), Some(clk), None, None])
            .q(q)
            .start_high(true),
    )
    .unwrap();
    e.drive(d, Zero, 0.0);
    e.drive(clk, Zero, 0.0);
    e.settle().unwrap();
    assert_eq!(e.value(q), One);
}

#[test]
fn an_sr_flip_flop_holds_and_reset_wins() {
    // S from 100 to 150 ns, R from 300 to 350 ns, then S
    // from 500 to 600 ns and R from 520 to 580 ns.
    let mut e = Engine::new();
    let [s, r, q, qb] = ["s", "r", "q", "qb"].map(|n| e.net(n));
    e.add(
        Part::new("A2", Function::SrFlop)
            .pins(vec![Some(s), Some(r)])
            .q(q)
            .q_bar(qb)
            .delay(5.0 * NS),
    )
    .unwrap();
    e.drive(s, Zero, 0.0);
    e.drive(r, Zero, 0.0);
    e.settle().unwrap();
    for (net, high, low) in [
        (s, 100.0, 150.0),
        (r, 300.0, 350.0),
        (s, 500.0, 600.0),
        (r, 520.0, 580.0),
    ] {
        e.drive(net, One, high * NS);
        e.drive(net, Zero, low * NS);
    }
    for (time, expected) in [
        (1.0, Zero),
        (200.0, One),
        (400.0, Zero),
        (510.0, One),
        (550.0, Zero),
        (590.0, One),
        (700.0, One),
    ] {
        e.advance(time * NS).unwrap();
        assert_eq!(
            (e.value(q), e.value(qb)),
            (expected, !expected),
            "at {time} ns"
        );
    }
}

#[test]
fn settling_finds_the_operating_point_of_gates_and_latches() {
    let mut e = Engine::new();
    let [a, n1, n2, s, r, q, qb] = ["a", "n1", "n2", "s", "r", "q", "qb"].map(|n| e.net(n));
    // A chain: a → inverter → inverter.
    e.add(inverter("A1", a, n1, 10.0 * NS)).unwrap();
    e.add(inverter("A2", n1, n2, 10.0 * NS)).unwrap();
    // A latch of two NANDs (AND through /Q), with both inputs high: it holds a state.
    let nand = |name: &str, x: NetId, y: NetId, out: NetId| {
        Part::new(name, Function::Gate(Gate::And))
            .inputs(&[x, y])
            .q_bar(out)
            .delay(10.0 * NS)
    };
    e.add(nand("A3", s, qb, q)).unwrap();
    e.add(nand("A4", r, q, qb)).unwrap();
    e.drive(a, One, 0.0);
    e.drive(s, One, 0.0);
    e.drive(r, One, 0.0);
    e.settle().unwrap();
    assert_eq!((e.value(n1), e.value(n2)), (Zero, One));
    assert_ne!(e.value(q), e.value(qb));
    assert!(matches!(e.value(q), Zero | One));
}

#[test]
fn a_loop_with_no_operating_point_is_an_error_naming_it() {
    // A free ring of three inverters: no state is consistent.
    let mut e = Engine::new();
    let [a, n1, n2, n3] = ["a", "n1", "n2", "n3"].map(|n| e.net(n));
    e.add(inverter("A1", n1, n2, 10.0 * NS)).unwrap();
    e.add(inverter("A2", n2, n3, 10.0 * NS)).unwrap();
    e.add(inverter("A3", n3, n1, 10.0 * NS)).unwrap();
    // An unrelated gate, which the error does not name.
    let out = e.net("out");
    e.add(buffer("B1", a, out, 0.0)).unwrap();
    e.drive(a, One, 0.0);
    match e.settle() {
        Err(DigitalError::NoOperatingPoint { parts }) => {
            assert_eq!(parts, ["A1", "A2", "A3"]);
        }
        other => panic!("{other:?}"),
    }
    let message = e.settle().unwrap_err().to_string();
    assert!(message.contains("A1, A2, A3"), "{message}");
}

/// A ring of three with an enable: a NAND of the enable and the last node, then two
/// inverters, Td = 10 ns. The enable is low at the operating point.
fn enabled_ring(e: &mut Engine, td: f64) -> [NetId; 4] {
    let [en, n1, n2, n3] = ["en", "n1", "n2", "n3"].map(|n| e.net(n));
    e.add(
        Part::new("A1", Function::Gate(Gate::And))
            .inputs(&[en, n3])
            .q_bar(n1)
            .levels(0.0, 5.0)
            .delay(td),
    )
    .unwrap();
    e.add(inverter("A2", n1, n2, td)).unwrap();
    e.add(inverter("A3", n2, n3, td)).unwrap();
    e.drive(en, Zero, 0.0);
    [en, n1, n2, n3]
}

#[test]
fn a_ring_with_an_enable_oscillates_with_a_period_of_six_delays() {
    let mut e = Engine::new();
    let [en, n1, n2, n3] = enabled_ring(&mut e, 10.0 * NS);
    e.settle().unwrap();
    assert_eq!([e.value(n1), e.value(n2), e.value(n3)], [One, Zero, One]);
    e.drive(en, One, 50.0 * NS);
    e.advance(200.0 * NS).unwrap();
    assert_changes(
        &e,
        n1,
        &[
            (60.0 * NS, Zero),
            (90.0 * NS, One),
            (120.0 * NS, Zero),
            (150.0 * NS, One),
            (180.0 * NS, Zero),
        ],
    );
}

#[test]
fn a_loop_with_no_delay_is_an_error_when_it_starts_oscillating() {
    let mut e = Engine::new();
    let [en, ..] = enabled_ring(&mut e, 0.0);
    e.settle().unwrap();
    e.drive(en, One, 50.0 * NS);
    match e.advance(100.0 * NS) {
        Err(DigitalError::ZeroDelayLoop { parts, time }) => {
            assert_eq!(parts, ["A1", "A2", "A3"]);
            assert!(close(time, 50.0 * NS));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn outputs_that_disagree_on_a_net_make_it_unknown() {
    let mut e = Engine::new();
    let [a, b, n, o] = ["a", "b", "n", "o"].map(|n| e.net(n));
    e.add(buffer("A1", a, n, 0.0)).unwrap();
    e.add(buffer("A2", b, n, 0.0)).unwrap();
    e.add(buffer("L1", n, o, 0.0)).unwrap();
    e.drive(a, One, 0.0);
    e.drive(b, Zero, 0.0);
    e.settle().unwrap();
    assert_eq!((e.value(n), e.value(o)), (X, X));
    // Shown halfway between the levels.
    assert_eq!(e.level(n, 0.0), 2.5);
    e.drive(b, One, 10.0 * NS);
    e.advance(20.0 * NS).unwrap();
    assert_eq!((e.value(n), e.value(o)), (One, One));
}

#[test]
fn parts_are_checked_when_added() {
    let mut e = Engine::new();
    let (a, y) = (e.net("a"), e.net("y"));
    for (part, needle) in [
        (
            Part::new("G1", Function::Gate(Gate::And)).q(y),
            "needs 1 to 8 inputs",
        ),
        (
            Part::new("G2", Function::Gate(Gate::And))
                .inputs(&[a; 9])
                .q(y),
            "needs 1 to 8 inputs",
        ),
        (
            Part::new("G3", Function::Gate(Gate::Buf)).inputs(&[a]),
            "has no output",
        ),
        (buffer("G4", a, y, -1.0), "the delay must be"),
        (
            buffer("G5", a, y, 0.0).levels(5.0, 5.0),
            "Vhigh must be above Vlow",
        ),
        (
            buffer("G6", a, y, 0.0).thresholds(2.0, 3.0),
            "falling threshold",
        ),
        (
            Part::new("F1", Function::DFlop).pins(vec![Some(a)]).q(y),
            "4 inputs",
        ),
    ] {
        let message = e.add(part).unwrap_err().to_string();
        assert!(
            message.contains(needle),
            "`{message}` should mention `{needle}`"
        );
    }
}

#[test]
fn a_gate_takes_up_to_eight_inputs() {
    // The 74HC30's NAND of eight; a ninth input is an error.
    let mut e = Engine::new();
    let ins: Vec<NetId> = (0..9).map(|k| e.net(&format!("i{k}"))).collect();
    let y = e.net("y");
    e.add(
        Part::new("A1", Function::Gate(Gate::And))
            .inputs(&ins[..8])
            .q_bar(y)
            .levels(0.0, 5.0)
            .delay(10.0 * NS),
    )
    .unwrap();
    for &n in &ins[..8] {
        e.drive(n, One, 0.0);
    }
    e.settle().unwrap();
    assert_eq!(e.value(y), Zero);
    e.drive(ins[7], Zero, 100.0 * NS);
    e.advance(200.0 * NS).unwrap();
    assert_changes(&e, y, &[(110.0 * NS, One)]);
    let message = e
        .add(Part::new("A2", Function::Gate(Gate::And)).inputs(&ins).q(y))
        .unwrap_err()
        .to_string();
    assert!(message.contains("1 to 8 inputs, got 9"), "{message}");
}

/// A 0–5 V tri-state buffer from `data` to `output`, enabled while `enable` is high,
/// with data delay `td` and enable delay `ten`.
fn tristate(name: &str, data: NetId, enable: NetId, output: NetId, td: f64, ten: f64) -> Part {
    Part::new(name, Function::Tristate)
        .inputs(&[data, enable])
        .q(output)
        .levels(0.0, 5.0)
        .delay(td)
        .enable_delay(ten)
}

#[test]
fn a_tristate_output_floats_while_disabled() {
    // Two tri-state buffers on one bus, read by a buffer. A change to or from Z takes the
    // enable delay; a change of the data while enabled takes the data delay.
    let mut e = Engine::new();
    let [a, b, ea, eb, bus, y, nbus] = ["a", "b", "ea", "eb", "bus", "y", "nbus"].map(|n| e.net(n));
    e.add(tristate("T1", a, ea, bus, 10.0 * NS, 20.0 * NS))
        .unwrap();
    e.add(tristate("T2", b, eb, bus, 10.0 * NS, 20.0 * NS))
        .unwrap();
    e.add(buffer("L1", bus, y, 0.0)).unwrap();
    // An inverting tri-state: its /Q floats too.
    e.add(
        Part::new("T3", Function::Tristate)
            .inputs(&[a, ea])
            .q_bar(nbus)
            .levels(0.0, 5.0),
    )
    .unwrap();
    for (net, value) in [(a, One), (b, Zero), (ea, One), (eb, Zero)] {
        e.set(net, value);
    }
    e.settle().unwrap();
    assert_eq!((e.value(bus), e.value(y), e.value(nbus)), (One, One, Zero));
    // T1 off: the bus floats, which an input reads as unknown, and shows halfway.
    e.drive(ea, Zero, 100.0 * NS);
    // T2 on, driving 0; then its data rises.
    e.drive(eb, One, 200.0 * NS);
    e.drive(b, One, 300.0 * NS);
    // T1 on again, driving 1 like T2; then its data falls: the two disagree.
    e.drive(ea, One, 400.0 * NS);
    e.drive(a, Zero, 500.0 * NS);
    e.advance(600.0 * NS).unwrap();
    assert_changes(
        &e,
        bus,
        &[
            (120.0 * NS, Z),
            (220.0 * NS, Zero),
            (310.0 * NS, One),
            (510.0 * NS, X),
        ],
    );
    assert!(same_level(e.level(bus, 150.0 * NS), 2.5));
    assert_changes(
        &e,
        y,
        &[
            (120.0 * NS, X),
            (220.0 * NS, Zero),
            (310.0 * NS, One),
            (510.0 * NS, X),
        ],
    );
    assert_changes(
        &e,
        nbus,
        &[(100.0 * NS, Z), (400.0 * NS, Zero), (500.0 * NS, One)],
    );
}

#[test]
fn a_tristate_output_lets_go_after_its_disable_delay() {
    // Enabling takes the enable delay, 20 ns; disabling the disable delay, 35 ns. Without
    // a disable delay, disabling takes the enable delay (the test above).
    let mut e = Engine::new();
    let [a, en, y] = ["a", "en", "y"].map(|n| e.net(n));
    let part = e
        .add(tristate("T1", a, en, y, 10.0 * NS, 20.0 * NS).disable_delay(35.0 * NS))
        .unwrap();
    e.set(a, One);
    e.set(en, Zero);
    e.settle().unwrap();
    assert_eq!(e.value(y), Z);
    e.drive(en, One, 100.0 * NS);
    e.drive(en, Zero, 300.0 * NS);
    e.advance(400.0 * NS).unwrap();
    // New timing applies to both delays.
    e.set_timing(
        part,
        Timing {
            td: 10.0 * NS,
            ten: 5.0 * NS,
            tdis: 50.0 * NS,
            trise: 0.0,
            tfall: 0.0,
        },
    );
    e.drive(en, One, 500.0 * NS);
    e.drive(en, Zero, 600.0 * NS);
    e.advance(700.0 * NS).unwrap();
    assert_changes(
        &e,
        y,
        &[
            (120.0 * NS, One),
            (335.0 * NS, Z),
            (505.0 * NS, One),
            (650.0 * NS, Z),
        ],
    );
}

#[test]
fn a_truth_table_gives_unknown_only_when_an_unknown_input_matters() {
    // y = a & !b | c, input k being bit k of the row.
    let table = TruthTable::new(3, |row| (row & 1 == 1 && row & 2 == 0) || row & 4 == 4).unwrap();
    let mut e = Engine::new();
    let [a, b, c, y, ny] = ["a", "b", "c", "y", "ny"].map(|n| e.net(n));
    e.add(
        Part::new("E1", Function::Table(table))
            .inputs(&[a, b, c])
            .q(y)
            .q_bar(ny)
            .levels(0.0, 5.0),
    )
    .unwrap();
    let check = |e: &mut Engine, values: [Logic; 3], expected: Logic| {
        for (net, value) in [a, b, c].into_iter().zip(values) {
            e.set(net, value);
        }
        e.settle().unwrap();
        assert_eq!(e.value(y), expected, "{values:?}");
        assert_eq!(e.value(ny), !expected, "{values:?}");
    };
    for row in 0..8usize {
        let bit = |k: usize| Logic::from(row >> k & 1 == 1);
        let expected = Logic::from((row & 1 == 1 && row & 2 == 0) || row & 4 == 4);
        check(&mut e, [bit(0), bit(1), bit(2)], expected);
    }
    // c high decides it, whatever a and b are; with c low, b decides it when high.
    check(&mut e, [X, X, One], One);
    check(&mut e, [X, One, Zero], Zero);
    check(&mut e, [X, Zero, Zero], X);
    check(&mut e, [One, Zero, X], One);
    check(&mut e, [Zero, Zero, X], X);
    assert!(TruthTable::new(9, |_| true).is_err());
    let message = Engine::new()
        .add(Part::new("E2", Function::Table(table)).inputs(&[a, b]).q(y))
        .unwrap_err()
        .to_string();
    assert!(message.contains("it has 3 inputs"), "{message}");
}

#[test]
fn new_timing_applies_to_the_changes_scheduled_after_it() {
    // As when the supply of a part changes: a change already scheduled keeps its time,
    // and takes the ramp in effect when it starts; the next one takes the new delay.
    let mut e = Engine::new();
    let (a, y) = (e.net("a"), e.net("y"));
    let part = e.add(buffer("A1", a, y, 10.0 * NS)).unwrap();
    e.drive(a, Zero, 0.0);
    e.settle().unwrap();
    e.drive(a, One, 100.0 * NS);
    e.advance(105.0 * NS).unwrap();
    e.set_timing(
        part,
        Timing {
            td: 20.0 * NS,
            ten: 20.0 * NS,
            tdis: 20.0 * NS,
            trise: 4.0 * NS,
            tfall: 8.0 * NS,
        },
    );
    e.drive(a, Zero, 300.0 * NS);
    e.advance(400.0 * NS).unwrap();
    assert_changes(&e, y, &[(110.0 * NS, One), (320.0 * NS, Zero)]);
    assert!(close(e.transitions(y)[1].duration, 4.0 * NS));
    assert!(close(e.transitions(y)[2].duration, 8.0 * NS));
}
