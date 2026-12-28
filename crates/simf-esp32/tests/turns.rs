//! What the chip does must not depend on where its runs are cut, nor on when an input is
//! given as long as its time is still to come: the scheduler cuts them where the circuit's
//! solver steps. Nor on whether the chip keeps the code it reads and skips the loops that
//! only wait: with `set_fast(false)` it runs one instruction at a time.

mod common;

use common::{CODE, US, pin};
use simf_esp32::{EN, Esp32, Firmware, VDD_INPUT};
use simf_mcu::{Change, Mcu, Ticks};

// Both cores at 240 MHz, both busy: they add to two words of the memory they share and to
// one table, drive GPIO18 and GPIO19 by what they find there, and sleep now and then. The
// first core has the edges of GPIO5 and a timer's alarm as interrupts and sends on UART0;
// the second its own timer (CCOMPARE0) and an interrupt the first one asks for. The handler
// writes down how often it ran and what it saw, with the cycle it ran at. Both call the
// ROM's crc32_le and __clzsi2, and the first reads GPIO36 by the ADC.
//
// .text
// j start
// .align 4
// .literal_position
// .org 0x340
// s32i a8, a15, 32
// l32i a8, a15, 0
// addi a8, a8, 1
// s32i a8, a15, 0
// l32i a8, a15, 4
// rsr.ccount a9
// add a9, a9, a8
// slli a8, a8, 5
// add a8, a8, a9
// l32i a9, a14, 0
// xor a8, a8, a9
// l32i a9, a14, 4
// add a8, a8, a9
// s32i a8, a15, 4
// rsr.prid a9
// bbsi a9, 5, app
// movi a8, 0x3ff44000
// l32i a9, a8, 0x44
// s32i a9, a8, 0x4c
// movi a8, 0x3ff5f000
// movi a9, 1
// s32i a9, a8, 0xa4
// movi a9, 0xe00a0c00
// s32i a9, a8, 0
// j out
// app:
// movi a8, 0x3ff000e0
// movi a9, 0
// s32i a9, a8, 0
// rsr.ccompare0 a9
// addmi a9, a9, 0x3b00
// wsr.ccompare0 a9
// out:
// l32i a8, a15, 32
// rfe
// .align 4
// second:
// movi a2, 0x40080000
// wsr.vecbase a2
// movi a14, 0x3ffb0000
// movi a15, 0x3ffb0140
// movi a2, 0
// s32i a2, a15, 0
// s32i a2, a15, 4
// movi a13, 0x3ff44000
// rsr.ccount a2
// addmi a2, a2, 0x4000
// wsr.ccompare0 a2
// movi a2, 0x240
// wsr.intenable a2
// movi a2, 0x20
// wsr.ps a2
// rsync
// movi a6, 0
// movi a5, 0x1234
// 1: l32i a2, a14, 4
// l32i a3, a14, 0
// add a5, a5, a3
// slli a4, a5, 3
// xor a5, a5, a4
// extui a4, a5, 7, 6
// addx4 a4, a4, a14
// l32i a7, a4, 0x200
// add a7, a7, a5
// s32i a7, a4, 0x200
// addi a2, a2, 3
// s32i a2, a14, 4
// addi a6, a6, 1
// extui a2, a5, 0, 9
// movi a7, 0x4000c7e8
// callx0 a7
// add a5, a5, a2
// extui a4, a6, 0, 6
// bnez a4, 2f
// movi a2, 0
// mov a3, a14
// movi a4, 16
// movi a7, 0x4005cfec
// callx0 a7
// xor a5, a5, a2
// movi a4, 0x80000
// extui a7, a5, 4, 1
// bnez a7, 3f
// s32i a4, a13, 0x08
// j 2f
// 3: s32i a4, a13, 0x0c
// 2: extui a4, a6, 0, 10
// bnez a4, 1b
// waiti 0
// j 1b
// .align 4
// start:
// movi a2, 0x40080000
// wsr.vecbase a2
// movi a14, 0x3ffb0000
// movi a15, 0x3ffb0100
// movi a2, 0x3ff00000
// movi a3, SPEED
// s32i a3, a2, 0x3c
// movi a13, 0x3ff44000
// movi a3, 0x3ff49000
// movi a4, 0x2a00
// s32i a4, a3, 0x70
// s32i a4, a3, 0x74
// s32i a4, a3, 0x6c
// movi a4, 0xc0000
// s32i a4, a13, 0x24
// movi a4, 0x8180
// s32i a4, a13, 0x9c
// movi a3, 9
// movi a4, 0x3ff00104
// s32i a3, a4, 56
// s32i a3, a4, 88
// movi a4, 0x3ff00218
// s32i a3, a4, 100
// movi a8, 0x3ff5f000
// movi a9, 170
// s32i a9, a8, 0x10
// movi a9, 0
// s32i a9, a8, 0x14
// s32i a9, a8, 0x18
// s32i a9, a8, 0x1c
// s32i a9, a8, 0x20
// movi a9, 1
// s32i a9, a8, 0x98
// movi a9, 0xe00a0c00
// s32i a9, a8, 0
// movi a3, 0x40080000 + second
// s32i a3, a2, 0x38
// movi a3, 1
// s32i a3, a2, 0x30
// movi a3, 0
// s32i a3, a2, 0x2c
// s32i a3, a2, 0x34
// movi a4, 0x200
// wsr.intenable a4
// movi a4, 0x20
// wsr.ps a4
// rsync
// movi a6, 0
// movi a5, 77
// movi a12, 0x3ff40000
// 1: l32i a3, a14, 4
// l32i a2, a14, 0
// xor a5, a5, a3
// srli a4, a5, 5
// add a5, a5, a4
// extui a4, a5, 3, 6
// addx4 a4, a4, a14
// l32i a7, a4, 0x200
// xor a7, a7, a5
// s32i a7, a4, 0x200
// addi a2, a2, 1
// s32i a2, a14, 0
// addi a6, a6, 1
// extui a2, a5, 0, 9
// movi a7, 0x4000c7e8
// callx0 a7
// add a5, a5, a2
// extui a4, a6, 0, 5
// bnez a4, 1b
// l32i a4, a13, 0x3c
// add a5, a5, a4
// movi a2, 0
// mov a3, a14
// movi a4, 16
// movi a7, 0x4005cfec
// callx0 a7
// xor a5, a5, a2
// movi a7, 0x3ff48854
// l32i a4, a7, 0
// add a5, a5, a4
// movi a4, 0
// s32i a4, a7, 0
// movi a4, 0x80a0000
// s32i a4, a7, 0
// movi a4, 0x40000
// extui a7, a5, 2, 1
// bnez a7, 3f
// s32i a4, a13, 0x08
// j 2f
// 3: s32i a4, a13, 0x0c
// 2: extui a4, a6, 0, 8
// bnez a4, 1b
// movi a4, 1
// movi a7, 0x3ff000e0
// s32i a4, a7, 0
// s32i a5, a12, 0
// extui a4, a6, 0, 11
// bnez a4, 1b
// waiti 0
// j 1b
const SHARES: &str = "\
    060801000040f43f00f0f53f000c0ae0e000f03f000008400000fb3f4001fb3f0040f43f34120000e8c70040eccf\
    054000000800000008400000fb3f0001fb3f0000f03f0040f43f0090f43f002a000000000c00808100000401f03f\
    1802f03f00f0f53f000c0ae0980308400000f43fe8c70040eccf05405488f43f00000a0800000400e000f03f|696\
    |898f880f1b88890f881f90ea038a99b088119a88980e908830981e9a88891f90eb0357e91a8127ff92281192681\
    38126ff0c199268299125ff990846040000008124ff0c09990890f00392d93b90f013888f003000000000211fff2\
    0e713e11efff11eff0c02290f291fd11dff20ea0322d24020f01322a24020e4132c0220e6131020000c065117ff2\
    81e380e3a55d04511405530504754e044a07224805a777264803b22291e1b66502084710fffc007002a55604054d\
    cd40c023d0e1c04710bffc00700205530410aff507404cc47492d86000000493d60409456a4fa00700006e9ff210\
    4ff20e713e103fff103ff2104ff0c2339f2d103ff3103ff4103ff42631c42631d42631b4101ff499d4101ff426d2\
    70c934100ff39e432641641fffe32641981fffe92a0aa99480c0999589968997899880c1992682691fafe990831f\
    afe39e20c1339c20c0339b239d242a20040e4132c0440e6131020000c064cd5c1f2fe381e280e3055305045414a5\
    5504354e044a07224805077307264801b22290e1b6650208471eafec007002a5560404456d4fc48fd4a550c02e03\
    e2042a01071e4fec0070020553071e3fe48074a550c04490741e1fe490741e1fe507204cc37492d460000493d604\
    0745634f90c1471dcfe4907590c6040a45644f800700086dfff";

