//! What changes a program's course: loops, calls and register windows, exceptions,
//! interrupts, timers and the atomic store, by the Xtensa Instruction Set Architecture
//! reference manual (its section in each test) and the ESP32's interrupt table (TRM v5.9,
//! Table 8.3-2). The code is the GNU assembler's, its source above it.

mod common;

use common::{BASE, CODE, Machine};
use simf_xtensa::{Exit, sr};

const USER: u32 = BASE + 0x340;
const DOUBLE: u32 = BASE + 0x3c0;
const LEVEL3: u32 = BASE + 0x1c0;
const EXCM: u32 = 1 << 4;
const UM: u32 = 1 << 5;
const WOE: u32 = 1 << 18;

// loop a2, 1f
// addi a5, a5, 1
// beqi a5, 3, 1f
// 1:
// loop a2, 2f
// addi a6, a6, 1
// j 2f
// 2:
// loopgtz a3, 3f
// addi a7, a7, 1
// 3:
// loopnez a4, 4f
// addi a7, a7, 1
// 4:
// loop a2, 5f
// addi a8, a8, 1
// 5:
// ill.n
const LOOPS: &str = "76820552c5012635ff76820562c601c6ffff76a30272c70176940272c70176820282c8016df0";

/// A branch to a loop's end leaves it (the first three are what an ESP32 gave).
#[test]
fn loops_end_as_on_the_chip() {
    let mut m = Machine::new(LOOPS);
    m.run(&[
        (2, 5),
        (3, -3i32 as u32),
        (4, 0),
        (5, 0),
        (6, 0),
        (7, 0),
        (8, 0),
    ]);
    assert_eq!([5, 6, 7, 8].map(|n| m.cpu.a(n)), [3, 1, 0, 5]);
}

// .org 0x000
// s32e a0, a5, -16
// s32e a1, a5, -12
// s32e a2, a5, -8
// s32e a3, a5, -4
// rfwo
// .org 0x040
// l32e a0, a5, -16
// l32e a1, a5, -12
// l32e a2, a5, -8
// l32e a3, a5, -4
// rfwu
// .org 0x080
// s32e a0, a9, -16
// l32e a0, a1, -12
// s32e a1, a9, -12
// s32e a2, a9, -8
// s32e a3, a9, -4
// s32e a4, a0, -32
// s32e a5, a0, -28
// s32e a6, a0, -24
// s32e a7, a0, -20
// rfwo
// .org 0x0c0
// l32e a0, a9, -16
// l32e a1, a9, -12
// l32e a2, a9, -8
// l32e a7, a1, -12
// l32e a3, a9, -4
// l32e a4, a7, -32
// l32e a5, a7, -28
// l32e a6, a7, -24
// l32e a7, a7, -20
// rfwu
// .org 0x100
// s32e a0, a13, -16
// l32e a0, a1, -12
// s32e a1, a13, -12
// s32e a2, a13, -8
// s32e a3, a13, -4
// s32e a4, a0, -48
// s32e a5, a0, -44
// s32e a6, a0, -40
// s32e a7, a0, -36
// s32e a8, a0, -32
// s32e a9, a0, -28
// s32e a10, a0, -24
// s32e a11, a0, -20
// rfwo
// .org 0x140
// l32e a0, a13, -16
// l32e a1, a13, -12
// l32e a2, a13, -8
// l32e a11, a1, -12
// l32e a3, a13, -4
// l32e a4, a11, -48
// l32e a5, a11, -44
// l32e a6, a11, -40
// l32e a7, a11, -36
// l32e a8, a11, -32
// l32e a9, a11, -28
// l32e a10, a11, -24
// l32e a11, a11, -20
// rfwu
const HANDLERS: &str = "00c54910d54920e54930f5490034000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000c50910d50920e50930f5090035000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000c94900d10910d94920e94930f94940804950904960a04970b0490034000000000000000000000000000000000000000000000000000000000000000000000000c90910d90920e90970d10930f90940870950970960a70970b7090035000000000000000000000000000000000000000000000000000000000000000000000000cd4900d10910dd4920ed4930fd49404049505049606049707049808049909049a0a049b0b0490034000000000000000000000000000000000000000000000000cd0910dd0920ed09b0d10930fd09404b09505b09606b09707b09808b09909b09a0ab09b0bb09003500";

