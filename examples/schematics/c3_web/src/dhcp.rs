//! A small DHCP server (RFC 2131): it lends each device that joins an address of the
//! access point's network, 192.168.4.2 and on.

use core::net::Ipv4Addr;

use embassy_net::Stack;
use embassy_net::udp::{PacketMetadata, UdpSocket};

/// The devices it has addresses for.
const DEVICES: usize = 8;

/// The options of a message start with this number.
const COOKIE: [u8; 4] = [0x63, 0x82, 0x53, 0x63];

/// The option `code` of `message`, if it has it.
fn option(message: &[u8], code: u8) -> Option<&[u8]> {
    let mut rest = message.get(240..)?;
    loop {
        match rest {
            [0, more @ ..] => rest = more,
            [found, n, more @ ..] if *found != 255 => {
                let value = more.get(..usize::from(*n))?;
                if *found == code {
                    return Some(value);
                }
                rest = &more[usize::from(*n)..];
            }
            _ => return None,
        }
    }
}

/// The answer to `asked`, in `answer`: its length.
fn answer(
    asked: &[u8],
    here: Ipv4Addr,
    devices: &mut [Option<[u8; 6]>; DEVICES],
    answer: &mut [u8; 300],
) -> Option<usize> {
    // A request (1) from Ethernet hardware (1, addresses of 6 bytes).
    if asked.get(..3)? != [1, 1, 6] || asked.get(236..240)? != COOKIE {
        return None;
    }
    let mac: [u8; 6] = asked[28..34].try_into().ok()?;
    let known = devices.iter().position(|d| *d == Some(mac));
    let k = known.or_else(|| devices.iter().position(Option::is_none))?;
    let [a, b, c, d] = here.octets();
    let lent = [a, b, c, d + 1 + k as u8];
    let kind = match option(asked, 53)? {
        [1] => 2, // DISCOVER: OFFER
        // REQUEST: ACK, if it asks for what it was offered; NAK otherwise.
        [3] => match option(asked, 50).unwrap_or(&asked[12..16]) == lent {
            true => 5,
            false => 6,
        },
        _ => return None,
    };
    devices[k] = Some(mac);
    answer.fill(0);
    answer[..3].copy_from_slice(&[2, 1, 6]);
    // The request's number and flags, and the device's address.
    answer[4..8].copy_from_slice(&asked[4..8]);
    answer[10..12].copy_from_slice(&asked[10..12]);
    answer[28..34].copy_from_slice(&mac);
    answer[236..240].copy_from_slice(&COOKIE);
    let mut n = 240;
    let mut put = |bytes: &[u8]| {
        answer[n..n + bytes.len()].copy_from_slice(bytes);
        n += bytes.len();
    };
    put(&[53, 1, kind, 54, 4, a, b, c, d]);
    if kind != 6 {
        // Lent for a day; the network's mask.
        put(&[51, 4, 0, 1, 0x51, 0x80, 1, 4, 255, 255, 255, 0]);
    }
    put(&[255]);
    if kind != 6 {
        answer[16..20].copy_from_slice(&lent);
    }
    Some(n)
}

#[embassy_executor::task]
pub async fn serve(stack: Stack<'static>, here: Ipv4Addr) {
    let (mut rx, mut tx) = ([0; 1200], [0; 600]);
    let (mut rx_meta, mut tx_meta) = ([PacketMetadata::EMPTY; 2], [PacketMetadata::EMPTY; 2]);
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    socket.bind(67).unwrap();
    let mut devices = [None; DEVICES];
    let (mut asked, mut said) = ([0; 600], [0; 300]);
    loop {
        let Ok((n, _)) = socket.recv_from(&mut asked).await else {
            continue;
        };
        if let Some(n) = answer(&asked[..n], here, &mut devices, &mut said) {
            // To everyone: the device has no address yet.
            let _ = socket.send_to(&said[..n], (Ipv4Addr::BROADCAST, 68)).await;
        }
    }
}
