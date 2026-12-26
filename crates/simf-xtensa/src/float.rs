//! The Floating-Point Coprocessor's arithmetic: single precision, the four rounding modes
//! and the status flags.
//!
//! The ISA leaves a few things free: the tables of the first approximations, the way the
//! divide and square root sequences (ISA §4.3.11.5) hand the exponent's adjustment to
//! DIVN.S, and which NaN comes out of an operation with several. Those are what an ESP32
//! (revision 3.1) answers, printed by a sketch on the real chip on 2026-12-26.

const EXP: u32 = 0xff << 23;
const SIGN: u32 = 1 << 31;
const MANTISSA: u32 = 0x7f_ffff;
const QUIET: u32 = 1 << 22;
/// The NaN of an invalid operation.
const DEFAULT_NAN: u32 = 0x7fc0_0000;

/// The status flags, where FSR has them (ISA Table 48).
pub(crate) const INEXACT: u32 = 1 << 7;
pub(crate) const UNDERFLOW: u32 = 1 << 8;
pub(crate) const OVERFLOW: u32 = 1 << 9;
pub(crate) const DIVIDE_BY_ZERO: u32 = 1 << 10;
pub(crate) const INVALID: u32 = 1 << 11;

/// FCR's rounding modes (ISA Table 47).
const NEAREST: u32 = 0;
const TO_ZERO: u32 = 1;
const UP: u32 = 2;
const DOWN: u32 = 3;

/// A result's bits and the flags it raises.
pub(crate) type Flagged = (u32, u32);

fn is_nan(x: u32) -> bool {
    x & !SIGN > EXP
}

fn is_signaling(x: u32) -> bool {
    is_nan(x) && x & QUIET == 0
}

fn is_infinite(x: u32) -> bool {
    x & !SIGN == EXP
}

fn is_zero(x: u32) -> bool {
    x & !SIGN == 0
}

fn wide(x: u32) -> f64 {
    f64::from(f32::from_bits(x))
}

/// `p + c` rounded to odd: a second rounding to fewer bits then gives the exact sum's.
/// (`p` and `c` are exact; two bits more than the target's are enough, and there are 29.)
fn to_odd(p: f64, c: f64) -> f64 {
    let sum = p + c;
    // The rounding error of the sum (Knuth's two-sum: exact for any order).
    let q = sum - p;
    let error = (p - (sum - q)) + (c - q);
    if error == 0.0 || sum.to_bits() & 1 != 0 {
        return sum;
    }
    // The last bit is even and something was lost: the neighbour on the error's side.
    let up = (error > 0.0) == (sum > 0.0);
    let bits = sum.to_bits();
    f64::from_bits(if up { bits + 1 } else { bits - 1 })
}

/// 2^e as an f64 (`e` from −1022 to 1023).
fn power(e: i32) -> f64 {
    f64::from_bits(((e + 1023) as u64) << 52)
}

/// Whether a magnitude `kept` whose lost part is `lost` of `one` is rounded away from zero.
fn rounds_up(mode: u32, negative: bool, kept: u64, lost: u64, one: u64) -> bool {
    match mode {
        NEAREST => lost > one / 2 || lost == one / 2 && kept & 1 != 0,
        TO_ZERO => false,
        UP => lost != 0 && !negative,
        _ => lost != 0 && negative,
    }
}

