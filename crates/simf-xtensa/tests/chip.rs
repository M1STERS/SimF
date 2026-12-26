//! Every data instruction against the real chip: 3000 inputs each, random and at the
//! edges, and the checksum (CRC-32) of the results that an ESP32 (revision 3.1) gave for
//! the same inputs on 2026-12-26, run as an Arduino sketch on its second core. The code is
//! the GNU assembler's.
//!
//! The registers of each: a2, a3 and a4 the inputs, a5 the result, a6 a second one. A code
//! ends with ILL.N, where the test stops it.

mod common;

use common::Machine;

/// The sketch's random numbers (xorshift32) and its checksum.
struct Inputs(u32);

impl Inputs {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// Integer `k`: an edge, a random one of a random length, a random one.
    fn integer(&mut self, k: u32) -> u32 {
        const EDGES: [u32; 17] = [
            0,
            1,
            2,
            0xffff_ffff,
            0x7fff_ffff,
            0x8000_0000,
            0x8000_0001,
            0x8000,
            0xffff_8000,
            0x7fff,
            0xffff,
            0x1_0000,
            31,
            32,
            33,
            0x5555_5555,
            0xaaaa_aaaa,
        ];
        let r = self.next();
        match k % 3 {
            0 => EDGES[r as usize % 17],
            1 => r >> (self.next() & 31),
            _ => r,
        }
    }

    /// Number `k`, its bits: an edge, one near 1, any bits.
    fn float(&mut self, k: u32) -> u32 {
        const EDGES: [u32; 27] = [
            0,
            0x8000_0000,
            0x3f80_0000,
            0xbf80_0000,
            0x7f80_0000,
            0xff80_0000,
            0x7fc0_0000,
            0xffc0_0001,
            0x7f80_0001,
            0xff81_2345,
            0x7fc1_2345,
            1,
            0x8000_0001,
            0x7f_ffff,
            0x80_0000,
            0x7f7f_ffff,
            0xff7f_ffff,
            0x4b00_0000,
            0x4eff_ffff,
            0x4f00_0000,
            0xcf00_0000,
            0x4f80_0000,
            0x3f00_0000,
            0x3fc0_0000,
            0x4020_0000,
            0x3380_0000,
            0x3400_0000,
        ];
        let r = self.next();
        match k % 3 {
            0 => EDGES[r as usize % 27],
            1 => r & 0x807f_ffff | (100 + self.next() % 56) << 23,
            _ => r,
        }
    }
}

fn crc(mut crc: u32, value: u32) -> u32 {
    crc ^= value;
    for _ in 0..32 {
        crc = crc >> 1 ^ if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
    }
    crc
}

const COUNT: u32 = 3000;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Two,
    /// As `Two`, never by 0.
    Divide,
    One,
    /// SAR from a4; the result, then SAR.
    Shift,
    /// A move if a3 is so: it may leave a5.
    Move,
    /// a5 counts the times it does not branch.
    Branch,
    /// The accumulator, kept from one to the next.
    Mac,
    Compare,
    ToInteger,
}

/// The checksum of a5 (and a6) over the inputs.
fn integers(kind: Kind, code: &str) -> u32 {
    let mut m = Machine::new(code);
    let seed = match kind {
        Kind::Two | Kind::Divide => 12345,
        Kind::One => 777,
        Kind::Shift => 99,
        Kind::Move => 5,
        Kind::Branch => 31,
        _ => 71,
    };
    let mut inputs = Inputs(seed);
    let mut sum = u32::MAX;
    for k in 0..COUNT {
        let a;
        let (mut b, mut s, mut r) = (0, 0, 0);
        match kind {
            Kind::Move => {
                r = inputs.integer(k);
                a = inputs.integer(k + 1);
                b = if k & 1 != 0 { 0 } else { inputs.integer(k) };
            }
            Kind::One => a = inputs.integer(k),
            Kind::Two | Kind::Divide => {
                a = inputs.integer(k);
                b = inputs.integer(k / 3);
                if kind == Kind::Divide && b == 0 {
                    b = 7;
                }
            }
            Kind::Branch => {
                a = inputs.integer(k);
                b = if k % 5 != 0 { inputs.integer(k + 1) } else { a };
            }
            _ => {
                a = inputs.integer(k);
                b = inputs.integer(k + 1);
                if kind == Kind::Shift {
                    s = inputs.next();
                }
            }
        }
        m.run(&[(2, a), (3, b), (4, s), (5, r)]);
        sum = crc(sum, m.cpu.a(5));
        if matches!(kind, Kind::Shift | Kind::Mac) {
            sum = crc(sum, m.cpu.a(6));
        }
    }
    sum
}

