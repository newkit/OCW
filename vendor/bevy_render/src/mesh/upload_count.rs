//! OCW patch (spec 11.4.2 *Upload pacing*): what a rendered frame uploads –
//! the meshes the allocator copied, the bytes of its slabs made or grown
//! (and copied GPU to GPU for it), the time all of it took on the render
//! thread, and the textures' bytes. The render world calls
//! [`finish_frame`] once a frame; [`last`] reads the frame that finished
//! last (from any thread).

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// One frame's uploads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UploadCounts {
    /// Meshes copied and their vertex and index bytes.
    pub meshes: u64,
    pub mesh_bytes: u64,
    /// Buffers made for slabs (new or grown): their bytes, and the bytes
    /// copied into them from the smaller buffer.
    pub slab_bytes: u64,
    pub slab_copied_bytes: u64,
    /// The mesh allocator's time (ns, the render thread).
    pub alloc_ns: u64,
    /// Texture data written.
    pub image_bytes: u64,
}

const N: usize = 6;
static NOW: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static LAST: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

fn of(v: [u64; N]) -> UploadCounts {
    let [meshes, mesh_bytes, slab_bytes, slab_copied_bytes, alloc_ns, image_bytes] = v;
    UploadCounts {
        meshes,
        mesh_bytes,
        slab_bytes,
        slab_copied_bytes,
        alloc_ns,
        image_bytes,
    }
}

pub(crate) fn note_meshes(meshes: u64, bytes: u64, ns: u64) {
    NOW[0].fetch_add(meshes, Relaxed);
    NOW[1].fetch_add(bytes, Relaxed);
    NOW[4].fetch_add(ns, Relaxed);
}

pub(crate) fn note_slab(bytes: u64, copied: u64) {
    NOW[2].fetch_add(bytes, Relaxed);
    NOW[3].fetch_add(copied, Relaxed);
}

pub(crate) fn note_image(bytes: u64) {
    NOW[5].fetch_add(bytes, Relaxed);
}

/// The frame's assets are prepared: its counts become [`last`]'s and the
/// next frame counts from zero.
pub fn finish_frame() -> UploadCounts {
    of(core::array::from_fn(|i| {
        let v = NOW[i].swap(0, Relaxed);
        LAST[i].store(v, Relaxed);
        v
    }))
}

/// The uploads of the frame that finished last.
pub fn last() -> UploadCounts {
    of(core::array::from_fn(|i| LAST[i].load(Relaxed)))
}
