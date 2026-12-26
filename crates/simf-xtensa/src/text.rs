//! Instructions in the assembler's words, for messages and to check the decoder.

use std::fmt;

use crate::decode::{Insn, Op};

/// The special registers of the LX6 by number (ISA summary §7.4; the ones the ESP32 has).
pub(crate) fn special_register(number: u8) -> Option<&'static str> {
    const NAMES: [(u8, &str); 63] = [
        (0, "lbeg"),
        (1, "lend"),
        (2, "lcount"),
        (3, "sar"),
        (4, "br"),
        (12, "scompare1"),
        (16, "acclo"),
        (17, "acchi"),
        (32, "m0"),
        (33, "m1"),
        (34, "m2"),
        (35, "m3"),
        (72, "windowbase"),
        (73, "windowstart"),
        (89, "mmid"),
        (96, "ibreakenable"),
        (97, "memctl"),
        (99, "atomctl"),
        (104, "ddr"),
        (128, "ibreaka0"),
        (129, "ibreaka1"),
        (144, "dbreaka0"),
        (145, "dbreaka1"),
        (160, "dbreakc0"),
        (161, "dbreakc1"),
        (176, "configid0"),
        (177, "epc1"),
        (178, "epc2"),
        (179, "epc3"),
        (180, "epc4"),
        (181, "epc5"),
        (182, "epc6"),
        (183, "epc7"),
        (192, "depc"),
        (194, "eps2"),
        (195, "eps3"),
        (196, "eps4"),
        (197, "eps5"),
        (198, "eps6"),
        (199, "eps7"),
        (208, "configid1"),
        (209, "excsave1"),
        (210, "excsave2"),
        (211, "excsave3"),
        (212, "excsave4"),
        (213, "excsave5"),
        (214, "excsave6"),
        (215, "excsave7"),
        (224, "cpenable"),
        (226, "interrupt"),
        (227, "intclear"),
        (228, "intenable"),
        (230, "ps"),
        (231, "vecbase"),
        (232, "exccause"),
        (233, "debugcause"),
        (234, "ccount"),
        (235, "prid"),
        (236, "icount"),
        (237, "icountlevel"),
        (238, "excvaddr"),
        (240, "ccompare0"),
        (241, "ccompare1"),
    ];
    let at = NAMES.binary_search_by_key(&number, |n| n.0);
    match number {
        242 => Some("ccompare2"),
        244 => Some("misc0"),
        245 => Some("misc1"),
        246 => Some("misc2"),
        247 => Some("misc3"),
        _ => at.ok().map(|k| NAMES[k].1),
    }
}

/// The user registers.
pub(crate) fn user_register(number: u8) -> Option<&'static str> {
    Some(match number {
        231 => "threadptr",
        232 => "fcr",
        233 => "fsr",
        234 => "f64r_lo",
        235 => "f64r_hi",
        236 => "f64s",
        _ => return None,
    })
}

struct Text(Insn, u32);

