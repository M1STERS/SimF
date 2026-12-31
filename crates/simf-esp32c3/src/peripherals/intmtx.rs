//! The interrupt matrix and the CPU's interrupt controller (TRM v1.4 chapter 8, §1.5).
//!
//! - **The matrix** (§8.3): 62 peripheral sources, each routed by its map register
//!   (offset 4·N, 5 bits) to one of CPU interrupts 1–31; 0 disconnects it (§8.3.3.3).
//!   Several sources may share one CPU interrupt: its line is their OR. INTR_STATUS_0/1
//!   show the sources' levels by source number.
//! - **The controller** (§1.5.2): each CPU interrupt is enabled (CPU_INT_ENABLE), level
//!   or edge (CPU_INT_TYPE, 1 = edge, latched on the line's rising edge) and has a
//!   priority 1–15 (CPU_INT_PRI_n at 0x114 + 4n: the register summary and esp32c3's PAC;
//!   Register 8.59's heading, 0x118 + 4n, would put PRI_31 on THRESH). It is
//!   **deliverable** while pending, enabled, its priority not 0 and at least
//!   CPU_INT_THRESH ("non-zero priority, higher or equal to the value in the threshold
//!   register", p. 44). EIP_STATUS shows the deliverable ones. A latched edge is cleared
//!   by CLEAR's bit, and while that bit is 1 no edge is latched (the TRM's "toggling":
//!   set, then cleared); a level interrupt is cleared at its source.
//! - **Taking one**: the core is offered the deliverable interrupt of highest priority,
//!   then lowest ID (p. 42), once it has been deliverable for the controller's fixed
//!   latency of 4 CPU cycles (§1.5.3.1: "CPU may execute up to 5 instructions before the
//!   preemption happens"), counted from when it became deliverable: the start of the
//!   store that made it so (a write to the controller's registers too), or a timer's
//!   event. The TRM's transient of up to 4 cycles after a write to the controller is not
//!   modeled.

use simf_mcu::Ticks;

pub(crate) const BASE: u32 = 0x600C_2000;
/// Peripheral interrupt sources (§8.3.1).
pub(crate) const SOURCES: usize = 62;

const STATUS: [u32; 2] = [0xF8, 0xFC];
const CLOCK_GATE: u32 = 0x100;
const ENABLE: u32 = 0x104;
const TYPE: u32 = 0x108;
const CLEAR: u32 = 0x10C;
const EIP_STATUS: u32 = 0x110;
/// CPU_INT_PRI_0's place (no such interrupt: its 4 bits are stored and ignored).
const PRI: u32 = 0x114;
const THRESH: u32 = 0x194;
const DATE: u32 = 0x7FC;
/// INTERRUPT_DATE (Register 8.61).
const DATE_VALUE: u32 = 0x0200_7210;

/// The controller's fixed latency, in CPU cycles (§1.5.3.1).
pub(crate) const LATENCY_CYCLES: Ticks = 4;

/// The sources SimF drives: the Wi-Fi driver's (0, WIFI_MAC), Bluetooth's (8, RWBLE), the pads (16), SPI2 (19), UART0 and UART1 (21, 22), the LEDC
/// (23), the USB-Serial-JTAG (26), RTC_CNTL (27), the RMT (28), I2C (29), the timer groups'
/// timers and watchdogs (32–35), SYSTIMER's three alarms (37–39), the ADCs (43), the GDMA's
/// channels (44–46) and SYSTEM's FROM_CPU_INTR0–3 (50–53).
pub(crate) const DRIVEN: u64 = 1
    | 1 << 8
    | 1 << 16
    | 1 << 19
    | 7 << 21
    | 7 << 26
    | 1 << 29
    | 0xF << 32
    | 0x7 << 37
    | 0xF << 43
    | 0xF << 50;