// entry a1, 32
// mov.n a6, a2
// call4 four
// mov.n a2, a6
// ill.n
// .align 4
// four:
// entry a1, 64
// mov.n a3, a2
// beqz a2, 1f
// addi a10, a2, -1
// call8 eight
// add a2, a10, a3
// 1: retw.n
// .align 4
// eight:
// entry a1, 64
// mov.n a3, a2
// beqz a2, 1f
// addi a14, a2, -1
// movi a7, 99
// call12 twelve
// add a2, a14, a3
// bnei a3, 2, 1f
// addi a2, a2, 0
// 1: retw
// .align 4
// twelve:
// entry a1, 64
// mov.n a3, a2
// beqz a2, 1f
// addi a6, a2, -1
// movi a11, 77
// call4 four
// add a2, a6, a3
// 1: retw.n
const CALLS: &str = "3641006d025500002d066df03681003d02168200a2c2ffa50000302a801df0003681003d02161201e2c2ff72a063350100302e8066230222c2009000000000003681003d0216b20062c2ffb2a04dd5fbff3026801df0";

/// 60 calls deep, by CALL4, CALL8 and CALL12 in turn: the registers overflow to the stack
/// through the ISA's six window handlers (§4.7.1) and come back.
#[test]
fn windows_overflow_to_the_stack_and_come_back() {
    let mut m = Machine::new(CALLS);
    m.put(BASE, HANDLERS);
    let top = BASE + 0x3f00;
    // The first frame's caller: its stack pointer, where a spill looks for it.
    let caller = (top - 12 - BASE) as usize;
    m.memory.bytes[caller..caller + 4].copy_from_slice(&(top + 0x40).to_le_bytes());
    m.cpu.set_ps(WOE | UM);
    m.run(&[(1, top), (2, 60)]);
    assert_eq!(m.cpu.a(2), 60 * 61 / 2);
    // The first frame's a1 went to its place below the second's stack (§4.7.1.5).
    assert_eq!(m.word(top - 32 - 64 - 12), top - 32);
}

// nop
// syscall
const SYSCALL: &str = "f02000005000";

/// A general exception (§4.4.1): EPC1, EXCCAUSE, PS.EXCM, and the vector by PS.UM; one
/// within it goes to the double exception's, with DEPC.
#[test]
fn exceptions_go_to_their_vectors() {
    let mut m = Machine::new(SYSCALL);
    assert_eq!(m.go(3), Exit::Hook);
    assert_eq!(m.cpu.pc(), USER);
    assert_eq!(m.cpu.special(sr::EXCCAUSE), Some(1), "SyscallCause");
    assert_eq!(m.cpu.special(sr::EPC1), Some(CODE + 3));
    assert_eq!(m.cpu.ps(), WOE | UM | EXCM);
    // Again, now with EXCM set.
    m.cpu.set_pc(CODE);
    assert_eq!(m.go(3), Exit::Hook);
    assert_eq!(m.cpu.pc(), DOUBLE);
    assert_eq!(m.cpu.special(sr::DEPC), Some(CODE + 3));
    assert_eq!(m.cpu.special(sr::EPC1), Some(CODE + 3));
    // In supervisor mode: the kernel's vector.
    let mut m = Machine::new(SYSCALL);
    m.cpu.set_ps(WOE);
    assert_eq!(m.go(3), Exit::Hook);
    assert_eq!(m.cpu.pc(), BASE + 0x300);
}

// l32i a5, a2, 4
const FAULTS: &str = "522201";

// s8i a5, a2, 7
const STORE: &str = "524207";

// quos a5, a2, a3
const DIVIDE: &str = "3052d2";

// movsp a1, a2
const ALLOCA: &str = "101200";

/// EXCCAUSE's codes (Table 4-64): 28 and 29, a load and a store where nothing is, with the
/// address; 6, a division by zero; 5, MOVSP with the caller's registers in memory.
#[test]
fn each_fault_has_its_cause() {
    for (code, cause, address) in [
        (FAULTS, 28, Some(0x1000_0004)),
        (STORE, 29, Some(0x1000_0007)),
        (DIVIDE, 6, None),
        (ALLOCA, 5, None),
    ] {
        let mut m = Machine::new(code);
        m.cpu.set_a(2, 0x1000_0000);
        m.cpu.set_a(3, 0);
        assert_eq!(m.go(2), Exit::Hook);
        assert_eq!(m.cpu.pc(), USER);
        assert_eq!(m.cpu.special(sr::EXCCAUSE), Some(cause));
        assert_eq!(m.cpu.special(sr::EPC1), Some(CODE));
        if let Some(address) = address {
            assert_eq!(m.cpu.special(sr::EXCVADDR), Some(address));
        }
    }
}

// 1: addi a5, a5, 1
// j 1b
const COUNTS: &str = "52c50146feff";

// addi a6, a6, 1
// rfi 3
const RETURN: &str = "62c601103300";

