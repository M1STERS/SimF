//! A chip's page on a port of this computer, fetched with the operating system's own TCP
//! ([`std::net::TcpStream`]) while the circuit runs live: the start page's web page example,
//! and `page_station` of `tests/firmware/esp32c3-wifi`, which joins a network. What a page
//! must be comes from the programs' own source files. No board was used.
//!
//! The tests skip, saying so, when the firmware's Rust target is not installed; CI
//! installs it.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use simf_gui::run::{ChipNetwork, Clock, End, LiveJob, Page, Request, State};
use simf_net::Settings;
use simf_netlist::{ParseOptions, RunSettings};

const CHIP: &str = "XU1:c3:chip";
const PAGE: &str = include_str!("../../../examples/schematics/c3_web/src/index.html");

/// A clock always ahead: the run goes as fast as the computer can.
struct Hurry(AtomicU64);

impl Clock for Hurry {
    fn seconds(&self) -> f64 {
        self.0.fetch_add(1, Ordering::Relaxed) as f64
    }
}

/// A DevKit that runs `program` (`parameters` of its X line), live, up to its address on
/// its network; `None` (after a message) without the Rust target.
fn live(program: &str) -> Option<LiveJob> {
    let text = format!(
        "a page\nXU1 v3v3 io2 io3 rst io0 io1 io10 v5 0 tx rx io9 io8 io7 io6 io5 io4 io18 \
         io19 esp32c3_devkit {program}\nR1 io4 0 330\n.tran 0 1\n"
    );
    let request = Request {
        text,
        dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        options: ParseOptions::default(),
        settings: RunSettings::default(),
    };
    let job = LiveJob::start(request, Arc::new(Hurry(AtomicU64::new(0))));
    let start = Instant::now();
    loop {
        drain(&job);
        match job.take_end() {
            Some(End::Parse(e)) if e.to_string().contains("rustup target add") => {
                eprintln!("skipped: {e}");
                return None;
            }
            Some(end) => panic!("{end:?}"),
            None => {}
        }
        if network(&job).is_some_and(|n| n.network.address.is_some()) {
            return Some(job);
        }
        assert!(
            start.elapsed() < Duration::from_secs(600),
            "{:?} {:?}",
            job.networks(),
            job.warnings()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Takes the points, as the window does each frame: the run waits for one that does not.
fn drain(job: &LiveJob) {
    assert_eq!(job.take().notices, Vec::<String>::new());
}

fn network(job: &LiveJob) -> Option<ChipNetwork> {
    let mut all = job.networks();
    assert!(all.len() < 2);
    all.pop()
}

fn page(job: &LiveJob) -> Option<Page> {
    network(job).unwrap().page
}

fn until<T>(job: &LiveJob, what: &str, mut ok: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        drain(job);
        if let Some(found) = ok() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(120), "never {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn open(job: &LiveJob, chip_port: u16, wanted: Option<u16>) -> u16 {
    job.open_page(CHIP, chip_port, wanted).unwrap();
    let page = until(job, "open", || {
        page(job).filter(|p| p.chip_port == chip_port)
    });
    page.port
}

fn connect(port: u16) -> TcpStream {
    let browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    browser
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    browser
}

/// All that comes to `browser` up to its end.
fn answer(job: &LiveJob, browser: &mut TcpStream) -> Vec<u8> {
    let mut got = Vec::new();
    let mut buffer = [0; 65536];
    until(job, "the end of the answer", || {
        match browser.read(&mut buffer) {
            Ok(0) => return Some(()),
            Ok(n) => got.extend(&buffer[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => panic!("{e} after {} bytes", got.len()),
        }
        None
    });
    got
}

fn ask(job: &LiveJob, port: u16, path: &str, host: &str) -> String {
    let mut browser = connect(port);
    write!(browser, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    String::from_utf8(answer(job, &mut browser)).unwrap()
}

/// The example's page, with the head its source writes.
fn expected() -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{PAGE}",
        PAGE.len()
    )
}

#[test]
fn a_browser_of_this_computer_and_no_other_opens_the_chips_page() {
    let Some(job) = live("firmware=\"examples/schematics/c3_web\"") else {
        return;
    };
    // Nothing is open before it is asked for.
    assert_eq!(page(&job), None);
    let port = open(&job, 80, None);
    let here = format!("127.0.0.1:{port}");
    for host in [&here, &format!("localhost:{port}")] {
        for _ in 0..5 {
            assert_eq!(ask(&job, port, "/", host), expected());
        }
    }
    let page_now = page(&job).unwrap();
    assert!(
        page_now.bytes > 10 * expected().len() as u64,
        "{page_now:?}"
    );

    // By another name it is refused, and the chip does not hear of it.
    let post = |host: &str| {
        let mut browser = connect(port);
        write!(browser, "POST /led HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        String::from_utf8(answer(&job, &mut browser)).unwrap()
    };
    let refused = post("evil.example");
    assert!(
        refused.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "{refused}"
    );
    let state = post(&here);
    assert!(state.contains("\"led\":true,\"presses\":1,"), "{state}");

    // Not at this computer's own address on its network. (The socket sends nothing: it
    // only finds the address it would send from.)
    let own = UdpSocket::bind("0.0.0.0:0").unwrap();
    match own.connect("192.0.2.1:9").and_then(|()| own.local_addr()) {
        Ok(own) => {
            let address = SocketAddr::new(own.ip(), port);
            let refused = TcpStream::connect_timeout(&address, Duration::from_secs(5));
            assert!(refused.is_err(), "{address}");
        }
        Err(e) => eprintln!("not tried: this computer is on no network ({e})"),
    }

    // Sixteen connections at once, and no seventeenth.
    let held: Vec<TcpStream> = (0..16).map(|_| connect(port)).collect();
    until(&job, "sixteen", || {
        (page(&job)?.connections == 16).then_some(())
    });
    let mut more = connect(port);
    let end = until(&job, "the seventeenth's end", || {
        match more.read(&mut [0; 9]) {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => None,
            end => Some(end.unwrap_or(0)),
        }
    });
    assert_eq!(end, 0);
    drop(held);
    until(&job, "none", || {
        (page(&job)?.connections == 0).then_some(())
    });
    assert_eq!(ask(&job, port, "/", &here), expected());

    // While the run is paused, the page waits.
    job.pause().unwrap();
    until(&job, "paused", || {
        (job.status().state == State::Paused).then_some(())
    });
    let mut browser = connect(port);
    write!(browser, "GET / HTTP/1.1\r\nHost: {here}\r\n\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let early = browser.read(&mut [0; 9]).unwrap_err();
    assert!(
        matches!(early.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        "{early}"
    );
    job.resume().unwrap();
    assert_eq!(answer(&job, &mut browser), expected().as_bytes());

    // A port where the program has nothing says so, and the open port stays the same.
    assert_eq!(open(&job, 81, None), port);
    let nothing = ask(&job, port, "/", &here);
    assert!(
        nothing.starts_with("HTTP/1.1 502 Bad Gateway\r\n"),
        "{nothing}"
    );

    // Closed, then open again where it was.
    job.close_page(CHIP).unwrap();
    until(&job, "closed", || page(&job).is_none().then_some(()));
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
    assert_eq!(open(&job, 80, Some(port)), port);
    assert_eq!(ask(&job, port, "/", &here), expected());

    // Closed with sixteen connections to the chip being made (paused, none is answered),
    // it gives them all back.
    job.pause().unwrap();
    until(&job, "paused", || {
        (job.status().state == State::Paused).then_some(())
    });
    let request = format!("GET / HTTP/1.1\r\nHost: {here}\r\n\r\n");
    let before = page(&job).unwrap().bytes;
    let held: Vec<TcpStream> = (0..16)
        .map(|_| {
            let mut browser = connect(port);
            browser.write_all(request.as_bytes()).unwrap();
            browser
        })
        .collect();
    until(&job, "sixteen requests", || {
        (page(&job)?.bytes == before + 16 * request.len() as u64).then_some(())
    });
    job.close_page(CHIP).unwrap();
    until(&job, "closed", || page(&job).is_none().then_some(()));
    drop(held);
    job.resume().unwrap();
    assert_eq!(open(&job, 80, Some(port)), port);
    assert_eq!(ask(&job, port, "/", &here), expected());

    // The address the user sets is the one it is reached at.
    let address = Some(Ipv4Addr::new(192, 168, 9, 50));
    let settings = Settings {
        address,
        ..Settings::default()
    };
    job.set_network(CHIP, settings).unwrap();
    until(&job, "at the address set", || {
        (network(&job)?.network.address == address).then_some(())
    });

    // After Stop nothing listens.
    job.finish();
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
}

#[test]
fn a_long_page_arrives_whole_and_the_chip_reaches_nothing_of_this_computer() {
    // The port the program tries on its router.
    let server = TcpListener::bind("127.0.0.1:45678").unwrap();
    server.set_nonblocking(true).unwrap();
    let Some(job) = live("firmware=\"tests/firmware/esp32c3-wifi\" bin=\"page_station\"") else {
        return;
    };
    assert_eq!(
        network(&job).unwrap().network.station.as_deref(),
        Some("simf-net")
    );
    let port = open(&job, 8080, None);
    // The program answers once it has tried them all.
    assert_eq!(ask(&job, port, "/", "localhost"), "a page of the station");
    assert_eq!(server.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    let told = job.warnings().join("\n");
    assert!(
        told.contains("XU1:c3:chip: the program looked for example.com")
            && told.contains("93.184.216.34"),
        "{told}"
    );
    let mut browser = connect(port);
    write!(browser, "GET /big HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let big = answer(&job, &mut browser);
    let expected: Vec<u8> = (0..1_000_000u32).map(|n| (n + n / 256) as u8).collect();
    assert!(big == expected, "{} bytes", big.len());
    job.finish();
}
