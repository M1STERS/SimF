//! The simulated network against frames written by hand from the RFCs' own layouts:
//! Ethernet II (RFC 894), ARP (826), IPv4 (791), ICMP (792), UDP (768), TCP (9293),
//! DHCP (2131, its options 2132) and DNS (1035). Nothing here uses smoltcp, so that the
//! network is not checked against its own code.

use std::net::Ipv4Addr;

use simf_core::{NetworkInput, NetworkOutput, Side};
use simf_net::{CONNECTIONS, Connection, DEVICE, Joining, Network, Settings, State};

const CHIP: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ROUTER: [u8; 6] = [0x02, 0x53, 0x69, 0x6D, 0x46, 0x01];
const EVERYONE: [u8; 6] = [0xff; 6];
/// The chip's address on its own access point, and the one it lends.
const HERE: [u8; 4] = [192, 168, 4, 1];
const LENT: [u8; 4] = [192, 168, 4, 2];

/// RFC 1071: 0 over bytes that hold their own checksum.
fn checksum(bytes: &[u8]) -> u16 {
    let mut sum = 0u32;
    for pair in bytes.chunks(2) {
        sum += u32::from(pair[0]) * 256 + u32::from(pair.get(1).copied().unwrap_or(0));
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn ethernet(to: [u8; 6], from: [u8; 6], kind: u16, rest: &[u8]) -> Vec<u8> {
    [&to[..], &from, &kind.to_be_bytes(), rest].concat()
}

fn ip(protocol: u8, from: [u8; 4], to: [u8; 4], rest: &[u8]) -> Vec<u8> {
    let length = (20 + rest.len() as u16).to_be_bytes();
    let mut head = [
        &[0x45, 0][..],
        &length,
        &[0, 0, 0, 0, 64, protocol, 0, 0],
        &from,
        &to,
    ]
    .concat();
    let sum = checksum(&head).to_be_bytes();
    head[10..12].copy_from_slice(&sum);
    [head, rest.to_vec()].concat()
}

/// The checksum of UDP and TCP covers the addresses, the protocol and the length too.
fn pseudo(protocol: u8, from: [u8; 4], to: [u8; 4], rest: &[u8]) -> u16 {
    let length = (rest.len() as u16).to_be_bytes();
    checksum(&[&from[..], &to, &[0, protocol], &length, rest].concat())
}

fn udp(from: ([u8; 4], u16), to: ([u8; 4], u16), data: &[u8]) -> Vec<u8> {
    let length = (8 + data.len() as u16).to_be_bytes();
    let ports = [from.1.to_be_bytes(), to.1.to_be_bytes()].concat();
    let mut packet = [&ports[..], &length, &[0, 0], data].concat();
    let sum = pseudo(17, from.0, to.0, &packet).to_be_bytes();
    packet[6..8].copy_from_slice(&sum);
    ip(17, from.0, to.0, &packet)
}

const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const ACK: u8 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    from: u16,
    to: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    data: Vec<u8>,
}

fn tcp(from: [u8; 4], to: [u8; 4], s: &Segment) -> Vec<u8> {
    let mut packet = [s.from.to_be_bytes(), s.to.to_be_bytes()].concat();
    packet.extend(s.seq.to_be_bytes());
    packet.extend(s.ack.to_be_bytes());
    // A header of 5 words, a window of 4096 bytes.
    packet.extend([5 << 4, s.flags, 16, 0, 0, 0, 0, 0]);
    packet.extend(&s.data);
    let sum = pseudo(6, from, to, &packet).to_be_bytes();
    packet[16..18].copy_from_slice(&sum);
    ip(6, from, to, &packet)
}

/// Reads an IPv4 packet with its checksum: protocol, from, to, and what it carries.
fn read_ip(frame: &[u8]) -> (u8, [u8; 4], [u8; 4], Vec<u8>) {
    assert_eq!(frame[12..14], [8, 0], "IPv4");
    let packet = &frame[14..];
    let head = usize::from(packet[0] & 15) * 4;
    assert_eq!((packet[0] >> 4, checksum(&packet[..head])), (4, 0));
    let length = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    let (from, to) = (&packet[12..16], &packet[16..20]);
    let rest = packet[head..length].to_vec();
    (
        packet[9],
        from.try_into().unwrap(),
        to.try_into().unwrap(),
        rest,
    )
}

fn read_tcp(frame: &[u8]) -> Segment {
    let (protocol, from, to, p) = read_ip(frame);
    assert_eq!((protocol, pseudo(6, from, to, &p)), (6, 0));
    let word = |at: usize| u32::from_be_bytes(p[at..at + 4].try_into().unwrap());
    Segment {
        from: u16::from_be_bytes([p[0], p[1]]),
        to: u16::from_be_bytes([p[2], p[3]]),
        seq: word(4),
        ack: word(8),
        // (PSH only asks for haste.)
        flags: p[13] & !8,
        data: p[usize::from(p[12] >> 4) * 4..].to_vec(),
    }
}

fn read_udp(frame: &[u8]) -> (u16, u16, Vec<u8>) {
    let (protocol, from, to, p) = read_ip(frame);
    assert_eq!((protocol, pseudo(17, from, to, &p)), (17, 0));
    let port = |at: usize| u16::from_be_bytes([p[at], p[at + 1]]);
    (port(0), port(2), p[8..].to_vec())
}

/// A DHCP message (RFC 2131, figure 1), `op` 1 from a client and 2 from a server.
fn dhcp(op: u8, id: [u8; 4], mac: [u8; 6], yours: [u8; 4], options: &[&[u8]]) -> Vec<u8> {
    let mut m = [&[op, 1, 6, 0][..], &id, &[0; 8], &yours, &[0; 8], &mac].concat();
    m.resize(236, 0);
    m.extend([0x63, 0x82, 0x53, 0x63]);
    m.extend(options.concat());
    m.push(255);
    m
}

/// The option `code` of a DHCP message.
fn option(message: &[u8], code: u8) -> Option<Vec<u8>> {
    assert_eq!(message[236..240], [0x63, 0x82, 0x53, 0x63]);
    let mut at = 240;
    while message[at] != 255 {
        if message[at] == 0 {
            at += 1;
            continue;
        }
        let n = usize::from(message[at + 1]);
        if message[at] == code {
            return Some(message[at + 2..at + 2 + n].to_vec());
        }
        at += 2 + n;
    }
    None
}

/// The network, its time, and the side the chip is on.
struct Bench {
    network: Network,
    now: f64,
    side: Side,
}

impl Bench {
    fn new(side: Side, settings: Settings) -> Bench {
        let mut network = Network::new(settings);
        network.poll(0.0);
        let now = 0.0;
        Bench { network, now, side }
    }

    fn hear(&mut self, what: NetworkOutput) {
        self.network.hear(what);
    }

    /// The chip sends `frame`.
    fn frame(&mut self, bytes: Vec<u8>) {
        let side = self.side;
        self.hear(NetworkOutput::Frame { side, bytes });
    }

    /// What it does by `ms` milliseconds later.
    fn all(&mut self, ms: f64) -> Vec<NetworkInput> {
        self.now += ms / 1000.0;
        self.network.poll(self.now)
    }

    /// The frames it sends by then.
    fn after(&mut self, ms: f64) -> Vec<Vec<u8>> {
        let side = self.side;
        let frame = |input| match input {
            NetworkInput::Frame { side: s, bytes } if s == side => bytes,
            other => panic!("{other:?}"),
        };
        self.all(ms).into_iter().map(frame).collect()
    }

    fn one(&mut self, ms: f64) -> Vec<u8> {
        let mut frames = self.after(ms);
        assert_eq!(frames.len(), 1, "{frames:02x?}");
        frames.remove(0)
    }

    /// An access point at [`HERE`] that SimF's device has joined, its address typed: the
    /// device is at .200.
    fn visited() -> Bench {
        let address = Some(Ipv4Addr::from(HERE));
        let settings = Settings {
            address,
            ..Settings::default()
        };
        let mut b = Bench::new(Side::AccessPoint, settings);
        b.hear(NetworkOutput::AccessPoint {
            name: "here".into(),
            password: false,
        });
        let join = NetworkInput::Join {
            mac: DEVICE,
            password: None,
        };
        assert_eq!(b.all(1.0), [join]);
        b.hear(NetworkOutput::Joined { mac: DEVICE });
        assert!(b.after(1.0).is_empty());
        b
    }

    /// Connects to port 80; answers its ARP question. The connection, and its SYN.
    fn asked(&mut self) -> (Connection, Segment) {
        let connection = self.network.connect(80).unwrap();
        let ask = self.one(1.0);
        let question = [&[0, 1, 8, 0, 6, 4, 0, 1][..], &DEVICE, &GUEST].concat();
        assert_eq!(ask[..14], ethernet(EVERYONE, DEVICE, 0x0806, &[])[..]);
        assert_eq!(
            ask[14..36],
            [&question[..], &[ask[32], ask[33], ask[34], ask[35]]].concat()[..]
        );
        assert_eq!(ask[38..42], HERE);
        let answer = [&[0, 1, 8, 0, 6, 4, 0, 2][..], &CHIP, &HERE, &DEVICE, &GUEST].concat();
        self.frame(ethernet(DEVICE, CHIP, 0x0806, &answer));
        (connection, read_tcp(&self.one(1.0)))
    }

    fn segment(&mut self, s: &Segment) {
        self.frame(ethernet(DEVICE, CHIP, 0x0800, &tcp(HERE, GUEST, s)));
    }

    /// A connection made; what the chip sends next, and what it expects.
    fn made(&mut self) -> (Connection, Segment) {
        let (connection, syn) = self.asked();
        assert_eq!((syn.to, syn.flags, syn.data.len()), (80, SYN, 0));
        assert_eq!(self.network.state(connection), State::Connecting);
        let mut chip = Segment {
            from: 80,
            to: syn.from,
            seq: 1000,
            ack: syn.seq + 1,
            flags: SYN | ACK,
            data: vec![],
        };
        self.segment(&chip);
        let ack = read_tcp(&self.one(1.0));
        assert_eq!((ack.flags, ack.seq, ack.ack), (ACK, syn.seq + 1, 1001));
        assert_eq!(self.network.state(connection), State::Open);
        chip.seq = 1001;
        chip.flags = ACK;
        (connection, chip)
    }
}

/// SimF's device, when the address was typed.
const GUEST: [u8; 4] = [192, 168, 4, 200];

#[test]
fn it_joins_an_access_point_and_gets_an_address_by_dhcp() {
    let mut b = Bench::new(Side::AccessPoint, Settings::default());
    b.hear(NetworkOutput::AccessPoint {
        name: "here".into(),
        password: false,
    });
    assert_eq!(
        b.all(1.0),
        [NetworkInput::Join {
            mac: DEVICE,
            password: None
        }]
    );
    b.hear(NetworkOutput::Joined { mac: DEVICE });

    // DHCPDISCOVER (RFC 2131, 4.4.1): from 0.0.0.0 port 68 to everyone's port 67.
    let frame = b.one(1.0);
    assert_eq!(frame[..12], [EVERYONE, DEVICE].concat());
    let (_, from, to, _) = read_ip(&frame);
    assert_eq!((from, to), ([0; 4], [255; 4]));
    let (from, to, discover) = read_udp(&frame);
    assert_eq!((from, to), (68, 67));
    assert_eq!(discover[..4], [1, 1, 6, 0]);
    assert_eq!(discover[28..34], DEVICE);
    assert_eq!(option(&discover, 53).unwrap(), [1]);
    // Not answered (the program's server is not up yet): asked again soon.
    assert!(b.after(300.0).is_empty());
    let (_, _, discover) = read_udp(&b.one(300.0));
    assert_eq!(option(&discover, 53).unwrap(), [1]);

    // A server answers with the message's own number (RFC 2131, table 3).
    let answer = |kind: u8, to: &[u8]| {
        let id: [u8; 4] = to[4..8].try_into().unwrap();
        let lease: &[u8] = &[51, 4, 0, 0, 14, 16];
        let server = [&[54, 4][..], &HERE].concat();
        let options = [
            &[53, 1, kind][..],
            &server,
            lease,
            &[1, 4, 255, 255, 255, 0],
        ];
        let message = dhcp(2, id, DEVICE, LENT, &options);
        ethernet(DEVICE, CHIP, 0x0800, &udp((HERE, 67), (LENT, 68), &message))
    };
    b.frame(answer(2, &discover));
    let (_, _, request) = read_udp(&b.one(1.0));
    assert_eq!(option(&request, 53).unwrap(), [3], "DHCPREQUEST");
    assert_eq!(option(&request, 50).unwrap(), LENT);
    assert_eq!(option(&request, 54).unwrap(), HERE);
    assert_eq!(b.network.status().address, None);
    b.frame(answer(5, &request));
    b.after(1.0);
    let status = b.network.status();
    assert_eq!(status.address, Some(HERE.into()), "the server is the chip");
    assert_eq!(status.access_point, Some(("here".into(), Joining::Joined)));

    // It has the address it was lent: it answers for it.
    let ask = [&[0, 1, 8, 0, 6, 4, 0, 1][..], &CHIP, &HERE, &[0; 6], &LENT].concat();
    b.frame(ethernet(EVERYONE, CHIP, 0x0806, &ask));
    let answer = [&[0, 1, 8, 0, 6, 4, 0, 2][..], &DEVICE, &LENT, &CHIP, &HERE].concat();
    let frames = b.after(1.0);
    assert!(
        frames.contains(&ethernet(CHIP, DEVICE, 0x0806, &answer)),
        "{frames:02x?}"
    );
}

#[test]
fn a_password_is_asked_for_and_is_not_shown() {
    let mut b = Bench::new(Side::AccessPoint, Settings::default());
    b.hear(NetworkOutput::AccessPoint {
        name: "here".into(),
        password: true,
    });
    assert!(b.all(1.0).is_empty(), "it does not try without one");
    let joining = |b: &Bench| b.network.status().access_point.unwrap().1;
    assert_eq!(joining(&b), Joining::NeedsPassword);

    let give = |b: &mut Bench, password: &str| {
        let password = Some(password.to_string());
        let settings = Settings {
            password: password.clone(),
            around: None,
            address: None,
        };
        assert!(!format!("{settings:?}").contains("open"));
        b.network.set(settings);
        assert_eq!(
            b.all(1.0),
            [NetworkInput::Join {
                mac: DEVICE,
                password
            }]
        );
        assert!(!format!("{:?}", b.network).contains("open"));
    };
    give(&mut b, "open barley");
    let why = "the password is wrong".to_string();
    b.hear(NetworkOutput::Refused {
        mac: DEVICE,
        why: why.clone(),
    });
    assert!(b.all(1.0).is_empty(), "it does not insist");
    assert_eq!(joining(&b), Joining::Refused(why));
    give(&mut b, "open sesame");
    assert_eq!(joining(&b), Joining::Asked);
    // Another device's answers are not its own.
    b.hear(NetworkOutput::Joined { mac: CHIP });
    assert_eq!(joining(&b), Joining::Asked);
}

#[test]
fn the_network_a_chip_finds_is_the_one_set() {
    let around = |name: &str, password: Option<&str>| {
        let network = (name.to_string(), password.map(str::to_string));
        Settings {
            around: Some(network),
            ..Settings::default()
        }
    };
    let told = |name: Option<&str>, password: Option<&str>| NetworkInput::Around {
        name: name.map(str::to_string),
        password: password.map(str::to_string),
    };
    let settings = around("home", Some("open sesame"));
    let shown = format!("{settings:?}");
    assert!(
        shown.contains("home") && !shown.contains("sesame"),
        "{shown}"
    );
    let mut network = Network::new(settings);
    assert_eq!(network.poll(0.0), [told(Some("home"), Some("open sesame"))]);
    network.set(around("home", None));
    assert_eq!(network.poll(0.1), [told(Some("home"), None)]);
    // Said once; and without one, any again.
    network.set(around("home", None));
    assert!(network.poll(0.2).is_empty());
    network.set(Settings::default());
    assert_eq!(network.poll(0.3), [told(None, None)]);
}

#[test]
fn a_connection_carries_bytes_both_ways_and_ends() {
    // RFC 9293: 3.5 (the three-way handshake), 3.6 (closing).
    let mut b = Bench::visited();
    let (connection, mut chip) = b.made();
    assert_eq!(b.network.send(connection, b"GET /"), 5);
    let sent = read_tcp(&b.one(1.0));
    assert_eq!((&sent.data[..], sent.seq), (&b"GET /"[..], chip.ack));
    chip.ack += 5;

    chip.data = b"a page".to_vec();
    b.segment(&chip);
    chip.seq += 6;
    let ack = read_tcp(&b.one(1.0));
    assert_eq!((ack.flags, ack.ack), (ACK, chip.seq));
    chip.data = vec![];
    chip.flags = FIN | ACK;
    b.segment(&chip);
    chip.seq += 1;
    assert_eq!(read_tcp(&b.one(1.0)).ack, chip.seq);
    // The chip has ended, but what it sent is still to be taken.
    assert_eq!(b.network.state(connection), State::Open);
    assert_eq!(b.network.receive(connection, 2), b"a ");
    assert_eq!(b.network.receive(connection, 100), b"page");
    assert_eq!(b.network.state(connection), State::Finished);
    b.network.close(connection);
    let last = read_tcp(&b.one(1.0));
    assert_eq!((last.flags, last.seq), (FIN | ACK, chip.ack));

    // Closed before the chip has ended: a reset (3.6.1).
    let mut b = Bench::visited();
    let (connection, chip) = b.made();
    b.network.close(connection);
    let last = read_tcp(&b.one(1.0));
    assert_eq!((last.flags & RST, last.seq), (RST, chip.ack));
}

#[test]
fn a_lost_a_late_and_a_repeated_frame_change_nothing() {
    let mut b = Bench::visited();
    // Its SYN is lost: it is sent again, the same.
    let (connection, first) = b.asked();
    let mut again = Vec::new();
    for _ in 0..40 {
        again.extend(b.after(100.0));
    }
    assert!(
        !again.is_empty() && again.iter().all(|f| read_tcp(f) == first),
        "{again:02x?}"
    );
    let mut chip = Segment {
        from: 80,
        to: first.from,
        seq: u32::MAX - 3,
        ack: first.seq + 1,
        flags: SYN | ACK,
        data: vec![],
    };
    b.segment(&chip);
    b.after(1.0);
    chip.flags = ACK;
    // The numbers go round (3.4) in the middle of what follows.
    let part = |at: u32, data: &[u8]| Segment {
        seq: (u32::MAX - 2).wrapping_add(at),
        data: data.to_vec(),
        ..chip.clone()
    };
    b.segment(&part(5, b"fghij"));
    b.after(1.0);
    assert_eq!(b.network.receive(connection, 100), b"", "a hole before it");
    b.segment(&part(0, b"abcde"));
    b.segment(&part(0, b"abcde"));
    b.segment(&part(3, b"defgh"));
    let acks = b.after(1.0);
    let last = read_tcp(acks.last().unwrap());
    assert_eq!(last.ack, (u32::MAX - 2).wrapping_add(10));
    assert_eq!(b.network.receive(connection, 100), b"abcdefghij");

    // What it sends is sent again until it is acknowledged, then no more.
    b.network.send(connection, b"hello");
    let sent = read_tcp(&b.one(1.0));
    let mut again = Vec::new();
    for _ in 0..30 {
        again.extend(b.after(100.0));
    }
    let again: Vec<Segment> = again.iter().map(|f| read_tcp(f)).collect();
    assert!(!again.is_empty(), "never again");
    assert!(
        again
            .iter()
            .all(|s| (s.seq, &s.data) == (sent.seq, &sent.data))
    );
    let ack = Segment {
        ack: sent.seq + 5,
        ..part(10, b"")
    };
    b.segment(&ack);
    assert!(b.after(1.0).is_empty() && b.after(5000.0).is_empty());

    // A frame cut short, or with a wrong checksum, is as one that never came.
    let mut bad = ethernet(DEVICE, CHIP, 0x0800, &tcp(HERE, GUEST, &part(10, b"X")));
    *bad.last_mut().unwrap() ^= 1;
    b.frame(bad.clone());
    for n in 0..bad.len() {
        b.frame(bad[..n].to_vec());
    }
    b.after(1.0);
    assert_eq!(b.network.receive(connection, 100), b"");
}

#[test]
fn a_port_that_refuses_is_tried_again_for_a_while() {
    let refuse = |b: &mut Bench, syn: &Segment| {
        // RFC 9293, 3.5.2: the answer to a SYN for a port where nothing listens.
        let reset = Segment {
            from: 80,
            to: syn.from,
            seq: 0,
            ack: syn.seq + 1,
            flags: RST | ACK,
            data: vec![],
        };
        b.segment(&reset);
    };
    let mut b = Bench::visited();
    let (connection, mut syn) = b.asked();
    let mut tries = 1;
    while b.network.state(connection) == State::Connecting {
        refuse(&mut b, &syn);
        let frames = b.after(0.1);
        assert!(
            frames.is_empty(),
            "{tries}: {:?} {syn:?}",
            read_tcp(&frames[0])
        );
        if let Some(frame) = b.after(21.0).first() {
            let next = read_tcp(frame);
            assert_ne!(next.from, syn.from, "a new connection, not the old one");
            syn = next;
            tries += 1;
        }
        assert!(tries < 1000, "for ever");
    }
    assert_eq!(b.network.state(connection), State::Refused);
    assert!(b.now > 3.0 && tries > 100, "{tries} in {} s", b.now);
    b.network.close(connection);

    // It listens at the second try.
    let mut b = Bench::visited();
    let (connection, syn) = b.asked();
    refuse(&mut b, &syn);
    b.after(0.1);
    let syn = read_tcp(&b.one(21.0));
    let yes = Segment {
        from: 80,
        to: syn.from,
        seq: 7,
        ack: syn.seq + 1,
        flags: SYN | ACK,
        data: vec![],
    };
    b.segment(&yes);
    b.after(1.0);
    assert_eq!(b.network.state(connection), State::Open);
    // Once made, a reset is the end.
    refuse(
        &mut b,
        &Segment {
            seq: syn.seq,
            ..syn
        },
    );
    let reset = Segment {
        seq: 8,
        flags: RST | ACK,
        ..yes
    };
    b.segment(&reset);
    b.after(1.0);
    assert_eq!(b.network.state(connection), State::Lost);
}

#[test]
fn connections_are_counted_and_end_with_the_network() {
    let mut network = Network::new(Settings::default());
    assert!(network.connect(80).is_err(), "no chip yet");
    let mut b = Bench::visited();
    let (first, _) = b.made();
    for _ in 1..CONNECTIONS {
        b.network.connect(80).unwrap();
    }
    assert!(b.network.connect(80).is_err());
    b.network.close(first);
    let last = b.network.connect(80).unwrap();
    b.after(1.0);
    b.hear(NetworkOutput::AccessPointStopped);
    assert_eq!(b.network.state(last), State::Lost);
    b.after(1.0);
    let status = b.network.status();
    assert_eq!((status.access_point, status.address), (None, None));
    assert!(b.network.connect(80).is_err());
}

/// The router's address, and the one it lends the chip.
const GATE: [u8; 4] = [10, 83, 70, 1];
const GIVEN: [u8; 4] = [10, 83, 70, 2];

/// A chip that has joined the network "there".
fn station() -> Bench {
    let mut b = Bench::new(Side::Station, Settings::default());
    b.hear(NetworkOutput::Connected {
        name: "there".into(),
    });
    assert!(b.after(1.0).is_empty());
    b
}

fn ask_dhcp(b: &mut Bench, options: &[&[u8]]) -> Vec<Vec<u8>> {
    let message = dhcp(1, [9, 8, 7, 6], CHIP, [0; 4], options);
    let packet = udp(([0; 4], 68), ([255; 4], 67), &message);
    b.frame(ethernet(EVERYONE, CHIP, 0x0800, &packet));
    b.after(1.0)
}

#[test]
fn the_router_lends_a_station_an_address() {
    // RFC 2131, table 3: what the server's messages hold.
    let mut b = station();
    let check = |frames: Vec<Vec<u8>>, kind: u8| {
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0][..12], [EVERYONE, ROUTER].concat());
        let (from, to, m) = read_udp(&frames[0]);
        assert_eq!((from, to), (67, 68));
        assert_eq!(m[..4], [2, 1, 6, 0]);
        assert_eq!((&m[4..8], &m[28..34]), (&[9, 8, 7, 6][..], &CHIP[..]));
        assert_eq!(option(&m, 53).unwrap(), [kind]);
        assert_eq!(option(&m, 54).unwrap(), GATE);
        m
    };
    let offer = check(ask_dhcp(&mut b, &[&[53, 1, 1]]), 2);
    assert_eq!(b.network.status().address, None, "only offered");
    let [wanted, server] = [(50, GIVEN), (54, GATE)].map(|(o, a)| [&[o, 4][..], &a].concat());
    let ack = check(ask_dhcp(&mut b, &[&[53, 1, 3], &wanted, &server]), 5);
    for m in [offer, ack] {
        assert_eq!(m[16..20], GIVEN);
        assert_eq!(option(&m, 1).unwrap(), [255, 255, 255, 0]);
        assert_eq!(option(&m, 3).unwrap(), GATE, "the router");
        assert_eq!(option(&m, 6).unwrap(), GATE, "the name server");
        assert_eq!(option(&m, 51).unwrap(), 86_400u32.to_be_bytes());
    }
    let status = b.network.status();
    assert_eq!(status.station.as_deref(), Some("there"));
    assert_eq!(status.address, Some(GIVEN.into()));

    // An address it did not lend (from another network): DHCPNAK, with none (4.3.2).
    let nak = check(
        ask_dhcp(&mut b, &[&[53, 1, 3], &[50, 4, 192, 168, 1, 7]]),
        6,
    );
    assert_eq!((&nak[16..20], option(&nak, 51)), (&[0; 4][..], None));
    // For another server: not its business.
    let other = ask_dhcp(&mut b, &[&[53, 1, 3], &wanted, &[54, 4, 10, 83, 70, 9]]);
    assert!(other.is_empty());

    b.hear(NetworkOutput::Disconnected);
    let status = b.network.status();
    assert_eq!((status.station, status.address), (None, None));
}

