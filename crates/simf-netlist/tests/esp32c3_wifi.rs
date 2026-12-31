//! Real Wi-Fi programs on SimF's ESP32-C3: those of `tests/firmware/esp32c3-wifi`, built
//! with cargo, with Espressif's compiled driver in them, run as a board boots them.
//!
//! No board was used: what is expected comes from Espressif's documentation (ESP-IDF
//! v5.5.1, docs/en/api-guides/wifi.rst, "the guide" below) and header, and from the
//! network protocols' own documents.
//!
//! The tests skip, saying so, when the firmware's Rust target is not installed; CI
//! installs it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use simf_core::Air;
use simf_core::elements::{Resistor, VoltageSource};
use simf_core::waveform::SourceValue;
use simf_core::{
    Circuit, NetworkEvent, NetworkInput, NetworkOutput, NodeId, Side, Simulator, Transient,
    TransientRun,
};
use simf_esp32c3::electrical::{self, Nodes};
use simf_esp32c3::{Boot, Esp32c3, Firmware, GPIOS, Options, Serial, TICK_HZ};
use simf_mcu::cargo::{self, BuildError, Builder};
use simf_mcu::{Mcu, McuSystem, Speculation, Ticks};

const TARGET: &str = "riscv32imc-unknown-none-elf";
const MS: Ticks = TICK_HZ / 1000;

/// The program `name`, all built once; `None` (after a message) without the target.
fn elf(name: &str) -> Option<PathBuf> {
    static BUILT: OnceLock<Option<Vec<(String, PathBuf)>>> = OnceLock::new();
    let programs = BUILT.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/firmware/esp32c3-wifi");
        let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
        match Builder::new(program).build(&dir) {
            Ok(programs) => Some(programs.into_iter().map(|p| (p.name, p.elf)).collect()),
            Err(BuildError::MissingTarget { target }) if target == TARGET => {
                eprintln!(
                    "skipped: the Rust target {TARGET} is not installed \
                     (`rustup target add {TARGET}`)"
                );
                None
            }
            Err(e) => panic!("the firmware does not build: {e}"),
        }
    });
    let found = programs.as_ref()?.iter().find(|(n, _)| n == name);
    Some(
        found
            .unwrap_or_else(|| panic!("no program {name}"))
            .1
            .clone(),
    )
}

/// A chip that runs `name`, as a board boots it, and what it printed and sent so far.
struct Bench {
    chip: Esp32c3,
    printed: String,
    network: Vec<(Ticks, NetworkOutput)>,
}

impl Bench {
    fn new(name: &str) -> Option<Bench> {
        let firmware = Firmware::read(&elf(name)?).unwrap();
        let chip = Esp32c3::with_options(&firmware, Boot::Bootloader, Options::default());
        Some(Bench {
            chip: chip.unwrap(),
            printed: String::new(),
            network: Vec::new(),
        })
    }

    fn run_to(&mut self, until: Ticks) {
        while self.chip.now() < until {
            let ran = self.chip.run(until);
            let mut bytes = Vec::new();
            self.chip.take_serial(Serial::UsbSerialJtag, &mut bytes);
            self.printed
                .push_str(&String::from_utf8_lossy(&bytes).replace('\r', ""));
            ran.unwrap_or_else(|e| panic!("having printed {:?}: {e}", self.printed));
            self.chip.take_network(&mut self.network);
        }
    }

    /// Runs until it has printed `line`, at most `ms` milliseconds more.
    fn run_until(&mut self, line: &str, ms: u64) {
        let end = self.chip.now() + ms * MS;
        while !self.printed.lines().any(|l| l == line) {
            assert!(self.chip.now() < end, "no {line:?} in {:?}", self.printed);
            self.run_to(self.chip.now() + MS);
        }
    }

    fn send(&mut self, input: NetworkInput) {
        let now = self.chip.now();
        self.chip.send_network(&input, now);
    }

    /// What it did on the network since the last call.
    fn heard(&mut self) -> Vec<NetworkOutput> {
        self.network.drain(..).map(|(_, what)| what).collect()
    }
}

#[test]
fn the_layouts_simf_is_checked_with_are_those_of_espressifs_header() {
    let Some(mut bench) = Bench::new("layouts") else {
        return;
    };
    bench.run_until("done", 100);
    let expected = include_str!("../../simf-radio/tests/wifi_layouts.txt").replace('\r', "");
    assert_eq!(bench.printed, expected);
}

