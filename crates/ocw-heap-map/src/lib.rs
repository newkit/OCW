//! Where the browser app's heap goes (spec §14 Phase 10, 10G *Where a
//! phone's memory goes*): a sampling wrapper around the page's allocator.
//! Every block of at least [`PERIOD`] bytes and, of the smaller ones, one
//! for every [`PERIOD`] bytes allocated is told to the page with the bytes
//! it stands for, and again when it is freed; the page takes the call
//! stack (`scripts/web-heap-map.py` puts `window.ocwHeapMap` there and
//! writes the tables). A measuring tool: only in builds of `ocw-web` with
//! the feature `heap-map`, never in one that is served.

use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering::Relaxed};

/// One sample stands for this many bytes of small blocks.
pub const PERIOD: usize = 32 << 10;

const BUCKETS: usize = 1 << 14;
const WAYS: usize = 8;

/// The sampled blocks' addresses, so that a free of any other block costs
/// only a look: buckets of [`WAYS`]; a block that finds its bucket full is
/// not sampled.
pub struct Sampled {
    slots: [AtomicU32; BUCKETS * WAYS],
    left: AtomicI64,
}

impl Default for Sampled {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampled {
    pub const fn new() -> Self {
        Self {
            slots: [const { AtomicU32::new(0) }; BUCKETS * WAYS],
            left: AtomicI64::new(PERIOD as i64),
        }
    }

    fn bucket(&self, at: u32) -> &[AtomicU32] {
        let b = (at >> 3).wrapping_mul(0x9E37_79B1) as usize >> (32 - BUCKETS.trailing_zeros());
        &self.slots[b * WAYS..(b + 1) * WAYS]
    }

    /// The bytes the block at `at` stands for, when it is sampled.
    pub fn took(&self, at: u32, size: usize) -> Option<u32> {
        let weight = if size >= PERIOD {
            size
        } else {
            let left = self.left.fetch_sub(size as i64, Relaxed) - size as i64;
            if left > 0 {
                return None;
            }
            self.left.fetch_add(PERIOD as i64, Relaxed);
            PERIOD
        };
        let slot = self.bucket(at).iter().find(|s| s.load(Relaxed) == 0)?;
        slot.store(at, Relaxed);
        Some(weight as u32)
    }

    /// Whether the block freed at `at` was sampled.
    pub fn gave(&self, at: u32) -> bool {
        match self.bucket(at).iter().find(|s| s.load(Relaxed) == at) {
            Some(s) => {
                s.store(0, Relaxed);
                true
            }
            None => false,
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod page {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        /// A sampled block: address, size, the bytes it stands for. Called
        /// inside the allocator: numbers only, nothing on our heap.
        #[wasm_bindgen(js_namespace = ["window", "ocwHeapMap"])]
        pub fn took(at: u32, size: u32, weight: u32);
        #[wasm_bindgen(js_namespace = ["window", "ocwHeapMap"])]
        pub fn gave(at: u32);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod page {
    pub fn took(_at: u32, _size: u32, _weight: u32) {}
    pub fn gave(_at: u32) {}
}

/// `A` with its blocks sampled.
pub struct HeapMap<A> {
    inner: A,
    sampled: Sampled,
}

impl<A> HeapMap<A> {
    pub const fn new(inner: A) -> Self {
        Self {
            inner,
            sampled: Sampled::new(),
        }
    }

    /// The allocator it wraps (its counters).
    pub const fn inner(&self) -> &A {
        &self.inner
    }

    fn took(&self, at: *mut u8, size: usize) {
        if !at.is_null()
            && let Some(w) = self.sampled.took(at as usize as u32, size)
        {
            page::took(at as usize as u32, size as u32, w);
        }
    }

    fn gave(&self, at: *mut u8) {
        if self.sampled.gave(at as usize as u32) {
            page::gave(at as usize as u32);
        }
    }
}

// SAFETY: every call goes to `inner` with the arguments it came with; the
// wrapper only notes addresses as numbers.
#[allow(unsafe_code)]
unsafe impl<A: GlobalAlloc> GlobalAlloc for HeapMap<A> {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { self.inner.alloc(l) };
        self.took(p, l.size());
        p
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { self.inner.alloc_zeroed(l) };
        self.took(p, l.size());
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        self.gave(p);
        unsafe { self.inner.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        self.gave(p);
        let q = unsafe { self.inner.realloc(p, l, size) };
        self.took(q, size);
        q
    }
}

/// `A` with its bytes counted: what is allocated now and the most that ever
/// was (for tests that ask how much a piece of work holds at once).
pub struct Peak<A> {
    inner: A,
    live: AtomicI64,
    peak: AtomicI64,
}

impl<A> Peak<A> {
    pub const fn new(inner: A) -> Self {
        Self {
            inner,
            live: AtomicI64::new(0),
            peak: AtomicI64::new(0),
        }
    }

    /// Runs `work`: its result, the bytes it left allocated and the most it
    /// held at once above what there was before.
    pub fn during<T>(&self, work: impl FnOnce() -> T) -> (T, i64, i64) {
        let before = self.live.load(Relaxed);
        self.peak.store(before, Relaxed);
        let out = work();
        let left = self.live.load(Relaxed) - before;
        (out, left, self.peak.load(Relaxed) - before)
    }

    fn add(&self, bytes: i64) {
        let live = self.live.fetch_add(bytes, Relaxed) + bytes;
        self.peak.fetch_max(live, Relaxed);
    }
}

// SAFETY: every call goes to `inner` with the arguments it came with; the
// wrapper only counts bytes.
#[allow(unsafe_code)]
unsafe impl<A: GlobalAlloc> GlobalAlloc for Peak<A> {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        self.add(l.size() as i64);
        unsafe { self.inner.alloc(l) }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        self.add(l.size() as i64);
        unsafe { self.inner.alloc_zeroed(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        self.add(-(l.size() as i64));
        unsafe { self.inner.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        // The old block is there until the new one holds its bytes.
        self.add(size as i64);
        let q = unsafe { self.inner.realloc(p, l, size) };
        self.add(-(l.size() as i64));
        q
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peak_is_the_most_held_at_once() {
        let a = Peak::new(std::alloc::System);
        let l = Layout::from_size_align(1000, 8).unwrap();
        #[allow(unsafe_code)]
        let (kept, left, peak) = a.during(|| unsafe {
            let (p, q) = (a.alloc(l), a.alloc(l));
            a.dealloc(p, l);
            q
        });
        assert_eq!((left, peak), (1000, 2000));
        #[allow(unsafe_code)]
        let ((), left, peak) = a.during(|| unsafe { a.dealloc(kept, l) });
        assert_eq!((left, peak), (-1000, 0));
    }

    /// Big blocks always, small ones once per period, each found again
    /// when it is freed.
    #[test]
    fn blocks_are_sampled_by_their_bytes() {
        let s = Box::new(Sampled::new());
        assert_eq!(s.took(8, 1 << 20), Some(1 << 20));
        assert!(s.gave(8));
        assert!(!s.gave(8));
        let mut weight = 0;
        let mut kept = Vec::new();
        for i in 0..10_000u32 {
            let at = 4096 + i * 1024;
            if let Some(w) = s.took(at, 1000) {
                weight += w as usize;
                kept.push(at);
            }
        }
        let all = 10_000 * 1000;
        assert!(weight.abs_diff(all) <= 2 * PERIOD, "{weight} of {all}");
        assert!(kept.iter().all(|a| s.gave(*a)));
    }
}
