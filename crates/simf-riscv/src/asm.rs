//! An RV32IMC encoder for tests (the `asm` feature), written from the encoding tables of
//! the RISC-V Unprivileged ISA (chapter "RV32I Base Integer Instruction Set", the M
//! extension and the C extension's "RVC Instruction Set Listings"), independently of the
//! decoder it tests. Registers are numbers 0 to 31; immediates are the instruction's
//! values (byte offsets for branches and jumps). simf-riscv's own tests use it, and a
//! chip's tests write exact programs with it.

fn r(f7: u32, rs2: u32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    f7 << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}

fn i(imm: i32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    ((imm as u32) & 0xfff) << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}

fn s(imm: i32, rs2: u32, rs1: u32, f3: u32) -> u32 {
    let imm = imm as u32;
    ((imm >> 5) & 0x7f) << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | (imm & 0x1f) << 7 | 0x23
}

fn b(imm: i32, rs2: u32, rs1: u32, f3: u32) -> u32 {
    let imm = imm as u32;
    ((imm >> 12) & 1) << 31
        | ((imm >> 5) & 0x3f) << 25
        | rs2 << 20
        | rs1 << 15
        | f3 << 12
        | ((imm >> 1) & 0xf) << 8
        | ((imm >> 11) & 1) << 7
        | 0x63
}

pub fn lui(rd: u32, imm: u32) -> u32 {
    (imm & 0xffff_f000) | rd << 7 | 0x37
}
pub fn auipc(rd: u32, imm: u32) -> u32 {
    (imm & 0xffff_f000) | rd << 7 | 0x17
}
pub fn jal(rd: u32, offset: i32) -> u32 {
    let imm = offset as u32;
    ((imm >> 20) & 1) << 31
        | ((imm >> 1) & 0x3ff) << 21
        | ((imm >> 11) & 1) << 20
        | ((imm >> 12) & 0xff) << 12
        | rd << 7
        | 0x6f
}
pub fn jalr(rd: u32, rs1: u32, offset: i32) -> u32 {
    i(offset, rs1, 0, rd, 0x67)
}

pub fn beq(rs1: u32, rs2: u32, offset: i32) -> u32 {
    b(offset, rs2, rs1, 0)
}
pub fn bne(rs1: u32, rs2: u32, offset: i32) -> u32 {
    b(offset, rs2, rs1, 1)
}
pub fn blt(rs1: u32, rs2: u32, offset: i32) -> u32 {
    b(offset, rs2, rs1, 4)
}
pub fn bge(rs1: u32, rs2: u32, offset: i32) -> u32 {
    b(offset, rs2, rs1, 5)
}
pub fn bltu(rs1: u32, rs2: u32, offset: i32) -> u32 {
    b(offset, rs2, rs1, 6)
}
pub fn bgeu(rs1: u32, rs2: u32, offset: i32) -> u32 {
    b(offset, rs2, rs1, 7)
}

pub fn lb(rd: u32, rs1: u32, offset: i32) -> u32 {
    i(offset, rs1, 0, rd, 0x03)
}
pub fn lh(rd: u32, rs1: u32, offset: i32) -> u32 {
    i(offset, rs1, 1, rd, 0x03)
}
pub fn lw(rd: u32, rs1: u32, offset: i32) -> u32 {
    i(offset, rs1, 2, rd, 0x03)
}
pub fn lbu(rd: u32, rs1: u32, offset: i32) -> u32 {
    i(offset, rs1, 4, rd, 0x03)
}
pub fn lhu(rd: u32, rs1: u32, offset: i32) -> u32 {
    i(offset, rs1, 5, rd, 0x03)
}
pub fn sb(rs2: u32, rs1: u32, offset: i32) -> u32 {
    s(offset, rs2, rs1, 0)
}
pub fn sh(rs2: u32, rs1: u32, offset: i32) -> u32 {
    s(offset, rs2, rs1, 1)
}
pub fn sw(rs2: u32, rs1: u32, offset: i32) -> u32 {
    s(offset, rs2, rs1, 2)
}

pub fn addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    i(imm, rs1, 0, rd, 0x13)
}
pub fn slti(rd: u32, rs1: u32, imm: i32) -> u32 {
    i(imm, rs1, 2, rd, 0x13)
}
pub fn sltiu(rd: u32, rs1: u32, imm: i32) -> u32 {
    i(imm, rs1, 3, rd, 0x13)
}
pub fn xori(rd: u32, rs1: u32, imm: i32) -> u32 {
    i(imm, rs1, 4, rd, 0x13)
}
pub fn ori(rd: u32, rs1: u32, imm: i32) -> u32 {
    i(imm, rs1, 6, rd, 0x13)
}
pub fn andi(rd: u32, rs1: u32, imm: i32) -> u32 {
    i(imm, rs1, 7, rd, 0x13)
}
pub fn slli(rd: u32, rs1: u32, shamt: u32) -> u32 {
    r(0, shamt, rs1, 1, rd, 0x13)
}
pub fn srli(rd: u32, rs1: u32, shamt: u32) -> u32 {
    r(0, shamt, rs1, 5, rd, 0x13)
}
pub fn srai(rd: u32, rs1: u32, shamt: u32) -> u32 {
    r(0x20, shamt, rs1, 5, rd, 0x13)
}

