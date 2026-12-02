//! OCW patch (spec 14 Phase 10, 10G *Bisecting a phone's crash*): the GPU
//! memory allocated through Bevy's [`Texture`](super::Texture) and
//! [`Buffer`](super::Buffer) wrappers, summed while they live – render
//! targets, depth and shadow maps, uniform and storage buffers, mesh slabs
//! and images alike (the asset sums of an app miss the targets and the
//! shadow maps). An estimate: the bytes of the texels and buffers as
//! created, without the driver's own padding, the canvas' buffers or
//! textures made straight from the `wgpu::Device`.

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

static TEXTURE_BYTES: AtomicU64 = AtomicU64::new(0);
static TEXTURES: AtomicU64 = AtomicU64::new(0);
static BUFFER_BYTES: AtomicU64 = AtomicU64::new(0);
static BUFFERS: AtomicU64 = AtomicU64::new(0);
static PEAK_BYTES: AtomicU64 = AtomicU64::new(0);
/// The live textures by id: their bytes and what they are ("585×1266
/// Rgba8UnormSrgb MSAA×4"), for the biggest ones (spec 4C *The phone's
/// memory budget*: which targets take the memory on a phone).
static LIVE_TEXTURES: Mutex<BTreeMap<u64, (u64, String)>> = Mutex::new(BTreeMap::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// The `n` biggest live textures, biggest first: (bytes, what).
pub fn largest_textures(n: usize) -> Vec<(u64, String)> {
    let Ok(live) = LIVE_TEXTURES.lock() else {
        return Vec::new();
    };
    let mut all: Vec<(u64, String)> = live.values().cloned().collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    all.truncate(n);
    all
}

/// The live sums.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuAllocated {
    pub texture_bytes: u64,
    pub textures: u64,
    pub buffer_bytes: u64,
    pub buffers: u64,
    /// The highest total so far.
    pub peak_bytes: u64,
}

impl GpuAllocated {
    pub fn total_bytes(&self) -> u64 {
        self.texture_bytes + self.buffer_bytes
    }
}

/// What is allocated now.
pub fn gpu_allocated() -> GpuAllocated {
    GpuAllocated {
        texture_bytes: TEXTURE_BYTES.load(Relaxed),
        textures: TEXTURES.load(Relaxed),
        buffer_bytes: BUFFER_BYTES.load(Relaxed),
        buffers: BUFFERS.load(Relaxed),
        peak_bytes: PEAK_BYTES.load(Relaxed),
    }
}

/// The bytes of one texel block of `format` (depth formats that cannot be
/// copied: their usual size).
pub fn block_bytes(format: wgpu::TextureFormat) -> u32 {
    use wgpu::TextureFormat as F;
    format.block_copy_size(None).unwrap_or(match format {
        F::Stencil8 => 1,
        F::Depth16Unorm => 2,
        F::Depth32FloatStencil8 => 8,
        _ => 4,
    })
}

/// The bytes of a texture: every mip level, layer and sample.
pub fn texture_bytes(
    size: wgpu::Extent3d,
    dimension: wgpu::TextureDimension,
    format: wgpu::TextureFormat,
    mips: u32,
    samples: u32,
) -> u64 {
    let (bw, bh) = format.block_dimensions();
    let block = u64::from(block_bytes(format));
    (0..mips.max(1))
        .map(|l| {
            let w = u64::from((size.width >> l).max(1).div_ceil(bw));
            let h = u64::from((size.height >> l).max(1).div_ceil(bh));
            let d = match dimension {
                wgpu::TextureDimension::D3 => u64::from((size.depth_or_array_layers >> l).max(1)),
                _ => u64::from(size.depth_or_array_layers.max(1)),
            };
            w * h * d * block
        })
        .sum::<u64>()
        * u64::from(samples.max(1))
}

/// What a texture is: "585×1266 Rgba8UnormSrgb MSAA×4", with its layers
/// and mip levels where it has more than one.
fn describe(t: &wgpu::Texture) -> String {
    let size = t.size();
    let mut what = format!("{}×{}", size.width, size.height);
    if size.depth_or_array_layers > 1 {
        what += &format!("×{}", size.depth_or_array_layers);
    }
    what += &format!(" {:?}", t.format());
    if t.sample_count() > 1 {
        what += &format!(" MSAA×{}", t.sample_count());
    }
    if t.mip_level_count() > 1 {
        what += &format!(" {} mips", t.mip_level_count());
    }
    what
}

/// One allocation, counted while any clone of its wrapper lives.
#[derive(Debug)]
pub(crate) struct Live {
    bytes: u64,
    texture: bool,
    /// The texture's id in [`LIVE_TEXTURES`] (0: a buffer).
    id: u64,
}

impl Live {
    fn new(bytes: u64, texture: bool) -> Arc<Self> {
        let (sum, count) = if texture {
            (&TEXTURE_BYTES, &TEXTURES)
        } else {
            (&BUFFER_BYTES, &BUFFERS)
        };
        sum.fetch_add(bytes, Relaxed);
        count.fetch_add(1, Relaxed);
        let total = TEXTURE_BYTES.load(Relaxed) + BUFFER_BYTES.load(Relaxed);
        PEAK_BYTES.fetch_max(total, Relaxed);
        Arc::new(Self {
            bytes,
            texture,
            id: 0,
        })
    }

    pub(crate) fn texture(t: &wgpu::Texture) -> Arc<Self> {
        let bytes = texture_bytes(
            t.size(),
            t.dimension(),
            t.format(),
            t.mip_level_count(),
            t.sample_count(),
        );
        let id = NEXT_ID.fetch_add(1, Relaxed);
        let mut live = Self::new(bytes, true);
        Arc::get_mut(&mut live).expect("new").id = id;
        if let Ok(mut all) = LIVE_TEXTURES.lock() {
            all.insert(id, (bytes, describe(t)));
        }
        live
    }

    pub(crate) fn buffer(b: &wgpu::Buffer) -> Arc<Self> {
        Self::new(b.size(), false)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if self.id != 0 {
            if let Ok(mut all) = LIVE_TEXTURES.lock() {
                all.remove(&self.id);
            }
        }
        let (sum, count) = if self.texture {
            (&TEXTURE_BYTES, &TEXTURES)
        } else {
            (&BUFFER_BYTES, &BUFFERS)
        };
        sum.fetch_sub(self.bytes.min(sum.load(Relaxed)), Relaxed);
        count.fetch_sub(1.min(count.load(Relaxed)), Relaxed);
    }
}

// Tested in the app (`ocw-web`'s `gpu_memory::tests`): this crate's own
// tests need Bevy's dev-dependencies outside the workspace.
