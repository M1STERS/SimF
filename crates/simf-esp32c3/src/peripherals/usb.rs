//! The USB-Serial-JTAG's serial side (TRM v1.4 chapter 30, Registers 30.1, 30.6,
//! 30.16–30.19), as a host sees it (E12).
//!
//! - **A host connected** (the default, [`Options::usb`](super::Options)): a SOF frame
//!   every millisecond, as USB full speed frames are (the TRM gives no rate), sets
//!   SOF_INT_RAW from the start and again after INT_CLR clears it, at the next frame. The
//!   host reads at once: the bytes written to EP1 are sent when WR_DONE is written or at
//!   the 64th byte, each an event at that time, and the buffer is free again.
//! - **No host**: no frame, nothing read. The buffer holds 64 bytes; once full, it is
//!   no longer free and a byte written is lost.
//! - **Bytes from the host** (§30.3.2), given with [`UsbSerialJtag::typed`]: they come in
//!   packets of up to 64, each only once the chip's buffer is free. The TRM does not say
//!   when the host tries: here at the first frame after the bytes were typed and the last
//!   packet was read whole. OUT_EP_DATA_AVAIL is 1 while the buffer holds an unread byte,
//!   which a read of EP1 takes (0 when there is none); each packet sets
//!   SERIAL_OUT_RECV_PKT_INT_RAW. While the chip is in light sleep or held in reset the
//!   host keeps its bytes; a reset but the CPU's loses those in the chip's
//!   buffer.
//! - INT_ST is INT_RAW masked by INT_ENA; any bit of it raises USB_SERIAL_JTAG_INTR.
//! - CONF0 (Register 30.2) holds what is written, from its reset 0x4200 (USB_PAD_ENABLE
//!   and DP_PULLUP set, as the register's diagram gives them): the pads GPIO18 and
//!   GPIO19 follow its pad and pull bits (see the GPIO module).
//!
//! Every other register is not modeled, nor what the pads GPIO18 and GPIO19 being used for
//! something else does to the host.

use std::collections::VecDeque;

use simf_mcu::Ticks;

use super::describe;

pub(crate) const BASE: u32 = 0x6004_3000;
/// USB_SERIAL_JTAG_INTR (Table 8.3-1).
pub(crate) const SOURCE: u32 = 26;
pub(crate) const EP1: u32 = 0x00;
const EP1_CONF: u32 = 0x04;
const INT_RAW: u32 = 0x08;
const INT_ST: u32 = 0x0C;
const INT_ENA: u32 = 0x10;
const INT_CLR: u32 = 0x14;
const CONF0: u32 = 0x18;
/// CONF0's reset (Register 30.2's diagram): USB_PAD_ENABLE (bit 14) and DP_PULLUP (9).
const CONF0_RESET: u32 = 0x4200;
/// CONF0's 15 bits.
const CONF0_BITS: u32 = 0x7FFF;

const WR_DONE: u32 = 1 << 0;
const DATA_FREE: u32 = 1 << 1;
const DATA_AVAIL: u32 = 1 << 2;
const SOF: u32 = 1 << 1;
/// SERIAL_OUT_RECV_PKT: a packet came from the host.
const RECV_PKT: u32 = 1 << 2;
/// SERIAL_IN_EMPTY, INT_RAW's reset: set again each time the host has read the buffer.
const SERIAL_IN_EMPTY: u32 = 1 << 3;
/// INT_RAW's 12 bits.
const INT_BITS: u32 = 0xFFF;
/// The USB-Serial-JTAG's buffer (§30.3).
const BUFFER: usize = 64;
/// Ticks of 480 MHz a USB frame (1 ms).
const FRAME: Ticks = 480_000;

/// The first frame after `t`.
fn frame_after(t: Ticks) -> Ticks {
    (t / FRAME + 1) * FRAME
}

#[derive(Debug, Clone)]
pub(crate) struct UsbSerialJtag {
    connected: bool,
    buffer: Vec<u8>,
    /// INT_RAW's bits but SOF.
    raw: u32,
    ena: u32,
    /// When SOF was last cleared.
    sof_cleared: Option<Ticks>,
    /// The frame after that has passed, its event given or not.
    sof_seen: bool,
    /// What was typed on the host and it has not sent, and when.
    host: VecDeque<(Ticks, u8)>,
    /// The packet from the host, what is left of it to read.
    received: VecDeque<u8>,
    /// The host sends no packet at a frame up to here: when the last one was read whole,
    /// or the chip began to run again.
    ready: Ticks,
    /// CONF0.
    pub(crate) conf0: u32,
}

impl UsbSerialJtag {
    /// As a reset at `now` leaves it.
    pub(crate) fn new(connected: bool, now: Ticks) -> Self {
        UsbSerialJtag {
            connected,
            buffer: Vec::new(),
            raw: SERIAL_IN_EMPTY,
            ena: 0,
            sof_cleared: None,
            sof_seen: false,
            host: VecDeque::new(),
            received: VecDeque::new(),
            ready: now,
            conf0: CONF0_RESET,
        }
    }