pub(crate) fn of(insn: &Insn, pc: u32) -> impl fmt::Display {
    Text(*insn, pc)
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Op::*;
        let Insn {
            op,
            r,
            s,
            t,
            len,
            imm,
            ..
        } = self.0;
        let target = self.0.target(self.1);
        let name = format!("{op:?}").to_lowercase();
        let n = if len == 2 { ".n" } else { "" };
        let float = name
            .strip_suffix('s')
            .map(|n| format!("{n}.s"))
            .unwrap_or_default();
        match op {
            Ret | Retw | Nop | Ill => write!(f, "{name}{n}"),
            L8ui | L16ui | L16si | L32i | S8i | S16i | S32i | L32ai | S32ri | S32c1i | L32e
            | S32e | S32nb => write!(f, "{name}{n} a{t}, a{s}, {imm}"),
            Addi | Addmi => write!(f, "{name}{n} a{t}, a{s}, {imm}"),
            L32r => write!(f, "l32r a{t}, {target:x}"),
            Call0 | Call4 | Call8 | Call12 | J => write!(f, "{name} {target:x}"),
            Callx0 | Callx4 | Callx8 | Callx12 | Jx | Ssr | Ssl | Ssa8l | Ssa8b => {
                write!(f, "{name} a{s}")
            }
            Entry => write!(f, "entry a{s}, {imm}"),
            Beqz | Bnez | Bltz | Bgez | Loop | Loopnez | Loopgtz => {
                write!(f, "{name}{n} a{s}, {target:x}")
            }
            Beqi | Bnei | Blti | Bgei | Bltui | Bgeui => {
                write!(f, "{name} a{s}, {}, {target:x}", self.0.compared())
            }
            Bnone | Beq | Blt | Bltu | Ball | Bbc | Bany | Bne | Bge | Bgeu | Bnall | Bbs => {
                write!(f, "{name} a{s}, a{t}, {target:x}")
            }
            Bbci | Bbsi => write!(f, "{name} a{s}, {t}, {target:x}"),
            Bf | Bt => write!(f, "{name} b{s}, {target:x}"),
            Movi => write!(f, "movi{n} a{t}, {imm}"),
            Mov => write!(f, "mov.n a{t}, a{s}"),
            Movsp | Nsa | Nsau | Rer | Wer => write!(f, "{name} a{t}, a{s}"),
            Add => write!(f, "add{n} a{r}, a{s}, a{t}"),
            Addx2 | Addx4 | Addx8 | Sub | Subx2 | Subx4 | Subx8 | Moveqz | Movnez | Movltz
            | Movgez | And | Or | Xor | Min | Max | Minu | Maxu | Src | Mull | Mul16u | Mul16s
            | Muluh | Mulsh | Quou | Quos | Remu | Rems => write!(f, "{name} a{r}, a{s}, a{t}"),
            Neg | Abs | Srl | Sra => write!(f, "{name} a{r}, a{t}"),
            Sll => write!(f, "sll a{r}, a{s}"),
            Movf | Movt => write!(f, "{name} a{r}, a{s}, b{t}"),
            Extui => write!(f, "extui a{r}, a{t}, {imm}, {s}"),
            Sext | Clamps => write!(f, "{name} a{r}, a{s}, {imm}"),
            Slli => write!(f, "slli a{r}, a{s}, {imm}"),
            Srai | Srli => write!(f, "{name} a{r}, a{t}, {imm}"),
            Ssai | Rotw => write!(f, "{name} {imm}"),
            Andb | Andbc | Orb | Orbc | Xorb => write!(f, "{name} b{r}, b{s}, b{t}"),
            Any4 | All4 | Any8 | All8 => write!(f, "{name} b{t}, b{s}"),
            Rsr | Wsr | Xsr => {
                let sr = special_register(imm as u8).unwrap_or("?");
                let sr = if op == Wsr && imm == 226 {
                    "intset"
                } else {
                    sr
                };
                write!(f, "{name}.{sr} a{t}")
            }
            Rur => write!(f, "rur.{} a{r}", user_register(imm as u8).unwrap_or("?")),
            Wur => write!(f, "wur.{} a{t}", user_register(imm as u8).unwrap_or("?")),
            Rsil => write!(f, "rsil a{t}, {imm}"),
            Waiti | Rfi => write!(f, "{name} {imm}"),
            Break if len == 2 => write!(f, "break.n {s}"),
            Break => write!(f, "break {s}, {t}"),
            Rfe | Rfde | Rfwo | Rfwu | Syscall | Isync | Memw => write!(f, "{name}"),
            Sync => write!(
                f,
                "{}",
                match imm {
                    1 => "rsync",
                    2 => "esync",
                    3 => "dsync",
                    8 => "excw",
                    _ => "extw",
                }
            ),
            Tlb => {
                let tlb = match imm {
                    3 => "ritlb0",
                    4 => "iitlb",
                    5 => "pitlb",
                    6 => "witlb",
                    7 => "ritlb1",
                    11 => "rdtlb0",
                    12 => "idtlb",
                    13 => "pdtlb",
                    14 => "wdtlb",
                    _ => "rdtlb1",
                };
                if matches!(imm, 4 | 12) {
                    write!(f, "{tlb} a{s}")
                } else {
                    write!(f, "{tlb} a{t}, a{s}")
                }
            }
            Cache => write!(f, "cache {t}, a{s}, {imm}"),
            Lsi | Ssi | Lsip | Ssip => write!(f, "{name} f{t}, a{s}, {imm}"),
            Lsx | Ssx | Lsxp | Ssxp => write!(f, "{name} f{r}, a{s}, a{t}"),
            AddS | SubS | MulS | MaddS | MsubS | MaddnS | DivnS => {
                write!(f, "{float} f{r}, f{s}, f{t}")
            }
            RoundS | TruncS | FloorS | CeilS | UtruncS => {
                write!(f, "{float} a{r}, f{s}, {imm}")
            }
            FloatS | UfloatS => write!(f, "{float} f{r}, a{s}, {imm}"),
            MovS | AbsS | NegS | Div0S | Recip0S | Sqrt0S | Rsqrt0S | Nexp01S | MksadjS
            | MkdadjS | AddexpS | AddexpmS => write!(f, "{float} f{r}, f{s}"),
            ConstS => write!(f, "const.s f{r}, {s}"),
            Rfr => write!(f, "rfr a{r}, f{s}"),
            Wfr => write!(f, "wfr f{r}, a{s}"),
            UnS | OeqS | UeqS | OltS | UltS | OleS | UleS => {
                write!(f, "{float} b{r}, f{s}, f{t}")
            }
            MoveqzS | MovnezS | MovltzS | MovgezS => write!(f, "{float} f{r}, f{s}, a{t}"),
            MovfS | MovtS => write!(f, "{float} f{r}, f{s}, b{t}"),
            Mac16 => {
                let (op2, op1) = (imm >> 4, imm & 15);
                let half = ["ll", "hl", "lh", "hh"][op1 as usize & 3];
                // The operands: DD, AD, DA or AA, and the load that goes with some.
                let (w, x, y) = (r & 3, r >> 2 & 1, t >> 2 & 1);
                let kind = |k: i32| match k {
                    0 => "umul",
                    1 => "mul",
                    2 => "mula",
                    _ => "muls",
                };
                match op2 {
                    0 | 1 => write!(
                        f,
                        "mula.dd.{half}.{} m{w}, a{s}, m{x}, m{}",
                        ["ldinc", "lddec"][op2 as usize],
                        2 + y
                    ),
                    4 | 5 => write!(
                        f,
                        "mula.da.{half}.{} m{w}, a{s}, m{x}, a{t}",
                        ["ldinc", "lddec"][op2 as usize & 1]
                    ),
                    2 => write!(f, "{}.dd.{half} m{x}, m{}", kind(op1 >> 2), 2 + y),
                    3 => write!(f, "{}.ad.{half} a{s}, m{}", kind(op1 >> 2), 2 + y),
                    6 => write!(f, "{}.da.{half} m{x}, a{t}", kind(op1 >> 2)),
                    7 => write!(f, "{}.aa.{half} a{s}, a{t}", kind(op1 >> 2)),
                    8 => write!(f, "ldinc m{w}, a{s}"),
                    _ => write!(f, "lddec m{w}, a{s}"),
                }
            }
        }
    }
}