/// `v`, a finite number that is exact or rounded to odd, in single precision. (`v` is zero or a
/// normal f64.)
fn single(v: f64, mode: u32) -> Flagged {
    let bits = v.to_bits();
    let negative = bits >> 63 != 0;
    let sign = u32::from(negative) << 31;
    if v == 0.0 {
        return (sign, 0);
    }
    let mut e = (bits >> 52 & 0x7ff) as i32 - 1023;
    let significand = 1 << 52 | bits & ((1 << 52) - 1);
    let round = |drop: u32| {
        // More than all of it: something under a quarter of the last place.
        let (kept, lost, one) = if drop > 54 {
            (0, 1, 1 << 54)
        } else {
            (
                significand >> drop,
                significand & ((1 << drop) - 1),
                1u64 << drop,
            )
        };
        (
            kept + u64::from(rounds_up(mode, negative, kept, lost, one)),
            lost != 0,
        )
    };
    let (mut kept, inexact) = round(29);
    if kept == 1 << 24 {
        kept >>= 1;
        e += 1;
    }
    // Here `e` is the exponent after rounding: what decides overflow and "tiny" (ISA Table 48).
    if e > 127 {
        let largest = mode == TO_ZERO || mode == UP && negative || mode == DOWN && !negative;
        return (
            sign | if largest { EXP - 1 } else { EXP },
            OVERFLOW | INEXACT,
        );
    }
    if e >= -126 {
        // A number under 2^-126 that rounds up to it with an unlimited exponent is stored the
        // same way by the denormal's rounding below.
        let field = (e + 127) as u32;
        return (
            sign | field << 23 | kept as u32 & MANTISSA,
            if inexact { INEXACT } else { 0 },
        );
    }
    let first = (bits >> 52 & 0x7ff) as i32 - 1023;
    let (kept, inexact) = round((29 - 126 - first) as u32);
    (
        sign | kept as u32,
        if inexact { INEXACT | UNDERFLOW } else { 0 },
    )
}

/// The first NaN of `operands`, made quiet, if there is one, and the flag of a signaling one.
fn nan_of(operands: &[u32]) -> Option<Flagged> {
    let nan = operands.iter().find(|x| is_nan(**x))?;
    let signaling = operands.iter().any(|x| is_signaling(*x));
    Some((nan | QUIET, if signaling { INVALID } else { 0 }))
}

/// The sign of an exact zero that is the sum of two numbers.
fn zero(p: f64, c: f64, mode: u32) -> u32 {
    if p == 0.0 && c == 0.0 && p.is_sign_negative() == c.is_sign_negative() {
        u32::from(p.is_sign_negative()) << 31
    } else {
        u32::from(mode == DOWN) << 31
    }
}

fn sum(p: f64, c: f64, mode: u32) -> Flagged {
    if !p.is_finite() || !c.is_finite() {
        let v = p + c;
        return if v.is_nan() {
            (DEFAULT_NAN, INVALID)
        } else {
            ((v as f32).to_bits(), 0)
        };
    }
    let v = to_odd(p, c);
    if v == 0.0 {
        (zero(p, c, mode), 0)
    } else {
        single(v, mode)
    }
}

/// ADD.S.
pub(crate) fn add(s: u32, t: u32, mode: u32) -> Flagged {
    nan_of(&[t, s]).unwrap_or_else(|| sum(wide(s), wide(t), mode))
}

/// SUB.S.
pub(crate) fn sub(s: u32, t: u32, mode: u32) -> Flagged {
    nan_of(&[t, s]).unwrap_or_else(|| sum(wide(s), -wide(t), mode))
}

/// Whether a product has no value: zero times infinity.
fn undefined(s: u32, t: u32) -> bool {
    is_zero(s) && is_infinite(t) || is_infinite(s) && is_zero(t)
}

/// MUL.S.
pub(crate) fn mul(s: u32, t: u32, mode: u32) -> Flagged {
    if let Some(nan) = nan_of(&[t, s]) {
        nan
    } else if undefined(s, t) {
        (DEFAULT_NAN, INVALID)
    } else {
        let v = wide(s) * wide(t);
        if v.is_finite() {
            single(v, mode)
        } else {
            ((v as f32).to_bits(), 0)
        }
    }
}

/// MADD.S (and MSUB.S with `negate`): `r ± s · t` with one rounding.
pub(crate) fn madd(r: u32, s: u32, t: u32, negate: bool, mode: u32) -> Flagged {
    let undefined = undefined(s, t);
    if let Some((nan, flags)) = nan_of(&[r, t, s]) {
        (nan, flags | if undefined { INVALID } else { 0 })
    } else if undefined {
        (DEFAULT_NAN, INVALID)
    } else {
        let v = wide(s) * wide(t);
        sum(if negate { -v } else { v }, wide(r), mode)
    }
}