/// Interrupt 23 of the ESP32 is of level 3: it goes to the level's vector with EPC3 and
/// EPS3, masks its own level, and RFI 3 comes back (§4.4.5).
#[test]
fn a_level_3_interrupt_is_taken_and_returns() {
    let mut m = Machine::new(COUNTS);
    m.put(LEVEL3, RETURN);
    m.cpu.set_special(sr::INTENABLE, 1 << 23);
    assert_eq!(m.go(10), Exit::Limit);
    assert_eq!((m.cpu.a(5), m.cpu.a(6)), (5, 0));
    m.cpu.set_lines(1 << 23);
    // The first instruction of the handler, and no second interrupt while it lasts.
    assert_eq!(m.go(1), Exit::Limit);
    assert_eq!((m.cpu.pc(), m.cpu.a(6)), (LEVEL3 + 3, 1));
    assert_eq!(m.cpu.special(sr::EPC1 + 2), Some(CODE));
    assert_eq!(m.cpu.special(sr::EPS2 + 1), Some(WOE | UM));
    assert_eq!(m.cpu.ps(), WOE | UM | EXCM | 3);
    m.cpu.set_lines(0);
    assert_eq!(m.go(1), Exit::Limit);
    assert_eq!((m.cpu.pc(), m.cpu.ps()), (CODE, WOE | UM));
    // PS.INTLEVEL 3 keeps it waiting.
    m.cpu.set_ps(WOE | UM | 3);
    m.cpu.set_lines(1 << 23);
    assert_eq!(m.go(10), Exit::Limit);
    assert_eq!(m.cpu.a(6), 1);
    // And not enabled, it is nothing.
    m.cpu.set_ps(WOE | UM);
    m.cpu.set_special(sr::INTENABLE, 0);
    assert_eq!(m.go(10), Exit::Limit);
    assert_eq!(m.cpu.a(6), 1);
}

// waiti 0
// addi a5, a5, 1
// ill.n
const SLEEPS: &str = "00700052c5016df0";

/// CCOMPARE0's interrupt, 6 on the ESP32 and of level 1, comes when CCOUNT equals it, wakes
/// a core that WAITI stopped (§4.4.6), and lasts until CCOMPARE0 is written.
#[test]
fn a_timer_wakes_the_core() {
    let mut m = Machine::new(SLEEPS);
    m.cpu.set_special(sr::INTENABLE, 1 << 6);
    m.cpu.set_special(sr::CCOMPARE0, 1000);
    assert_eq!(m.go(5000), Exit::Waiting);
    assert!(m.cpu.is_waiting());
    let wakes = m.cpu.next_timer().unwrap();
    assert_eq!(wakes, 1000);
    m.cpu.pass(wakes - 1 - m.cpu.cycle());
    assert!(m.cpu.is_waiting());
    m.cpu.pass(1);
    assert!(!m.cpu.is_waiting());
    assert_eq!(m.go(5), Exit::Hook);
    assert_eq!(m.cpu.pc(), USER);
    assert_eq!(m.cpu.special(sr::EXCCAUSE), Some(4), "Level1InterruptCause");
    assert_eq!(m.cpu.special(sr::EPC1), Some(CODE + 3), "after WAITI");
    assert_eq!(m.cpu.a(5), 0);
    assert_eq!(m.cpu.special(sr::INTERRUPT), Some(1 << 6));
    m.cpu.set_special(sr::CCOMPARE0, 500);
    assert_eq!(m.cpu.special(sr::INTERRUPT), Some(0));
    // Behind CCOUNT now, it matches again only after the count's 2^32.
    assert_eq!(m.cpu.next_timer(), Some(500 + (1 << 32)));
}

// wsr.scompare1 a3
// s32c1i a4, a2, 0
// ill.n
const SWAPS: &str = "300c1342e2006df0";

/// S32C1I stores only over the value SCOMPARE1 holds, and gives what was there (§4.3.13).
#[test]
fn the_atomic_store_compares_first() {
    let mut m = Machine::new(SWAPS);
    let at = BASE + 0x2000;
    m.put(at, "2a000000");
    m.run(&[(2, at), (3, 42), (4, 7)]);
    assert_eq!((m.cpu.a(4), m.word(at)), (42, 7));
    m.run(&[(2, at), (3, 42), (4, 9)]);
    assert_eq!((m.cpu.a(4), m.word(at)), (7, 7));
}

// l32i a5, a2, 0
// l16ui a6, a2, 0
// l16si a7, a2, 2
// s32i a3, a2, 8
// ill.n
const UNALIGNED: &str = "5222006212007292013262026df0";

/// The ESP32's cores load and store at any address: an l32i one byte on gave the same on
/// the chip.
#[test]
fn unaligned_data_needs_no_exception() {
    let mut m = Machine::new(UNALIGNED);
    let at = BASE + 0x2000;
    m.put(at, "00112233445566f7");
    m.run(&[(2, at + 1), (3, 0x0403_0201)]);
    assert_eq!(m.cpu.a(5), 0x4433_2211);
    assert_eq!(m.cpu.a(6), 0x2211);
    assert_eq!(m.cpu.a(7), 0x4433);
    assert_eq!((m.word(at + 8), m.word(at + 12)), (0x0302_0100, 4));
}