#[test]
fn integer_instructions_give_what_the_chip_gives() {
    for (kind, name, code, expected) in INTEGERS {
        let sum = integers(kind, code);
        assert_eq!(sum, expected, "{name}: {sum:#x}, the chip {expected:#x}");
    }
}

/// The checksum of a5, every flag of a6, and a6's checksum.
fn floats(m: &mut Machine, mut inputs: impl FnMut(u32) -> [u32; 3]) -> (u32, u32, u32) {
    let (mut sum, mut flags, mut flags_sum) = (u32::MAX, 0, 0);
    for k in 0..COUNT {
        let [a, b, c] = inputs(k);
        m.run(&[(2, a), (3, b), (4, c), (5, 0)]);
        sum = crc(sum, m.cpu.a(5));
        flags |= m.cpu.a(6);
        flags_sum = crc(flags_sum, m.cpu.a(6));
    }
    (sum, flags, flags_sum)
}

#[test]
fn floating_point_gives_what_the_chip_gives_in_each_rounding_mode() {
    for (name, code, expected) in FLOATS {
        for (mode, expected) in expected.into_iter().enumerate() {
            let mut m = Machine::new(code);
            m.rounding(mode as u32);
            let mut i = Inputs(4242);
            let got = floats(&mut m, |k| [i.float(k), i.float(k / 3), i.float(k / 9)]);
            assert_eq!(got, expected, "{name} in rounding mode {mode}");
        }
    }
}

#[test]
fn comparisons_and_conversions_give_what_the_chip_gives() {
    for (kind, name, code, expected) in CONVERSIONS {
        let mut m = Machine::new(code);
        let mut i = Inputs(4242);
        let got = floats(&mut m, |k| {
            let a = i.float(k);
            let b = match kind {
                Kind::Compare if k % 7 != 0 => i.float(k / 3),
                _ => a,
            };
            [a, b, 0]
        });
        assert_eq!(got, expected, "{name}");
    }
}

#[test]
fn integers_become_floats_as_on_the_chip() {
    // FLOAT.S and UFLOAT.S by 1, then by 2^-9 and 2^-15.
    let code = "72a00070e9f30002ca4050fa0002da4060fa9002ca4080faf002da4090fa90aee36df0";
    for (mode, expected) in [
        (0x2bee50a7, 0x080),
        (0xdc33b099, 0x080),
        (0xc7fc8b35, 0x080),
        (0x5396cd4b, 0x080),
    ]
    .into_iter()
    .enumerate()
    {
        let mut m = Machine::new(code);
        m.rounding(mode as u32);
        let mut inputs = Inputs(88);
        let (mut sum, mut flags) = (u32::MAX, 0);
        for k in 0..COUNT {
            m.run(&[(2, inputs.integer(k))]);
            for r in [5, 6, 8, 9] {
                sum = crc(sum, m.cpu.a(r));
            }
            flags |= m.cpu.a(10);
        }
        assert_eq!((sum, flags), expected, "rounding mode {mode}");
    }
}