/// An operation rounded to nearest whose result the computer's own arithmetic gives with every
/// flag it could raise already in `fsr`: a normal number well inside the range.
pub(crate) fn plain(v: f32, fsr: u32) -> bool {
    let e = v.to_bits() >> 23 & 0xff;
    fsr & INEXACT != 0 && e > 1 && e < 0xff
}

/// `x` = ±m · 4^n with 1 ≤ m < 4: m's bits, without the sign, and n. The special values are
/// what DIV0.S makes of them: the exponent of 1, and a zero is 1.
fn narrow(x: u32) -> (u32, i32) {
    let magnitude = x & !SIGN;
    let e = (magnitude >> 23) as i32;
    if e == 0xff {
        return (127 << 23 | magnitude & MANTISSA, 0);
    }
    if magnitude == 0 {
        return (127 << 23, 0);
    }
    let (e, mantissa) = if e == 0 {
        // Bit 23 is where a normal number's leading one is.
        let shift = magnitude.leading_zeros() as i32 - 8;
        (1 - shift, magnitude << shift & MANTISSA)
    } else {
        (e, magnitude & MANTISSA)
    };
    let n = (e - 127).div_euclid(2);
    (((e - 2 * n) as u32) << 23 | mantissa, n)
}

/// NEXP01.S: narrowed, and its sign inverted. A NaN stays one.
pub(crate) fn nexp01(x: u32) -> u32 {
    if is_nan(x) {
        x ^ SIGN
    } else {
        narrow(x).0 | !x & SIGN
    }
}

/// The mantissas of the reciprocals of 1 to 2 by the argument's seven highest mantissa bits.
#[rustfmt::skip]
const RECIPROCAL: [u8; 128] = [
    0x7f, 0x7d, 0x7b, 0x79, 0x77, 0x75, 0x74, 0x72, 0x70, 0x6e, 0x6d, 0x6b, 0x69, 0x68, 0x66, 0x64,
    0x63, 0x61, 0x60, 0x5e, 0x5d, 0x5b, 0x5a, 0x58, 0x57, 0x55, 0x54, 0x53, 0x51, 0x50, 0x4f, 0x4d,
    0x4c, 0x4b, 0x4a, 0x48, 0x47, 0x46, 0x45, 0x44, 0x42, 0x41, 0x40, 0x3f, 0x3e, 0x3d, 0x3c, 0x3b,
    0x3a, 0x39, 0x38, 0x37, 0x36, 0x35, 0x34, 0x33, 0x32, 0x31, 0x30, 0x2f, 0x2e, 0x2d, 0x2c, 0x2b,
    0x2a, 0x29, 0x28, 0x28, 0x27, 0x26, 0x25, 0x24, 0x23, 0x23, 0x22, 0x21, 0x20, 0x1f, 0x1f, 0x1e,
    0x1d, 0x1c, 0x1c, 0x1b, 0x1a, 0x19, 0x19, 0x18, 0x17, 0x17, 0x16, 0x15, 0x15, 0x14, 0x13, 0x13,
    0x12, 0x11, 0x11, 0x10, 0x0f, 0x0f, 0x0e, 0x0e, 0x0d, 0x0c, 0x0c, 0x0b, 0x0b, 0x0a, 0x09, 0x09,
    0x08, 0x08, 0x07, 0x07, 0x06, 0x05, 0x05, 0x04, 0x04, 0x03, 0x03, 0x02, 0x02, 0x01, 0x01, 0x01,
];

