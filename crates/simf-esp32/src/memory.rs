//! Memory a snapshot shares: 4 KB pages behind `Arc`, copied on the first write after a
//! copy of the chip (C4). Copying the chip copies about a hundred pointers, not 400 KB.

use std::sync::{Arc, LazyLock};

use simf_xtensa::Width;

/// The page size.
pub(crate) const PAGE: usize = 4096;

type Page = [u8; PAGE];

/// One zero page all fresh memory starts from.
static ZERO: LazyLock<Arc<Page>> = LazyLock::new(|| Arc::new([0; PAGE]));

/// Read-write memory of a whole number of pages, zero at the start.
#[derive(Debug, Clone)]
pub(crate) struct Paged {
    pages: Vec<Arc<Page>>,
}

impl Paged {
    /// `size` bytes (a multiple of [`PAGE`]).
    pub(crate) fn new(size: usize) -> Self {
        debug_assert!(size.is_multiple_of(PAGE));
        Paged {
            pages: vec![Arc::clone(&ZERO); size / PAGE],
        }
    }

    pub(crate) fn byte(&self, offset: u32) -> u8 {
        let o = offset as usize;
        self.pages[o / PAGE][o % PAGE]
    }

    pub(crate) fn set_byte(&mut self, offset: u32, value: u8) {
        let o = offset as usize;
        Arc::make_mut(&mut self.pages[o / PAGE])[o % PAGE] = value;
    }

    /// A load of `width` at `offset`, aligned to it (so inside one page).
    #[inline(always)]
    pub(crate) fn load(&self, offset: u32, width: Width) -> u32 {
        let o = offset as usize;
        let page = &self.pages[o / PAGE];
        let at = o % PAGE;
        match width {
            Width::Byte => u32::from(page[at]),
            Width::Half => u32::from(u16::from_le_bytes([page[at], page[at + 1]])),
            Width::Word => u32::from_le_bytes([page[at], page[at + 1], page[at + 2], page[at + 3]]),
        }
    }

    /// The bytes of the instruction at `offset`: four, or those left with zeros after them
    /// at the memory's end.
    #[inline(always)]
    pub(crate) fn code(&self, offset: u32) -> Option<u32> {
        let o = offset as usize;
        if let Some(bytes) = self.pages.get(o / PAGE)?.get(o % PAGE..o % PAGE + 4) {
            return Some(u32::from_le_bytes(bytes.try_into().ok()?));
        }
        let size = self.pages.len() * PAGE;
        let byte = |k: usize| {
            if o + k < size {
                self.byte((o + k) as u32)
            } else {
                0
            }
        };
        Some(u32::from_le_bytes(std::array::from_fn(byte)))
    }

    /// A store of the low `width` bits of `value` at `offset`, aligned to it.
    #[inline(always)]
    pub(crate) fn store(&mut self, offset: u32, width: Width, value: u32) {
        let o = offset as usize;
        let page = Arc::make_mut(&mut self.pages[o / PAGE]);
        let at = o % PAGE;
        let n = width.bytes() as usize;
        page[at..at + n].copy_from_slice(&value.to_le_bytes()[..n]);
    }
}