// The first core goes round a loop that only waits, with interrupts off for a part of it by
// the ROM's _xtos_set_intlevel, until a handler sets a word: an edge of GPIO5, or each fourth
// match of its timer. Then it writes an instruction of the function `patched` (one of two)
// and calls it, drives GPIO18, waits by its cycle counter and by the ROM's ets_delay_us, and
// sends a byte. With SECOND the second core sleeps and its timer wakes it to do the same.
//
// .text
// j start
// .align 4
// .literal_position
// patches: .word 0x6208a052, 0x6204a052
// .org 0x340
// s32i a8, a15, 32
// s32i a9, a15, 36
// rsr.interrupt a8
// bbci a8, 6, 1f
// rsr.ccompare0 a9
// l32i a8, a15, 8
// add a9, a9, a8
// wsr.ccompare0 a9
// l32i a8, a15, 0
// addi a8, a8, 1
// s32i a8, a15, 0
// extui a8, a8, 0, 2
// bnez a8, 1f
// movi a8, 1
// s32i a8, a14, 0
// 1: rsr.prid a9
// bbsi a9, 5, 2f
// movi a8, 0x3ff44000
// l32i a9, a8, 0x44
// beqz a9, 2f
// s32i a9, a8, 0x4c
// s32i a9, a14, 0
// 2: l32i a8, a15, 32
// l32i a9, a15, 36
// rfe
// .align 4
// patched:
// _movi a5, 1
// _addi a6, a6, 1
// _ret
// .align 4
// second:
// movi a2, 0x40080000
// wsr.vecbase a2
// movi a14, 0x3ffb0000
// movi a15, 0x3ffb0140
// movi a2, 0x2b01
// s32i a2, a15, 8
// rsr.ccount a2
// addmi a2, a2, 0x1000
// wsr.ccompare0 a2
// movi a2, 0x40
// wsr.intenable a2
// movi a2, 0x20
// wsr.ps a2
// 1: waiti 0
// j 1b
// .align 4
// start:
// movi a2, 0x40080000
// wsr.vecbase a2
// movi a14, 0x3ffb0000
// movi a15, 0x3ffb0100
// movi a2, 0x4f03
// s32i a2, a15, 8
// movi a2, 0x3ff00000
// movi a3, 2
// s32i a3, a2, 0x3c
// movi a13, 0x3ff44000
// movi a3, 0x3ff49000
// movi a4, 0x2a00
// s32i a4, a3, 0x70
// s32i a4, a3, 0x6c
// movi a4, 0x40000
// s32i a4, a13, 0x24
// movi a4, 0x8180
// s32i a4, a13, 0x9c
// movi a3, 9
// movi a4, 0x3ff00104
// s32i a3, a4, 88
// movi a3, SECOND
// beqz a3, 1f
// movi a3, 0x40080000 + second
// s32i a3, a2, 0x38
// movi a3, 1
// s32i a3, a2, 0x30
// movi a3, 0
// s32i a3, a2, 0x2c
// s32i a3, a2, 0x34
// 1: rsr.ccount a2
// addmi a2, a2, 0x2000
// wsr.ccompare0 a2
// movi a4, 0x240
// wsr.intenable a4
// movi a4, 0x20
// wsr.ps a4
// rsync
// movi a6, 0
// movi a12, 0x3ff40000
// poll:
// movi a2, 3
// movi a7, 0x4000bfdc
// callx0 a7
// mov a10, a2
// l32i a3, a14, 16
// addi a3, a3, 1
// s32i a3, a14, 16
// l32i a11, a14, 0
// addi a3, a3, -1
// s32i a3, a14, 16
// movi a3, 0
// mov a2, a10
// callx0 a7
// beqz a11, poll
// movi a3, 0
// s32i a3, a14, 0
// extui a3, a6, 0, 1
// l32r a4, patches
// bnez a3, 1f
// l32r a4, patches + 4
// 1: movi a3, 0x40080000 + patched
// s32i a4, a3, 0
// isync
// callx0 a3
// l32i a4, a14, 20
// add a4, a4, a5
// s32i a4, a14, 20
// movi a4, 0x40000
// bbci a6, 1, 1f
// s32i a4, a13, 0x08
// j 2f
// 1: s32i a4, a13, 0x0c
// 2: rsr.ccount a3
// 1: rsr.ccount a4
// sub a4, a4, a3
// movi a2, 900
// bltu a4, a2, 1b
// movi a2, 3
// movi a7, 0x40008534
// callx0 a7
// s32i a6, a12, 0
// j poll
const POLLS0: &str = "\
    06ed00000040f43f000008400000fb3f4001fb3f012b0000000008400000fb3f0001fb3f034f00000000f03f0040\
    f43f0090f43f002a000000000400808100000401f03f8c0308400000f43fdcbf0040800308400000040034850040\
    52a0086252a00462|732|898f999f80e20367681990f003882f8a9990f013880f1b88890f808014cc380c18826e0\
    090eb0357e90d8126ff9228118c49926813926e00888f989f0030000052a00162c601800000000000211fff20e71\
    3e11efff11eff211fff292f20ea0322d21020f0134c0220e4132c0220e61300700046feff00002118ff20e713e11\
    7fff117ff2118ff292f2117ff0c2339f2d117ff3117ff4117ff42631c42631b4116ff499d4116ff426d270c93411\
    5ff3264160c038cd33113ff39e20c1339c20c0339b239d220ea0322d22020f01342a24040e4132c0440e61310200\
    062a000c10aff0c32710affc00700ad02384e1b33394eb80e0b33394e32a000a02a20c0070016dbfd0c03390e603\
    0044104ff5623004103ff31fffe426300002000c00300485e5a44495e41fbfe176604492d460000493d30ea0340e\
    a033044c022a3842734f30c3271f5fec00700690c86e4ff";