const INTEGERS: [(Kind, &str, &str, u32); 79] = [
    (Kind::Two, "add", "3052806df0", 0x2f4cff97),
    (Kind::Two, "addx2", "3052906df0", 0xfd3edeee),
    (Kind::Two, "addx4", "3052a06df0", 0x811997e3),
    (Kind::Two, "addx8", "3052b06df0", 0xd4c5f94c),
    (Kind::Two, "sub", "3052c06df0", 0x8b7ac94a),
    (Kind::Two, "subx2", "3052d06df0", 0x014fa0bd),
    (Kind::Two, "subx4", "3052e06df0", 0x61f55d58),
    (Kind::Two, "subx8", "3052f06df0", 0xd961de89),
    (Kind::Two, "and", "3052106df0", 0x9477de71),
    (Kind::Two, "or", "3052206df0", 0xa4bc965d),
    (Kind::Two, "xor", "3052306df0", 0xa593254d),
    (Kind::Two, "min", "3052436df0", 0x940b51f8),
    (Kind::Two, "max", "3052536df0", 0xa4c019d4),
    (Kind::Two, "minu", "3052636df0", 0xe8521997),
    (Kind::Two, "maxu", "3052736df0", 0xd89951bb),
    (Kind::Two, "mull", "3052826df0", 0x7fa88f2d),
    (Kind::Two, "muluh", "3052a26df0", 0x6cf37293),
    (Kind::Two, "mulsh", "3052b26df0", 0x482123c1),
    (Kind::Two, "mul16u", "3052c16df0", 0x3b6ab871),
    (Kind::Two, "mul16s", "3052d16df0", 0x33e348c1),
    (Kind::Divide, "quou", "3052c26df0", 0xe4378f57),
    (Kind::Divide, "quos", "3052d26df0", 0x72d9cde6),
    (Kind::Divide, "remu", "3052e26df0", 0x89cef913),
    (Kind::Divide, "rems", "3052f26df0", 0x59c543ff),
    (Kind::One, "neg", "2050606df0", 0xf0662280),
    (Kind::One, "abs", "2051606df0", 0xa2b184bb),
    (Kind::One, "nsa", "50e2406df0", 0x82e607bc),
    (Kind::One, "nsau", "50f2406df0", 0xda2202a5),
    (Kind::One, "sext7", "0052236df0", 0x79118d61),
    (Kind::One, "sext15", "8052236df0", 0x33e71fc4),
    (Kind::One, "sext22", "f052236df0", 0x0d0016cc),
    (Kind::One, "clamps7", "0052336df0", 0xb27d2541),
    (Kind::One, "clamps15", "8052336df0", 0xd245c09c),
    (Kind::One, "clamps22", "f052336df0", 0x3d147f28),
    (Kind::One, "extui", "2055a46df0", 0x79f2259a),
    (Kind::One, "srli", "205d416df0", 0xe7013faf),
    (Kind::One, "srai", "2055316df0", 0xe1971acb),
    (Kind::One, "slli", "1052016df0", 0x64328827),
    (Kind::One, "addi", "52c2b36df0", 0xffc3b998),
    (Kind::One, "addmi", "52d2806df0", 0xaab49942),
    (Kind::Shift, "ssr srl", "0004402050916003036df0", 0xb97038dd),
    (Kind::Shift, "ssr sra", "0004402050b16003036df0", 0x879fca12),
    (Kind::Shift, "ssl sll", "0014400052a16003036df0", 0x55cad2a7),
    (Kind::Shift, "ssr src", "0004403052816003036df0", 0x0c465d71),
    (Kind::Shift, "ssl src", "0014403052816003036df0", 0x0e784dc4),
    (
        Kind::Shift,
        "ssa8l src",
        "0024403052816003036df0",
        0xd3245637,
    ),
    (
        Kind::Shift,
        "ssa8b src",
        "0034403052816003036df0",
        0xa75977a4,
    ),
    (Kind::Shift, "ssl srl", "0014402050916003036df0", 0x0a1debe4),
    (Kind::Shift, "ssl sra", "0014402050b16003036df0", 0x8b588e6b),
    (Kind::Shift, "ssr sll", "0004400052a16003036df0", 0x29dae7ed),
    (
        Kind::Shift,
        "wsr.sar sll",
        "4003130052a16003036df0",
        0x32e23b02,
    ),
    (
        Kind::Shift,
        "wsr.sar srl",
        "4003132050916003036df0",
        0x691dcb1e,
    ),
    (
        Kind::Shift,
        "wsr.sar src",
        "4003133052816003036df0",
        0x7f349869,
    ),
    (Kind::Move, "moveqz", "3052836df0", 0xaab97b2c),
    (Kind::Move, "movnez", "3052936df0", 0x4b3a03f6),
    (Kind::Move, "movltz", "3052a36df0", 0xbda76710),
    (Kind::Move, "movgez", "3052b36df0", 0x5c241fca),
    (Kind::Branch, "beq", "37120252c5016df0", 0xba555567),
    (Kind::Branch, "bne", "37920252c5016df0", 0xe368241b),
    (Kind::Branch, "blt", "37220252c5016df0", 0xa26948fd),
    (Kind::Branch, "bge", "37a20252c5016df0", 0xfb543981),
    (Kind::Branch, "bltu", "37320252c5016df0", 0xf0187e5c),
    (Kind::Branch, "bgeu", "37b20252c5016df0", 0xa9250f20),
    (Kind::Branch, "bany", "37820252c5016df0", 0x438bcbd3),
    (Kind::Branch, "bnone", "37020252c5016df0", 0x1ab6baaf),
    (Kind::Branch, "ball", "37420252c5016df0", 0x33afb514),
    (Kind::Branch, "bnall", "37c20252c5016df0", 0x6a92c468),
    (Kind::Branch, "bbc", "37520252c5016df0", 0xf03e9b11),
    (Kind::Branch, "bbs", "37d20252c5016df0", 0xa903ea6d),
    (
        Kind::Mac,
        "mul.aa.ll",
        "2020133022133021132023133402745010036011036df0",
        0xb0d324a8,
    ),
    (
        Kind::Mac,
        "mul.aa.hh",
        "2020133022133021132023133402775010036011036df0",
        0xd5791bbb,
    ),
    (
        Kind::Mac,
        "umul.aa.lh",
        "2020133022133021132023133402725010036011036df0",
        0x2d373e5b,
    ),
    (
        Kind::Mac,
        "umul.aa.hl",
        "2020133022133021132023133402715010036011036df0",
        0x86c47942,
    ),
    (
        Kind::Mac,
        "mula.aa.hl",
        "2020133022133021132023133402795010036011036df0",
        0x88751380,
    ),
    (
        Kind::Mac,
        "muls.aa.lh",
        "20201330221330211320231334027e5010036011036df0",
        0xc19822ec,
    ),
    (
        Kind::Mac,
        "mula.dd",
        "20201330221330211320231304002b5010036011036df0",
        0x8f6c27ee,
    ),
    (
        Kind::Mac,
        "muls.dd",
        "20201330221330211320231344402c5010036011036df0",
        0xf6c8f10e,
    ),
    (
        Kind::Mac,
        "mula.ad",
        "20201330221330211320231304023a5010036011036df0",
        0x2e2e93bd,
    ),
    (
        Kind::Mac,
        "muls.da",
        "20201330221330211320231334406d5010036011036df0",
        0xe5079478,
    ),
];

