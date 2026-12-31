//! The page of a chip, opened from this computer's browser: a port on 127.0.0.1 whose
//! connections go to a port of the chip in SimF's simulated network ([`simf_net`]).
//!
//! It listens on 127.0.0.1 only, so no other computer reaches it, and only between
//! [`Gateway::open`] and its drop. It opens no connection to anywhere: the chip answers, it
//! never calls.
//!
//! It carries HTTP, and a WebSocket once a request has asked for one. It looks at the head of
//! each request and changes nothing in it (but see the next paragraph). A request is refused unless its
//! `Host` is this computer by its own name: a website that gives its name this computer's
//! address, to be let in by the browser as the page's own site (DNS rebinding), is not. Nor is
//! one that another site's page made and says so (its `Origin`), such as a WebSocket. The
//! browser keeps connections to different names apart, so the first request speaks for its
//! connection.
//!
//! A program may send its visitor to its own address: the sign-in page of a device's network
//! does it with each request that asks for it by another name. On this computer that address is
//! nobody's, or another device's. So an answer that sends the browser there sends it back
//! here, and from then on the program is asked for by its own address.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use simf_net::{CONNECTIONS, Connection, Network, State};

/// The most bytes that wait each way of a connection; the longest head of a request.
const BUFFER: usize = 16 * 1024;
/// How long a browser that has ended its side waits for the chip, in the run's seconds.
const PATIENCE: f64 = 5.0;
/// How long the end of an answer waits for the browser to have taken it.
const LINGER: Duration = Duration::from_secs(2);
/// How long a browser may hold a connection without asking, or without taking the end of an
/// answer: there are few.
const IDLE: Duration = Duration::from_secs(10);

/// How a gateway is going, for the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Its port on this computer.
    pub port: u16,
    /// The chip's port it goes to.
    pub chip_port: u16,
    /// Its connections now.
    pub connections: usize,
    /// The bytes it has carried, both ways.
    pub bytes: u64,
}

/// A port of this computer that is a port of the chip.
#[derive(Debug)]
pub struct Gateway {
    listener: TcpListener,
    port: u16,
    /// The chip's port new connections go to.
    pub chip_port: u16,
    links: Vec<Link>,
    bytes: u64,
    /// Whether the program wants to be asked for by its own address.
    own_name: bool,
}

/// What a gateway's connections need to know.
#[derive(Debug)]
struct Names {
    /// The gateway's port on this computer, the chip's, and the chip's address.
    port: u16,
    chip_port: u16,
    chip: Option<Ipv4Addr>,
    own_name: bool,
}

impl Names {
    /// The chip as a request's `Host`: without the port HTTP has (RFC 9110, section 7.2).
    fn chip_host(&self) -> Option<String> {
        let chip = self.chip?;
        Some(match self.chip_port {
            80 => chip.to_string(),
            port => format!("{chip}:{port}"),
        })
    }
}

#[derive(Debug)]
enum Stage {
    /// The head of the first request comes.
    Head,
    /// Connected to the chip; since when, in the run's time, the browser has ended its side
    /// and nothing has gone to the chip or come from it.
    Chip(Connection, Option<f64>),
    /// What waits for the browser is the last.
    Last,
    /// All sent and said so: until the browser ends too.
    Ending(Instant),
}

#[derive(Debug)]
struct Link {
    browser: TcpStream,
    stage: Stage,
    /// Whether the browser may send more.
    more: bool,
    /// When a byte last came from the browser or went to it.
    moved: Instant,
    /// What the browser has sent and is not looked at yet, and what it is.
    asked: Vec<u8>,
    next: Next,
    to_chip: Vec<u8>,
    to_browser: Vec<u8>,
    /// The beginning of the chip's first answer, until its head has all come.
    answer: Option<Vec<u8>>,
}

/// What comes next from the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// A request's head.
    Head,
    /// So many bytes of a request's body, then a head.
    Body(u64),
    /// What is no longer HTTP, to the end: a request asked for another protocol.
    Other,
}

/// What the beginning of a request says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Head {
    /// Not all of its head has come.
    Partial,
    /// To this computer: it may go on.
    Good {
        /// The bytes of the head.
        length: usize,
        /// What follows it.
        next: Next,
    },
    /// Refused: the answer's status and why.
    Bad(&'static str, &'static str),
}