/// The same, with SECOND.
const POLLS1: &str = "\
    06ed00000040f43f000008400000fb3f4001fb3f012b0000000008400000fb3f0001fb3f034f00000000f03f0040\
    f43f0090f43f002a000000000400808100000401f03f8c0308400000f43fdcbf0040800308400000040034850040\
    52a0086252a00462|732|898f999f80e20367681990f003882f8a9990f013880f1b88890f808014cc380c18826e0\
    090eb0357e90d8126ff9228118c49926813926e00888f989f0030000052a00162c601800000000000211fff20e71\
    3e11efff11eff211fff292f20ea0322d21020f0134c0220e4132c0220e61300700046feff00002118ff20e713e11\
    7fff117ff2118ff292f2117ff0c2339f2d117ff3117ff4117ff42631c42631b4116ff499d4116ff426d270c93411\
    5ff3264160c138cd33113ff39e20c1339c20c0339b239d220ea0322d22020f01342a24040e4132c0440e61310200\
    062a000c10aff0c32710affc00700ad02384e1b33394eb80e0b33394e32a000a02a20c0070016dbfd0c03390e603\
    0044104ff5623004103ff31fffe426300002000c00300485e5a44495e41fbfe176604492d460000493d30ea0340e\
    a033044c022a3842734f30c3271f5fec00700690c86e4ff";

