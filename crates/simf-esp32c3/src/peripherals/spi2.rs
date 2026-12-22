//! GP-SPI2 as a master, its transfers controlled by the CPU (TRM v1.4 chapter 27,
//! `0x6002_4000`): FSPICLK, FSPID (MOSI), FSPIQ (MISO) and FSPICS0–5 through the GPIO
//! matrix (output signals 63, 65, 68–73; input 64).
//!
//! - **The clock** (§27.7, Registers 27.12, 27.13): the module clock is PLL_F80M_CLK
//!   (6 ticks a cycle) with CLK_GATE's MST_CLK_SEL, else XTAL_CLK (12 ticks), and needs
//!   CLK_EN and MST_CLK_ACTIVE (warned of if clear: the transfer does not run).
//!   SPI_CLK is it divided by (CLKCNT_N + 1)(CLKDIV_PRE + 1), or itself with
//!   CLK_EQU_SYSCLK. Each SPI_CLK cycle's leading edge is at its count 0 and its
//!   trailing edge at count CLKCNT_H + 1 (half a module cycle with CLK_EQU_SYSCLK):
//!   the TRM gives no duty, an assumption that gives 50 % with the values it asks for.
//! - **A transfer** starts when SPI_USR is set, with the registers as they are then
//!   (SPI_UPDATE takes effect at once and reads 0): CS falls at the store's tick; the
//!   phases follow (§27.5.8): CMD (COMMAND_BITLEN + 1 bits of COMMAND_VALUE, its low
//!   byte first), ADDR (ADDR_BITLEN + 1 bits from the top of USR_ADDR_VALUE), DUMMY
//!   (DUMMY_CYCLELEN + 1 cycles, without clock with USR_DUMMY_IDLE) and the data,
//!   MS_DATA_BITLEN + 1 bits out of W0–W15 (USR_MOSI) and into them (USR_MISO) at once
//!   in full duplex, byte 0 being W0[7:0] (§27.5.5.1); W8–W15 with the HIGHPART bits.
//!   WR_BIT_ORDER and RD_BIT_ORDER choose MSB or LSB first. The bytes sent are those of
//!   W0–W15 when USR is set.
//! - **The modes** (Table 27.7-1): SPI_CLK idles at CK_IDLE_EDGE; CPHA is CK_OUT_EDGE xor
//!   CK_IDLE_EDGE. CPHA 0: the first bit is on MOSI when CS falls, each bit is sampled
//!   on the leading edge and the next one shifted out on the trailing edge; CPHA 1:
//!   shifted out on the leading edge and sampled on the trailing one. MISO is read at
//!   the latch edge's tick (DIN_MODE 0, no delay).
//! - **CS** (§27.6): the first latch edge comes 0.5 SPI_CLK cycles after CS falls, or
//!   (CS_SETUP_TIME + 1.5) with CS_SETUP; CS rises 0.5 cycles after the last one, or
//!   (CS_HOLD_TIME + 1.5) with CS_HOLD (the TRM's formulas; its PREP-state wording
//!   differs). CS_KEEP_ACTIVE keeps it low; CSx_DIS leaves CSx high; MASTER_CS_POL
//!   inverts it. USR clears and TRANS_DONE (DMA_INT_RAW bit 12) sets when CS rises,
//!   or would. MOSI keeps its last bit after a transfer (low before the first).
//! - Not modeled, warned of when a transfer starts with them: slave mode, DMA, the
//!   dual, quad and QPI modes, the 3-line mode (SIO), the input and output delays
//!   (DIN_MODE, DOUT_MODE), and half duplex with both MOSI and MISO (SimF does both at
//!   once). Q_POL, D_POL, HOLD_POL and WP_POL are stored only.

use std::collections::VecDeque;

use simf_mcu::Ticks;

use super::uart::Line;

pub(crate) const BASE: u32 = 0x6002_4000;
/// The interrupt matrix's source (GPSPI2_INTR_2, Table 8.3-1).
pub(crate) const SOURCE: u32 = 19;
/// The GPIO matrix's signals (Table 5.11-1).
pub(crate) const CLK: usize = 63;
pub(crate) const MISO: usize = 64;
pub(crate) const MOSI: usize = 65;
pub(crate) const CS0: usize = 68;
/// CS0–CS5.
pub(crate) const CS: usize = 6;

