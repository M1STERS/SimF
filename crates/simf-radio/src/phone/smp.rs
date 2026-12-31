//! Pairing over Bluetooth LE as the phone does it: "LE legacy pairing" (Core Specification
//! 5.0, Vol 3 Part H 2.3.5), by a number of six digits or by a touch ("Just Works"). The
//! newer way (LE Secure Connections) needs elliptic curves, which SimF does not have: the
//! phone does not offer it, and a device that takes both uses this one.

use crate::aes;

/// What the phone can show and read: KeyboardDisplay.
const IO: u8 = 4;
/// Bonding, and protection from a man in the middle: a number, if the other can.
const REQUIREMENTS: u8 = 0x01 | 0x04;
/// The keys it asks of the other: the one to encrypt with later, and who it is.
const KEYS: u8 = 0x01 | 0x02;

/// `Pairing Failed`'s reasons (3.5.5).
const CONFIRM_FAILED: u8 = 0x04;
const NOT_SUPPORTED: u8 = 0x05;
const PASSKEY_FAILED: u8 = 0x01;

/// AES-128 as the Security Manager's `e` (2.2.1): numbers whose last byte is the lowest.
/// Here they are kept as they travel, the lowest byte first.
fn e(key: [u8; 16], block: [u8; 16]) -> [u8; 16] {
    let turned = |mut x: [u8; 16]| {
        x.reverse();
        x
    };
    turned(aes::encrypt(&turned(key), &turned(block)))
}

fn xor(a: [u8; 16], b: [u8; 16]) -> [u8; 16] {
    std::array::from_fn(|k| a[k] ^ b[k])
}

/// An address and its type, as the functions take them: the lowest byte first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Who {
    pub(super) random: bool,
    pub(super) address: [u8; 6],
}

/// `c1` (2.2.3): what each shows of its random number before it tells it.
fn c1(
    key: [u8; 16],
    random: [u8; 16],
    request: [u8; 7],
    response: [u8; 7],
    first: Who,
    second: Who,
) -> [u8; 16] {
    let mut p1 = [0; 16];
    p1[0] = first.random.into();
    p1[1] = second.random.into();
    p1[2..9].copy_from_slice(&request);
    p1[9..].copy_from_slice(&response);
    let mut p2 = [0; 16];
    p2[..6].copy_from_slice(&second.address);
    p2[6..12].copy_from_slice(&first.address);
    e(key, xor(e(key, xor(random, p1)), p2))
}

/// `s1` (2.2.4): the key both encrypt with first, from both random numbers.
fn s1(key: [u8; 16], second: [u8; 16], first: [u8; 16]) -> [u8; 16] {
    let mut r = [0; 16];
    r[..8].copy_from_slice(&first[..8]);
    r[8..].copy_from_slice(&second[..8]);
    e(key, r)
}

/// A key to encrypt with, and the numbers by which the other end finds it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Key {
    pub(super) random: [u8; 8],
    pub(super) diversifier: u16,
    pub(super) key: [u8; 16],
}

/// Not the key.
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key")
    }
}

/// How the two make sure of each other (Table 2.8, for legacy pairing, the phone first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    JustWorks,
    /// The other shows a number; the user types it into the phone.
    Typed,
    /// The phone shows it; the other's user types it.
    Shown,
}

/// By what the other can show and read. (The phone always asks for protection, so the
/// other's word on it changes nothing.)
fn method(io: u8) -> Method {
    match io {
        // DisplayOnly, DisplayYesNo.
        0 | 1 => Method::Typed,
        // KeyboardOnly, KeyboardDisplay.
        2 | 4 => Method::Shown,
        _ => Method::JustWorks,
    }
}

