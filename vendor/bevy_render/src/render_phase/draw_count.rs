//! OCW patch (spec 11.4.2 *Render counters*): the draw commands every
//! [`TrackedRenderPass`](super::TrackedRenderPass) issues, by the class of
//! its pass (the main view, the shadow maps, everything else), summed per
//! rendered frame. `calls` are the commands the CPU records (a direct draw
//! or one multi-draw); `draws` the draws they stand for (a multi-draw of
//! `count` is `count` draws – with a GPU count buffer its `max_count`, the
//! batches before the GPU's culling). The render world calls
//! [`finish_frame`] once a frame after its passes; [`last`] reads the
//! frame that finished last (from any thread).

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Which kind of pass draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PassClass {
    /// The cameras' 3D passes: prepass, opaque, transmissive, transparent.
    Main,
    /// A light's shadow map (a cascade, a point or spot light's view).
    Shadow,
    /// Everything else: the UI, post-processing, mip generation …
    #[default]
    Other,
}

impl PassClass {
    pub const ALL: [PassClass; 3] = [PassClass::Main, PassClass::Shadow, PassClass::Other];

    /// The class of a pass by its descriptor's label (Bevy's names:
    /// `main_opaque_pass_3d`, `prepass`, `shadow_directional_light_0_cascade_1`).
    pub fn of_label(label: Option<&str>) -> Self {
        let Some(l) = label else {
            return PassClass::Other;
        };
        if l.contains("shadow") {
            PassClass::Shadow
        } else if (l.starts_with("main_") && l.ends_with("_3d"))
            || l.contains("prepass")
            || l.contains("deferred")
        {
            PassClass::Main
        } else {
            PassClass::Other
        }
    }

    fn index(self) -> usize {
        match self {
            PassClass::Main => 0,
            PassClass::Shadow => 1,
            PassClass::Other => 2,
        }
    }
}

/// One frame's commands and draws by class (indexed as [`PassClass::ALL`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawCounts {
    pub calls: [u64; 3],
    pub draws: [u64; 3],
    /// Frames finished so far (0: none counted yet).
    pub frame: u64,
}

impl DrawCounts {
    pub fn calls(&self, c: PassClass) -> u64 {
        self.calls[c.index()]
    }
    pub fn draws(&self, c: PassClass) -> u64 {
        self.draws[c.index()]
    }
}

static CALLS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static DRAWS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static LAST_CALLS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static LAST_DRAWS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static FRAME: AtomicU64 = AtomicU64::new(0);

/// A pass of class `c` recorded one command standing for `draws` draws.
#[inline]
pub(crate) fn note(c: PassClass, draws: u32) {
    let i = c.index();
    CALLS[i].fetch_add(1, Relaxed);
    DRAWS[i].fetch_add(u64::from(draws), Relaxed);
}

/// The frame's passes are recorded: its counts become [`last`]'s and the
/// next frame counts from zero.
pub fn finish_frame() -> DrawCounts {
    let mut out = DrawCounts::default();
    for i in 0..3 {
        out.calls[i] = CALLS[i].swap(0, Relaxed);
        out.draws[i] = DRAWS[i].swap(0, Relaxed);
        LAST_CALLS[i].store(out.calls[i], Relaxed);
        LAST_DRAWS[i].store(out.draws[i], Relaxed);
    }
    out.frame = FRAME.fetch_add(1, Relaxed) + 1;
    out
}

/// The counts of the frame that finished last.
pub fn last() -> DrawCounts {
    let mut out = DrawCounts {
        frame: FRAME.load(Relaxed),
        ..DrawCounts::default()
    };
    for i in 0..3 {
        out.calls[i] = LAST_CALLS[i].load(Relaxed);
        out.draws[i] = LAST_DRAWS[i].load(Relaxed);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_are_classed_by_their_labels() {
        assert_eq!(PassClass::of_label(Some("main_opaque_pass_3d")), PassClass::Main);
        assert_eq!(PassClass::of_label(Some("main_transparent_pass_3d")), PassClass::Main);
        assert_eq!(PassClass::of_label(Some("prepass")), PassClass::Main);
        assert_eq!(
            PassClass::of_label(Some("shadow_directional_light_0_cascade_2")),
            PassClass::Shadow
        );
        assert_eq!(PassClass::of_label(Some("shadow_spot_light_3")), PassClass::Shadow);
        assert_eq!(PassClass::of_label(Some("main_opaque_pass_2d")), PassClass::Other);
        assert_eq!(PassClass::of_label(Some("ui")), PassClass::Other);
        assert_eq!(PassClass::of_label(None), PassClass::Other);
    }

    #[test]
    fn a_frame_sums_its_commands_by_class() {
        finish_frame();
        note(PassClass::Main, 1);
        note(PassClass::Main, 40);
        note(PassClass::Shadow, 7);
        let f = finish_frame();
        // Other tests may draw at the same time: at least these.
        assert!(f.calls(PassClass::Main) >= 2 && f.draws(PassClass::Main) >= 41);
        assert!(f.calls(PassClass::Shadow) >= 1 && f.draws(PassClass::Shadow) >= 7);
        assert_eq!(last(), DrawCounts { frame: last().frame, ..f });
    }
}