/// The code of a program above, where `|n|` stands for `n` zeros.
fn code(text: &str) -> String {
    text.split('|')
        .enumerate()
        .map(|(k, part)| {
            if k % 2 == 1 {
                "00".repeat(part.parse().unwrap())
            } else {
                part.to_string()
            }
        })
        .collect()
}

fn chip(text: &str, fast: bool) -> Esp32 {
    let flash = common::flash(&code(text), 0);
    let mut chip = Esp32::new(&Firmware::new(flash, None).unwrap()).unwrap();
    chip.set_fast(fast);
    chip.set_analog_source(|at| [(at % 1_000_003) as f64 * 3e-6; 18]);
    chip
}

/// xorshift64.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// All a program can see of the chip, and all it told.
#[derive(Debug, PartialEq, Clone, Default)]
struct Seen {
    now: Ticks,
    cores: Vec<Vec<u32>>,
    cycles: Vec<u64>,
    memory: Vec<u8>,
    changes: Vec<Change>,
    events: Vec<(Ticks, String)>,
    warnings: Vec<(Ticks, String)>,
}

fn look(chip: &Esp32, told: &Seen) -> Seen {
    let core = |k: usize| {
        let cpu = chip.cpu(k);
        let state = [cpu.pc(), cpu.ps(), u32::from(cpu.is_waiting())];
        let special = (0..=255).filter_map(|r| cpu.special(r));
        let f = (0..16).map(|n| cpu.f(n).to_bits());
        state
            .into_iter()
            .chain((0..64).map(|n| cpu.a(n)))
            .chain(special)
            .chain(f)
            .collect()
    };
    let ram = (0x3ffa_e000..0x4000_0000).chain(CODE..CODE + 0x2000);
    Seen {
        now: chip.now(),
        cores: vec![core(0), core(1)],
        cycles: vec![chip.cpu(0).cycle(), chip.cpu(1).cycle()],
        memory: ram.map(|a| chip.peek(a).unwrap()).collect(),
        ..told.clone()
    }
}