    fn raw(&self, now: Ticks) -> u32 {
        let sof = self.connected && self.sof_cleared.is_none_or(|at| now / FRAME > at / FRAME);
        self.raw | if sof { SOF } else { 0 }
    }

    pub(crate) fn int_st(&self, now: Ticks) -> u32 {
        self.raw(now) & self.ena
    }

    /// Whether a host is there.
    pub(crate) fn connected(&self) -> bool {
        self.connected
    }

    /// `bytes` typed on the host at `at`.
    pub(crate) fn typed(&mut self, bytes: &[u8], at: Ticks) {
        self.host.extend(bytes.iter().map(|&b| (at, b)));
    }

    /// The host's side goes on from `old`'s, before a reset.
    pub(crate) fn keep_from(&mut self, old: &mut UsbSerialJtag) {
        self.host = std::mem::take(&mut old.host);
    }

    /// The chip runs again at `now`: no packet came before.
    pub(crate) fn runs_from(&mut self, now: Ticks) {
        self.ready = self.ready.max(now);
        self.frames_passed(now);
    }

    /// A frame whose event was not given (SOF's interrupt was off, or the chip asleep) is
    /// none to come: INT_RAW has it at `now`.
    fn frames_passed(&mut self, now: Ticks) {
        self.sof_seen |= self.sof_cleared.is_some_and(|c| frame_after(c) <= now);
    }

    /// The frame of the host's next packet, if it has one to send and the buffer is free.
    fn packet(&self) -> Option<Ticks> {
        let &(typed, _) = self.host.front()?;
        (self.connected && self.received.is_empty()).then(|| frame_after(typed.max(self.ready)))
    }

    /// The next packet, or a frame whose SOF would interrupt.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        let sof = self
            .sof_cleared
            .filter(|_| self.connected && self.ena & SOF != 0 && !self.sof_seen)
            .map(frame_after);
        self.packet().into_iter().chain(sof).min()
    }

    /// The events due at `at`: the bytes received.
    pub(crate) fn fire(&mut self, at: Ticks) -> Vec<u8> {
        self.frames_passed(at);
        if self.packet().is_none_or(|t| t > at) {
            return Vec::new();
        }
        while self.received.len() < BUFFER {
            match self.host.front() {
                Some(&(typed, byte)) if typed < at => {
                    self.received.push_back(byte);
                    self.host.pop_front();
                }
                _ => break,
            }
        }
        self.raw |= RECV_PKT;
        self.received.iter().copied().collect()
    }

    /// A read of EP1 at `now` took its byte.
    pub(crate) fn pop(&mut self, now: Ticks) {
        if self.received.pop_front().is_some() && self.received.is_empty() {
            self.ready = now;
        }
    }

    pub(crate) fn read(&self, now: Ticks, offset: u32) -> Option<u32> {
        match offset {
            EP1 => Some(self.received.front().copied().unwrap_or(0).into()),
            EP1_CONF => {
                let free = self.buffer.len() < BUFFER;
                let unread = !self.received.is_empty();
                Some(if free { DATA_FREE } else { 0 } | if unread { DATA_AVAIL } else { 0 })
            }
            INT_RAW => Some(self.raw(now)),
            INT_ST => Some(self.int_st(now)),
            INT_ENA => Some(self.ena),
            INT_CLR => Some(0),
            CONF0 => Some(self.conf0),
            _ => None,
        }
    }

    pub(crate) fn write(
        &mut self,
        now: Ticks,
        offset: u32,
        value: u32,
        byte: Option<u8>,
        events: &mut Vec<(Ticks, String)>,
        out: &mut Vec<u8>,
    ) {
        match offset {
            EP1 => {
                if let Some(byte) = byte {
                    if self.buffer.len() < BUFFER {
                        self.buffer.push(byte);
                    }
                    if self.buffer.len() == BUFFER {
                        self.send(now, events, out);
                    }
                }
            }
            EP1_CONF => {
                if value & WR_DONE != 0 {
                    self.send(now, events, out);
                }
            }
            INT_ENA => {
                self.ena = value & INT_BITS;
                self.frames_passed(now);
            }
            INT_CLR => {
                if value & SOF != 0 {
                    self.sof_cleared = Some(now);
                    self.sof_seen = false;
                }
                self.raw &= !(value & !SOF);
            }
            CONF0 => self.conf0 = value & CONF0_BITS,
            _ => {}
        }
    }

    /// The host reads the buffer, if there is a host.
    fn send(&mut self, now: Ticks, events: &mut Vec<(Ticks, String)>, out: &mut Vec<u8>) {
        if !self.connected {
            return;
        }
        for byte in self.buffer.drain(..) {
            events.push((now, format!("USB Serial/JTAG sent {}", describe(byte))));
            out.push(byte);
        }
        self.raw |= SERIAL_IN_EMPTY;
    }
}