/// Table 8.3-1's names of the sources SimF's warnings name; the others (Bluetooth, GPIO_NMI, SPI1, the cache's) are warned of by number only.
fn source_name(s: usize) -> Option<&'static str> {
    Some(match s {
        15 => "UHCI0_INTR",
        16 => "GPIO_PROCPU_INTR",
        19 => "GPSPI2_INTR_2",
        20 => "I2S_INTR",
        21 => "UART_INTR (UART0)",
        22 => "UART1_INTR",
        23 => "LEDC_INTR",
        24 => "EFUSE_INTR",
        25 => "TWAI_INTR",
        26 => "USB_SERIAL_JTAG_INTR",
        28 => "RMT_INTR",
        29 => "I2C_EXT0_INTR",
        43 => "APB_ADC_INTR",
        44 => "GDMA_CH0_INTR",
        45 => "GDMA_CH1_INTR",
        46 => "GDMA_CH2_INTR",
        47 => "RSA_INTR",
        48 => "AES_INTR",
        49 => "SHA_INTR",
        54 => "ASSIST_DEBUG_INTR",
        55 => "PMS_DMA_VIO_INTR",
        56 => "PMS_IBUS_VIO_INTR",
        57 => "PMS_DBUS_VIO_INTR",
        58 => "PMS_PERI_VIO_INTR",
        59 => "PMS_PERI_VIO_SIZE_INTR",
        _ => return None,
    })
}

