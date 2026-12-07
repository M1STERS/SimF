//! Program flow: jumps, branches, skips, calls and returns, with their cycles (the AVR
//! Instruction Set Manual's AVRe column, 16-bit PC).

mod common;

use common::*;

/// Runs one instruction and returns its cycles.
fn cycles_of(avr: &mut simf_avr::Avr) -> u64 {
    let start = avr.cycle();
    avr.step().unwrap();
    avr.cycle() - start
}

#[test]
fn relative_and_absolute_jumps_land_where_they_should() {
    // 0: RJMP +2 → 3; 3: RJMP -3 → 1; 1: IJMP → Z = 10; 10: JMP 0x0020.
    let mut words = vec![rjmp(2), ijmp(), nop(), rjmp(-3)];
    words.resize(10, nop());
    words.extend(jmp(0x20));
    let mut avr = avr(&words);
    avr.set_register(30, 10);
    avr.set_register(31, 0);
    assert_eq!(cycles_of(&mut avr), 2, "RJMP");
    assert_eq!(avr.pc(), 3);
    assert_eq!(cycles_of(&mut avr), 2, "RJMP back");
    assert_eq!(avr.pc(), 1);
    assert_eq!(cycles_of(&mut avr), 2, "IJMP");
    assert_eq!(avr.pc(), 10);
    assert_eq!(cycles_of(&mut avr), 3, "JMP");
    assert_eq!(avr.pc(), 0x20);
}

#[test]
fn the_program_counter_wraps_past_the_end_of_flash() {
    // RJMP -2 at address 0 (two words back from the next) goes to the last word, 0x3fff.
    let mut avr = avr(&[rjmp(-2)]);
    avr.step().unwrap();
    assert_eq!(avr.pc(), 0x3fff);
    // A NOP in the last word (the flash full of NOPs) goes on at word 0.
    let words = vec![nop(); 0x4000];
    let mut avr = simf_avr::Avr::new(&simf_avr::Program::from_words(&words));
    avr.set_pc(0x3fff);
    avr.step().unwrap();
    assert_eq!(avr.pc(), 0, "past the last word comes the first");
}

#[test]
fn branches_take_two_cycles_when_taken_and_one_when_not() {
    for s in 0..8u8 {
        // BRBS s, +5 and BRBC s, -5, with the flag set then clear.
        let mut avr = avr(&[brbs(s, 5), brbc(s, -1)]);
        avr.set_sreg(1 << s);
        assert_eq!(cycles_of(&mut avr), 2, "BRBS {s} taken");
        assert_eq!(avr.pc(), 6);
        avr.set_pc(0);
        avr.set_sreg(0);
        assert_eq!(cycles_of(&mut avr), 1, "BRBS {s} not taken");
        assert_eq!(avr.pc(), 1);
        avr.set_sreg(0);
        assert_eq!(cycles_of(&mut avr), 2, "BRBC {s} taken");
        assert_eq!(avr.pc(), 1, "BRBC -1 loops onto itself");
        avr.set_sreg(1 << s);
        assert_eq!(cycles_of(&mut avr), 1, "BRBC {s} not taken");
        assert_eq!(avr.pc(), 2);
    }
    // The extremes of the 7-bit offset.
    let mut avr = avr(&[breq(63)]);
    avr.set_sreg(1 << Z);
    avr.step().unwrap();
    assert_eq!(avr.pc(), 64);
    let mut words = vec![nop(); 70];
    words[64] = breq(-64);
    let mut avr = simf_avr::Avr::new(&simf_avr::Program::from_words(&words));
    avr.set_pc(64);
    avr.set_sreg(1 << Z);
    avr.step().unwrap();
    assert_eq!(avr.pc(), 1);
}

