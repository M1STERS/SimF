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
//! - EP1 reads 0 (the host sends nothing in 10c1). INT_ST is INT_RAW masked by INT_ENA.
//! - CONF0 (Register 30.2) holds what is written, from its reset 0x4200 (USB_PAD_ENABLE
//!   and DP_PULLUP set, as the register's diagram gives them): the pads GPIO18 and
//!   GPIO19 follow its pad and pull bits (see the GPIO module).
//!
//! Every other register is not modeled.

use simf_mcu::Ticks;

use super::describe;

pub(crate) const BASE: u32 = 0x6004_3000;
const EP1: u32 = 0x00;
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
const SOF: u32 = 1 << 1;
/// SERIAL_IN_EMPTY, INT_RAW's reset: set again each time the host has read the buffer.
const SERIAL_IN_EMPTY: u32 = 1 << 3;
/// INT_RAW's 12 bits.
const INT_BITS: u32 = 0xFFF;
/// The USB-Serial-JTAG's buffer (§30.3).
const BUFFER: usize = 64;
/// Ticks of 480 MHz a USB frame (1 ms).
const FRAME: Ticks = 480_000;

#[derive(Debug, Clone)]
pub(crate) struct UsbSerialJtag {
    connected: bool,
    buffer: Vec<u8>,
    /// INT_RAW's bits but SOF.
    raw: u32,
    ena: u32,
    /// When SOF was last cleared.
    sof_cleared: Option<Ticks>,
    /// The bytes the host read, not yet taken.
    pub(crate) out: Vec<u8>,
    /// CONF0.
    pub(crate) conf0: u32,
}

impl UsbSerialJtag {
    pub(crate) fn new(connected: bool) -> Self {
        UsbSerialJtag {
            connected,
            buffer: Vec::new(),
            raw: SERIAL_IN_EMPTY,
            ena: 0,
            sof_cleared: None,
            out: Vec::new(),
            conf0: CONF0_RESET,
        }
    }

    fn raw(&self, now: Ticks) -> u32 {
        let sof = self.connected && self.sof_cleared.is_none_or(|at| now / FRAME > at / FRAME);
        self.raw | if sof { SOF } else { 0 }
    }

    pub(crate) fn read(&self, now: Ticks, offset: u32) -> Option<u32> {
        match offset {
            EP1 => Some(0),
            EP1_CONF => Some(if self.buffer.len() < BUFFER {
                DATA_FREE
            } else {
                0
            }),
            INT_RAW => Some(self.raw(now)),
            INT_ST => Some(self.raw(now) & self.ena),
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
    ) {
        match offset {
            EP1 => {
                if let Some(byte) = byte {
                    if self.buffer.len() < BUFFER {
                        self.buffer.push(byte);
                    }
                    if self.buffer.len() == BUFFER {
                        self.send(now, events);
                    }
                }
            }
            EP1_CONF => {
                if value & WR_DONE != 0 {
                    self.send(now, events);
                }
            }
            INT_ENA => self.ena = value & INT_BITS,
            INT_CLR => {
                if value & SOF != 0 {
                    self.sof_cleared = Some(now);
                }
                self.raw &= !(value & !SOF);
            }
            CONF0 => self.conf0 = value & CONF0_BITS,
            _ => {}
        }
    }

    /// The host reads the buffer, if there is a host.
    fn send(&mut self, now: Ticks, events: &mut Vec<(Ticks, String)>) {
        if !self.connected {
            return;
        }
        for byte in self.buffer.drain(..) {
            events.push((now, format!("USB Serial/JTAG sent {}", describe(byte))));
            self.out.push(byte);
        }
        self.raw |= SERIAL_IN_EMPTY;
    }
}