/// "source N (name)" for an error: Table 8.3-1's name where [`source_name`] has it, else
/// what drives a source SimF drives.
pub(crate) fn describe_source(s: u32) -> String {
    let driven = match s {
        0 => Some("the Wi-Fi driver's".to_string()),
        27 => Some("RTC_CNTL".to_string()),
        32 | 34 => Some(format!("TIMG{}'s timer T0", (s - 32) / 2)),
        33 | 35 => Some(format!("TIMG{}'s watchdog", (s - 33) / 2)),
        37..=39 => Some(format!("SYSTIMER's alarm {}", s - 37)),
        50..=53 => Some(format!("FROM_CPU_INTR{}", s - 50)),
        _ => None,
    };
    match driven.or_else(|| source_name(s as usize).map(str::to_string)) {
        Some(name) => format!("source {s}, {name}"),
        None => format!("source {s}"),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Matrix {
    map: [u8; SOURCES],
    clock_gate: u32,
    enable: u32,
    edge: u32,
    clear: u32,
    pri: [u8; 32],
    thresh: u8,
    /// The sources' levels.
    levels: u64,
    /// Each CPU interrupt's line: the OR of its sources.
    lines: u32,
    /// Latched edges.
    latched: u32,
    /// The deliverable interrupts, and since when each has been.
    deliverable: u32,
    since: [Ticks; 32],
    /// Sources warned of (mapped to an enabled interrupt but not driven).
    warned: u64,
    /// A register changed since the last [`Matrix::set_levels`].
    dirty: bool,
}

impl Default for Matrix {
    fn default() -> Self {
        Matrix {
            map: [0; SOURCES],
            clock_gate: 1,
            enable: 0,
            edge: 0,
            clear: 0,
            pri: [0; 32],
            thresh: 0,
            levels: 0,
            lines: 0,
            latched: 0,
            deliverable: 0,
            since: [0; 32],
            warned: 0,
            dirty: false,
        }
    }
}

impl Matrix {
    /// From reset, for a program made with ESP-IDF: its start-up routes the sources of the
    /// faults it guards against (two of the cache's, 36 and 61, the debug assistant's and
    /// the memory protection's), which come only from a program that does something wrong.
    /// The program did not ask for them, so SimF does not warn of them.
    pub(crate) fn for_idf() -> Matrix {
        Matrix {
            warned: 1 << 36 | 1 << 54 | 0b111 << 56 | 1 << 61,
            ..Matrix::default()
        }
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            o if o < 4 * SOURCES as u32 => u32::from(self.map[(o / 4) as usize]),
            o if o == STATUS[0] => self.levels as u32,
            o if o == STATUS[1] => (self.levels >> 32) as u32,
            CLOCK_GATE => self.clock_gate,
            ENABLE => self.enable,
            TYPE => self.edge,
            CLEAR => self.clear,
            EIP_STATUS => self.deliverable,
            o if (PRI..THRESH).contains(&o) => u32::from(self.pri[((o - PRI) / 4) as usize]),
            THRESH => u32::from(self.thresh),
            DATE => DATE_VALUE,
            _ => return None,
        })
    }

    /// A write at `now`; the warnings it gives, if it routes a source SimF does not
    /// drive to an interrupt that could be taken.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Vec<String> {
        match offset {
            o if o < 4 * SOURCES as u32 => self.map[(o / 4) as usize] = (value & 0x1f) as u8,
            CLOCK_GATE => self.clock_gate = value & 1,
            ENABLE => self.enable = value,
            TYPE => self.edge = value,
            CLEAR => {
                self.clear = value;
                self.latched &= !value;
            }
            o if (PRI..THRESH).contains(&o) => {
                self.pri[((o - PRI) / 4) as usize] = (value & 0xf) as u8
            }
            THRESH => self.thresh = (value & 0xf) as u8,
            _ => return Vec::new(), // read only, or not a register
        }
        self.dirty = true;
        self.set_levels(now, self.levels);
        self.undriven()
    }

    /// The sources' levels from `now` on.
    pub(crate) fn set_levels(&mut self, now: Ticks, levels: u64) {
        // Nothing to do when neither the levels nor the registers changed.
        if levels == self.levels && !self.dirty {
            return;
        }
        self.dirty = false;
        self.levels = levels;
        let mut lines = 0u32;
        for (s, &n) in self.map.iter().enumerate() {
            if n != 0 && levels >> s & 1 != 0 {
                lines |= 1 << n;
            }
        }
        let rising = lines & !self.lines;
        self.lines = lines;
        self.latched |= rising & self.edge & !self.clear;
        let pending = (self.lines & !self.edge) | (self.latched & self.edge);
        let mut deliverable = 0;
        for n in 1..32 {
            let p = self.pri[n];
            if pending >> n & 1 != 0 && self.enable >> n & 1 != 0 && p != 0 && p >= self.thresh {
                deliverable |= 1 << n;
            }
        }
        for n in 1..32 {
            if deliverable >> n & 1 != 0 && self.deliverable >> n & 1 == 0 {
                self.since[n] = now;
            }
        }
        self.deliverable = deliverable;
    }

    /// The interrupt the core is offered at `now`, with `latency` ticks of latency: of
    /// those deliverable that long, the highest priority, then the lowest ID.
    pub(crate) fn interrupt(&self, now: Ticks, latency: Ticks) -> Option<u32> {
        if self.deliverable == 0 {
            return None;
        }
        let mut best: Option<usize> = None;
        for n in 1..32 {
            if self.deliverable >> n & 1 != 0
                && self.since[n].saturating_add(latency) <= now
                && best.is_none_or(|b| self.pri[n] > self.pri[b])
            {
                best = Some(n);
            }
        }
        best.map(|n| n as u32)
    }

    /// The sources routed to CPU interrupt `n` that are high, or, if none is (an edge
    /// interrupt whose source fell), all those routed to it.
    pub(crate) fn sources_of(&self, n: u32) -> Vec<u32> {
        let routed: Vec<u32> = (0..SOURCES as u32)
            .filter(|&s| u32::from(self.map[s as usize]) == n)
            .collect();
        let high: Vec<u32> = routed
            .iter()
            .copied()
            .filter(|&s| self.levels >> s & 1 != 0)
            .collect();
        if high.is_empty() { routed } else { high }
    }

    /// When the next deliverable interrupt is due, if any is deliverable.
    pub(crate) fn next_due(&self, latency: Ticks) -> Option<Ticks> {
        (1..32)
            .filter(|n| self.deliverable >> n & 1 != 0)
            .map(|n| self.since[n].saturating_add(latency))
            .min()
    }

    /// Warnings for sources that are routed to an enabled interrupt of non-zero
    /// priority but that SimF does not drive, once each.
    fn undriven(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for (s, &n) in self.map.iter().enumerate() {
            let n = usize::from(n);
            let bit = 1u64 << s;
            if n == 0
                || self.enable >> n & 1 == 0
                || self.pri[n] == 0
                || DRIVEN & bit != 0
                || self.warned & bit != 0
            {
                continue;
            }
            self.warned |= bit;
            let name = source_name(s)
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            out.push(format!(
                "the program routed interrupt source {s}{name} to CPU interrupt {n}, but \
                 SimF does not drive that source: it never fires"
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::describe_source;

    #[test]
    fn an_error_names_each_source_simf_drives_and_table_8_3_1s_names() {
        let cases = [
            (27, "source 27, RTC_CNTL"),
            (44, "source 44, GDMA_CH0_INTR"),
            (32, "source 32, TIMG0's timer T0"),
            (33, "source 33, TIMG0's watchdog"),
            (34, "source 34, TIMG1's timer T0"),
            (35, "source 35, TIMG1's watchdog"),
            (37, "source 37, SYSTIMER's alarm 0"),
            (39, "source 39, SYSTIMER's alarm 2"),
            (50, "source 50, FROM_CPU_INTR0"),
            (53, "source 53, FROM_CPU_INTR3"),
            (21, "source 21, UART_INTR (UART0)"),
            (36, "source 36"),
        ];
        for (s, text) in cases {
            assert_eq!(describe_source(s), text);
        }
    }
}
