//! Real Wi-Fi programs on SimF's ESP32-C3 in SimF's simulated network (`simf-net`): the
//! start page's web page example (`examples/schematics/c3_web`), an access point that lends
//! addresses, and `page_station` of `tests/firmware/esp32c3-wifi`, which joins a network.
//! Both are built with cargo and run as a board boots them, the chip alone.
//!
//! What a page must be comes from the programs' own source files. No board was used.
//!
//! The tests skip, saying so, when the firmware's Rust target is not installed; CI
//! installs it.

use std::path::{Path, PathBuf};

use simf_core::NetworkOutput;
use simf_esp32c3::{Boot, Esp32c3, Firmware, Options, Serial, TICK_HZ};
use simf_mcu::cargo::{self, BuildError, Builder};
use simf_mcu::{Mcu, Ticks};
use simf_net::{Connection, Joining, Network, Settings, State};

const TARGET: &str = "riscv32imc-unknown-none-elf";
const MS: Ticks = TICK_HZ / 1000;

/// The program `name` of the project `folder`; `None` (after a message) without the target.
fn elf(folder: &str, name: &str) -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(folder);
    let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
    match Builder::new(program).build(&dir) {
        Ok(programs) => {
            let found = programs.into_iter().find(|p| p.name == name);
            Some(found.unwrap_or_else(|| panic!("no program {name}")).elf)
        }
        Err(BuildError::MissingTarget { target }) if target == TARGET => {
            eprintln!(
                "skipped: the Rust target {TARGET} is not installed \
                 (`rustup target add {TARGET}`)"
            );
            None
        }
        Err(e) => panic!("the firmware does not build: {e}"),
    }
}

/// A chip in the network, brought on together a millisecond at a time.
struct Bench {
    chip: Esp32c3,
    network: Network,
    printed: String,
    /// Everything the chip did on the network, with its times.
    did: Vec<(Ticks, NetworkOutput)>,
    /// Frames of the chip left out: every one whose number this divides.
    lose: Option<usize>,
}

impl Bench {
    fn new(folder: &str, name: &str) -> Option<Bench> {
        let firmware = Firmware::read(&elf(folder, name)?).unwrap();
        let chip = Esp32c3::with_options(&firmware, Boot::Bootloader, Options::default());
        Some(Bench {
            chip: chip.unwrap(),
            network: Network::new(Settings::default()),
            printed: String::new(),
            did: Vec::new(),
            lose: None,
        })
    }

    fn web() -> Option<Bench> {
        Bench::new("examples/schematics/c3_web", "c3_web")
    }

    fn step(&mut self) {
        let until = self.chip.now() + MS;
        while self.chip.now() < until {
            let ran = self.chip.run(until);
            ran.unwrap_or_else(|e| panic!("having printed {:?}: {e}", self.printed));
        }
        let mut bytes = Vec::new();
        self.chip.take_serial(Serial::UsbSerialJtag, &mut bytes);
        self.printed.push_str(&String::from_utf8_lossy(&bytes));
        let from = self.did.len();
        self.chip.take_network(&mut self.did);
        for (k, (_, what)) in self.did.iter().enumerate().skip(from) {
            let frame = matches!(what, NetworkOutput::Frame { .. });
            if !(frame && self.lose.is_some_and(|n| k % n == 0)) {
                self.network.hear(what.clone());
            }
        }
        let now = self.chip.now();
        for input in self.network.poll(now as f64 / TICK_HZ as f64) {
            self.chip.send_network(&input, now);
        }
    }

    /// Goes on until `ok`, at most `ms` milliseconds.
    fn until(&mut self, what: &str, ms: u64, mut ok: impl FnMut(&mut Bench) -> bool) {
        let end = self.chip.now() + ms * MS;
        while !ok(self) {
            let status = self.network.status();
            let printed = &self.printed;
            assert!(
                self.chip.now() < end,
                "never {what}: {status:?} {printed:?}"
            );
            self.step();
        }
    }

    /// Sends `request` on `connection`, and takes the answer to its end.
    fn answer(&mut self, connection: Connection, request: &str) -> Vec<u8> {
        let mut got = Vec::new();
        self.until("open", 5000, |b| b.network.state(connection) == State::Open);
        assert_eq!(
            self.network.send(connection, request.as_bytes()),
            request.len()
        );
        self.until("answered", 60_000, |b| {
            got.extend(b.network.receive(connection, usize::MAX));
            let state = b.network.state(connection);
            assert!(state != State::Lost && state != State::Refused, "{state:?}");
            state == State::Finished
        });
        self.network.close(connection);
        got
    }

