//! Memory a snapshot shares: 4 KB pages behind `Arc`, copied on the first write after a
//! copy of the chip (C4). Copying the chip copies about a hundred pointers, not 400 KB.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};

use simf_xtensa::Width;

/// The page size.
pub(crate) const PAGE: usize = 4096;
const WORDS: usize = PAGE / 4;
/// The most pages of a memory.
const PAGES: usize = 128;

/// (Atomic so that the one memory that has a page to itself can write it through its `Arc`,
/// without asking at each store who else has it. No page is ever written while it is shared.)
type Page = [AtomicU32; WORDS];

/// One zero page all fresh memory starts from.
static ZERO: LazyLock<Arc<Page>> = LazyLock::new(|| Arc::new([const { AtomicU32::new(0) }; WORDS]));

/// Read-write memory of a whole number of pages, zero at the start.
#[derive(Debug)]
pub(crate) struct Paged {
    pages: Vec<Arc<Page>>,
    /// The pages no copy shares, a bit each. A copy (which has only `&self`) clears them.
    own: [AtomicU64; PAGES / 64],
}

impl Clone for Paged {
    fn clone(&self) -> Self {
        for own in &self.own {
            own.store(0, Relaxed);
        }
        Paged {
            pages: self.pages.clone(),
            own: Default::default(),
        }
    }
}

impl Paged {
    /// `size` bytes (a multiple of [`PAGE`]).
    pub(crate) fn new(size: usize) -> Self {
        debug_assert!(size.is_multiple_of(PAGE) && size <= PAGES * PAGE);
        Paged {
            pages: vec![Arc::clone(&ZERO); size / PAGE],
            own: Default::default(),
        }
    }

    /// The word around `offset`.
    #[inline(always)]
    fn word(&self, offset: u32) -> u32 {
        let o = offset as usize;
        self.pages[o / PAGE][o % PAGE / 4].load(Relaxed)
    }

    /// The word around `offset`, to write.
    #[inline(always)]
    fn word_mut(&mut self, offset: u32) -> &AtomicU32 {
        let o = offset as usize;
        let page = o / PAGE;
        if self.own[page / 64 % (PAGES / 64)].load(Relaxed) >> (page % 64) & 1 == 0 {
            self.take(page);
        }
        &self.pages[page][o % PAGE / 4]
    }

    /// Makes a page this memory's own: a copy, unless no one else has it.
    #[cold]
    fn take(&mut self, page: usize) {
        if Arc::get_mut(&mut self.pages[page]).is_none() {
            let old = &self.pages[page];
            let new = Arc::new(std::array::from_fn(|k| {
                AtomicU32::new(old[k].load(Relaxed))
            }));
            self.pages[page] = new;
        }
        *self.own[page / 64].get_mut() |= 1 << (page % 64);
    }

    pub(crate) fn byte(&self, offset: u32) -> u8 {
        self.load(offset, Width::Byte) as u8
    }

    pub(crate) fn set_byte(&mut self, offset: u32, value: u8) {
        self.store(offset, Width::Byte, value.into());
    }

    /// A load of `width` at `offset`, aligned to it (so inside one word).
    #[inline(always)]
    pub(crate) fn load(&self, offset: u32, width: Width) -> u32 {
        let word = self.word(offset);
        match width {
            Width::Byte => word >> (8 * (offset & 3)) & 0xff,
            Width::Half => word >> (8 * (offset & 2)) & 0xffff,
            Width::Word => word,
        }
    }

    /// The bytes of the instruction at `offset`: four, or those left with zeros after them
    /// at the memory's end.
    #[inline(always)]
    pub(crate) fn code(&self, offset: u32) -> Option<u32> {
        let size = self.pages.len() * PAGE;
        if offset as usize >= size {
            return None;
        }
        let first = self.word(offset);
        let within = offset & 3;
        if within == 0 {
            return Some(first);
        }
        let next = (offset & !3) + 4;
        let second = if (next as usize) < size {
            self.word(next)
        } else {
            0
        };
        Some(first >> (8 * within) | second << (32 - 8 * within))
    }

    /// A store of the low `width` bits of `value` at `offset`, aligned to it.
    #[inline(always)]
    pub(crate) fn store(&mut self, offset: u32, width: Width, value: u32) {
        let word = self.word_mut(offset);
        let (mask, shift) = match width {
            Width::Byte => (0xff, 8 * (offset & 3)),
            Width::Half => (0xffff, 8 * (offset & 2)),
            Width::Word => return word.store(value, Relaxed),
        };
        word.store(
            word.load(Relaxed) & !(mask << shift) | (value & mask) << shift,
            Relaxed,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy and its original never see each other's stores, whichever writes first and
    /// however often a page changes hands.
    #[test]
    fn copies_keep_apart() {
        let mut a = Paged::new(2 * PAGE);
        a.store(4, Width::Word, 0x1122_3344);
        let mut b = a.clone();
        a.store(4, Width::Byte, 0xaa);
        b.store(6, Width::Half, 0xbbbb);
        let mut c = b.clone();
        b.store(8, Width::Word, 7);
        c.store(7, Width::Byte, 0xcc);
        drop(b.clone());
        b.store(4, Width::Byte, 0x55);
        let words = |m: &Paged| [4, 8].map(|o| m.load(o, Width::Word));
        assert_eq!(words(&a), [0x1122_33aa, 0]);
        assert_eq!(words(&b), [0xbbbb_3355, 7]);
        assert_eq!(words(&c), [0xccbb_3344, 0]);
        assert_eq!(Paged::new(PAGE).load(4, Width::Word), 0, "the zero page");
    }

    /// Code is read at any byte, across words and pages, and ends with the memory.
    #[test]
    fn code_is_read_at_any_byte() {
        let mut m = Paged::new(2 * PAGE);
        for o in 0..2 * PAGE as u32 {
            m.set_byte(o, (o * 7 + o / 256) as u8);
        }
        let byte = |o: u32| if o < 2 * PAGE as u32 { m.byte(o) } else { 0 };
        for o in (0..20).chain(4080..4100).chain(8185..8192) {
            let expected = u32::from_le_bytes([0, 1, 2, 3].map(|k| byte(o + k)));
            assert_eq!(m.code(o), Some(expected), "{o}");
        }
        assert_eq!(m.code(8192), None);
    }
}
