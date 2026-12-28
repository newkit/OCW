//! The live heap of the browser app (spec §14 Phase 10 B2, the memory per
//! resident tile): a counting wrapper around the system allocator (wasm's
//! dlmalloc), so the status line, `world.info` and the browser test
//! (`window.ocw.heap()`) can tell the bytes in use from the wasm memory,
//! which only grows. A few relaxed atomic operations per allocation.
//!
//! It is the global allocator of the browser build and of this crate's
//! native tests (the memory report in `world`); the desktop app is not
//! built with it.

use std::alloc::System;

use cap::Cap;

/// The system allocator with its bytes counted (`cap`: the workspace
/// forbids `unsafe`, an allocator needs it). No limit.
#[cfg(all(any(target_arch = "wasm32", test), not(feature = "heap-map")))]
#[global_allocator]
static COUNTING: Cap<System> = Cap::new(System, usize::MAX);

#[cfg(all(not(any(target_arch = "wasm32", test)), not(feature = "heap-map")))]
static COUNTING: Cap<System> = Cap::new(System, usize::MAX);

/// The measuring build (feature `heap-map`): the same counters, and the
/// sampled blocks told to the page.
#[cfg(feature = "heap-map")]
#[global_allocator]
static MAPPED: ocw_heap_map::HeapMap<Cap<System>> =
    ocw_heap_map::HeapMap::new(Cap::new(System, usize::MAX));

#[cfg(not(feature = "heap-map"))]
fn counting() -> &'static Cap<System> {
    &COUNTING
}

#[cfg(feature = "heap-map")]
fn counting() -> &'static Cap<System> {
    MAPPED.inner()
}

/// Bytes allocated now (0 where this is not the global allocator).
pub fn live() -> u64 {
    counting().allocated() as u64
}

/// The most bytes allocated at once since the start.
pub fn peak() -> u64 {
    counting().max_allocated() as u64
}

/// The heap's steps (v5.42, the iPhone's memory): each point of a frame
/// where the heap or its peak moved by 4 MB or more since the last mark,
/// as (frame × 10 + stage, live, peak) – where a ride's start peak comes
/// from. Stages: 1 First, 2 PreUpdate, 3 Update, 4 PostUpdate, 5 Last;
/// the render world's 6 PrepareAssets, 7 Queue, 8 Render, 9 Cleanup. At
/// most [`TRACE_MAX`].
static TRACE: std::sync::Mutex<Vec<(u32, u64, u64)>> = std::sync::Mutex::new(Vec::new());
/// The marks kept.
pub const TRACE_MAX: usize = 400;
const TRACE_STEP: u64 = 4 << 20;

/// The frame the main world is in (set in `First`).
pub static FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Marks `stage` of the current frame in the trace, and adds what the
/// heap moved since the last mark (of any stage) to `stage`'s sum
/// ([`net_by_stage`]): over a ride, where the heap that stays was taken –
/// stage 1 holds what came between two frames (the tasks the page runs
/// there: fetches, the tile builds).
pub fn mark(stage: u32) {
    trace(FRAME.load(std::sync::atomic::Ordering::Relaxed) * 10 + stage);
    let live = live() as i64;
    if let Ok(mut n) = NET.lock() {
        let last = std::mem::replace(&mut n.0, live);
        if last != 0
            && let Some(sum) = n.1.get_mut(stage as usize)
        {
            *sum += live - last;
        }
    }
}

/// The heap at the last mark and the moves summed per stage (0 – 9).
static NET: std::sync::Mutex<(i64, [i64; 10])> = std::sync::Mutex::new((0, [0; 10]));

/// What the heap moved per stage since the start (bytes; index = stage of
/// [`mark`]).
pub fn net_by_stage() -> [i64; 10] {
    NET.lock().map(|n| n.1).unwrap_or_default()
}

/// What the heap moved in labelled steps, summed (bytes): the world
/// stream's steps ([`probe`]).
static PROBES: std::sync::Mutex<Vec<(&'static str, i64, u64)>> = std::sync::Mutex::new(Vec::new());

/// Runs `f` and adds what it left on the heap to `label`'s sum
/// ([`probes`]).
pub fn probe<T>(label: &'static str, f: impl FnOnce() -> T) -> T {
    let before = live() as i64;
    let v = f();
    let moved = live() as i64 - before;
    if let Ok(mut p) = PROBES.lock() {
        match p.iter_mut().find(|e| e.0 == label) {
            Some(e) => {
                e.1 += moved;
                e.2 += 1;
            }
            None => p.push((label, moved, 1)),
        }
    }
    v
}

static OPENED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// A system that opens a probe ([`close`] adds what came since to its
/// label): for chained systems that cannot be wrapped in [`probe`].
pub fn open() {
    OPENED.store(live() as i64, std::sync::atomic::Ordering::Relaxed);
}

/// Closes the probe [`open`] opened under `label`.
pub fn close(label: &'static str) {
    let before = OPENED.load(std::sync::atomic::Ordering::Relaxed);
    probe(label, || ());
    let moved = live() as i64 - before;
    if let Ok(mut p) = PROBES.lock()
        && let Some(e) = p.iter_mut().find(|e| e.0 == label)
    {
        e.1 += moved;
    }
}

/// The probes' sums: (label, bytes left on the heap, calls).
pub fn probes() -> Vec<(&'static str, i64, u64)> {
    PROBES.lock().map(|p| p.clone()).unwrap_or_default()
}

/// Marks point `frame` in the trace if the heap moved enough.
pub fn trace(frame: u32) {
    let (live, peak) = (live(), peak());
    let Ok(mut t) = TRACE.lock() else {
        return;
    };
    let moved = t
        .last()
        .is_none_or(|&(_, l, p)| live.abs_diff(l) >= TRACE_STEP || peak.abs_diff(p) >= TRACE_STEP);
    if moved && t.len() < TRACE_MAX {
        t.push((frame, live, peak));
    }
}

/// The trace so far.
pub fn trace_marks() -> Vec<(u32, u64, u64)> {
    TRACE.lock().map(|t| t.clone()).unwrap_or_default()
}

/// The status line's part: "heap 312 MB (peak 405 MB)".
pub fn summary() -> String {
    format!(
        "heap {:.0} MB (peak {:.0} MB)",
        live() as f64 / 1e6,
        peak() as f64 / 1e6
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The counter follows allocations and frees, the peak keeps the most
    /// (other tests allocate in parallel, so only lower bounds hold).
    #[test]
    fn the_counter_follows_allocations() {
        let v = vec![1u8; 64 << 20];
        assert!(live() >= 64 << 20);
        assert!(peak() >= 64 << 20);
        drop(v);
        assert!(peak() >= 64 << 20);
        assert!(summary().starts_with("heap "));
        // A mark is only kept after the heap moved by `TRACE_STEP`; other
        // tests allocate and free in parallel, so frame 2 follows an
        // allocation far larger than their noise (8 MiB was flaky).
        trace(1);
        let w = vec![1u8; 256 << 20];
        std::hint::black_box(&w);
        trace(2);
        drop(w);
        let marks = trace_marks();
        assert!(marks.iter().any(|m| m.0 == 1 || m.0 == 2), "{marks:?}");
        assert!(marks.iter().any(|m| m.0 == 2), "{marks:?}");
    }
}
