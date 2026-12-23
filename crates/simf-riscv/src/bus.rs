//! What the core sees of the chip around it: memory, custom CSRs and interrupts.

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
    /// Nothing answers at that address, or it refuses this kind of access: the core
    /// raises an access-fault exception and the program goes on in its trap handler.
    Access,
    /// The chip stops the run: something the program did that the chip does not define,
    /// or that SimF does not model. [`Hart::step`](crate::Hart::step) returns it.
    Stop(E),
}

/// The chip around the core. Accesses are little-endian and come aligned to their width
/// unless the core is configured to split misaligned accesses, in which case each byte
/// comes on its own. Values are returned zero-extended; the core extends signs.
pub trait Bus {
    /// What stops a run (see [`Fault::Stop`]).
    type Error;

    /// Fetches the 16-bit parcel of an instruction at an even address.
    fn fetch(&mut self, address: u32) -> Result<u16, Fault<Self::Error>>;

    /// The four bytes at an even address of memory a program runs from, as two fetches
    /// would give them, for [`Hart::run_plain`](crate::Hart::run_plain); `None` where
    /// fetching could do more than read, or fail.
    fn code(&self, address: u32) -> Option<u32> {
        let _ = address;
        None
    }

    /// Loads `width` bits from `address`.
    fn load(&mut self, address: u32, width: Width) -> Result<u32, Fault<Self::Error>>;

    /// Stores the low `width` bits of `value` at `address`.
    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<(), Fault<Self::Error>>;

    /// Whether the chip has this CSR, one the core does not: an ESP32-C3's performance
    /// counter, for example. A CSR neither has is an illegal instruction.
    fn has_csr(&self, csr: u16) -> bool {
        let _ = csr;
        false
    }

    /// Reads a CSR that [`Bus::has_csr`] claims.
    fn csr_read(&mut self, csr: u16) -> u32 {
        let _ = csr;
        0
    }

    /// Writes a CSR that [`Bus::has_csr`] claims; `false` refuses the write (a read-only
    /// CSR), which is an illegal instruction. The core has already refused writes to CSRs
    /// whose address marks them read-only (bits 11:10 = 11).
    fn csr_write(&mut self, csr: u16, value: u32) -> bool {
        let _ = (csr, value);
        false
    }

    /// The interrupt the chip's interrupt controller presents to the core, if any: its
    /// cause number, 0 to 31 (mcause holds 5 bits), which goes to `mcause` and selects
    /// the vector in vectored mode. The
    /// controller has already applied its enables, priorities and threshold; the core
    /// applies `mstatus.MIE` (machine mode) and wakes from WFI for any interrupt. A core
    /// with [`MachineCsrs::Standard`](crate::MachineCsrs::Standard) does not call it: its
    /// mie reads zero.
    fn interrupt(&mut self) -> Option<u32> {
        None
    }
}