pub fn add(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 0, rd, 0x33)
}
pub fn sub(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0x20, rs2, rs1, 0, rd, 0x33)
}
pub fn sll(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 1, rd, 0x33)
}
pub fn slt(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 2, rd, 0x33)
}
pub fn sltu(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 3, rd, 0x33)
}
pub fn xor(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 4, rd, 0x33)
}
pub fn srl(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 5, rd, 0x33)
}
pub fn sra(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0x20, rs2, rs1, 5, rd, 0x33)
}
pub fn or(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 6, rd, 0x33)
}
pub fn and(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(0, rs2, rs1, 7, rd, 0x33)
}

pub fn mul(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 0, rd, 0x33)
}
pub fn mulh(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 1, rd, 0x33)
}
pub fn mulhsu(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 2, rd, 0x33)
}
pub fn mulhu(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 3, rd, 0x33)
}
pub fn div(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 4, rd, 0x33)
}
pub fn divu(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 5, rd, 0x33)
}
pub fn rem(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 6, rd, 0x33)
}
pub fn remu(rd: u32, rs1: u32, rs2: u32) -> u32 {
    r(1, rs2, rs1, 7, rd, 0x33)
}

pub const FENCE: u32 = 0x0ff0_000f;
pub const FENCE_I: u32 = 0x0000_100f;
pub const ECALL: u32 = 0x0000_0073;
pub const EBREAK: u32 = 0x0010_0073;
pub const MRET: u32 = 0x3020_0073;
pub const SRET: u32 = 0x1020_0073;
pub const WFI: u32 = 0x1050_0073;
pub const NOP: u32 = 0x0000_0013;

pub fn csrrw(rd: u32, csr: u32, rs1: u32) -> u32 {
    csr << 20 | rs1 << 15 | 1 << 12 | rd << 7 | 0x73
}
pub fn csrrs(rd: u32, csr: u32, rs1: u32) -> u32 {
    csr << 20 | rs1 << 15 | 2 << 12 | rd << 7 | 0x73
}
pub fn csrrc(rd: u32, csr: u32, rs1: u32) -> u32 {
    csr << 20 | rs1 << 15 | 3 << 12 | rd << 7 | 0x73
}
pub fn csrrwi(rd: u32, csr: u32, uimm: u32) -> u32 {
    csr << 20 | uimm << 15 | 5 << 12 | rd << 7 | 0x73
}
pub fn csrrsi(rd: u32, csr: u32, uimm: u32) -> u32 {
    csr << 20 | uimm << 15 | 6 << 12 | rd << 7 | 0x73
}
pub fn csrrci(rd: u32, csr: u32, uimm: u32) -> u32 {
    csr << 20 | uimm << 15 | 7 << 12 | rd << 7 | 0x73
}

// ---- The C extension (RV32C). `p` registers are x8..x15. ----

fn creg(r: u32) -> u32 {
    assert!((8..16).contains(&r), "x{r} is not a compressed register");
    r - 8
}

fn bit(v: u32, n: u32) -> u32 {
    (v >> n) & 1
}