/// How a run is cut and when its inputs are given.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cuts {
    /// Not cut, all inputs given at the start.
    None,
    /// Cut at random, the inputs given from time to time.
    Random,
    /// As short as can be, each input as late as can be.
    Short,
}

/// Runs `chip` to each of `stops`, with these inputs (time, input, level).
fn go(
    mut chip: Esp32,
    inputs: &[(Ticks, usize, bool)],
    stops: &[Ticks],
    cuts: Cuts,
    r: &mut Random,
) -> Vec<Seen> {
    let mut told = Seen::default();
    let mut given = 0;
    let mut out = Vec::new();
    for &stop in stops {
        while chip.now() < stop {
            let now = chip.now();
            let until = match cuts {
                Cuts::None => stop,
                Cuts::Random => {
                    let most = 1 << r.below(15);
                    now + 1 + r.below(most)
                }
                Cuts::Short => now + 1 + r.below(3),
            };
            let until = until.min(stop);
            let known = match cuts {
                Cuts::None => Ticks::MAX,
                Cuts::Random => now + r.below(3000),
                Cuts::Short => now,
            };
            while let Some(&(at, input, high)) = inputs.get(given).filter(|i| i.0 <= known) {
                chip.set_input(input, high, at);
                given += 1;
            }
            // An input before where it then is sends it back, as the scheduler does.
            let before = chip.clone();
            chip.run(until).unwrap();
            // (With all that change at that same tick: together is not one after the other.)
            if let Some(&(at, ..)) = inputs.get(given)
                && at < chip.earliest_input()
            {
                chip = before;
                while let Some(&(at, input, high)) = inputs.get(given).filter(|i| i.0 == at) {
                    chip.set_input(input, high, at);
                    given += 1;
                }
                continue;
            }
            assert_eq!(chip.sample_needed(), None);
            let had = told.changes.len();
            chip.take_changes(&mut told.changes);
            assert!(told.changes.is_sorted_by_key(|c| c.ticks));
            assert!(told.changes[had..].iter().all(|c| c.ticks <= chip.now()));
            assert!(chip.now() >= now);
            chip.take_events(&mut told.events);
            chip.take_warnings(&mut told.warnings);
        }
        out.push(look(&chip, &told));
    }
    out
}