/// Each with its results in FCR's four rounding modes: the checksum, FSR's flags seen (bits
/// 7 to 11: inexact, underflow, overflow, division by zero, invalid) and their checksum.
type Checks = (u32, u32, u32);

const FLOATS: [(&str, &str, [Checks; 4]); 19] = [
    (
        "add.s",
        "72a00070e9f35002fa5013fa5024fa10200a4052fa906ee36df0",
        [
            (0x43610ccb, 0xa80, 0xc3d25f8b),
            (0x24b0ec6d, 0xa80, 0xc3d25f8b),
            (0x95d22bd4, 0xa80, 0xc40cf403),
            (0x44fc77fd, 0xa80, 0x9ff358a5),
        ],
    ),
    (
        "sub.s",
        "72a00070e9f35002fa5013fa5024fa10201a4052fa906ee36df0",
        [
            (0xba73e3bd, 0xa80, 0x377c3c59),
            (0x705e0c7c, 0xa80, 0x377c3c59),
            (0x92aa8b19, 0xa80, 0x1334eddb),
            (0x3a29e86d, 0xa80, 0xef40bd89),
        ],
    ),
    (
        "mul.s",
        "72a00070e9f35002fa5013fa5024fa10202a4052fa906ee36df0",
        [
            (0xa2d2c88e, 0xb80, 0x655a0f79),
            (0x666e22fc, 0xb80, 0x655a0f79),
            (0x30f903e7, 0xb80, 0x655a0f79),
            (0xca7facb0, 0xb80, 0x655a0f79),
        ],
    ),
    (
        "madd.s",
        "72a00070e9f35002fa5013fa5024fa10204a4052fa906ee36df0",
        [
            (0xff6a9d0a, 0xb80, 0xcada4d95),
            (0x8151401c, 0xb80, 0xfe6edec4),
            (0x748d7683, 0xb80, 0x41f8003b),
            (0xb60d643f, 0xb80, 0x86d1d7f6),
        ],
    ),
    (
        "msub.s",
        "72a00070e9f35002fa5013fa5024fa10205a4052fa906ee36df0",
        [
            (0x68fa9c69, 0xb80, 0xf7bbf76c),
            (0xa3a4ed90, 0xb80, 0xf7bbf76c),
            (0xb26ab82f, 0xb80, 0x14729139),
            (0xdee1102b, 0xb80, 0xfbec755a),
        ],
    ),
    (
        "mov.s",
        "72a00070e9f35002fa5013fa5024fa0020fa4052fa906ee36df0",
        [
            (0xd701e2cd, 0x000, 0x00000000),
            (0xd701e2cd, 0x000, 0x00000000),
            (0xd701e2cd, 0x000, 0x00000000),
            (0xd701e2cd, 0x000, 0x00000000),
        ],
    ),
    (
        "abs.s",
        "72a00070e9f35002fa5013fa5024fa1020fa4052fa906ee36df0",
        [
            (0xd4770ef2, 0x000, 0x00000000),
            (0xd4770ef2, 0x000, 0x00000000),
            (0xd4770ef2, 0x000, 0x00000000),
            (0xd4770ef2, 0x000, 0x00000000),
        ],
    ),
    (
        "neg.s",
        "72a00070e9f35002fa5013fa5024fa6020fa4052fa906ee36df0",
        [
            (0x49fec8ca, 0x000, 0x00000000),
            (0x49fec8ca, 0x000, 0x00000000),
            (0x49fec8ca, 0x000, 0x00000000),
            (0x49fec8ca, 0x000, 0x00000000),
        ],
    ),
    (
        "recip0.s",
        "72a00070e9f35002fa5013fa5024fa8020fa4052fa906ee36df0",
        [
            (0x615fe192, 0xc00, 0xd527911b),
            (0x615fe192, 0xc00, 0xd527911b),
            (0x615fe192, 0xc00, 0xd527911b),
            (0x615fe192, 0xc00, 0xd527911b),
        ],
    ),
    (
        "rsqrt0.s",
        "72a00070e9f35002fa5013fa5024faa020fa4052fa906ee36df0",
        [
            (0x28791482, 0xc00, 0x35b8d379),
            (0x28791482, 0xc00, 0x35b8d379),
            (0x28791482, 0xc00, 0x35b8d379),
            (0x28791482, 0xc00, 0x35b8d379),
        ],
    ),
    (
        "sqrt0.s",
        "72a00070e9f35002fa5013fa5024fa9020fa4052fa906ee36df0",
        [
            (0x0b77c732, 0x000, 0x00000000),
            (0x0b77c732, 0x000, 0x00000000),
            (0x0b77c732, 0x000, 0x00000000),
            (0x0b77c732, 0x000, 0x00000000),
        ],
    ),
    (
        "div0.s",
        "72a00070e9f35002fa5013fa5024fa7020fa4052fa906ee36df0",
        [
            (0xf0d14fef, 0x000, 0x00000000),
            (0xf0d14fef, 0x000, 0x00000000),
            (0xf0d14fef, 0x000, 0x00000000),
            (0xf0d14fef, 0x000, 0x00000000),
        ],
    ),
    (
        "nexp01.s",
        "72a00070e9f35002fa5013fa5024fab020fa4052fa906ee36df0",
        [
            (0x971d08ad, 0x000, 0x00000000),
            (0x971d08ad, 0x000, 0x00000000),
            (0x971d08ad, 0x000, 0x00000000),
            (0x971d08ad, 0x000, 0x00000000),
        ],
    ),
    (
        "mksadj.s",
        "72a00070e9f35002fa5013fa5024fac020fa4052fa906ee36df0",
        [
            (0x13c30662, 0x800, 0x45862838),
            (0x13c30662, 0x800, 0x45862838),
            (0x13c30662, 0x800, 0x45862838),
            (0x13c30662, 0x800, 0x45862838),
        ],
    ),
    (
        "mkdadj.s",
        "72a00070e9f35002fa5013fa5024fad020fa4052fa906ee36df0",
        [
            (0x3ca8fe72, 0xc00, 0xf80029db),
            (0x3ca8fe72, 0xc00, 0xf80029db),
            (0x3ca8fe72, 0xc00, 0xf80029db),
            (0x3ca8fe72, 0xc00, 0xf80029db),
        ],
    ),
    (
        "addexp.s",
        "72a00070e9f35002fa5013fa5024fae020fa4052fa906ee36df0",
        [
            (0x1eec21de, 0x000, 0x00000000),
            (0x1eec21de, 0x000, 0x00000000),
            (0x1eec21de, 0x000, 0x00000000),
            (0x1eec21de, 0x000, 0x00000000),
        ],
    ),
    (
        "addexpm.s",
        "72a00070e9f35002fa5013fa5024faf020fa4052fa906ee36df0",
        [
            (0xa55ae961, 0x000, 0x00000000),
            (0xa55ae961, 0x000, 0x00000000),
            (0xa55ae961, 0x000, 0x00000000),
            (0xa55ae961, 0x000, 0x00000000),
        ],
    ),
    (
        "maddn.s",
        "72a00070e9f35002fa5013fa5024fa10206a4052fa906ee36df0",
        [
            (0xff6a9d0a, 0x000, 0x00000000),
            (0xff6a9d0a, 0x000, 0x00000000),
            (0xff6a9d0a, 0x000, 0x00000000),
            (0xff6a9d0a, 0x000, 0x00000000),
        ],
    ),
    (
        "divn.s",
        "72a00070e9f35002fa5013fa5024fa10207a4052fa906ee36df0",
        [
            (0xe368845e, 0x380, 0x51a38a57),
            (0x4d823b2f, 0x380, 0x41abc7ed),
            (0x867b5f58, 0x380, 0x51a38a57),
            (0x706512e2, 0x380, 0x41abc7ed),
        ],
    ),
];