/// Reads the head of a request (RFC 9112, sections 2 to 6).
fn head(bytes: &[u8]) -> Head {
    const NO_HTTP: Head = Head::Bad("400 Bad Request", "this is not an HTTP request");
    const NO_NAME: Head = Head::Bad(
        "403 Forbidden",
        "the page is opened as 127.0.0.1 or localhost, by no other name",
    );
    if bytes.first().is_some_and(|b| !b.is_ascii_uppercase()) {
        return NO_HTTP;
    }
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if bytes.len() < BUFFER {
            Head::Partial
        } else {
            Head::Bad(
                "431 Request Header Fields Too Large",
                "the head of the request is over 16 KiB",
            )
        };
    };
    let Ok(text) = std::str::from_utf8(&bytes[..end]) else {
        return NO_HTTP;
    };
    let mut lines = text.split("\r\n");
    let first: Vec<&str> = lines.next().unwrap_or_default().split(' ').collect();
    match first[..] {
        [_, target, version]
            if version.starts_with("HTTP/1.") && (target.starts_with('/') || target == "*") => {}
        _ => return NO_HTTP,
    }
    let (mut hosts, mut origins, mut lengths) = (Vec::new(), Vec::new(), Vec::new());
    let (mut chunks, mut other) = (false, false);
    for line in lines {
        // (A name has no space, and no line goes on in the next: section 5.)
        match line.split_once(':') {
            Some((name, value)) if !name.contains([' ', '\t']) => {
                if name.eq_ignore_ascii_case("host") {
                    hosts.push(value.trim());
                } else if name.eq_ignore_ascii_case("origin") {
                    origins.push(value.trim());
                } else if name.eq_ignore_ascii_case("content-length") {
                    lengths.push(value.trim());
                }
                chunks |= name.eq_ignore_ascii_case("transfer-encoding");
                other |= name.eq_ignore_ascii_case("upgrade");
            }
            _ => return NO_HTTP,
        }
    }
    let [host] = hosts[..] else {
        return NO_NAME;
    };
    if !is_here(host) {
        return NO_NAME;
    }
    let own = format!("http://{host}");
    if !origins.iter().all(|o| o.eq_ignore_ascii_case(&own)) {
        return Head::Bad("403 Forbidden", "another site's page made this request");
    }
    // Where the next request begins: it is looked at too.
    if chunks {
        return Head::Bad(
            "501 Not Implemented",
            "a request sent in chunks is not carried",
        );
    }
    let body = match lengths[..] {
        [] => 0,
        [n] if n.bytes().all(|b| b.is_ascii_digit()) => match n.parse() {
            Ok(n) => n,
            Err(_) => return NO_HTTP,
        },
        _ => return NO_HTTP,
    };
    Head::Good {
        length: end + 4,
        next: if other { Next::Other } else { Next::Body(body) },
    }
}

/// The head of a request with `host` as its `Host`, and as its `Origin`'s (which was this
/// gateway: [`head`] refuses another).
fn asked_for(head: &[u8], host: &str) -> Vec<u8> {
    let text = String::from_utf8_lossy(head);
    let lines = text.split("\r\n").map(|line| match line.split_once(':') {
        Some((name, _)) if name.eq_ignore_ascii_case("host") => format!("{name}: {host}"),
        Some((name, _)) if name.eq_ignore_ascii_case("origin") => {
            format!("{name}: http://{host}")
        }
        _ => line.to_string(),
    });
    lines.collect::<Vec<_>>().join("\r\n").into_bytes()
}

/// An answer whose `Location` (RFC 9110, section 10.2.2) is on `chip`, with `here` in its
/// place; None if it has none.
fn sent_back(answer: &[u8], chip: &str, here: &str) -> Option<Vec<u8>> {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&answer[..end]).ok()?;
    let mut found = false;
    let lines = head.split("\r\n").map(|line| {
        let place = line.split_once(':').and_then(|(name, value)| {
            let to = value.trim().strip_prefix("http://")?.strip_prefix(chip)?;
            let same = to.is_empty() || to.starts_with(['/', '?', '#']);
            (name.eq_ignore_ascii_case("location") && same).then_some((name, to))
        });
        match place {
            Some((name, to)) => {
                found = true;
                format!("{name}: http://{here}{to}")
            }
            None => line.to_string(),
        }
    });
    let mut whole = lines.collect::<Vec<_>>().join("\r\n").into_bytes();
    whole.extend(&answer[end..]);
    found.then_some(whole)
}

/// An answer that says that it is the connection's last (RFC 9112, section 9.6), so that the
/// browser asks for the next page on another one, whose answer is looked at too: `answered`
/// looks at the first of each. One that changes the protocol (101) stays as it is.
fn the_last(answer: Vec<u8>) -> Vec<u8> {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n");
    let head = end.and_then(|end| std::str::from_utf8(&answer[..end]).ok());
    let (Some(end), Some(head)) = (end, head) else {
        return answer;
    };
    if !head.starts_with("HTTP/1.") || head.split(' ').nth(1) == Some("101") {
        return answer;
    }
    // (HTTP/1.0's is the last unless it says otherwise.)
    if head.starts_with("HTTP/1.0") && !head.to_ascii_lowercase().contains("\nconnection:") {
        return answer;
    }
    let is_it = |line: &&str| {
        let name = line.split_once(':').map_or("", |(name, _)| name);
        !["connection", "keep-alive"].contains(&name.to_ascii_lowercase().as_str())
    };
    let mut lines: Vec<&str> = head.split("\r\n").filter(is_it).collect();
    lines.push("Connection: close");
    let mut whole = lines.join("\r\n").into_bytes();
    whole.extend(&answer[end..]);
    whole
}

