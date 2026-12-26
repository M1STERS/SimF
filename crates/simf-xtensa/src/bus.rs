//! What the core sees of the chip around it: its memory.

/// The width of a memory access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// 8 bits.
    Byte,
    /// 16 bits.
    Half,
    /// 32 bits.
    Word,
}

impl Width {
    /// Its size in bytes.
    #[inline]
    pub fn bytes(self) -> u32 {
        match self {
            Width::Byte => 1,
            Width::Half => 2,
            Width::Word => 4,
        }
    }
}

/// Why the bus did not complete an access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault<E> {
    /// Nothing answers at that address: the core raises LoadProhibitedCause or
    /// StoreProhibitedCause.
    Prohibited,
    /// The memory there refuses this kind of access, such as a byte from memory that
    /// takes whole words only: the core raises LoadStoreErrorCause.
    Refused,
    /// The access must wait for the rest of the chip to reach the core's time. Nothing has
    /// happened: the core stops before the instruction ([`Exit::Later`](crate::Exit)).
    Later,
    /// The chip stops the run ([`Exit::Stop`](crate::Exit)).
    Stop(E),
}

/// The chip around the core. Accesses are little-endian and may be unaligned, which the
/// ESP32's cores do in hardware. Values are returned zero-extended.
pub trait Bus {
    /// What stops a run (see [`Fault::Stop`]).
    type Error;

    /// The instruction at `address`: its bytes from the lowest bits up (what lies past its
    /// 2 or 3 bytes does not matter). `None` where no code can be read.
    fn code(&self, address: u32) -> Option<u32>;

    /// Loads `width` from `address`.
    fn load(&mut self, address: u32, width: Width) -> Result<u32, Fault<Self::Error>>;

    /// Stores the low `width` of `value` at `address`.
    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<(), Fault<Self::Error>>;

    /// Whether an access just answered [`Fault::Later`] may go now, at the core's cycle
    /// `cycle`: the core then does its instruction again at once, and calls
    /// [`after`](Bus::after).
    fn turn(&mut self, cycle: u64) -> bool {
        let _ = cycle;
        false
    }

    /// After an instruction that [`turn`](Bus::turn) let go: whether the core stops here
    /// ([`Exit::Limit`](crate::Exit)), for the chip to look at what it changed.
    fn after(&mut self) -> bool {
        false
    }

    /// Whether the chip runs something of its own in place of the illegal instruction at
    /// `address` ([`Exit::Hook`](crate::Exit)); otherwise it is an exception.
    fn hooked(&self, address: u32) -> bool {
        let _ = address;
        false
    }
}