/// The chip sends `packet` to the router.
fn to_router(b: &mut Bench, packet: &[u8]) -> Vec<Vec<u8>> {
    b.frame(ethernet(ROUTER, CHIP, 0x0800, packet));
    b.after(1.0)
}

/// Lets the router know the chip's address, as any ARP question does.
fn known(b: &mut Bench) {
    let ask = [&[0, 1, 8, 0, 6, 4, 0, 1][..], &CHIP, &GIVEN, &[0; 6], &GATE].concat();
    b.frame(ethernet(EVERYONE, CHIP, 0x0806, &ask));
    let answer = [&[0, 1, 8, 0, 6, 4, 0, 2][..], &ROUTER, &GATE, &CHIP, &GIVEN].concat();
    assert_eq!(b.after(1.0), [ethernet(CHIP, ROUTER, 0x0806, &answer)]);
}

#[test]
fn there_is_no_internet_and_the_user_is_told_once() {
    let mut b = station();
    known(&mut b);
    let syn = |to: u16| Segment {
        from: 5000,
        to,
        seq: 1,
        ack: 0,
        flags: SYN,
        data: vec![],
    };
    let outside = [93, 184, 216, 34];
    let packet = tcp(GIVEN, outside, &syn(80));
    // RFC 792: type 3, code 0, the packet's header and its first 64 bits.
    let mut icmp = [&[3, 0, 0, 0, 0, 0, 0, 0][..], &packet[..28]].concat();
    let sum = checksum(&icmp).to_be_bytes();
    icmp[2..4].copy_from_slice(&sum);
    let answer = ethernet(CHIP, ROUTER, 0x0800, &ip(1, GATE, GIVEN, &icmp));
    for _ in 0..2 {
        assert_eq!(to_router(&mut b, &packet), [&answer[..]]);
    }
    let told = b.network.take_notices();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("93.184.216.34") && told[0].contains("no internet"));
    // Of an ICMP message, no ICMP error (RFC 1122, 3.2.2).
    assert!(
        to_router(
            &mut b,
            &ip(1, GIVEN, outside, &[8, 0, 0xf7, 0xff, 0, 0, 0, 0])
        )
        .is_empty()
    );

    // Nor of a fragment that is not the first (the same section): offset 1, more to come.
    let mut later = packet.clone();
    later[6..8].copy_from_slice(&[0x20, 1]);
    later[10..12].fill(0);
    let sum = checksum(&later[..20]).to_be_bytes();
    later[10..12].copy_from_slice(&sum);
    assert!(to_router(&mut b, &later).is_empty());

    // A question for example.com's address (RFC 1035, 4.1): RCODE 2, "server failure".
    let question = b"\x07example\x03com\x00\x00\x01\x00\x01";
    let ask = [&[0xAB, 0xCD, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0][..], question].concat();
    let frames = to_router(&mut b, &udp((GIVEN, 6000), (GATE, 53), &ask));
    let answer = [
        &[0xAB, 0xCD, 0x81, 0x82, 0, 1, 0, 0, 0, 0, 0, 0][..],
        question,
    ]
    .concat();
    assert_eq!(read_udp(&frames[0]), (53, 6000, answer));
    let told = b.network.take_notices();
    assert!(
        told.len() == 1 && told[0].contains("example.com"),
        "{told:?}"
    );
    // One cut short anywhere is not answered.
    for n in 0..ask.len() {
        assert!(to_router(&mut b, &udp((GIVEN, 6000), (GATE, 53), &ask[..n])).is_empty());
    }

    // The router has no page of its own, nor this computer's: a reset (RFC 9293, 3.5.2).
    for port in [80, 445, 8080] {
        let frames = to_router(&mut b, &tcp(GIVEN, GATE, &syn(port)));
        let reset = read_tcp(&frames[0]);
        assert_eq!((reset.from, reset.flags & RST, reset.ack), (port, RST, 2));
    }
}