fn compare(program: &str, inputs: &[(Ticks, usize, bool)], stops: &[Ticks], seed: u64) {
    let mut r = Random(seed);
    let whole = go(chip(program, true), inputs, stops, Cuts::None, &mut r);
    for (cuts, fast) in [
        (Cuts::None, false),
        (Cuts::Random, true),
        (Cuts::Random, false),
        (Cuts::Short, true),
    ] {
        let cut = go(chip(program, fast), inputs, stops, cuts, &mut r);
        for (a, b) in whole.iter().zip(&cut) {
            let at = a.now;
            let how = format!("seed {seed}, {cuts:?}, fast {fast}, by {at}");
            // (The first difference is enough to read.)
            let first = a.changes.iter().zip(&b.changes).find(|(a, b)| a != b);
            assert_eq!(first, None, "{how}");
            assert_eq!(a.changes.len(), b.changes.len(), "{how}: the pins' changes");
            assert_eq!(a.events, b.events, "{how}");
            assert_eq!(a.cycles, b.cycles, "{how}: the cycles");
            assert_eq!(a.cores, b.cores, "{how}: the registers");
            assert_eq!(a.warnings, b.warnings, "{how}");
            assert_eq!(a.now, b.now, "{how}: the time");
            assert!(a == b, "{how}: the memory");
        }
    }
}

/// Edges at random times, some at the same tick on two inputs.
fn edges(r: &mut Random, inputs: &[usize], until: Ticks, gap: u64) -> Vec<(Ticks, usize, bool)> {
    let mut levels = vec![true; inputs.len()];
    let mut at = 100;
    let mut out: Vec<(Ticks, usize, bool)> = Vec::new();
    while at < until {
        let k = r.below(inputs.len() as u64) as usize;
        // (Two changes of one input at one tick are one.)
        if !out.iter().rev().any(|i| (i.0, i.1) == (at, inputs[k])) {
            levels[k] = !levels[k];
            out.push((at, inputs[k], levels[k]));
        }
        if r.below(5) != 0 {
            at += 1 + r.below(gap);
        }
    }
    out
}

/// A word of the memory seen.
fn word(seen: &Seen, address: u32) -> u32 {
    let at = (address - 0x3ffa_e000) as usize;
    u32::from_le_bytes(seen.memory[at..at + 4].try_into().unwrap())
}