/// The mantissas of the reciprocal square roots of 1 to 2, then of 2 to 4, by the argument's
/// six highest mantissa bits.
#[rustfmt::skip]
const RECIPROCAL_ROOT: [u8; 128] = [
    0x7f, 0x7d, 0x7b, 0x79, 0x77, 0x76, 0x74, 0x72, 0x71, 0x6f, 0x6d, 0x6c, 0x6a, 0x69, 0x67, 0x66,
    0x64, 0x63, 0x61, 0x60, 0x5f, 0x5d, 0x5c, 0x5b, 0x5a, 0x58, 0x57, 0x56, 0x55, 0x54, 0x53, 0x52,
    0x50, 0x4f, 0x4e, 0x4d, 0x4c, 0x4b, 0x4a, 0x49, 0x48, 0x47, 0x46, 0x46, 0x45, 0x44, 0x43, 0x42,
    0x41, 0x40, 0x3f, 0x3f, 0x3e, 0x3d, 0x3c, 0x3b, 0x3b, 0x3a, 0x39, 0x38, 0x38, 0x37, 0x36, 0x35,
    0x34, 0x33, 0x32, 0x30, 0x2f, 0x2e, 0x2c, 0x2b, 0x2a, 0x29, 0x28, 0x27, 0x26, 0x25, 0x23, 0x22,
    0x21, 0x20, 0x1f, 0x1e, 0x1e, 0x1d, 0x1c, 0x1b, 0x1a, 0x19, 0x18, 0x17, 0x17, 0x16, 0x15, 0x14,
    0x13, 0x13, 0x12, 0x11, 0x10, 0x10, 0x0f, 0x0e, 0x0e, 0x0d, 0x0c, 0x0c, 0x0b, 0x0a, 0x0a, 0x09,
    0x09, 0x08, 0x07, 0x07, 0x06, 0x06, 0x05, 0x04, 0x04, 0x03, 0x03, 0x02, 0x02, 0x01, 0x01, 0x00,
];

fn reciprocal(x: u32) -> u32 {
    u32::from(RECIPROCAL[(x >> 16 & 127) as usize]) << 16
}

/// `narrowed` has the exponent of 1 or of 2.
fn reciprocal_root(narrowed: u32) -> u32 {
    let second = narrowed >> 23 & 1 == 0;
    let index = u32::from(second) << 6 | narrowed >> 17 & 63;
    u32::from(RECIPROCAL_ROOT[index as usize]) << 16
}

/// DIV0.S: the approximate reciprocal of the narrowed divisor, with its sign.
pub(crate) fn div0(x: u32) -> u32 {
    let (m, _) = narrow(x);
    x & SIGN | (253 - (m >> 23)) << 23 | reciprocal(m)
}

/// SQRT0.S: the approximate reciprocal square root of the narrowed argument, with its sign.
pub(crate) fn sqrt0(x: u32) -> u32 {
    // A zero is taken as 2 here.
    let m = if is_zero(x) { 128 << 23 } else { narrow(x).0 };
    x & SIGN | 126 << 23 | reciprocal_root(m)
}

/// RECIP0.S.
pub(crate) fn recip0(x: u32) -> Flagged {
    let sign = x & SIGN;
    if is_nan(x) {
        let flags = if is_signaling(x) { INVALID } else { 0 };
        return (sign | EXP | QUIET | reciprocal(x) >> 1, flags);
    }
    if is_infinite(x) {
        return (sign, 0);
    }
    if is_zero(x) {
        return (sign | EXP, DIVIDE_BY_ZERO);
    }
    let (m, n) = narrow(x);
    let field = 253 - (m >> 23) as i32 - 2 * n;
    let bits = match field {
        255.. => EXP,
        1.. => (field as u32) << 23 | reciprocal(m),
        // The two largest binades: the result is a denormal.
        _ => (1 << 23 | reciprocal(m)) >> (1 - field),
    };
    (sign | bits, 0)
}

