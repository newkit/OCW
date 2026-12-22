//! Upload pacing (spec 11.4.2 *Upload pacing*): the mesh allocator's slab
//! sizes.

use bevy::prelude::*;
use bevy::render::mesh::allocator::MeshAllocatorSettings;

const MB: u64 = 1024 * 1024;

/// The mesh slabs' sizes (bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlabSizes {
    /// A new slab's first size, for every vertex layout and index size.
    pub min: u64,
    /// A slab grows by half until here; then the next one starts.
    pub max: u64,
}

impl SlabSizes {
    /// Bevy's own: one slab per layout, grown (copied) up to 512 MB.
    pub const BEVY: Self = Self {
        min: MB,
        max: 512 * MB,
    };

    /// `bevy` or `MIN-MAX` in MB (`OCW_MESH_SLABS`, for comparisons).
    pub fn parse(s: &str) -> Option<Self> {
        if s.trim() == "bevy" {
            return Some(Self::BEVY);
        }
        let (a, b) = s.split_once('-')?;
        let (min, max) = (a.trim().parse::<u64>().ok()?, b.trim().parse::<u64>().ok()?);
        (min > 0 && min <= max && max <= 2048).then_some(Self {
            min: min * MB,
            max: max * MB,
        })
    }

    fn apply(self, s: &mut MeshAllocatorSettings) {
        s.min_slab_size = self.min;
        s.max_slab_size = self.max;
        // A mesh this large gets a buffer of its own.
        s.large_threshold = self.max / 2;
    }
}

pub struct UploadPacePlugin;

impl Plugin for UploadPacePlugin {
    fn build(&self, app: &mut App) {
        let sizes = std::env::var("OCW_MESH_SLABS")
            .ok()
            .and_then(|v| SlabSizes::parse(&v))
            .unwrap_or(SlabSizes::BEVY);
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            let mut s = MeshAllocatorSettings::default();
            sizes.apply(&mut s);
            render.insert_resource(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slab_sizes_are_read() {
        assert_eq!(SlabSizes::parse("bevy"), Some(SlabSizes::BEVY));
        assert_eq!(
            SlabSizes::parse("4-64"),
            Some(SlabSizes {
                min: 4 * MB,
                max: 64 * MB
            })
        );
        for bad in ["", "4", "0-64", "64-4", "4-9999", "a-b"] {
            assert_eq!(SlabSizes::parse(bad), None, "{bad}");
        }
    }
}