#[test]
fn two_busy_cores_do_the_same_however_their_runs_are_cut() {
    for seed in 1..=2 {
        let mut r = Random(seed * 0x9e37_79b9);
        let stops: Vec<_> = (0..4)
            .map(|k| (300 + 700 * k) * US + r.below(4000))
            .collect();
        let inputs = edges(&mut r, &[pin(5), pin(4)], *stops.last().unwrap(), 20_000);
        compare(SHARES, &inputs, &stops, seed);
    }
    // Resets as well, by EN and as VDD falls (the detector is off: only a warning).
    for seed in 20..=21 {
        let mut r = Random(seed * 0x9e37_79b9);
        let stops: Vec<_> = (1..4).map(|k| 900 * k * US + r.below(4000)).collect();
        let mut inputs = edges(
            &mut r,
            &[pin(5), EN, VDD_INPUT],
            *stops.last().unwrap(),
            90_000,
        );
        inputs.sort_by_key(|i| i.0);
        compare(SHARES, &inputs, &stops, seed);
    }
    // They were busy, and both handlers ran.
    let mut r = Random(1);
    let inputs = edges(&mut r, &[pin(5), pin(4)], 2000 * US, 20_000);
    let seen = go(
        chip(SHARES, true),
        &inputs,
        &[2000 * US],
        Cuts::None,
        &mut r,
    )
    .remove(0);
    let [ones, threes, first, second] = [0, 4, 0x100, 0x140].map(|o| word(&seen, 0x3ffb_0000 + o));
    assert!(ones > 5_000 && threes > 15_000, "{ones} {threes}");
    assert!(first > 20 && second > 20, "{first} {second}");
    assert!(seen.changes.len() > 100 && !seen.events.is_empty());
}

/// A program that polls: parts of its wait are skipped, up to an interrupt or an event.
#[test]
fn a_loop_that_waits_does_the_same_skipped_or_not() {
    for (seed, program) in (1..=3).zip([POLLS0, POLLS1].into_iter().cycle()) {
        let mut r = Random(seed * 0x9e37_79b9);
        let stops: Vec<_> = (1..5).map(|k| 700 * k * US + r.below(4000)).collect();
        let last = *stops.last().unwrap();
        let mut inputs = edges(&mut r, &[pin(5), pin(4)], last, 200_000);
        if seed % 3 == 0 {
            inputs = edges(&mut r, &[pin(5), EN, VDD_INPUT], last, 300_000);
        }
        compare(program, &inputs, &stops, seed);
    }
    // It was woken by its timer and by the pin, and both forms of `patched` ran.
    let mut r = Random(1);
    let inputs = edges(&mut r, &[pin(5), pin(4)], 2000 * US, 200_000);
    for (program, second) in [(POLLS0, false), (POLLS1, true)] {
        let seen = go(
            chip(program, true),
            &inputs,
            &[2000 * US],
            Cuts::None,
            &mut r,
        )
        .remove(0);
        let [timer, sum, woken] = [0x100, 20, 0x140].map(|o| word(&seen, 0x3ffb_0000 + o));
        assert!(timer > 15 && sum > 40 && sum % 8 != 1, "{timer} {sum}");
        assert_eq!(woken > 30, second, "{woken}");
        assert!(seen.changes.len() > 5 && seen.events.len() > 5);
    }
}

/// So that the test above does not compare the plain way with itself. After a reset too. The
/// timer here comes every 1.1 ms (0x40003 cycles, not 0x4f03), about as an RTOS's tick.
#[test]
fn most_of_a_wait_is_skipped() {
    assert_eq!(POLLS0.matches("034f0000").count(), 1);
    let program = POLLS0.replace("034f0000", "03000400");
    // (A run ends at each change of a pin, until it is taken.)
    let run = |chip: &mut Esp32, until: Ticks| {
        while chip.now() < until {
            chip.run(until).unwrap();
            chip.take_changes(&mut Vec::new());
        }
    };
    let mut chip = chip(&program, true);
    run(&mut chip, 20_000 * US);
    let before = chip.waited();
    let share = before as f64 / chip.cpu(0).cycle() as f64;
    assert!((0.5..1.0).contains(&share), "{share}");
    // (The cores count their cycles from 0 again.)
    chip.set_input(EN, false, 20_100 * US);
    chip.set_input(EN, true, 20_200 * US);
    run(&mut chip, 24_000 * US);
    let share = (chip.waited() - before) as f64 / chip.cpu(0).cycle() as f64;
    assert!((0.5..1.0).contains(&share), "{share} after a reset");
    let mut plain = self::chip(&program, false);
    run(&mut plain, 1_000 * US);
    assert_eq!(plain.waited(), 0);
}