/// RSQRT0.S.
pub(crate) fn rsqrt0(x: u32) -> Flagged {
    let sign = x & SIGN;
    if is_zero(x) {
        return (sign | EXP, DIVIDE_BY_ZERO);
    }
    let (m, n) = narrow(x);
    if is_nan(x) || sign != 0 {
        let flags = if is_nan(x) && !is_signaling(x) {
            0
        } else {
            INVALID
        };
        return (sign | EXP | QUIET | reciprocal_root(m), flags);
    }
    if is_infinite(x) {
        return (0, 0);
    }
    (((126 - n) as u32) << 23 | reciprocal_root(m), 0)
}

/// What the end of a sequence multiplies the narrow result by (a power of two), or the codes of
/// the results that replace it. It travels as two numbers of 5 bits, added (times 8) to the
/// exponents of DIVN.S's third operand (the low half) and first (the high half), whose own
/// exponents are known to within 8.
const SPECIAL: i32 = 12 << 5;
const SPECIAL_ZERO: i32 = SPECIAL;
const SPECIAL_INFINITY: i32 = SPECIAL + 2;
const SPECIAL_NAN: i32 = SPECIAL + 4;

/// As MKDADJ.S and MKSADJ.S leave it: for ADDEXP.S in the exponent, for ADDEXPM.S in the
/// bits 21 to 14 of the mantissa.
fn packed(adjustment: i32) -> u32 {
    let half = |five: i32| (127 + 8 * (five & 31)) as u32 & 0xff;
    half(adjustment) << 23 | half(adjustment >> 5) << 14
}

/// MKDADJ.S: the adjustment for `dividend` / `divisor`.
pub(crate) fn mkdadj(divisor: u32, dividend: u32) -> Flagged {
    let negative = ((divisor ^ dividend) >> 31) as i32;
    let both = |f: fn(u32) -> bool| f(divisor) && f(dividend);
    if is_nan(divisor) || is_nan(dividend) {
        let signaling = is_signaling(divisor) || is_signaling(dividend);
        (
            packed(SPECIAL_NAN + negative),
            if signaling { INVALID } else { 0 },
        )
    } else if both(is_infinite) || both(is_zero) {
        (packed(SPECIAL_NAN + negative), INVALID)
    } else if is_infinite(dividend) {
        (packed(SPECIAL_INFINITY + negative), 0)
    } else if is_zero(divisor) {
        (packed(SPECIAL_INFINITY + negative), DIVIDE_BY_ZERO)
    } else if is_zero(dividend) || is_infinite(divisor) {
        (packed(SPECIAL_ZERO + negative), 0)
    } else {
        (packed(2 * (narrow(dividend).1 - narrow(divisor).1)), 0)
    }
}

/// MKSADJ.S: the adjustment for the square root of `x`.
pub(crate) fn mksadj(x: u32) -> Flagged {
    if is_zero(x) {
        (packed(SPECIAL_ZERO + (x >> 31) as i32), 0)
    } else if is_nan(x) && !is_signaling(x) {
        (packed(SPECIAL_NAN), 0)
    } else if is_nan(x) || x & SIGN != 0 {
        (packed(SPECIAL_NAN), INVALID)
    } else if is_infinite(x) {
        (packed(SPECIAL_INFINITY), 0)
    } else {
        (packed(narrow(x).1), 0)
    }
}

fn add_exponent(to: u32, sign_and_exponent: u32) -> u32 {
    let exponent = (to >> 23 & 0xff)
        .wrapping_add(sign_and_exponent & 0xff)
        .wrapping_sub(127);
    let sign = to >> 31 ^ sign_and_exponent >> 8 & 1;
    sign << 31 | (exponent & 0xff) << 23 | to & MANTISSA
}

/// ADDEXP.S.
pub(crate) fn addexp(to: u32, from: u32) -> u32 {
    add_exponent(to, from >> 23)
}

/// ADDEXPM.S.
pub(crate) fn addexpm(to: u32, from: u32) -> u32 {
    add_exponent(to, from >> 14 & 0x1ff)
}