/// Whether `host`, with or without a port, is this computer by its own name.
fn is_here(host: &str) -> bool {
    let name = match host.split_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        Some(_) => return false,
        None => host,
    };
    name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost")
}

impl Gateway {
    /// Opens a port of 127.0.0.1 for the chip's port `chip_port`: `wanted`, so that a page
    /// left open in the browser goes on, if it is free; else one the system chooses.
    pub fn open(chip_port: u16, wanted: Option<u16>) -> std::io::Result<Gateway> {
        let bind = |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
        let listener = match wanted {
            Some(port) => bind(port).or_else(|_| bind(0)),
            None => bind(0),
        }?;
        listener.set_nonblocking(true)?;
        Ok(Gateway {
            port: listener.local_addr()?.port(),
            listener,
            chip_port,
            links: Vec::new(),
            bytes: 0,
            own_name: false,
        })
    }

    /// How it is going.
    pub fn page(&self) -> Page {
        Page {
            port: self.port,
            chip_port: self.chip_port,
            connections: self.links.len(),
            bytes: self.bytes,
        }
    }

    /// Whether the chip has something to do for it.
    pub fn is_busy(&self) -> bool {
        self.links
            .iter()
            .any(|l| matches!(l.stage, Stage::Chip(..)))
    }

    /// Takes the browser's new connections, and carries what there is each way, with the run
    /// at `now`. It never waits.
    pub fn poll(&mut self, network: &mut Network, now: f64) {
        // First those there are: one whose browser has left makes room for a new one.
        self.carry(0, network, now);
        let old = self.links.len();
        while let Ok((browser, _)) = self.listener.accept() {
            // One too many is closed at once.
            if self.links.len() < CONNECTIONS && browser.set_nonblocking(true).is_ok() {
                // (Without it, a page is only slower.)
                let _ = browser.set_nodelay(true);
                self.links.push(Link {
                    browser,
                    stage: Stage::Head,
                    more: true,
                    moved: Instant::now(),
                    asked: Vec::new(),
                    next: Next::Head,
                    to_chip: Vec::new(),
                    to_browser: Vec::new(),
                    answer: Some(Vec::new()),
                });
            }
        }
        self.carry(old, network, now);
    }

    /// Carries what there is each way of the connections from the `first` on, and drops those
    /// that have ended.
    fn carry(&mut self, first: usize, network: &mut Network, now: f64) {
        let bytes = &mut self.bytes;
        let mut names = Names {
            port: self.port,
            chip_port: self.chip_port,
            chip: network.status().address,
            own_name: self.own_name,
        };
        let mut links = self.links.split_off(first);
        links.retain_mut(|link| {
            let goes_on = link.poll(network, &mut names, now, bytes);
            if !goes_on && let Stage::Chip(connection, _) = link.stage {
                network.close(connection);
            }
            goes_on
        });
        self.links.append(&mut links);
        self.own_name = names.own_name;
    }

    /// Ends its connections; the port closes.
    pub fn close(self, network: &mut Network) {
        for link in self.links {
            if let Stage::Chip(connection, _) = link.stage {
                network.close(connection);
            }
        }
    }
}

impl Link {
    /// Whether it goes on.
    fn poll(
        &mut self,
        network: &mut Network,
        names: &mut Names,
        now: f64,
        bytes: &mut u64,
    ) -> bool {
        if !self.read(bytes) {
            return false;
        }
        if let Stage::Head = self.stage {
            match self.look(names) {
                Err((status, why)) => self.answer(status, why),
                Ok(()) if !self.to_chip.is_empty() => match network.connect(names.chip_port) {
                    Ok(connection) => self.stage = Stage::Chip(connection, None),
                    Err(why) => self.answer("503 Service Unavailable", why),
                },
                Ok(()) if !self.more => return false,
                Ok(()) => {}
            }
        } else if let Stage::Chip(..) = self.stage
            && self.look(names).is_err()
        {
            // The browser asks again on another connection, and is told why there.
            self.write(bytes);
            return false;
        }
        if let Stage::Chip(connection, mut quiet) = self.stage {
            let sent = network.send(connection, &self.to_chip);
            self.to_chip.drain(..sent);
            let room = BUFFER.saturating_sub(self.to_browser.len());
            let got = network.receive(connection, room);
            if !self.more {
                if self.to_chip.is_empty() {
                    // (Once is enough; again does nothing.)
                    network.finish(connection);
                }
                if quiet.is_none() || sent > 0 || !got.is_empty() {
                    quiet = Some(now);
                }
            }
            self.stage = Stage::Chip(connection, quiet);
            let state = network.state(connection);
            let ended = matches!(state, State::Finished | State::Lost);
            self.answered(&got, ended, names);
            match state {
                State::Finished => {
                    network.close(connection);
                    self.stage = Stage::Last;
                }
                State::Refused => {
                    network.close(connection);
                    self.answer(
                        "502 Bad Gateway",
                        "the chip's program has nothing at that port",
                    );
                }
                // What had come goes to the browser; the rest is lost.
                State::Lost if !self.to_browser.is_empty() => {
                    network.close(connection);
                    self.stage = Stage::Last;
                }
                State::Lost => return false,
                _ if quiet.is_some_and(|since| now - since > PATIENCE) => return false,
                _ => {}
            }
        }
        if !self.write(bytes) {
            return false;
        }
        match self.stage {
            Stage::Head | Stage::Last if self.moved.elapsed() > IDLE => false,
            Stage::Last if self.to_browser.is_empty() => {
                self.stage = Stage::Ending(Instant::now());
                self.more && self.browser.shutdown(Shutdown::Write).is_ok()
            }
            // Closed with bytes not read, the end of the answer might be lost.
            Stage::Ending(since) => self.more && since.elapsed() < LINGER,
            _ => true,
        }
    }

