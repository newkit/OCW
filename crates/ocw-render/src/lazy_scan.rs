//! When the chunks built near the camera (plants, ground detail) are looked
//! at again (realism plan O7; spec 11.4.2 *The frame's own work*): their
//! systems walked every chunk of every resident tile – some 20,000 – in
//! every frame, or every fourth, although only the camera's own movement,
//! new chunks and new settings can change what a chunk needs. A pass over
//! all of them now runs only then; what it found to build waits in a queue
//! that the frames between work off.

use bevy::ecs::lifecycle::HookContext;
use bevy::ecs::world::DeferredWorld;
use bevy::prelude::*;

/// A camera this far (m) from where the last pass saw it asks for another.
/// The distances at which chunks are built and dropped have margins of at
/// least 20 m beyond what is drawn, so none is missed in view.
pub const RESCAN_M: f32 = 10.0;

/// Counts the chunks that ever came, by kind (component hooks), and the
/// plant chunks that went (one gone leaves its place under a phone's
/// `PlantCap` to another): each asks for a pass. Without the resource (a bare test app) every frame
/// passes.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChunksCome {
    pub plants: u64,
    pub ground: u64,
}

/// The `on_add` and `on_remove` hook of `vegetation::LazyPlants`.
pub fn plants_came(mut world: DeferredWorld, _: HookContext) {
    if let Some(mut c) = world.get_resource_mut::<ChunksCome>() {
        c.plants += 1;
    }
}

/// The `on_add` hook of `ground_detail::LazyGround` and of a tile's list
/// of chunks (`ground_detail::GroundChunks`).
pub fn ground_came(mut world: DeferredWorld, _: HookContext) {
    if let Some(mut c) = world.get_resource_mut::<ChunksCome>() {
        c.ground += 1;
    }
}

/// What a system's last pass saw: `K` its settings.
#[derive(Debug)]
pub struct Scan<K> {
    last: Option<(Vec<Vec3>, u64, K)>,
}

impl<K> Default for Scan<K> {
    fn default() -> Self {
        Self { last: None }
    }
}

impl<K: PartialEq> Scan<K> {
    /// Whether a pass is due for cameras at `eyes`, `come` chunks so far
    /// (`None`: not counted) and the settings `key`; if so they are what
    /// the next question compares with.
    pub fn due(&mut self, eyes: &[Vec3], come: Option<u64>, key: K) -> bool {
        if let (Some((at, n, k)), Some(come)) = (&self.last, come)
            && *n == come
            && *k == key
            && at.len() == eyes.len()
            && at
                .iter()
                .zip(eyes)
                .all(|(a, b)| a.distance_squared(*b) <= RESCAN_M * RESCAN_M)
        {
            return false;
        }
        let mut at = self.last.take().map(|l| l.0).unwrap_or_default();
        at.clear();
        at.extend_from_slice(eyes);
        self.last = Some((at, come.unwrap_or(0), key));
        true
    }

    /// The next frame passes whatever happens (chunks without a place yet).
    pub fn again(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_due_for_movement_new_chunks_and_new_settings_only() {
        let mut s = Scan::default();
        let eye = Vec3::new(5.0, 2.0, 0.0);
        assert!(s.due(&[eye], Some(3), 1), "the first");
        assert!(!s.due(&[eye], Some(3), 1));
        // Slow movement adds up from where the last pass was.
        for i in 1..=10 {
            assert!(!s.due(&[eye + Vec3::X * i as f32], Some(3), 1), "{i} m");
        }
        assert!(s.due(&[eye + Vec3::X * 10.1], Some(3), 1), "moved");
        assert!(!s.due(&[eye + Vec3::X * 10.1], Some(3), 1));
        assert!(s.due(&[eye + Vec3::X * 10.1], Some(4), 1), "a new chunk");
        assert!(s.due(&[eye + Vec3::X * 10.1], Some(4), 2), "new settings");
        assert!(s.due(&[eye, eye], Some(4), 2), "another camera");
        assert!(!s.due(&[eye, eye], Some(4), 2));
        s.again();
        assert!(s.due(&[eye, eye], Some(4), 2), "asked for");
        // Not counted: always.
        assert!(s.due(&[eye, eye], None, 2));
        assert!(s.due(&[eye, eye], None, 2));
    }
}
