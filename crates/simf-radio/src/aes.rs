//! AES-128, encrypting one block (FIPS 197): what a Bluetooth controller does for its host
//! (`LE Encrypt`) and what pairing with Bluetooth LE is made of.

/// The S-box, computed as FIPS 197 §5.1.1 defines it: the inverse in GF(2⁸), then the
/// affine transformation.
fn sbox() -> [u8; 256] {
    let mut out = [0; 256];
    let (mut p, mut q) = (1u8, 1u8);
    loop {
        // p runs over the powers of 3, q over those of its inverse.
        p ^= (p << 1) ^ if p & 0x80 != 0 { 0x1b } else { 0 };
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        out[usize::from(p)] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    out[0] = 0x63;
    out
}

fn double(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

/// `block` encrypted with `key`, both with the standard's first byte first.
pub fn encrypt(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
    let s = sbox();
    let sub = |b: u8| s[usize::from(b)];
    let mut round_key = *key;
    let mut state: [u8; 16] = std::array::from_fn(|k| block[k] ^ key[k]);
    let mut constant = 1;
    for round in 1..=10 {
        // SubBytes and ShiftRows: row r (the bytes r, r + 4, ...) goes left by r.
        let mut next: [u8; 16] = std::array::from_fn(|k| sub(state[(k + 4 * (k % 4)) % 16]));
        if round < 10 {
            for column in next.as_chunks_mut::<4>().0 {
                let [a, b, c, d] = [column[0], column[1], column[2], column[3]];
                let all = a ^ b ^ c ^ d;
                column[0] = a ^ all ^ double(a ^ b);
                column[1] = b ^ all ^ double(b ^ c);
                column[2] = c ^ all ^ double(c ^ d);
                column[3] = d ^ all ^ double(d ^ a);
            }
        }
        // The next round's key (§5.2).
        for k in 0..4 {
            round_key[k] ^= sub(round_key[12 + (k + 1) % 4]);
        }
        round_key[0] ^= constant;
        constant = double(constant);
        for k in 4..16 {
            round_key[k] ^= round_key[k - 4];
        }
        state = std::array::from_fn(|k| next[k] ^ round_key[k]);
    }
    state
}

#[cfg(test)]
mod tests {
    use super::encrypt;

    /// FIPS 197, appendices B and C.1.
    #[test]
    fn the_standards_examples_come_out() {
        let hex = |s: &str| -> [u8; 16] {
            std::array::from_fn(|k| u8::from_str_radix(&s[2 * k..2 * k + 2], 16).unwrap())
        };
        for (key, block, expected) in [
            (
                "2b7e151628aed2a6abf7158809cf4f3c",
                "3243f6a8885a308d313198a2e0370734",
                "3925841d02dc09fbdc118597196a0b32",
            ),
            (
                "000102030405060708090a0b0c0d0e0f",
                "00112233445566778899aabbccddeeff",
                "69c4e0d86a7b0430d8cdb78070b4c55a",
            ),
        ] {
            assert_eq!(encrypt(&hex(key), &hex(block)), hex(expected));
        }
    }
}