    /// Lets go to the chip what the browser has sent, each request once its head is looked
    /// at; or the answer's status and why it is refused.
    fn look(&mut self, names: &Names) -> Result<(), (&'static str, &'static str)> {
        loop {
            let (length, next) = match self.next {
                Next::Head => match head(&self.asked) {
                    Head::Partial => return Ok(()),
                    Head::Bad(status, why) => return Err((status, why)),
                    Head::Good { length, next } => (length, next),
                },
                Next::Body(0) => (0, Next::Head),
                Next::Body(_) | Next::Other if self.asked.is_empty() => return Ok(()),
                Next::Body(left) => {
                    let length = self.asked.len().min(left.try_into().unwrap_or(usize::MAX));
                    (length, Next::Body(left - length as u64))
                }
                Next::Other => (self.asked.len(), Next::Other),
            };
            let part: Vec<u8> = self.asked.drain(..length).collect();
            let own = names.chip_host().filter(|_| names.own_name);
            match own.filter(|_| self.next == Next::Head) {
                Some(host) => self.to_chip.extend(asked_for(&part, &host)),
                None => self.to_chip.extend(part),
            }
            self.next = next;
        }
    }

    /// Takes what the chip has answered. The head of its first answer waits here until it is
    /// whole: one that sends the browser to the chip's own address sends it back here.
    fn answered(&mut self, got: &[u8], ended: bool, names: &mut Names) {
        let Some(mut head) = self.answer.take() else {
            self.to_browser.extend(got);
            return;
        };
        head.extend(got);
        let whole = head.windows(4).any(|w| w == b"\r\n\r\n");
        // (What begins otherwise is not HTTP.)
        let start = b"HTTP/1.";
        let http = head.iter().zip(start).all(|(a, b)| a == b);
        if !whole && http && !ended && head.len() < BUFFER {
            self.answer = Some(head);
            return;
        }
        let back = names.chip_host().and_then(|chip| {
            let here = format!("127.0.0.1:{}", names.port);
            sent_back(&head, &chip, &here)
        });
        names.own_name |= back.is_some();
        self.to_browser.extend(the_last(back.unwrap_or(head)));
    }