const CONVERSIONS: [(Kind, &str, &str, Checks); 16] = [
    (
        Kind::Compare,
        "un.s",
        "72a00070e9f35002fa5013fa10001b76000252c501906ee36df0",
        (0xe685c125, 0x800, 0x6309031d),
    ),
    (
        Kind::Compare,
        "oeq.s",
        "72a00070e9f35002fa5013fa10002b76000252c501906ee36df0",
        (0xa97512ee, 0x800, 0x6309031d),
    ),
    (
        Kind::Compare,
        "ueq.s",
        "72a00070e9f35002fa5013fa10003b76000252c501906ee36df0",
        (0xdaa8beaa, 0x800, 0x6309031d),
    ),
    (
        Kind::Compare,
        "olt.s",
        "72a00070e9f35002fa5013fa10004b76000252c501906ee36df0",
        (0x6267d1b1, 0x800, 0x0dd63c38),
    ),
    (
        Kind::Compare,
        "ult.s",
        "72a00070e9f35002fa5013fa10005b76000252c501906ee36df0",
        (0x11ba7df5, 0x800, 0x6309031d),
    ),
    (
        Kind::Compare,
        "ole.s",
        "72a00070e9f35002fa5013fa10006b76000252c501906ee36df0",
        (0x5e4aae3e, 0x800, 0x0dd63c38),
    ),
    (
        Kind::Compare,
        "ule.s",
        "72a00070e9f35002fa5013fa10007b76000252c501906ee36df0",
        (0x2d97027a, 0x800, 0x6309031d),
    ),
    (
        Kind::ToInteger,
        "trunc0",
        "72a00070e9f35002fa00509a906ee36df0",
        (0x38c0dbab, 0x880, 0x815ded28),
    ),
    (
        Kind::ToInteger,
        "trunc7",
        "72a00070e9f35002fa70509a906ee36df0",
        (0x6b443f8d, 0x880, 0x131cbce6),
    ),
    (
        Kind::ToInteger,
        "utrunc0",
        "72a00070e9f35002fa0050ea906ee36df0",
        (0xddc1fd57, 0x880, 0xeacfab15),
    ),
    (
        Kind::ToInteger,
        "utrunc15",
        "72a00070e9f35002faf050ea906ee36df0",
        (0x73ca1f56, 0x880, 0x97314999),
    ),
    (
        Kind::ToInteger,
        "round0",
        "72a00070e9f35002fa00508a906ee36df0",
        (0x4adf55b9, 0x880, 0x815ded28),
    ),
    (
        Kind::ToInteger,
        "round3",
        "72a00070e9f35002fa30508a906ee36df0",
        (0xb76df8d5, 0x880, 0x8e752649),
    ),
    (
        Kind::ToInteger,
        "floor0",
        "72a00070e9f35002fa0050aa906ee36df0",
        (0x3fbf56e7, 0x880, 0x815ded28),
    ),
    (
        Kind::ToInteger,
        "ceil0",
        "72a00070e9f35002fa0050ba906ee36df0",
        (0x229c2851, 0x880, 0x815ded28),
    ),
    (
        Kind::ToInteger,
        "ceil5",
        "72a00070e9f35002fa5050ba906ee36df0",
        (0x141d3316, 0x880, 0x65d1f6bd),
    ),
];