/// What pairing wants next.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Do {
    /// Send this to the other's Security Manager.
    Send(Vec<u8>),
    /// Show this number, for the other's user.
    Show(u32),
    /// Ask the user for the number the other shows.
    Ask,
    /// Encrypt with this key.
    Encrypt(Key),
    /// The keys for later are here.
    Keep(Key),
    /// The last of its keys came: the pairing is over.
    Over,
    /// It failed, for this reason of the Specification's.
    Failed(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum At {
    #[default]
    Idle,
    /// The request is out.
    Asked,
    /// The user has to type the number.
    Number,
    /// Its confirm value is out.
    Confirmed,
    /// Its random number is out.
    Told,
    /// Both have the key; the ones for later come.
    Keys,
}

/// A pairing.
#[derive(Clone, Default)]
pub(super) struct Smp {
    at: At,
    own: Option<Who>,
    other: Option<Who>,
    request: [u8; 7],
    response: [u8; 7],
    number: [u8; 16],
    random: [u8; 16],
    confirm: [u8; 16],
    coming: Key,
    /// The keys the other still has to send, of [`KEYS`].
    left: u8,
}

impl Smp {
    pub(super) fn busy(&self) -> bool {
        !matches!(self.at, At::Idle | At::Keys)
    }

    /// Whether the connection is encrypted but the pairing goes on: the other sends its keys
    /// first (2.1, Phase 3), and may refuse until then what it asked the pairing for.
    pub(super) fn keys_to_come(&self) -> bool {
        self.at == At::Keys && self.left != 0
    }

    /// The other sent one of its kinds of keys.
    fn came(&mut self, kind: u8) -> Option<Do> {
        let was = self.left;
        self.left &= !kind;
        (was != 0 && self.left == 0).then_some(Do::Over)
    }

    /// Starts pairing, with a random number for later.
    pub(super) fn start(&mut self, own: Who, other: Who, random: [u8; 16]) -> Vec<Do> {
        self.request = [1, IO, 0, REQUIREMENTS, 16, 0, KEYS];
        *self = Smp {
            at: At::Asked,
            own: Some(own),
            other: Some(other),
            request: self.request,
            random,
            ..Smp::default()
        };
        vec![Do::Send(self.request.to_vec())]
    }

    /// The user typed the number, or would not.
    pub(super) fn typed(&mut self, number: Option<u32>) -> Vec<Do> {
        if self.at != At::Number {
            return Vec::new();
        }
        match number {
            Some(n) => {
                self.number[..4].copy_from_slice(&n.to_le_bytes());
                self.confirm()
            }
            None => self.fail(PASSKEY_FAILED),
        }
    }

    fn fail(&mut self, reason: u8) -> Vec<Do> {
        self.at = At::Idle;
        vec![Do::Send(vec![5, reason]), Do::Failed(reason)]
    }

    fn c1(&self, random: [u8; 16]) -> [u8; 16] {
        match (self.own, self.other) {
            (Some(own), Some(other)) => {
                c1(self.number, random, self.request, self.response, own, other)
            }
            _ => [0; 16],
        }
    }

    fn confirm(&mut self) -> Vec<Do> {
        self.at = At::Confirmed;
        let mut out = vec![3];
        out.extend(self.c1(self.random));
        vec![Do::Send(out)]
    }

    /// The other's Security Manager sent `bytes`. `key` is what the phone has of an earlier
    /// pairing.
    pub(super) fn heard(&mut self, bytes: &[u8], number: u32, key: Option<Key>) -> Vec<Do> {
        let [code, rest @ ..] = bytes else {
            return Vec::new();
        };
        let sixteen = || <[u8; 16]>::try_from(rest).unwrap_or_default();
        match (code, self.at) {
            // It asks for security.
            (0x0B, At::Idle | At::Keys) => match key {
                Some(key) => vec![Do::Encrypt(key)],
                None => vec![Do::Failed(0)],
            },
            // It wants to pair, but the phone starts pairings.
            (0x01, _) => self.fail(NOT_SUPPORTED),
            (0x05, _) => {
                self.at = At::Idle;
                vec![Do::Failed(rest.first().copied().unwrap_or(0))]
            }
            (0x02, At::Asked) => {
                self.response = <[u8; 7]>::try_from(bytes).unwrap_or_default();
                match method(self.response[1]) {
                    Method::JustWorks => self.confirm(),
                    Method::Typed => {
                        self.at = At::Number;
                        vec![Do::Ask]
                    }
                    Method::Shown => {
                        self.number[..4].copy_from_slice(&number.to_le_bytes());
                        let mut out = vec![Do::Show(number)];
                        out.extend(self.confirm());
                        out
                    }
                }
            }
            (0x03, At::Confirmed) => {
                self.confirm = sixteen();
                self.at = At::Told;
                let mut out = vec![4];
                out.extend(self.random);
                vec![Do::Send(out)]
            }
            (0x04, At::Told) => {
                let random = sixteen();
                if self.c1(random) != self.confirm {
                    return self.fail(CONFIRM_FAILED);
                }
                self.at = At::Keys;
                self.left = self.response[6] & KEYS;
                let mut key = s1(self.number, random, self.random);
                // "Encryption Key Size": the bytes past it are 0 (2.3.4).
                let size = usize::from(self.response[4].clamp(7, 16));
                key[size..].fill(0);
                vec![Do::Encrypt(Key {
                    key,
                    ..Key::default()
                })]
            }
            (0x06, At::Keys) => {
                self.coming.key = sixteen();
                Vec::new()
            }
            (0x07, At::Keys) if rest.len() == 10 => {
                self.coming.diversifier = u16::from_le_bytes([rest[0], rest[1]]);
                self.coming.random = std::array::from_fn(|k| rest[2 + k]);
                let mut out = vec![Do::Keep(self.coming)];
                out.extend(self.came(0x01));
                out
            }
            // Its identity key came before; its address ends them.
            (0x09, At::Keys) => self.came(0x02).into_iter().collect(),
            _ => Vec::new(),
        }
    }
}

/// Why a pairing failed, in words.
pub(super) fn why(reason: u8) -> &'static str {
    match reason {
        PASSKEY_FAILED => "no number was given",
        0x03 => "it asks for more than SimF's phone can do (LE Secure Connections)",
        CONFIRM_FAILED => "the number was not the same",
        NOT_SUPPORTED => "it does not pair",
        0x06 => "the key would be too short",
        0x09 => "too many attempts",
        _ => "it refused",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number as the Specification prints it, the lowest byte first.
    fn number<const N: usize>(text: &str) -> [u8; N] {
        let mut out =
            std::array::from_fn(|k| u8::from_str_radix(&text[2 * k..2 * k + 2], 16).unwrap());
        out.reverse();
        out
    }

    // Core Specification 5.0, Vol 3 Part H 2.2.3 and 2.2.4, their examples.
    #[test]
    fn the_functions_give_the_specifications_examples() {
        let who = |random, text| Who {
            random,
            address: number(text),
        };
        let confirm = c1(
            [0; 16],
            number("5783D52156AD6F0E6388274EC6702EE0"),
            number("07071000000101"),
            number("05000800000302"),
            who(true, "A1A2A3A4A5A6"),
            who(false, "B1B2B3B4B5B6"),
        );
        assert_eq!(confirm, number("1e1e3fef878988ead2a74dc5bef13b86"));
        let key = s1(
            [0; 16],
            number("000F0E0D0C0B0A091122334455667788"),
            number("010203040506070899AABBCCDDEEFF00"),
        );
        assert_eq!(key, number("9a1fe1f0e8b0f49b5b4216ae796da062"));
    }

    // 2.3.5.5: the initiator checks the other's confirm value against its random number, and
    // ends the pairing with "Confirm Value Failed" (4, Table 3.7) if they do not match.
    #[test]
    fn a_wrong_confirm_value_ends_the_pairing() {
        let who = |k| Who {
            random: false,
            address: [k; 6],
        };
        // Nothing to show or read, 16 bytes of key, its key for later to come.
        let response = [2, 3, 0, 1, 16, 0, 1];
        let (own, other) = ([0x11; 16], [0x22; 16]);
        for right in [true, false] {
            let mut smp = Smp::default();
            let asked = smp.start(who(1), who(2), own);
            let [Do::Send(request)] = &asked[..] else {
                panic!("no request");
            };
            let request = request[..].try_into().unwrap();
            assert!(smp.heard(&response, 0, None).len() == 1, "its confirm");
            let mut confirm = c1([0; 16], other, request, response, who(1), who(2));
            confirm[15] ^= u8::from(!right);
            smp.heard(&[&[3][..], &confirm].concat(), 0, None);
            let end = smp.heard(&[&[4][..], &other].concat(), 0, None);
            let key = s1([0; 16], other, own);
            assert!(match (&end[..], right) {
                ([Do::Encrypt(k)], true) => k.key == key,
                ([Do::Send(told), Do::Failed(4)], false) => told == &[5, 4],
                _ => false,
            });
        }
    }

    // Table 2.8 for an initiator that is KeyboardDisplay.
    #[test]
    fn who_shows_the_number_is_the_specifications_table() {
        let all = [0, 1, 2, 3, 4].map(method);
        use Method::{JustWorks, Shown, Typed};
        assert_eq!(all, [Typed, Typed, Shown, JustWorks, Shown]);
    }
}