pub fn c_addi4spn(rd: u32, nzuimm: u32) -> u16 {
    // nzuimm[5:4|9:6|2|3] in bits 12:11|10:7|6|5.
    let v = ((nzuimm >> 4) & 3) << 11
        | ((nzuimm >> 6) & 0xf) << 7
        | bit(nzuimm, 2) << 6
        | bit(nzuimm, 3) << 5
        | creg(rd) << 2;
    v as u16
}
pub fn c_lw(rd: u32, rs1: u32, uimm: u32) -> u16 {
    // uimm[5:3] in 12:10, uimm[2] in 6, uimm[6] in 5.
    (2 << 13
        | ((uimm >> 3) & 7) << 10
        | creg(rs1) << 7
        | bit(uimm, 2) << 6
        | bit(uimm, 6) << 5
        | creg(rd) << 2) as u16
}
pub fn c_sw(rs2: u32, rs1: u32, uimm: u32) -> u16 {
    (6 << 13
        | ((uimm >> 3) & 7) << 10
        | creg(rs1) << 7
        | bit(uimm, 2) << 6
        | bit(uimm, 6) << 5
        | creg(rs2) << 2) as u16
}
fn ci(f3: u32, rd: u32, imm: i32, op: u32) -> u16 {
    let imm = imm as u32;
    (f3 << 13 | bit(imm, 5) << 12 | rd << 7 | (imm & 0x1f) << 2 | op) as u16
}
pub fn c_nop() -> u16 {
    ci(0, 0, 0, 1)
}
pub fn c_addi(rd: u32, imm: i32) -> u16 {
    ci(0, rd, imm, 1)
}
fn cj_imm(offset: i32) -> u32 {
    // offset[11|4|9:8|10|6|7|3:1|5] in bits 12|11|10:9|8|7|6|5:3|2.
    let o = offset as u32;
    bit(o, 11) << 12
        | bit(o, 4) << 11
        | ((o >> 8) & 3) << 9
        | bit(o, 10) << 8
        | bit(o, 6) << 7
        | bit(o, 7) << 6
        | ((o >> 1) & 7) << 3
        | bit(o, 5) << 2
}
pub fn c_jal(offset: i32) -> u16 {
    (1 << 13 | cj_imm(offset) | 1) as u16
}
pub fn c_j(offset: i32) -> u16 {
    (5 << 13 | cj_imm(offset) | 1) as u16
}
pub fn c_li(rd: u32, imm: i32) -> u16 {
    ci(2, rd, imm, 1)
}
pub fn c_addi16sp(nzimm: i32) -> u16 {
    // nzimm[9] in 12, nzimm[4|6|8:7|5] in 6|5|4:3|2.
    let v = nzimm as u32;
    (3 << 13
        | bit(v, 9) << 12
        | 2 << 7
        | bit(v, 4) << 6
        | bit(v, 6) << 5
        | ((v >> 7) & 3) << 3
        | bit(v, 5) << 2
        | 1) as u16
}
pub fn c_lui(rd: u32, nzimm: i32) -> u16 {
    // nzimm[17] in 12, nzimm[16:12] in 6:2; `nzimm` is the value of bits 17:12.
    ci(3, rd, nzimm, 1)
}
pub fn c_srli(rd: u32, shamt: u32) -> u16 {
    (4 << 13 | bit(shamt, 5) << 12 | creg(rd) << 7 | (shamt & 0x1f) << 2 | 1) as u16
}
pub fn c_srai(rd: u32, shamt: u32) -> u16 {
    (4 << 13 | bit(shamt, 5) << 12 | 1 << 10 | creg(rd) << 7 | (shamt & 0x1f) << 2 | 1) as u16
}
pub fn c_andi(rd: u32, imm: i32) -> u16 {
    let imm = imm as u32;
    (4 << 13 | bit(imm, 5) << 12 | 2 << 10 | creg(rd) << 7 | (imm & 0x1f) << 2 | 1) as u16
}
fn ca(f2: u32, rd: u32, rs2: u32) -> u16 {
    (4 << 13 | 3 << 10 | creg(rd) << 7 | f2 << 5 | creg(rs2) << 2 | 1) as u16
}
pub fn c_sub(rd: u32, rs2: u32) -> u16 {
    ca(0, rd, rs2)
}
pub fn c_xor(rd: u32, rs2: u32) -> u16 {
    ca(1, rd, rs2)
}
pub fn c_or(rd: u32, rs2: u32) -> u16 {
    ca(2, rd, rs2)
}
pub fn c_and(rd: u32, rs2: u32) -> u16 {
    ca(3, rd, rs2)
}
fn cb_branch(f3: u32, rs1: u32, offset: i32) -> u16 {
    // offset[8|4:3] in 12|11:10, offset[7:6|2:1|5] in 6:5|4:3|2.
    let o = offset as u32;
    (f3 << 13
        | bit(o, 8) << 12
        | ((o >> 3) & 3) << 10
        | creg(rs1) << 7
        | ((o >> 6) & 3) << 5
        | ((o >> 1) & 3) << 3
        | bit(o, 5) << 2
        | 1) as u16
}
pub fn c_beqz(rs1: u32, offset: i32) -> u16 {
    cb_branch(6, rs1, offset)
}
pub fn c_bnez(rs1: u32, offset: i32) -> u16 {
    cb_branch(7, rs1, offset)
}
pub fn c_slli(rd: u32, shamt: u32) -> u16 {
    (bit(shamt, 5) << 12 | rd << 7 | (shamt & 0x1f) << 2 | 2) as u16
}
pub fn c_lwsp(rd: u32, uimm: u32) -> u16 {
    // uimm[5] in 12, uimm[4:2|7:6] in 6:4|3:2.
    (2 << 13 | bit(uimm, 5) << 12 | rd << 7 | ((uimm >> 2) & 7) << 4 | ((uimm >> 6) & 3) << 2 | 2)
        as u16
}
pub fn c_swsp(rs2: u32, uimm: u32) -> u16 {
    // uimm[5:2|7:6] in 12:9|8:7.
    (6 << 13 | ((uimm >> 2) & 0xf) << 9 | ((uimm >> 6) & 3) << 7 | rs2 << 2 | 2) as u16
}
pub fn c_jr(rs1: u32) -> u16 {
    (4 << 13 | rs1 << 7 | 2) as u16
}
pub fn c_mv(rd: u32, rs2: u32) -> u16 {
    (4 << 13 | rd << 7 | rs2 << 2 | 2) as u16
}
pub fn c_ebreak() -> u16 {
    (4 << 13 | 1 << 12 | 2) as u16
}
pub fn c_jalr(rs1: u32) -> u16 {
    (4 << 13 | 1 << 12 | rs1 << 7 | 2) as u16
}
pub fn c_add(rd: u32, rs2: u32) -> u16 {
    (4 << 13 | 1 << 12 | rd << 7 | rs2 << 2 | 2) as u16
}