    fn fetch(&mut self, port: u16, path: &str) -> Vec<u8> {
        let connection = self.network.connect(port).unwrap();
        self.answer(
            connection,
            &format!("GET {path} HTTP/1.1\r\nHost: chip\r\n\r\n"),
        )
    }
}

const PAGE: &str = include_str!("../../../examples/schematics/c3_web/src/index.html");

/// The example's page, with the head its source writes.
fn page() -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{PAGE}",
        PAGE.len()
    )
}

#[test]
fn the_examples_page_is_fetched_twenty_times_from_its_access_point() {
    let Some(mut b) = Bench::web() else {
        return;
    };
    b.until("an address", 3000, |b| b.network.status().address.is_some());
    let status = b.network.status();
    assert_eq!(
        status.access_point,
        Some(("SimF-C3".into(), Joining::Joined))
    );
    // `HERE` in its main.rs.
    assert_eq!(status.address.unwrap().octets(), [192, 168, 4, 1]);
    for n in 0..20 {
        let got = b.fetch(80, "/");
        assert_eq!(String::from_utf8_lossy(&got), page(), "fetch {n}");
    }
    let nothing = b.fetch(80, "/nothing");
    assert!(nothing.starts_with(b"HTTP/1.1 404 Not Found\r\n"));

    // As many at once as the network takes: the program serves three, the others wait.
    let connections: Vec<_> = (0..16).map(|_| b.network.connect(80).unwrap()).collect();
    let request = "GET / HTTP/1.1\r\n\r\n";
    let mut open = connections.clone();
    let mut got = vec![Vec::new(); 16];
    let mut asked = [false; 16];
    b.until("sixteen pages", 60_000, |b| {
        for (k, c) in connections.iter().enumerate() {
            if !asked[k] && b.network.state(*c) == State::Open {
                asked[k] = b.network.send(*c, request.as_bytes()) == request.len();
            }
            got[k].extend(b.network.receive(*c, usize::MAX));
            if asked[k] && b.network.state(*c) == State::Finished {
                b.network.close(*c);
                open.retain(|o| o != c);
            }
        }
        open.is_empty()
    });
    for got in got {
        assert_eq!(String::from_utf8_lossy(&got), page());
    }
    assert!(b.network.take_notices().is_empty());
}

#[test]
fn a_station_gets_an_address_serves_and_gets_nowhere_else() {
    let Some(mut b) = Bench::new("tests/firmware/esp32c3-wifi", "page_station") else {
        return;
    };
    // The port the program tries on its router, open on this computer.
    let server = std::net::TcpListener::bind("127.0.0.1:45678").unwrap();
    server.set_nonblocking(true).unwrap();
    b.until("the last try", 60_000, |b| {
        b.printed.contains("router false")
    });
    assert_eq!(
        b.printed.replace('\r', ""),
        "address 10.83.70.2/24 router 10.83.70.1\n\
         example.com false\n\
         outside false\n\
         router false\n"
    );
    let e = server.accept().unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock, "nobody came");
    let told = b.network.take_notices().join("\n");
    assert!(
        told.contains("example.com") && told.contains("93.184.216.34"),
        "{told}"
    );

    for _ in 0..20 {
        assert_eq!(b.fetch(8080, "/"), b"a page of the station");
    }
    let big = b.fetch(8080, "/big");
    let expected: Vec<u8> = (0..1_000_000u32).map(|n| (n + n / 256) as u8).collect();
    assert!(big == expected, "{} bytes", big.len());
}

#[test]
fn a_page_arrives_whole_when_frames_are_lost_and_the_same_every_time() {
    let run = |lose| {
        let mut b = Bench::web()?;
        b.lose = lose;
        b.until("an address", 10_000, |b| {
            b.network.status().address.is_some()
        });
        for _ in 0..3 {
            let got = b.fetch(80, "/");
            assert_eq!(String::from_utf8_lossy(&got), page());
        }
        Some(b.did)
    };
    for lose in [None, Some(5)] {
        let Some(first) = run(lose) else {
            return;
        };
        assert_eq!(first, run(lose).unwrap(), "losing {lose:?}");
    }
}
