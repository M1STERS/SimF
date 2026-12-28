//! A run's points as its signals' changes: the same values, bit for bit, as the list of
//! every signal at every point.

use std::ops::Range;

use simf_core::{AnalysisKind, Dataset, Recording, Signal, SignalKind, Stretch};

fn points(t: &[f64], signals: &[(&str, &[f64])]) -> Dataset {
    let signal = |name: &str, kind, values: &[f64]| Signal {
        values: values.to_vec(),
        ..Signal::new(name, kind)
    };
    Dataset {
        analysis: AnalysisKind::Transient,
        axis: Some(signal("time", SignalKind::Time, t)),
        signals: signals
            .iter()
            .map(|(name, values)| signal(name, SignalKind::Voltage, values))
            .collect(),
        events: Vec::new(),
    }
}

fn recording(points: &Dataset) -> Recording {
    Recording::from_dataset(points).unwrap()
}

fn bits(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| v.to_bits()).collect()
}

/// The names, the times and every value, bit for bit.
fn assert_same(a: &Dataset, b: &Dataset, what: &str) {
    let time = |d: &Dataset| bits(&d.axis.as_ref().unwrap().values);
    assert_eq!(time(a), time(b), "{what}: time");
    assert_eq!(a.signals.len(), b.signals.len(), "{what}");
    for (a, b) in a.signals.iter().zip(&b.signals) {
        assert_eq!((&a.name, a.kind), (&b.name, b.kind), "{what}");
        assert_eq!(bits(&a.values), bits(&b.values), "{what}: {}", a.name);
    }
}

/// Numbers that look random, the same every time (a linear congruential generator).
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = (self.0.wrapping_mul(6364136223846793005)).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// `n` points of three signals: one that rests for long stretches, one that nearly always
/// moves, and one with the values that compare in odd ways.
fn mixed(n: usize, seed: u64) -> Dataset {
    let odd = [0.0, -0.0, f64::NAN, -f64::NAN, f64::INFINITY, 1.0];
    let mut dice = Dice(seed);
    let (mut rests, mut moves, mut strange) = (Vec::new(), Vec::new(), Vec::new());
    let mut level = 0.0;
    for k in 0..n {
        if dice.below(9) == 0 {
            level = dice.below(4) as f64;
        }
        rests.push(level);
        moves.push((k as f64 * 0.7).sin() * f64::from(dice.below(5) != 0));
        strange.push(odd[dice.below(6) as usize]);
    }
    let t: Vec<f64> = (0..n).map(|k| k as f64).collect();
    points(
        &t,
        &[
            ("V(rests)", &rests),
            ("V(moves)", &moves),
            ("V(odd)", &strange),
        ],
    )
}

fn part(d: &Dataset, range: Range<usize>) -> Dataset {
    let cut = |s: &Signal| Signal {
        values: s.values[range.clone()].to_vec(),
        ..Signal::new(s.name.clone(), s.kind)
    };
    Dataset {
        analysis: d.analysis,
        axis: d.axis.as_ref().map(cut),
        signals: d.signals.iter().map(cut).collect(),
        events: Vec::new(),
    }
}

#[test]
fn every_value_comes_back_as_it_was() {
    for seed in 0..50 {
        let all = mixed(200, seed);
        let run = recording(&all);
        assert_eq!(run.len(), 200);
        for signal in &all.signals {
            // (Found by name, in any case.)
            let track = run.track(&signal.name.to_lowercase()).unwrap();
            assert_eq!(bits(&track.values()), bits(&signal.values));
            assert_eq!(
                track.last().unwrap().to_bits(),
                signal.values[199].to_bits()
            );
        }
        assert_same(&run.into_dataset(), &all, "one list");
    }
}

#[test]
fn points_that_are_no_run_are_refused() {
    let good = points(&[0.0, 1.0], &[("V(a)", &[1.0, 2.0])]);
    let mut no_time = good.clone();
    no_time.axis = None;
    let mut short = good.clone();
    short.signals[0].values.pop();
    let mut complex = good.clone();
    complex.signals[0].imaginary = Some(vec![0.0; 2]);
    assert!(Recording::from_dataset(&good).is_some());
    for bad in [no_time, short, complex] {
        assert!(Recording::from_dataset(&bad).is_none(), "{bad:?}");
    }
}

#[test]
fn what_repeats_takes_no_room() {
    let n = 10_000;
    let t: Vec<f64> = (0..n).map(|k| k as f64).collect();
    let still = vec![5.0; n];
    let step: Vec<f64> = (0..n).map(|k| f64::from(k >= 4000)).collect();
    let all = points(
        &t,
        &[("V(still)", &still), ("V(step)", &step), ("V(t)", &t)],
    );
    let run = recording(&all);
    // The times, one value, two, and all of the third's.
    assert_eq!(run.stored(), n + 1 + 2 + n);
    assert_eq!(recording(&points(&[], &[("V(a)", &[])])).stored(), 0);
}

#[test]
fn stretches_are_the_values_and_the_gaps_in_order() {
    let t: Vec<f64> = (0..8).map(|k| k as f64).collect();
    let y = [1.0, 2.0, 2.0, 2.0, 3.0, 4.0, 4.0, 4.0];
    let run = recording(&points(&t, &[("V(y)", &y)]));
    let track = run.track("V(y)").unwrap();
    let stretches: Vec<_> = track.stretches().collect();
    assert_eq!(
        stretches,
        [
            (0..2, Stretch::Values(&[1.0, 2.0])),
            (2..4, Stretch::Held(2.0)),
            (4..6, Stretch::Values(&[3.0, 4.0])),
            (6..8, Stretch::Held(4.0)),
        ]
    );
}

/// A run handed over in pieces: a signal that rests has no value in the later ones, which
/// still know what it is; and pieces joined again are the whole.
#[test]
fn pieces_know_what_a_resting_signal_was_and_join_into_the_whole() {
    for seed in 0..50 {
        let all = mixed(300, seed);
        let mut dice = Dice(seed + 1000);
        let mut run = recording(&part(&all, 0..0));
        let mut joined: Option<Recording> = None;
        let mut from = 0;
        while from < 300 {
            // (Pieces with no point too.)
            let to = (from + dice.below(40) as usize).min(300);
            run.join(recording(&part(&all, from..to)));
            let piece = run.take();
            assert_eq!(run.len(), 0);
            assert_same(
                &piece.clone().into_dataset(),
                &part(&all, from..to),
                &format!("piece {from}..{to}, seed {seed}"),
            );
            match &mut joined {
                Some(joined) => joined.join(piece),
                None => joined = Some(piece),
            }
            from = to;
        }
        assert_same(&joined.unwrap().into_dataset(), &all, "joined");
    }
    // What does not move is stored once, not once a piece.
    let still = |t: f64| recording(&points(&[t], &[("V(a)", &[5.0])]));
    let mut run = still(0.0);
    assert_eq!(run.take().stored(), 2);
    run.join(still(1.0));
    let piece = run.take();
    assert_eq!(piece.stored(), 1, "only its time");
    assert_eq!(piece.tracks()[0].values()[..], [5.0]);
    assert_eq!(
        piece.tracks()[0].stretches().collect::<Vec<_>>(),
        [(0..1, Stretch::Held(5.0))]
    );
}