    /// Answers by itself, and nothing more.
    fn answer(&mut self, status: &str, why: &str) {
        let text = format!("SimF: {why}\n");
        self.to_browser = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        )
        .into_bytes();
        self.stage = Stage::Last;
    }

    /// Reads what the browser has sent; whether the connection holds.
    fn read(&mut self, bytes: &mut u64) -> bool {
        let mut buffer = [0; BUFFER];
        while self.more {
            // What comes after the answer is not for anyone.
            let done = matches!(self.stage, Stage::Last | Stage::Ending(_));
            let room = if done {
                BUFFER
            } else {
                BUFFER.saturating_sub(self.asked.len() + self.to_chip.len())
            };
            if room == 0 {
                break;
            }
            match self.browser.read(&mut buffer[..room]) {
                Ok(0) => self.more = false,
                Ok(_) if done => {}
                Ok(n) => {
                    self.asked.extend(&buffer[..n]);
                    self.moved = Instant::now();
                    *bytes += n as u64;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// Writes what the browser takes; whether the connection holds.
    fn write(&mut self, bytes: &mut u64) -> bool {
        while !self.to_browser.is_empty() {
            match self.browser.write(&self.to_browser) {
                Ok(0) => return false,
                Ok(n) => {
                    self.to_browser.drain(..n);
                    self.moved = Instant::now();
                    *bytes += n as u64;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use simf_core::{NetworkInput, NetworkOutput};

    use super::*;

    #[test]
    fn only_a_request_to_this_computer_by_its_own_name_goes_on() {
        let get = |host: &str| head(format!("GET / HTTP/1.1\r\n{host}\r\n\r\n").as_bytes());
        for host in [
            "Host: 127.0.0.1:50123",
            "Host: 127.0.0.1",
            "host:localhost:50123",
            "HOST: LocalHost ",
            "Accept: */*\r\nHost: localhost:80\r\nA: b:c",
            // The page's own scripts say where they are from.
            "Host: 127.0.0.1:50123\r\nOrigin: http://127.0.0.1:50123",
        ] {
            assert!(matches!(get(host), Head::Good { .. }), "{host}");
        }
        for host in [
            "Host: evil.example",
            "Host: evil.example:50123",
            "Host: 127.0.0.1.evil.example",
            "Host: localhost.evil.example",
            "Host: 192.168.1.20:50123",
            "Host: 127.0.0.1:80@evil.example",
            "Host: ",
            // None, and two of which one is good.
            "Accept: */*",
            "Host: localhost\r\nHost: evil.example",
            // Another site's: a WebSocket's answers would be given to it.
            "Host: 127.0.0.1:50123\r\nOrigin: http://evil.example\r\nUpgrade: websocket",
            "Host: 127.0.0.1:50123\r\norigin: https://127.0.0.1:50123",
            "Host: 127.0.0.1:50123\r\nOrigin: http://127.0.0.1:8080",
            "Host: 127.0.0.1:50123\r\nOrigin: null",
            "Host: localhost\r\nOrigin: http://localhost\r\nOrigin: http://evil.example",
        ] {
            let Head::Bad(status, _) = get(host) else {
                panic!("{host}: {:?}", get(host));
            };
            assert_eq!(status, "403 Forbidden", "{host}");
        }
        // Not HTTP/1, a full address in the request line, a name apart from its colon and
        // a line that goes on.
        for request in [
            "hello\r\n\r\n",
            "\u{16}\u{3}\u{1}",
            "GET /\r\nHost: localhost\r\n\r\n",
            "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
            "GET http://evil.example/ HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "GET / HTTP/1.1\r\nHost : evil.example\r\nHost: localhost\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: localhost\r\n evil.example\r\n\r\n",
        ] {
            let Head::Bad(status, _) = head(request.as_bytes()) else {
                panic!("{request:?}");
            };
            assert_eq!(status, "400 Bad Request", "{request:?}");
        }
    }

    const CHIP: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";

    /// A gateway to an access point whose program says nothing unless the test does.
    fn silent() -> (Network, Gateway) {
        let address = Some(Ipv4Addr::new(192, 168, 4, 1));
        let mut network = Network::new(simf_net::Settings {
            address,
            ..Default::default()
        });
        network.hear(NetworkOutput::AccessPoint {
            name: "here".into(),
            password: false,
        });
        network.hear(NetworkOutput::Joined {
            mac: simf_net::DEVICE,
        });
        (network, Gateway::open(80, None).unwrap())
    }

    /// `n` browsers that have asked for the page, their requests on their way to the chip.
    fn asking(n: usize, gateway: &mut Gateway, network: &mut Network) -> Vec<TcpStream> {
        let ask = |_| {
            let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, gateway.port)).unwrap();
            browser.write_all(REQUEST).unwrap();
            browser
        };
        let browsers = (0..n).map(ask).collect();
        until(|| {
            gateway.poll(network, 0.0);
            let to_chip = |l: &&Link| matches!(l.stage, Stage::Chip(..));
            gateway.links.iter().filter(to_chip).count() == n
        });
        browsers
    }

    /// Waits for the operating system to have carried what was sent.
    fn until(mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(20), "never");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    const SYN: u8 = 2;
    const RST: u8 = 4;
    const ACK: u8 = 16;

    /// The flags and the data of a frame's TCP segment, if it has one.
    fn segment(frame: &[u8]) -> Option<(u8, &[u8])> {
        (frame[12..14] == [8, 0]).then(|| {
            let tcp = &frame[34..];
            (tcp[13], &tcp[usize::from(tcp[12] >> 4) * 4..])
        })
    }

    /// The chip's answer to an ARP question (RFC 826).
    fn arp(frame: &[u8]) -> Vec<u8> {
        let same = &[8, 6, 0, 1, 8, 0, 6, 4, 0, 2];
        let (asker, own) = (&frame[22..32], &frame[38..42]);
        [&frame[6..12], &CHIP, &same[..], &CHIP, own, asker].concat()
    }

    /// The chip's answer to a TCP segment (RFC 9293, section 3.1), which it acknowledges.
    fn tcp(frame: &[u8], sequence: u32, flags: u8, data: &[u8]) -> Vec<u8> {
        let (its_flags, its_data) = segment(frame).unwrap();
        let (from, to, its) = (&frame[26..30], &frame[30..34], &frame[34..]);
        let sum = |bytes: &[u8]| {
            let pairs = bytes.chunks(2);
            let sum: u32 = pairs.map(|p| u32::from(p[0]) << 8 | u32::from(p[1])).sum();
            let sum = (sum & 0xffff) + (sum >> 16);
            (!((sum & 0xffff) + (sum >> 16)) as u16).to_be_bytes()
        };
        let next = u32::from_be_bytes(its[4..8].try_into().unwrap());
        let next = next + its_data.len() as u32 + u32::from(its_flags & SYN != 0);
        let (sequence, next) = (sequence.to_be_bytes(), next.to_be_bytes());
        let mut tcp = [&its[2..4], &its[..2], &sequence, &next].concat();
        // 20 bytes of header, a window of 4096.
        tcp.extend([0x50, flags, 16, 0, 0, 0, 0, 0]);
        tcp.extend(data);
        assert!(
            data.len().is_multiple_of(2) && data.len() < 200,
            "for `sum` and the lengths"
        );
        let length = tcp.len() as u8;
        let check = sum(&[to, from, &[0, 6, 0, length], &tcp].concat());
        tcp[16..18].copy_from_slice(&check);
        let start = [0x45, 0, 0, 20 + length, 0, 0, 0, 0, 64, 6, 0, 0];
        let mut ip = [&start[..], to, from].concat();
        let check = sum(&ip);
        ip[10..12].copy_from_slice(&check);
        [&frame[6..12], &CHIP, &[8, 0], &ip, &tcp].concat()
    }

    /// Goes on to `now` with a chip that answers each TCP segment with `answers`.
    fn chip(
        network: &mut Network,
        now: f64,
        mut answers: impl FnMut(&[u8], u8, &[u8]) -> Vec<Vec<u8>>,
    ) {
        for input in network.poll(now) {
            let NetworkInput::Frame { side, bytes: frame } = input else {
                continue;
            };
            let frames = match segment(&frame) {
                None => vec![arp(&frame)],
                Some((flags, data)) => answers(&frame, flags, data),
            };
            for bytes in frames {
                network.hear(NetworkOutput::Frame { side, bytes });
            }
        }
    }

    /// Runs a page's connection with a program that serves it, `answer` to each request
    /// (its segments after the acknowledgment), until `ok`. What the program was asked.
    fn serve(
        network: &mut Network,
        gateway: &mut Gateway,
        mut answer: impl FnMut(&[u8], &[u8]) -> Vec<Vec<u8>>,
        mut ok: impl FnMut(&Gateway) -> bool,
    ) -> String {
        let (mut now, mut heard) = (0.0, Vec::new());
        until(|| {
            now += 1e-3;
            gateway.poll(network, now);
            chip(network, now, |frame, flags, data| {
                if flags & SYN != 0 {
                    return vec![tcp(frame, 0, SYN | ACK, b"")];
                }
                if data.is_empty() {
                    return Vec::new();
                }
                heard.extend(data);
                answer(frame, data)
            });
            ok(gateway)
        });
        String::from_utf8(heard).unwrap()
    }

    #[test]
    fn each_request_of_a_connection_is_looked_at() {
        // Another site's page may use again a connection whose first request did not say
        // where it is from (an image's does not).
        let (mut network, mut gateway) = silent();
        let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, gateway.port)).unwrap();
        let first = "POST /a HTTP/1.1\r\nHost: localhost\r\ncontent-length: 5\r\n\r\nhello";
        let second = "GET /b HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost\r\n\r\n";
        let third = "POST /c HTTP/1.1\r\nHost: localhost\r\nOrigin: http://evil.example\r\n\r\n";
        write!(browser, "{first}{second}{third}").unwrap();
        let heard = serve(
            &mut network,
            &mut gateway,
            |frame, _| vec![tcp(frame, 1, ACK, b"")],
            |g| g.bytes > 0 && g.links.is_empty(),
        );
        // (The first two may be lost with the third: the browser asks for them again.)
        assert!(!heard.contains("/c"), "{heard}");

        // And when it comes later.
        let (mut network, mut gateway) = silent();
        let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, gateway.port)).unwrap();
        browser.write_all(first.as_bytes()).unwrap();
        let mut sent = false;
        let heard = serve(
            &mut network,
            &mut gateway,
            |frame, data| {
                if data.ends_with(b"hello") {
                    browser.write_all(second.as_bytes()).unwrap();
                } else if !sent {
                    browser.write_all(third.as_bytes()).unwrap();
                    sent = true;
                }
                vec![tcp(frame, 1, ACK, b"")]
            },
            |g| g.bytes > 0 && g.links.is_empty(),
        );
        assert_eq!(heard, format!("{first}{second}"));
    }

    #[test]
    fn a_program_that_sends_its_visitor_to_its_own_address_is_asked_by_it() {
        // As a device's sign-in page does: to its address, whoever asks by another name.
        let (mut network, mut gateway) = silent();
        let port = gateway.port;
        let ask = |browser: &mut TcpStream| {
            write!(browser, "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        };
        let mut heard = Vec::new();
        let mut got = Vec::new();
        for _ in 0..2 {
            let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            ask(&mut browser);
            heard.push(serve(
                &mut network,
                &mut gateway,
                |frame, data| {
                    let own = String::from_utf8_lossy(data).contains("Host: 192.168.4.1\r\n");
                    // (The head in two pieces: it may be cut anywhere.)
                    let (one, two): (&[u8], &[u8]) = if own {
                        (b"HTTP/1.1 200 OK\r\n\r", b"\nthe page!")
                    } else {
                        let to = b"HTTP/1.1 302 Found\r\nLocation: http://192.168";
                        (to, b".4.1/a?b=1\r\nA: b\r\n\r\n")
                    };
                    let next = 1 + one.len() as u32;
                    let end = next + two.len() as u32;
                    vec![
                        tcp(frame, 1, ACK, one),
                        tcp(frame, next, ACK, two),
                        tcp(frame, end, RST | ACK, b""),
                    ]
                },
                |g| !g.is_busy() && g.bytes > 0 && g.links.iter().all(|l| l.to_browser.is_empty()),
            ));
            browser
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut answer = String::new();
            browser.read_to_string(&mut answer).unwrap();
            got.push(answer);
        }
        assert!(heard[0].contains(&format!("Host: 127.0.0.1:{port}\r\n")));
        let back = format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/a?b=1\r\n");
        assert_eq!(got[0], back + "A: b\r\nConnection: close\r\n\r\n");
        assert_eq!(heard[1], "GET / HTTP/1.1\r\nHost: 192.168.4.1\r\n\r\n");
        assert_eq!(
            got[1],
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nthe page!"
        );
    }

    #[test]
    fn a_browser_is_told_to_ask_on_another_connection() {
        let last = |head: &str| {
            let whole = the_last(format!("{head}\r\n\r\nbody").into_bytes());
            String::from_utf8(whole).unwrap()
        };
        let head = "HTTP/1.1 200 OK\r\nContent-Length: 4";
        let closed = format!("{head}\r\nConnection: close\r\n\r\nbody");
        for more in ["", "\r\nconnection: Keep-Alive\r\nKeep-Alive: timeout=5"] {
            assert_eq!(last(&format!("{head}{more}")), closed);
        }
        assert_eq!(
            last("HTTP/1.0 200 OK\r\nConnection: keep-alive"),
            "HTTP/1.0 200 OK\r\nConnection: close\r\n\r\nbody"
        );
        // A WebSocket's (RFC 6455, section 4.2.2), and what is not HTTP.
        let socket =
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade";
        for same in [socket, "HTTP/1.0 200 OK", "SSH-2.0-toy"] {
            assert_eq!(last(same), format!("{same}\r\n\r\nbody"));
        }
    }

    #[test]
    fn a_request_says_that_it_is_from_the_page_the_program_knows() {
        let asked = "POST /a HTTP/1.1\r\nHost: 127.0.0.1:5000\r\norigin: http://127.0.0.1:5000\r\nA: b\r\n\r\n";
        assert_eq!(
            String::from_utf8(asked_for(asked.as_bytes(), "192.168.4.1")).unwrap(),
            "POST /a HTTP/1.1\r\nHost: 192.168.4.1\r\norigin: http://192.168.4.1\r\nA: b\r\n\r\n"
        );
    }

    #[test]
    fn only_the_chips_own_address_is_sent_back_here() {
        let answer = |to: &str| format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\n\r\nbody");
        let back = |to: &str, chip: &str| {
            let back = sent_back(answer(to).as_bytes(), chip, "127.0.0.1:5000")?;
            Some(String::from_utf8(back).unwrap())
        };
        let here = Some(answer("http://127.0.0.1:5000/"));
        assert_eq!(back("http://192.168.4.1/", "192.168.4.1"), here);
        assert_eq!(back("http://192.168.4.1:81/", "192.168.4.1:81"), here);
        for to in [
            "/wifi",
            "http://192.168.4.10/",
            "http://192.168.4.1:81/",
            "http://example.com/192.168.4.1",
            "https://192.168.4.1/",
        ] {
            assert_eq!(back(to, "192.168.4.1"), None, "{to}");
        }
    }

    #[test]
    fn what_the_chip_sent_before_it_reset_arrives() {
        let page = b"HTTP/1.0 200 OK\r\n\r\nthe page!";
        let (mut network, mut gateway) = silent();
        let mut browser = asking(1, &mut gateway, &mut network).remove(0);
        let end = 1 + page.len() as u32;
        serve(
            &mut network,
            &mut gateway,
            |frame, _| {
                let page = tcp(frame, 1, ACK, page);
                vec![page, tcp(frame, end, RST | ACK, b"")]
            },
            |g| !g.is_busy(),
        );
        gateway.poll(&mut network, 1.0);
        browser
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut got = Vec::new();
        browser.read_to_end(&mut got).unwrap();
        assert_eq!(got, page);
    }

    #[test]
    fn a_connection_that_ends_makes_room_for_another() {
        // Browsers that go away.
        let (mut network, mut gateway) = silent();
        let browsers = asking(CONNECTIONS, &mut gateway, &mut network);
        assert!(network.connect(80).is_err(), "full");
        for browser in &browsers {
            browser.shutdown(Shutdown::Both).unwrap();
        }
        until(|| {
            gateway.poll(&mut network, 0.0);
            gateway.links.iter().all(|l| !l.more)
        });
        // A browser that has ended its side may wait for the answer, for 5 s of the run.
        gateway.poll(&mut network, 4.9);
        assert_eq!(gateway.links.len(), CONNECTIONS);
        gateway.poll(&mut network, 5.1);
        assert_eq!(gateway.links.len(), 0);
        assert!(network.connect(80).is_ok());

        // And those a chip with nothing at that port refuses.
        let (mut network, mut gateway) = silent();
        let _browsers = asking(CONNECTIONS, &mut gateway, &mut network);
        for ms in 0..4000 {
            let now = f64::from(ms) / 1000.0;
            chip(&mut network, now, |frame, flags, _| {
                let refused = (flags == SYN).then(|| tcp(frame, 0, RST | ACK, b""));
                refused.into_iter().collect()
            });
            gateway.poll(&mut network, now);
        }
        assert!(!gateway.is_busy());
        assert!(network.connect(80).is_ok());
    }

    #[test]
    fn browsers_that_left_make_room_for_those_that_come_with_them() {
        let (mut network, mut gateway) = silent();
        let port = gateway.port;
        let come = || TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let first: Vec<TcpStream> = (0..CONNECTIONS).map(|_| come()).collect();
        until(|| {
            gateway.poll(&mut network, 0.0);
            gateway.links.len() == CONNECTIONS
        });
        // All leave and as many come before SimF looks again.
        drop(first);
        let _second: Vec<TcpStream> = (0..CONNECTIONS).map(|_| come()).collect();
        std::thread::sleep(Duration::from_millis(200));
        gateway.poll(&mut network, 0.0);
        assert_eq!(gateway.links.len(), CONNECTIONS);
    }

    #[test]
    fn what_follows_a_head_is_known() {
        let next = |fields: &str| {
            let text = format!("POST / HTTP/1.1\r\nHost: localhost\r\n{fields}\r\nmore");
            match head(text.as_bytes()) {
                Head::Good { length, next } => {
                    assert_eq!(&text[length..], "more");
                    Ok(next)
                }
                Head::Bad(status, _) => Err(&status[..3]),
                Head::Partial => panic!("{fields}"),
            }
        };
        assert_eq!(next(""), Ok(Next::Body(0)));
        assert_eq!(next("Content-Length: 12\r\n"), Ok(Next::Body(12)));
        assert_eq!(next("Upgrade-Insecure-Requests: 1\r\n"), Ok(Next::Body(0)));
        assert_eq!(next("upgrade: websocket\r\n"), Ok(Next::Other));
        // What two readers could take for different lengths (RFC 9112, section 6.3).
        for fields in [
            "Content-Length: +1\r\n",
            "Content-Length: 1, 1\r\n",
            "Content-Length:\r\n",
            "Content-Length: 1\r\ncontent-length: 2\r\n",
            "Content-Length: 99999999999999999999\r\n",
        ] {
            assert_eq!(next(fields), Err("400"), "{fields}");
        }
        assert_eq!(next("Transfer-Encoding: chunked\r\n"), Err("501"));
    }

    #[test]
    fn a_browser_that_asks_for_nothing_does_not_keep_its_place() {
        let (mut network, mut gateway) = silent();
        let _asked = asking(1, &mut gateway, &mut network);
        let _idle = TcpStream::connect((Ipv4Addr::LOCALHOST, gateway.port)).unwrap();
        until(|| {
            gateway.poll(&mut network, 0.0);
            gateway.links.len() == 2
        });
        let Some(before) = Instant::now().checked_sub(IDLE + Duration::from_secs(1)) else {
            return; // (The computer has just started.)
        };
        for link in &mut gateway.links {
            link.moved = before;
        }
        gateway.poll(&mut network, 0.0);
        // The one that waits for the chip stays.
        assert_eq!(gateway.links.len(), 1);
        assert!(gateway.is_busy());
    }

    #[test]
    fn a_port_that_is_taken_is_not_the_end() {
        let first = Gateway::open(80, None).unwrap();
        let second = Gateway::open(80, Some(first.port)).unwrap();
        assert_ne!(second.port, first.port);
    }

    #[test]
    fn a_head_is_waited_for_up_to_its_longest() {
        assert_eq!(head(b""), Head::Partial);
        assert_eq!(head(b"GET / HT"), Head::Partial);
        assert_eq!(
            head(b"GET / HTTP/1.1\r\nHost: localhost\r\n"),
            Head::Partial
        );
        let mut long = b"GET / HTTP/1.1\r\nHost: localhost\r\nA: ".to_vec();
        long.resize(BUFFER - 1, b'a');
        assert_eq!(head(&long), Head::Partial);
        long.push(b'a');
        assert!(matches!(head(&long), Head::Bad(s, _) if s.starts_with("431")));
    }
}