const CMD: u32 = 0x00;
const ADDR: u32 = 0x04;
const CTRL: u32 = 0x08;
const CLOCK: u32 = 0x0C;
const USER: u32 = 0x10;
const USER1: u32 = 0x14;
const USER2: u32 = 0x18;
const MS_DLEN: u32 = 0x1C;
const MISC: u32 = 0x20;
const DIN_MODE: u32 = 0x24;
const DOUT_MODE: u32 = 0x2C;
const DMA_CONF: u32 = 0x30;
const DMA_INT_ENA: u32 = 0x34;
const DMA_INT_CLR: u32 = 0x38;
const DMA_INT_RAW: u32 = 0x3C;
const DMA_INT_ST: u32 = 0x40;
const W0: u32 = 0x98;
const SLAVE: u32 = 0xE0;
const CLK_GATE: u32 = 0xE8;
const DATE: u32 = 0xF0;

/// The registers stored as written, with their reset values (Registers 27.1–27.37).
const STORED: [(u32, u32); 15] = [
    (ADDR, 0),
    (CTRL, 0x003C_0000),
    (CLOCK, 0x8000_3043),
    (USER, 0x8000_00C0),
    (USER1, 0xB841_0007),
    (USER2, 0x7800_0000),
    (MS_DLEN, 0),
    (MISC, 0x3E),
    (DIN_MODE, 0),
    (0x28, 0), // DIN_NUM
    (DOUT_MODE, 0),
    (DMA_CONF, 0),
    (DMA_INT_ENA, 0),
    (SLAVE, 0x0280_0000),
    (CLK_GATE, 0),
];

const USR: u32 = 1 << 24;
const TRANS_DONE: u32 = 1 << 12;

// USER's bits.
const DOUTDIN: u32 = 1 << 0;
const QPI_MODE: u32 = 1 << 3;
const CS_HOLD: u32 = 1 << 6;
const CS_SETUP: u32 = 1 << 7;
const CK_OUT_EDGE: u32 = 1 << 9;
const FWRITE: u32 = 3 << 12;
const SIO: u32 = 1 << 17;
const MISO_HIGHPART: u32 = 1 << 24;
const MOSI_HIGHPART: u32 = 1 << 25;
const DUMMY_IDLE: u32 = 1 << 26;
const USR_MOSI: u32 = 1 << 27;
const USR_MISO: u32 = 1 << 28;
const USR_DUMMY: u32 = 1 << 29;
const USR_ADDR: u32 = 1 << 30;
const USR_COMMAND: u32 = 1 << 31;
// CTRL's.
const F_DUAL_QUAD: u32 = 3 << 5 | 3 << 8 | 3 << 15;
const RD_BIT_ORDER: u32 = 1 << 25;
const WR_BIT_ORDER: u32 = 1 << 26;
// MISC's.
const CK_DIS: u32 = 1 << 6;
const CK_IDLE_EDGE: u32 = 1 << 29;
const CS_KEEP_ACTIVE: u32 = 1 << 30;
// CLK_GATE's.
const CLK_EN: u32 = 1 << 0;
const MST_CLK_ACTIVE: u32 = 1 << 1;
const MST_CLK_SEL: u32 = 1 << 2;

/// What happens on a line at an edge of the transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// CS's active level, on or off.
    Cs(bool),
    Clk(bool),
    Mosi(bool),
    /// MISO read for data bit `k`.
    Sample(u32),
    /// The transfer's end: USR clears and TRANS_DONE sets.
    Done,
    /// MISC changed CS's or the clock's idle level at a store.
    Refresh,
}

#[derive(Debug, Clone)]
pub(crate) struct Spi2 {
    regs: [u32; 64],
    w: [u32; 16],
    raw: u32,
    usr: bool,
    plan: VecDeque<(Ticks, Action)>,
    /// The data bits the transfer sends, and how many it takes in.
    sent: Vec<u8>,
    received: Vec<u8>,
    bits: u32,
    clk: bool,
    mosi: bool,
    cs_active: bool,
    /// The output signals' levels last shown: CLK, MOSI, CS0–CS5.
    shown: [Option<bool>; 8],
}

/// What [`Spi2::fire`] did.
#[derive(Debug, Default)]
pub(crate) struct Fired {
    pub(crate) output: bool,
    pub(crate) log: Vec<String>,
}