/// The chip's own address (its options' default) and, one bit apart, its access point's:
/// esp-hal sets the locally administered bit, or the next one if it is set.
const CHIP: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const PHONE: [u8; 6] = [0x02, 0, 0, 0, 0, 0x99];
/// The access point's address in its network, and the phone's.
const HERE: [u8; 4] = [192, 168, 4, 1];
const THERE: [u8; 4] = [192, 168, 4, 2];

/// The program `access_point`'s own address, as it prints it.
fn own_address(printed: &str) -> [u8; 6] {
    let line = printed.lines().find_map(|l| l.strip_prefix("mac ["));
    let hex = line.unwrap().trim_end_matches(']').split(", ");
    let bytes: Vec<u8> = hex.map(|h| u8::from_str_radix(h, 16).unwrap()).collect();
    bytes.try_into().unwrap()
}

fn ethernet(to: [u8; 6], from: [u8; 6], kind: u16, rest: &[u8]) -> Vec<u8> {
    [&to[..], &from, &kind.to_be_bytes(), rest].concat()
}

/// An ARP packet for IPv4 on Ethernet (RFC 826): operation 1 asks, 2 answers.
fn arp(operation: u8, from: ([u8; 6], [u8; 4]), to: ([u8; 6], [u8; 4])) -> Vec<u8> {
    let head = [0, 1, 0x08, 0, 6, 4, 0, operation];
    [&head[..], &from.0, &from.1, &to.0, &to.1].concat()
}