#[test]
fn skips_take_one_two_or_three_cycles() {
    // Each skip instruction, skipping a one-word NOP and each two-word instruction.
    let lds_words = lds(0, 0x100);
    let sts_words = sts(0x100, 0);
    let jmp_words = jmp(0x20);
    let call_words = call(0x20);
    let cases: [(&str, u16, bool); 6] = [
        ("CPSE equal", cpse(16, 17), true),
        ("SBRC clear", sbrc(18, 0), true),
        ("SBRS set", sbrs(18, 1), true),
        ("CPSE different", cpse(16, 19), false),
        ("SBRC set", sbrc(18, 1), false),
        ("SBRS clear", sbrs(18, 0), false),
    ];
    for (name, op, skips) in cases {
        for (next, words, skipped) in [
            ("NOP", vec![nop()], 2u64),
            ("LDS", lds_words.to_vec(), 3u64),
            ("STS", sts_words.to_vec(), 3u64),
            ("JMP", jmp_words.to_vec(), 3u64),
            ("CALL", call_words.to_vec(), 3u64),
        ] {
            let mut program = vec![op];
            program.extend(&words);
            program.push(nop());
            let mut avr = avr(&program);
            avr.set_register(16, 7);
            avr.set_register(17, 7);
            avr.set_register(19, 8);
            avr.set_register(18, 0b10);
            let c = cycles_of(&mut avr);
            if skips {
                assert_eq!(c, skipped, "{name} over {next}");
                assert_eq!(avr.pc(), 1 + words.len() as u16, "{name} over {next}");
            } else {
                assert_eq!(c, 1, "{name}");
                assert_eq!(avr.pc(), 1, "{name}");
            }
        }
    }
}

#[test]
fn sbic_and_sbis_skip_on_an_io_bit() {
    // GPIOR0 (I/O 0x1e) is a plain register: bit 3 set, bit 2 clear.
    for (name, op, skips) in [
        ("SBIC clear", sbic(0x1e, 2), true),
        ("SBIC set", sbic(0x1e, 3), false),
        ("SBIS set", sbis(0x1e, 3), true),
        ("SBIS clear", sbis(0x1e, 2), false),
    ] {
        let mut avr = avr(&[op, nop(), nop()]);
        avr.set_data(0x3e, 0b1000);
        let c = cycles_of(&mut avr);
        assert_eq!((c, avr.pc()), if skips { (2, 2) } else { (1, 1) }, "{name}");
    }
}

#[test]
fn calls_push_the_return_address_low_byte_first_and_returns_pop_it() {
    // 0: CALL 0x0100; 2: NOP. At 0x100: RCALL +1 → 0x102; 0x101: RET; 0x102: ICALL → Z.
    let mut words = vec![nop(); 0x110];
    words[0] = call(0x100)[0];
    words[1] = call(0x100)[1];
    words[0x100] = rcall(1);
    words[0x101] = ret();
    words[0x102] = icall();
    words[0x108] = ret();
    let mut avr = simf_avr::Avr::new(&simf_avr::Program::from_words(&words));
    assert_eq!(avr.sp(), 0x08ff, "SP starts at RAMEND");
    assert_eq!(cycles_of(&mut avr), 4, "CALL");
    assert_eq!(avr.pc(), 0x100);
    assert_eq!(avr.sp(), 0x08fd);
    // The return address 0x0002: high byte at SP+1, low byte at SP+2.
    assert_eq!((avr.data(0x08fe), avr.data(0x08ff)), (0x00, 0x02));
    assert_eq!(cycles_of(&mut avr), 3, "RCALL");
    assert_eq!(avr.pc(), 0x102);
    assert_eq!((avr.data(0x08fc), avr.data(0x08fd)), (0x01, 0x01));
    avr.set_register(30, 0x08);
    avr.set_register(31, 0x01);
    assert_eq!(cycles_of(&mut avr), 3, "ICALL");
    assert_eq!(avr.pc(), 0x108);
    assert_eq!(cycles_of(&mut avr), 4, "RET");
    assert_eq!(avr.pc(), 0x103);
    avr.set_pc(0x101);
    assert_eq!(cycles_of(&mut avr), 4, "RET");
    assert_eq!(avr.pc(), 0x101);
}

