//! What one part sends by radio reaches the circuit's other radios, whoever runs the
//! simulation: with parts that only send and listen, in a circuit of one resistor.

use std::sync::{Arc, Mutex};

use simf_core::elements::{Resistor, VoltageSource};
use simf_core::{
    AcSolution, Air, Circuit, Complex64, DriverOutput, NetworkInput, NetworkOutput, NodeId,
    Segment, Settling, SimError, Simulator, Solution, Subsystem, Transient, Watch,
};

const GND: NodeId = NodeId::GROUND;

type Heard = Arc<Mutex<Vec<(f64, Air)>>>;

/// Sends `says`, each at its time, and keeps what it hears.
#[derive(Debug)]
struct Radio {
    name: &'static str,
    says: Vec<(f64, Air)>,
    ready: Vec<(f64, NetworkOutput)>,
    next: usize,
    deaf: bool,
    heard: Heard,
}

impl Subsystem for Radio {
    fn name(&self) -> &str {
        self.name
    }
    fn watches(&self) -> &[Watch] {
        &[]
    }
    fn drivers(&self) -> &[DriverOutput] {
        &[]
    }
    fn signals(&self) -> &[String] {
        &[]
    }
    fn reset(&mut self) {
        self.next = 0;
    }
    fn settle(&mut self, _: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        Ok(Vec::new())
    }
    fn start(&mut self, _: &[bool]) -> Result<(), SimError> {
        Ok(())
    }
    fn input_changed(&mut self, _: usize, _: bool, _: f64) {}
    fn takes_network(&self) -> Result<(), String> {
        if self.deaf {
            Err("no radio".into())
        } else {
            Ok(())
        }
    }
    fn send_network(&mut self, input: NetworkInput, time: f64) -> Result<(), String> {
        let NetworkInput::Air(air) = input else {
            panic!("{input:?}");
        };
        self.heard.lock().unwrap().push((time, air));
        Ok(())
    }
    fn next_event(&mut self) -> Option<f64> {
        self.says.get(self.next).map(|(at, _)| *at)
    }
    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        while let Some((at, air)) = self.says.get(self.next)
            && *at <= time
        {
            self.ready.push((*at, NetworkOutput::Air(air.clone())));
            self.next += 1;
        }
        Ok(false)
    }
    fn take_changes(&mut self, _: &mut Vec<(usize, Segment)>) {}
    fn take_network(&mut self, out: &mut Vec<(f64, NetworkOutput)>) {
        out.append(&mut self.ready);
    }
    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}
    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<Complex64>) {}
}

fn packet(n: u8) -> Air {
    Air::EspNow {
        from: [2, 0, 0, 0, 0, n],
        to: [0xFF; 6],
        channel: 1,
        keys: None,
        bytes: vec![n],
    }
}

#[test]
fn what_a_radio_sends_reaches_the_others_and_not_itself() {
    let mut c = Circuit::new();
    let p = c.node("p");
    c.add_device(VoltageSource::new("V1", p, GND, 1.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", p, GND, 1e3).unwrap())
        .unwrap();
    let mut heard = Vec::new();
    for (name, says, deaf) in [
        ("one", vec![(1e-3, packet(1)), (3e-3, packet(3))], false),
        ("two", vec![(2e-3, packet(2))], false),
        ("none", vec![], true),
    ] {
        heard.push(Heard::default());
        let radio = Radio {
            name,
            says,
            ready: Vec::new(),
            next: 0,
            deaf,
            heard: heard.last().unwrap().clone(),
        };
        c.add_subsystem(Box::new(radio));
    }
    Simulator::new(c)
        .unwrap()
        .transient(&Transient::new(1e-3, 5e-3))
        .unwrap();
    let heard: Vec<_> = heard.iter().map(|h| h.lock().unwrap().clone()).collect();
    let of = |k: usize| heard[k].iter().map(|(_, a)| a.clone()).collect::<Vec<_>>();
    assert!(of(0) == [packet(2)], "one heard {:?}", heard[0]);
    assert!(of(1) == [packet(1), packet(3)], "two heard {:?}", heard[1]);
    assert!(of(2).is_empty(), "{:?}", heard[2]);
    // Each after it was sent, at once for a program.
    for (k, sent) in [(0, vec![2e-3]), (1, vec![1e-3, 3e-3])] {
        for ((at, _), sent) in heard[k].iter().zip(sent) {
            assert!(*at > sent && *at < sent + 1e-3, "{at} of {sent}");
        }
    }
}