impl Spi2 {
    /// Whether a transfer is under way.
    pub(crate) fn busy(&self) -> bool {
        !self.plan.is_empty()
    }

    pub(crate) fn reset() -> Self {
        let mut regs = [0; 64];
        for &(offset, value) in &STORED {
            regs[offset as usize / 4] = value;
        }
        let mut spi = Spi2 {
            regs,
            w: [0; 16],
            raw: 0,
            usr: false,
            plan: VecDeque::new(),
            sent: Vec::new(),
            received: Vec::new(),
            bits: 0,
            clk: false,
            mosi: false,
            cs_active: false,
            shown: [None; 8],
        };
        spi.shown = spi.outputs();
        spi
    }

    fn reg(&self, offset: u32) -> u32 {
        self.regs[offset as usize / 4]
    }

    pub(crate) fn int_st(&self) -> u32 {
        self.raw & self.reg(DMA_INT_ENA)
    }

    /// Output signal `s`'s level, if SPI2 drives it.
    pub(crate) fn level(&self, s: usize) -> Option<bool> {
        let misc = self.reg(MISC);
        match s {
            CLK => Some(self.clk),
            MOSI => Some(self.mosi),
            _ if (CS0..CS0 + CS).contains(&s) => {
                let x = s - CS0;
                if misc >> x & 1 != 0 {
                    return Some(true);
                }
                let pol = misc >> (7 + x) & 1 != 0;
                // Active low, inverted by MASTER_CS_POL.
                Some(!self.cs_active ^ pol)
            }
            _ => None,
        }
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            CMD => u32::from(self.usr) << 24 | self.cmd_bitlen(),
            DMA_INT_RAW => self.raw,
            DMA_INT_CLR => 0,
            DMA_INT_ST => self.int_st(),
            o if (W0..W0 + 64).contains(&o) => self.w[(o - W0) as usize / 4],
            0xE4 => 0, // SLAVE1: slave only
            DATE => 0x0200_7220,
            o if STORED.iter().any(|s| s.0 == o) => self.reg(o),
            _ => return None,
        })
    }

    fn cmd_bitlen(&self) -> u32 {
        self.regs[CMD as usize / 4] & 0x3_FFFF
    }

    /// A store at `now`: the warnings it gives.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Vec<String> {
        match offset {
            CMD => {
                self.regs[CMD as usize / 4] = value & 0x3_FFFF;
                if value & USR != 0 {
                    return self.start(now);
                }
            }
            DMA_INT_CLR | DMA_INT_RAW => self.raw &= !value,
            o if (W0..W0 + 64).contains(&o) => self.w[(o - W0) as usize / 4] = value,
            DATE | DMA_INT_ST | 0xE4 => {}
            o => {
                if STORED.iter().any(|s| s.0 == o) {
                    self.regs[o as usize / 4] = value;
                }
                if o == MISC {
                    // CS and the idle clock follow at once, between transfers.
                    if !self.usr {
                        self.clk = value & CK_IDLE_EDGE != 0;
                    }
                    if self.outputs() != self.shown {
                        self.plan.push_front((now, Action::Refresh));
                    }
                }
            }
        }
        Vec::new()
    }

    /// Byte `k` of the data buffer from `base` (0, or 32 for W8–W15), wrapping.
    fn byte(&self, highpart: bool, k: usize) -> u8 {
        let (base, size) = if highpart { (32, 32) } else { (0, 64) };
        let i = base + k % size;
        (self.w[i / 4] >> (8 * (i % 4))) as u8
    }

    fn set_byte(&mut self, highpart: bool, k: usize, b: u8) {
        let (base, size) = if highpart { (32, 32) } else { (0, 64) };
        let i = base + k % size;
        let shift = 8 * (i % 4);
        self.w[i / 4] = self.w[i / 4] & !(0xFF << shift) | u32::from(b) << shift;
    }

    /// SPI_USR set at `now`: plans the transfer.
    fn start(&mut self, now: Ticks) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.usr {
            warnings.push(
                "the program set SPI2's USR while a transfer was running: SimF ignores it"
                    .to_string(),
            );
            return warnings;
        }
        let (user, ctrl, misc, gate) = (
            self.reg(USER),
            self.reg(CTRL),
            self.reg(MISC),
            self.reg(CLK_GATE),
        );
        let unmodeled = |what: &str| {
            format!("the program started an SPI2 transfer in {what}, which SimF does not model")
        };
        if gate & (CLK_EN | MST_CLK_ACTIVE) != CLK_EN | MST_CLK_ACTIVE {
            warnings.push(
                "the program started an SPI2 transfer with its clock off (CLK_GATE's CLK_EN or \
                 MST_CLK_ACTIVE clear): nothing happens"
                    .to_string(),
            );
            return warnings;
        }
        if self.reg(SLAVE) & 1 << 26 != 0 {
            warnings.push(unmodeled("slave mode"));
            return warnings;
        }
        if self.reg(DMA_CONF) & (3 << 27) != 0 {
            warnings.push(unmodeled("DMA mode"));
        }
        if ctrl & F_DUAL_QUAD != 0 || user & (FWRITE | QPI_MODE) != 0 {
            warnings.push(unmodeled("a dual, quad or QPI mode"));
        }
        if user & SIO != 0 {
            warnings.push(unmodeled("the 3-line mode (SIO)"));
        }
        if self.reg(DIN_MODE) & 0xFF != 0 || self.reg(DOUT_MODE) & 0xF != 0 {
            warnings.push(unmodeled(
                "delayed input or output timing (DIN_MODE, DOUT_MODE)",
            ));
        }
        let mosi = user & USR_MOSI != 0;
        let miso = user & USR_MISO != 0;
        if user & DOUTDIN == 0 && mosi && miso {
            warnings.push(
                "the program started a half-duplex SPI2 transfer with both USR_MOSI and \
                 USR_MISO: SimF sends and receives at once, as in full duplex"
                    .to_string(),
            );
        }

        // The clock.
        let module = if gate & MST_CLK_SEL != 0 { 6 } else { 12 };
        let clock = self.reg(CLOCK);
        let (period, trail) = if clock & 1 << 31 != 0 {
            (module, module / 2)
        } else {
            let n = u64::from(clock >> 12 & 0x3F) + 1;
            let pre = u64::from(clock >> 18 & 0xF) + 1;
            let h = u64::from(clock >> 6 & 0x3F) + 1;
            (module * n * pre, module * pre * h.min(n - 1).max(1))
        };
        let idle = misc & CK_IDLE_EDGE != 0;
        let cpha = (user & CK_OUT_EDGE != 0) != idle;
        let clocked = misc & CK_DIS == 0;

        // The bits: (level out, if any; whether the clock runs; data bit sampled).
        let lsb_out = ctrl & WR_BIT_ORDER != 0;
        let mut cycles: Vec<(Option<bool>, bool, Option<u32>)> = Vec::new();
        if user & USR_COMMAND != 0 {
            let len = (self.reg(USER2) >> 28 & 0xF) + 1;
            let value = self.reg(USER2) & 0xFFFF;
            let bytes = [value as u8, (value >> 8) as u8];
            for i in 0..len {
                let b = bytes[(i / 8) as usize];
                let k = if lsb_out { i % 8 } else { 7 - i % 8 };
                cycles.push((Some(b >> k & 1 != 0), true, None));
            }
        }
        if user & USR_ADDR != 0 {
            let len = (self.reg(USER1) >> 27 & 0x1F) + 1;
            let value = self.reg(ADDR);
            for i in 0..len {
                let b = (value >> (24 - 8 * (i / 8))) as u8;
                let k = if lsb_out { i % 8 } else { 7 - i % 8 };
                cycles.push((Some(b >> k & 1 != 0), true, None));
            }
        }
        if user & USR_DUMMY != 0 {
            let len = (self.reg(USER1) & 0xFF) + 1;
            for _ in 0..len {
                cycles.push((None, user & DUMMY_IDLE == 0, None));
            }
        }
        self.bits = 0;
        self.sent.clear();
        self.received.clear();
        if mosi || miso {
            let len = (self.reg(MS_DLEN) & 0x3_FFFF) + 1;
            let highpart = user & MOSI_HIGHPART != 0;
            for k in 0..len {
                let out = mosi.then(|| {
                    let b = self.byte(highpart, (k / 8) as usize);
                    let j = if lsb_out { k % 8 } else { 7 - k % 8 };
                    b >> j & 1 != 0
                });
                cycles.push((out, true, miso.then_some(k)));
            }
            if mosi {
                self.sent = (0..len.div_ceil(8))
                    .map(|i| self.byte(highpart, i as usize))
                    .collect();
            }
            if miso {
                self.bits = len;
                self.received = vec![0; len.div_ceil(8) as usize];
            }
        }

        // Their edges: the first latch edge after CS's setup, then one a period.
        let usr1 = self.reg(USER1);
        let half = period / 2;
        let setup = if user & CS_SETUP != 0 {
            period * u64::from(usr1 >> 17 & 0x1F) + period + half
        } else {
            half
        };
        let hold = if user & CS_HOLD != 0 {
            period * u64::from(usr1 >> 22 & 0x1F) + period + half
        } else {
            half
        };
        let mut plan = vec![(now, Action::Cs(true))];
        let first_latch = now + setup;
        for (i, &(out, runs, sample)) in cycles.iter().enumerate() {
            let latch = first_latch + period * i as u64;
            let (lead, trailing) = if cpha {
                (latch - trail, latch)
            } else {
                (latch, latch + trail)
            };
            if let Some(level) = out {
                // CPHA 0: the first bit before the first edge, the others on the
                // trailing edge before them; CPHA 1: on the leading edge.
                let at = if cpha {
                    lead
                } else if i == 0 {
                    now
                } else {
                    lead - (period - trail)
                };
                plan.push((at, Action::Mosi(level)));
            }
            if runs && clocked {
                plan.push((lead, Action::Clk(!idle)));
                plan.push((trailing, Action::Clk(idle)));
            }
            if let Some(k) = sample {
                plan.push((latch, Action::Sample(k)));
            }
        }
        let last_latch = first_latch + period * (cycles.len().max(1) as u64 - 1);
        let end = last_latch + hold;
        if misc & CS_KEEP_ACTIVE == 0 {
            plan.push((end, Action::Cs(false)));
        }
        plan.push((end, Action::Done));
        // In time order; on one tick, as planned.
        plan.sort_by_key(|p| p.0);
        self.plan = plan.into();
        self.usr = true;
        self.clk = idle;
        warnings
    }

    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.plan.front().map(|p| p.0)
    }

    /// Runs what is due at `at`, reading MISO from `miso`.
    pub(crate) fn fire(&mut self, at: Ticks, miso: &impl Line) -> Fired {
        let mut fired = Fired::default();
        let rd_lsb = self.reg(CTRL) & RD_BIT_ORDER != 0;
        let highpart = self.reg(USER) & MISO_HIGHPART != 0;
        while let Some(&(t, action)) = self.plan.front() {
            if t > at {
                break;
            }
            self.plan.pop_front();
            match action {
                Action::Cs(active) => self.cs_active = active,
                Action::Clk(level) => self.clk = level,
                Action::Mosi(level) => self.mosi = level,
                Action::Sample(k) => {
                    let j = if rd_lsb { k % 8 } else { 7 - k % 8 };
                    let i = (k / 8) as usize;
                    self.received[i] |= u8::from(miso.level(t)) << j;
                    if k % 8 == 7 || k + 1 == self.bits {
                        self.set_byte(highpart, i, self.received[i]);
                    }
                }
                Action::Done => {
                    self.usr = false;
                    self.raw |= TRANS_DONE;
                    fired.log.push(self.describe());
                }
                Action::Refresh => {}
            }
        }
        let outputs = self.outputs();
        fired.output = outputs != self.shown;
        self.shown = outputs;
        fired
    }

    /// The output signals' levels: CLK, MOSI, CS0–CS5.
    fn outputs(&self) -> [Option<bool>; 8] {
        let mut out = [None; 8];
        out[0] = self.level(CLK);
        out[1] = self.level(MOSI);
        for x in 0..CS {
            out[2 + x] = self.level(CS0 + x);
        }
        out
    }

    /// The transfer's event: what it sent and received.
    fn describe(&self) -> String {
        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        match (self.sent.is_empty(), self.received.is_empty()) {
            (false, false) => format!(
                "SPI2 sent {}, received {}",
                hex(&self.sent),
                hex(&self.received)
            ),
            (false, true) => format!("SPI2 sent {}", hex(&self.sent)),
            (true, false) => format!("SPI2 received {}", hex(&self.received)),
            (true, true) => "SPI2 transfer without data".to_string(),
        }
    }
}