/// A number whose exponent carries five bits of an adjustment: the number, and the bits.
/// Its own exponent is from −3 to 4.
fn unpack(x: u32) -> (f64, i32) {
    let e = (x >> 23 & 0xff).wrapping_sub(124) & 0xff;
    (wide(x & !EXP | ((e & 7) + 124) << 23), (e >> 3) as i32)
}

/// DIVN.S: `r + s · t`, adjusted, with one rounding.
pub(crate) fn divn(r: u32, s: u32, t: u32, mode: u32) -> Flagged {
    let (r, high) = unpack(r);
    let (t, low) = unpack(t);
    let adjustment = high << 5 | low;
    // An infinity in `s` is read as the number its bits would be: 2^128.
    let p = t * if is_infinite(s) {
        power(128).copysign(f64::from(f32::from_bits(s)))
    } else if is_nan(s) {
        power(128)
    } else {
        wide(s)
    };
    let v = to_odd(p, r);
    // The result's exponent field is counted in ten bits with a sign, and wraps.
    let own = (v.to_bits() >> 52 & 0x7ff) as i32 - 1023;
    let field = (own + 127 + adjustment + 512).rem_euclid(1024) - 512;
    if is_nan(s) {
        let special = (SPECIAL..SPECIAL + 8).contains(&adjustment);
        let low = field <= 0 && !special;
        return (s | QUIET, if low { UNDERFLOW | INEXACT } else { 0 });
    }
    if (SPECIAL..SPECIAL + 8).contains(&adjustment) {
        let bits = [0, SIGN, EXP, SIGN | EXP, DEFAULT_NAN, DEFAULT_NAN, 0, SIGN];
        return (bits[(adjustment - SPECIAL) as usize], 0);
    }
    if v == 0.0 {
        (zero(p, r, mode), 0)
    } else {
        single(v * power(field - 127 - own), mode)
    }
}

/// How ROUND.S, FLOOR.S, CEIL.S and TRUNC.S round.
pub(crate) type Rounding = fn(f64) -> f64;

/// ROUND.S, FLOOR.S, CEIL.S, TRUNC.S: `x · 2^scale` to a signed integer, after `round`,
/// saturated; a NaN is the largest.
pub(crate) fn to_signed(x: u32, scale: u32, round: Rounding) -> Flagged {
    let exact = wide(x) * f64::from(1u32 << scale);
    let v = round(exact);
    let fits = v >= f64::from(i32::MIN) && v <= f64::from(i32::MAX);
    let bits = if v.is_nan() {
        0x7fff_ffff
    } else {
        v as i32 as u32
    };
    (bits, conversion_flags(fits, v == exact))
}

fn conversion_flags(fits: bool, exact: bool) -> u32 {
    match (fits, exact) {
        (false, _) => INVALID,
        (_, false) => INEXACT,
        _ => 0,
    }
}

/// UTRUNC.S. (A NaN and too large values give 0xffff_ffff; a negative one its signed
/// conversion's bits, as the ISA's operation says.)
pub(crate) fn to_unsigned(x: u32, scale: u32) -> Flagged {
    let exact = wide(x) * f64::from(1u32 << scale);
    let v = exact.trunc();
    let fits = v >= 0.0 && v <= f64::from(u32::MAX);
    let bits = if v.is_nan() {
        0xffff_ffff
    } else if v < 0.0 {
        v as i32 as u32
    } else {
        v as u32
    };
    (bits, conversion_flags(fits, v == exact))
}

/// FLOAT.S and UFLOAT.S: an integer divided by `2^scale`.
pub(crate) fn from_integer(value: f64, scale: u32, mode: u32) -> Flagged {
    single(value / f64::from(1u32 << scale), mode)
}

/// Whether a comparison raises the flag: the ordered ones (OLT.S and OLE.S) for any NaN, the
/// others for a signaling one.
pub(crate) fn comparison_flags(s: u32, t: u32, any_nan: bool) -> u32 {
    let raises = |x| if any_nan { is_nan(x) } else { is_signaling(x) };
    if raises(s) || raises(t) { INVALID } else { 0 }
}