#[test]
fn a_program_that_asks_for_no_end_of_addresses_does_not_fill_the_messages() {
    let mut b = station();
    known(&mut b);
    for n in 1..=100 {
        let packet = udp((GIVEN, 6000), ([93, 184, 216, n], 9), b"hello");
        assert_eq!(to_router(&mut b, &packet).len(), 1, "each is answered");
    }
    assert_eq!(b.network.take_notices().len(), 20);
}

#[test]
fn simf_never_takes_the_address_typed_for_the_chip() {
    // Its device is at .200 and its router at .1, unless the chip is there.
    let typed = |b: &mut Bench, last: u8| {
        b.network.set(Settings {
            address: Some(Ipv4Addr::new(192, 168, 4, last)),
            ..Settings::default()
        });
    };
    let from = |b: &mut Bench| {
        b.network.connect(80).unwrap();
        b.one(1.0)[28..32].to_vec()
    };
    let mut b = station();
    typed(&mut b, 1);
    assert_eq!(from(&mut b), [192, 168, 4, 2]);

    // The device leaves the access point and joins it again at its new address.
    let mut b = Bench::visited();
    typed(&mut b, 200);
    let join = NetworkInput::Join {
        mac: DEVICE,
        password: None,
    };
    assert_eq!(b.all(1.0), [NetworkInput::Leave { mac: DEVICE }, join]);
    b.hear(NetworkOutput::Joined { mac: DEVICE });
    b.after(1.0);
    assert_eq!(from(&mut b), [192, 168, 4, 201]);
}