#[test]
fn every_instruction_takes_its_cycles() {
    // (name, program, cycles of the first instruction)
    let lds_words = lds(1, 0x100);
    let sts_words = sts(0x100, 1);
    let cases: Vec<(&str, Vec<u16>, u64)> = vec![
        ("ADD", vec![add(1, 2)], 1),
        ("ADC", vec![adc(1, 2)], 1),
        ("SUB", vec![sub(1, 2)], 1),
        ("SBC", vec![sbc(1, 2)], 1),
        ("AND", vec![and(1, 2)], 1),
        ("OR", vec![or(1, 2)], 1),
        ("EOR", vec![eor(1, 2)], 1),
        ("MOV", vec![mov(1, 2)], 1),
        ("CP", vec![cp(1, 2)], 1),
        ("CPC", vec![cpc(1, 2)], 1),
        ("SUBI", vec![subi(16, 1)], 1),
        ("SBCI", vec![sbci(16, 1)], 1),
        ("ANDI", vec![andi(16, 1)], 1),
        ("ORI", vec![ori(16, 1)], 1),
        ("CPI", vec![cpi(16, 1)], 1),
        ("LDI", vec![ldi(16, 1)], 1),
        ("MOVW", vec![movw(0, 2)], 1),
        ("COM", vec![com(1)], 1),
        ("NEG", vec![neg(1)], 1),
        ("SWAP", vec![swap(1)], 1),
        ("INC", vec![inc(1)], 1),
        ("DEC", vec![dec(1)], 1),
        ("ASR", vec![asr(1)], 1),
        ("LSR", vec![lsr(1)], 1),
        ("ROR", vec![ror(1)], 1),
        ("BST", vec![bst(1, 0)], 1),
        ("BLD", vec![bld(1, 0)], 1),
        ("BCLR", vec![bclr(0)], 1),
        ("ADIW", vec![adiw(24, 1)], 2),
        ("SBIW", vec![sbiw(24, 1)], 2),
        ("MUL", vec![mul(1, 2)], 2),
        ("MULS", vec![muls(16, 17)], 2),
        ("MULSU", vec![mulsu(16, 17)], 2),
        ("FMUL", vec![fmul(16, 17)], 2),
        ("FMULS", vec![fmuls(16, 17)], 2),
        ("FMULSU", vec![fmulsu(16, 17)], 2),
        ("LD X", vec![ld(1, P::X, M::Plain)], 2),
        ("LD Y+", vec![ld(1, P::Y, M::Inc)], 2),
        ("LD -Z", vec![ld(1, P::Z, M::Dec)], 2),
        ("LDD", vec![ldd(1, P::Y, 5)], 2),
        ("LDS", lds_words.to_vec(), 2),
        ("ST X", vec![st(P::X, M::Plain, 1)], 2),
        ("STD", vec![std(P::Z, 3, 1)], 2),
        ("STS", sts_words.to_vec(), 2),
        ("PUSH", vec![push(1)], 2),
        ("POP", vec![pop(1)], 2),
        ("LPM", vec![lpm()], 3),
        ("LPM Z+", vec![lpm_z(1, true)], 3),
        ("IN", vec![in_(1, 0x3f)], 1),
        ("OUT", vec![out(0x1e, 1)], 1),
        ("SBI", vec![sbi(0x1e, 1)], 2),
        ("CBI", vec![cbi(0x1e, 1)], 2),
        ("BSET", vec![bset(0)], 1),
        ("NOP", vec![nop()], 1),
        ("SLEEP", vec![sleep()], 1),
        ("WDR", vec![wdr()], 1),
        ("BREAK", vec![brk()], 1),
    ];
    for (name, program, cycles) in cases {
        let mut avr = avr(&program);
        // Pointers into SRAM, so the loads and stores stay in range, and room for POP
        // below the top of the stack (SPL at data address 0x5d).
        for r in [26, 28, 30] {
            avr.set_register(r, 0x00);
            avr.set_register(r + 1, 0x02);
        }
        avr.set_data(0x5d, 0xf0);
        assert_eq!(cycles_of(&mut avr), cycles, "{name}");
    }
}