/// The checksum of RFC 1071 over `bytes`: 0 over a header that holds its own.
fn checksum(bytes: &[u8]) -> u16 {
    let words = bytes.chunks(2);
    let words = words.map(|w| u32::from(w[0]) << 8 | u32::from(*w.get(1).unwrap_or(&0)));
    let mut sum: u32 = words.sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// A UDP datagram (RFC 768, its checksum left out, which is 0) in an IPv4 packet
/// (RFC 791).
fn udp(from: ([u8; 4], u16), to: ([u8; 4], u16), data: &[u8]) -> Vec<u8> {
    let length = (20 + 8 + data.len() as u16).to_be_bytes();
    let mut ip = [&[0x45, 0][..], &length, &[0, 0, 0, 0, 64, 17, 0, 0]].concat();
    ip.extend(from.0);
    ip.extend(to.0);
    let sum = checksum(&ip).to_be_bytes();
    ip[10..12].copy_from_slice(&sum);
    ip.extend(from.1.to_be_bytes());
    ip.extend(to.1.to_be_bytes());
    ip.extend((8 + data.len() as u16).to_be_bytes());
    ip.extend([0, 0]);
    ip.extend(data);
    ip
}

fn to_ap(bytes: Vec<u8>) -> NetworkInput {
    NetworkInput::Frame {
        side: Side::AccessPoint,
        bytes,
    }
}

fn join(password: &str) -> NetworkInput {
    NetworkInput::Join {
        mac: PHONE,
        password: Some(password.into()),
    }
}

#[test]
fn a_real_access_point_takes_a_device_answers_arp_and_echoes_udp() {
    let Some(mut bench) = Bench::new("access_point") else {
        return;
    };
    bench.run_until("started", 100);
    let up = NetworkOutput::AccessPoint {
        name: "simf-ap".into(),
        password: true,
    };
    // It tells the parts of a circuit too, the other boards among them.
    let heard = bench.heard();
    assert_eq!(heard[0], up);
    assert!(
        matches!(&heard[1..], [NetworkOutput::Air(Air::AccessPoint { name, .. })] if name == b"simf-ap"),
        "{heard:?}"
    );
    let own = own_address(&bench.printed);
    assert_ne!(
        own, CHIP,
        "the access point's is another than the station's"
    );
    bench.run_to(bench.chip.now() + 5 * MS);

    bench.send(join("open sesame"));
    bench.run_until("joined [02, 00, 00, 00, 00, 99] 1", 20);
    assert_eq!(bench.heard(), [NetworkOutput::Joined { mac: PHONE }]);

    // Who has 192.168.4.1? The answer is the program's own network stack's.
    let everyone = [0xff; 6];
    let ask = arp(1, (PHONE, THERE), ([0; 6], HERE));
    bench.send(to_ap(ethernet(everyone, PHONE, 0x0806, &ask)));
    bench.run_to(bench.chip.now() + 5 * MS);
    let answer = arp(2, (own, HERE), (PHONE, THERE));
    let from_ap = |bytes| NetworkOutput::Frame {
        side: Side::AccessPoint,
        bytes,
    };
    assert_eq!(
        bench.heard(),
        [from_ap(ethernet(PHONE, own, 0x0806, &answer))]
    );

    let hello = udp((THERE, 4000), (HERE, 7), b"hello");
    bench.send(to_ap(ethernet(own, PHONE, 0x0800, &hello)));
    bench.run_until("echo 5", 20);
    bench.run_to(bench.chip.now() + 5 * MS);
    let heard = bench.heard();
    let [NetworkOutput::Frame { bytes, .. }] = &heard[..] else {
        panic!("{heard:?}");
    };
    // The headers' addresses and ports turned round, their checksums right.
    let (ethernet, ip) = bytes.split_at(14);
    assert_eq!(ethernet, [&PHONE[..], &own, &[8, 0]].concat());
    assert_eq!(checksum(&ip[..20]), 0);
    assert_eq!((&ip[12..16], &ip[16..20]), (&HERE[..], &THERE[..]));
    assert_eq!(
        (&ip[20..24], &ip[28..]),
        (&[0, 7, 15, 160][..], &b"hello"[..])
    );

    bench.send(NetworkInput::Leave { mac: PHONE });
    bench.run_until("left [02, 00, 00, 00, 00, 99] 1", 20);
}

/// What the program `station` prints and does with the network `network`.
fn station(network: Option<(&str, Option<&str>)>) -> Option<Bench> {
    let mut bench = Bench::new("station")?;
    bench.chip.set_wifi_network(network);
    bench.run_until("done", 400);
    Some(bench)
}

#[test]
fn a_real_station_scans_joins_sends_and_leaves() {
    for network in [None, Some(("simf-net", Some("open sesame")))] {
        let Some(mut bench) = station(network) else {
            return;
        };
        assert_eq!(
            bench.printed,
            "started\n\
             found simf-net Some(Wpa2Personal) -50\n\
             on simf-net channel 1\n\
             rssi Ok(-50)\n\
             off simf-net AssociationLeave\n\
             done\n"
        );
        let heard = bench.heard();
        let [
            NetworkOutput::Connected { name },
            NetworkOutput::Frame { side, bytes },
            NetworkOutput::Disconnected,
        ] = &heard[..]
        else {
            panic!("{heard:?}");
        };
        assert_eq!((name.as_str(), *side), ("simf-net", Side::Station));
        assert_eq!(bytes[..14], [&[0xff; 6][..], &CHIP, &[8, 0]].concat());
        assert!(bytes.ends_with(b"hello"));
        let mut log = Vec::new();
        bench.chip.take_events(&mut log);
        let log = format!("{log:?}");
        assert!(log.contains("Wi-Fi: joined") && !log.contains("sesame"));
    }
}

#[test]
fn a_real_station_is_told_why_it_could_not_join() {
    // The guide's reasons, by the names esp-radio gives them.
    for (network, reason) in [
        (("another", Some("open sesame")), "NoAccessPointFound"),
        (("simf-net", Some("open barley")), "HandshakeTimeout"),
        (("simf-net", None), "NoAccessPointFoundInAuthmodeThreshold"),
    ] {
        let Some(bench) = station(Some(network)) else {
            return;
        };
        let refused = bench.printed.lines().find(|l| l.starts_with("refused"));
        let refused = refused.unwrap_or_else(|| panic!("{:?}", bench.printed));
        let told = refused.contains(&format!("reason: {reason},"));
        assert!(told, "{network:?}: {refused}");
    }
}

/// The access point's run with the network's inputs at fixed times, advanced as `pieces`
/// says (milliseconds): what it did on the network, with its times.
fn visited(pieces: u64, fast: bool) -> Option<(String, Vec<(Ticks, NetworkOutput)>)> {
    let mut bench = Bench::new("access_point")?;
    bench.chip.set_fast(fast);
    for (at, input) in visit() {
        bench.chip.send_network(&input, at * MS + 77);
    }
    while bench.chip.now() < 40 * MS {
        bench.run_to(bench.chip.now() + pieces * MS);
    }
    bench.network.retain(|(t, _)| *t < 40 * MS);
    Some((bench.printed, bench.network))
}

/// A device's visit to the access point: what it does, by the millisecond.
fn visit() -> Vec<(u64, NetworkInput)> {
    let ask = arp(1, (PHONE, THERE), ([0; 6], HERE));
    let ask = ethernet([0xff; 6], PHONE, 0x0806, &ask);
    vec![
        (1, join("open sesame")),
        (10, join("open barley")),
        (12, join("open sesame")),
        (15, to_ap(ask.clone())),
        (20, to_ap(ask)),
        (25, NetworkInput::Leave { mac: PHONE }),
    ]
}

#[test]
fn the_network_is_the_same_in_other_pieces_and_without_the_fast_path() {
    let Some((printed, network)) = visited(1, true) else {
        return;
    };
    // Off, up (told to SimF's network and to other boards), refused, joined, two answers.
    assert_eq!(network.len(), 7, "{network:?}");
    for (pieces, fast) in [(40, true), (3, true), (1, false)] {
        let (p, n) = visited(pieces, fast).unwrap();
        assert!(p.starts_with(&printed) || printed.starts_with(&p));
        assert_eq!(n, network, "pieces of {pieces} ms, fast {fast}");
    }
}

/// The access point's program on a chip in a circuit, its pads loaded with 10 kΩ, and the
/// same visit: what it did on the network.
fn in_a_circuit(elf: &Path, speculation: Speculation) -> Vec<NetworkEvent> {
    let firmware = Firmware::read(elf).unwrap();
    let chip = Esp32c3::new(&firmware, Boot::Bootloader).unwrap();
    let mut c = Circuit::new();
    let vdd = c.node("vdd");
    let supply = VoltageSource::with_value("VDD", vdd, NodeId::GROUND, SourceValue::dc(3.3));
    c.add_device(supply.unwrap()).unwrap();
    let gpio: [NodeId; GPIOS] = std::array::from_fn(|n| {
        let node = c.node(&format!("gpio{n}"));
        // GPIO2, GPIO8 and GPIO9 high select the flash at the reset, as on a board.
        let to = if [2, 8, 9].contains(&n) {
            vdd
        } else {
            NodeId::GROUND
        };
        c.add_device(Resistor::new(format!("R{n}"), node, to, 10e3).unwrap())
            .unwrap();
        node
    });
    let nodes = Nodes {
        gpio,
        en: vdd,
        vdd,
        ground: NodeId::GROUND,
    };
    let system = McuSystem::new(chip, electrical::wiring("U1", &nodes))
        .unwrap()
        .with_speculation(speculation);
    for device in system.devices().unwrap() {
        c.add_device(device).unwrap();
    }
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let mut run = sim.begin_transient(&Transient::new(0.1e-3, 40e-3)).unwrap();

    let refused = |sim: &mut Simulator, run: &TransientRun, part: &str, at: f64| {
        let input = NetworkInput::Leave { mac: PHONE };
        let e = sim.send_network(run, part, input, at).unwrap_err();
        e.to_string()
    };
    sim.advance(&mut run, 0.5e-3).unwrap();
    assert!(refused(&mut sim, &run, "U9", 1.0).contains("no part of that name"));
    assert!(refused(&mut sim, &run, "U1", 0.4e-3).contains("in its past"));
    assert!(refused(&mut sim, &run, "U1", f64::NAN).contains("in its past"));

    let mut done = Vec::new();
    for (at, input) in visit() {
        // Each is given up to 1 ms ahead of its time.
        let at = at as f64 * 1e-3 + 0.25e-6;
        sim.advance(&mut run, at - 0.4e-3).unwrap();
        sim.send_network(&run, "u1", input, at).unwrap();
        done.extend(run.take_network());
    }
    sim.advance(&mut run, 40e-3).unwrap();
    done.extend(run.take_network());
    assert!(run.take_network().is_empty());
    done
}

#[test]
fn in_a_circuit_the_network_is_the_same_with_and_without_running_ahead() {
    let Some(elf) = elf("access_point") else {
        return;
    };
    let without = in_a_circuit(&elf, Speculation::Off);
    assert_eq!(without.len(), 7, "{without:?}");
    assert!(without.iter().all(|e| e.part == "U1"));
    let refused = |e: &NetworkEvent| matches!(e.what, NetworkOutput::Refused { .. });
    let refusals: Vec<f64> = without
        .iter()
        .filter(|e| refused(e))
        .map(|e| e.time)
        .collect();
    // Refused as it asks: at its own times, to a tick.
    for (at, ms) in refusals.iter().zip([1.0, 10.0]) {
        assert!(
            (at - ms * 1e-3 - 0.25e-6).abs() < 2.0 / TICK_HZ as f64,
            "{at}"
        );
    }
    let ahead = in_a_circuit(&elf, Speculation::default_for(3));
    assert_eq!(ahead, without);
}