#[test]
fn the_address_typed_for_an_access_point_is_not_lent_to_the_station() {
    // A program with both sides: an access point with no DHCP server, whose address the
    // user typed, and a station that asks for one.
    let typed = Settings {
        address: Some(HERE.into()),
        ..Settings::default()
    };
    let discover = |b: &mut Bench| {
        let offer = ask_dhcp(b, &[&[53, 1, 1]]);
        let (_, _, m) = read_udp(&offer[0]);
        assert_eq!(m[16..20], GIVEN);
        assert_eq!(option(&m, 54).unwrap(), GATE);
    };
    let request = |b: &mut Bench| {
        let wanted = [&[50, 4][..], &GIVEN].concat();
        let ack = ask_dhcp(b, &[&[53, 1, 3], &wanted]);
        let (_, _, m) = read_udp(&ack[0]);
        assert_eq!(option(&m, 53).unwrap(), [5]);
    };
    // Typed before the program asks.
    let mut b = Bench::new(Side::Station, typed.clone());
    b.hear(NetworkOutput::Connected {
        name: "there".into(),
    });
    discover(&mut b);
    request(&mut b);
    assert_eq!(b.network.status().address, Some(GIVEN.into()));

    // Until SimF has joined the access point, nothing is at the address typed.
    let mut b = Bench::new(Side::Station, typed.clone());
    b.hear(NetworkOutput::AccessPoint {
        name: "here".into(),
        password: true,
    });
    b.hear(NetworkOutput::Connected {
        name: "there".into(),
    });
    b.all(1.0);
    assert_eq!(b.network.status().address, None);

    // Typed once it has its address: the station keeps it, and its connections.
    let mut b = station();
    discover(&mut b);
    request(&mut b);
    let kept = b.network.connect(80).unwrap();
    b.network.set(typed);
    b.all(1.0);
    assert_eq!(b.network.state(kept), State::Connecting);

    // The access point comes up: the page is asked of it first.
    b.hear(NetworkOutput::AccessPoint {
        name: "here".into(),
        password: true,
    });
    b.all(1.0);
    assert_eq!(b.network.status().address, Some(GIVEN.into()), "not joined");
    b.hear(NetworkOutput::Joined { mac: DEVICE });
    b.all(1.0);
    assert_eq!(b.network.status().address, Some(HERE.into()));
    b.network.connect(80).unwrap();
    let asked = b.all(1.0);
    assert!(
        asked.iter().any(|input| matches!(input,
            NetworkInput::Frame { side: Side::AccessPoint, bytes } if bytes[38..42] == HERE)),
        "{asked:?}"
    );
}

#[test]
fn a_chip_with_no_address_of_its_own_is_reached_at_the_one_typed() {
    let mut b = station();
    assert!(b.network.take_notices().is_empty());
    b.after(6000.0);
    let told = b.network.take_notices();
    assert!(
        told.len() == 1 && told[0].contains("type the chip's address"),
        "{told:?}"
    );
    let address = Some(Ipv4Addr::new(192, 168, 9, 50));
    b.network.set(Settings {
        address,
        ..Settings::default()
    });
    b.after(1.0);
    assert_eq!(b.network.status().address, address);
    b.network.connect(80).unwrap();
    // The router is in the chip's network now.
    let ask = b.one(1.0);
    assert_eq!(
        (&ask[28..32], &ask[38..42]),
        (&[192, 168, 9, 1][..], &[192, 168, 9, 50][..])
    );

    let mut b = Bench::new(Side::AccessPoint, Settings::default());
    b.hear(NetworkOutput::AccessPoint {
        name: "here".into(),
        password: false,
    });
    b.all(1.0);
    b.hear(NetworkOutput::Joined { mac: DEVICE });
    b.after(6000.0);
    let told = b.network.take_notices();
    assert!(
        told.len() == 1 && told[0].contains("no DHCP server"),
        "{told:?}"
    );
}
