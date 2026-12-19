//! The browser app's memory on phones (spec 14 Phase 10 B2, B7; the
//! iPhone's restarts of 2026-11-22 and 2026-11-23). iOS kills a tab's
//! WebContent process well below the phone's RAM – on an iPhone 15 about
//! 400 – 500 MB of wasm memory, GPU buffers and textures (WebGL counts in
//! the same budget), the compiled module and the browser's own share
//! together – and Safari loads it again. A phone or tablet (the page's
//! `handheld`) therefore rides in the **Phone** mode: the renderer meshes
//! the 3 × 3 tiles around the rider (desktop: 5 × 5; beyond, the far
//! terrain stands in) one tile at a time ([`MemoryMode::tile_pace`]), the
//! streaming fetches two rings and keeps three (desktop: 3 / 5) with half
//! the tile budget, the sun's shadow map is 1024² and the unused point
//! light shadow cube tiny, and a guard ([`MemoryGuard`]) steps down near
//! the budget. The page draws at pixel ratio 1.5 there (`ocw-gpu.js`
//! `pixelRatioCap`: WebKit cannot take the preset's cap). After a page
//! died in a ride it rides on in `memory=saver`, after a second death in
//! `memory=minimal`, then it stops (`ocw-gpu.js` `nextMemoryStep`);
//! `memory=normal` is the desktop's. iPhones and iPads (iOS WebKit) start
//! in the saver mode (spec 14 Phase 10, 10G, v6.77). Desktops are
//! unchanged.

use bevy::prelude::*;
use ocw_client::quality::DeviceInfo;
use ocw_worldstore::stream::resident::Residency;

/// The memory guard (v5.42, the iPhone's memory): what a phone's tab may
/// use – the wasm memory (it never shrinks) and what the app holds on the
/// GPU – before iOS kills it (an iPhone 15 kills a tab well below its RAM;
/// ~450 MB is taken as safe). Near the budget the guard steps down instead
/// of letting the tab die: first the world keeps only the tiles around
/// the rider (the minimal mode's residency) and the smallest shadow map,
/// then it fetches no ring beyond the rider's own tiles. Each step once,
/// logged and printed to the console; never back up within a ride.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryGuard {
    /// The budget (bytes).
    pub budget: u64,
    /// Steps taken (0 – 2).
    pub stage: u8,
}

/// What the guard does at a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardStep {
    /// 85 % of the budget: the minimal mode's residency and shadow map.
    Shrink,
    /// 95 %: no tiles beyond the rider's ring are fetched or kept.
    Least,
}

impl MemoryGuard {
    /// Phones and their saver modes get a guard; desktops none.
    pub fn for_mode(mode: MemoryMode) -> Option<Self> {
        let mb = match mode {
            MemoryMode::Normal => return None,
            MemoryMode::Phone => 450,
            MemoryMode::Saver => 400,
            MemoryMode::Minimal => 350,
        };
        Some(Self {
            budget: mb << 20,
            stage: 0,
        })
    }

    /// The step for `used` bytes (wasm memory + GPU), if one is due now.
    pub fn check(&mut self, used: u64) -> Option<GuardStep> {
        let share = used as f64 / self.budget.max(1) as f64;
        let step = match self.stage {
            0 | 1 if share >= 0.95 => GuardStep::Least,
            0 if share >= 0.85 => GuardStep::Shrink,
            _ => return None,
        };
        self.stage = match step {
            GuardStep::Shrink => 1,
            GuardStep::Least => 2,
        };
        Some(step)
    }

    /// The residency after `step` (never more than before). Its floor
    /// (the user's log of 2026-12-14: "0 of 8199 tiles resident … 41
    /// loaded, 41 dropped" after the last step): the tiles under and
    /// around the rider (the fetch ring) always stay
    /// ([`Residency::plan_ahead`] never drops them, whatever the budget),
    /// and one ring beyond them is kept, so a tile that arrives just
    /// after the rider crossed into the next one is not dropped at once.
    pub fn residency(step: GuardStep, now: Residency) -> Residency {
        let (fetch, keep, budget) = match step {
            GuardStep::Shrink => (1, 2, 24 << 20),
            GuardStep::Least => (1, 2, GUARD_FLOOR_BYTES),
        };
        let fetch = now.fetch_radius.min(fetch);
        Residency {
            fetch_radius: fetch,
            keep_radius: now.keep_radius.min(keep).max(fetch),
            budget_bytes: now.budget_bytes.min(budget),
        }
    }

    /// What the guard counts: the bytes the app holds now – the live heap
    /// (`crate::heap::live`; the wasm memory only where the heap is not
    /// counted) and the GPU's meshes and textures. The wasm memory never
    /// shrinks: a load that once took 1.6 GB (the whole grid zone, the
    /// user's log of 2026-12-14) kept it over the budget for the rest of
    /// the ride, and the guard dropped every tile it could.
    pub fn used(live_heap: u64, wasm: Option<u64>, gpu: u64) -> Option<u64> {
        let held = if live_heap > 0 { Some(live_heap) } else { wasm };
        held.map(|h| h + gpu)
    }
}

/// How often the guard looks (s).
const GUARD_INTERVAL_S: f64 = 2.0;

/// The least tile budget the guard sets (bytes; the fetch ring stays
/// over it anyway).
pub const GUARD_FLOOR_BYTES: u64 = 16 << 20;

/// [`MemoryMode::near_reach_m`] of the saver mode (m; the road ahead twice
/// as far, `ocw_render::package::REACH_AHEAD`).
pub const SAVER_REACH_M: f64 = 300.0;
/// … of the minimal mode and after the guard's last step (m).
pub const MINIMAL_REACH_M: f64 = 200.0;

/// The guard's system: every [`GUARD_INTERVAL_S`] the live heap and the
/// GPU sums against the budget ([`MemoryGuard::used`]).
pub fn guard_memory(world: &mut World) {
    let now = world.resource::<Time>().elapsed_secs_f64();
    let Some(mut guard) = world.get_resource::<MemoryGuard>().copied() else {
        return;
    };
    let last = world.get_resource::<GuardClock>().map_or(f64::MIN, |c| c.0);
    if now - last < GUARD_INTERVAL_S {
        return;
    }
    world.insert_resource(GuardClock(now));
    let g = crate::gpu_memory::GpuMemory::now();
    let Some(used) = MemoryGuard::used(
        crate::heap::live(),
        crate::wasm_memory_bytes(),
        g.slab_bytes.max(g.mesh_bytes) + g.image_bytes,
    ) else {
        return;
    };
    let Some(step) = guard.check(used) else {
        return;
    };
    world.insert_resource(guard);
    if let Some(mut stream) = world.get_resource_mut::<crate::world::WorldStream>() {
        stream.options.residency = MemoryGuard::residency(step, stream.options.residency);
    }
    world.insert_resource(ocw_render::quality::ShadowMapCap(Some(512)));
    if step == GuardStep::Least {
        // New tiles with a third of the trees, only the nearest meshed.
        world.insert_resource(ocw_render::package::PlantThinning(3));
        let reach = world
            .get_resource::<ocw_render::package::NearTileReach>()
            .and_then(|r| r.0)
            .map_or(MINIMAL_REACH_M, |r| r.min(MINIMAL_REACH_M));
        world.insert_resource(ocw_render::package::NearTileReach(Some(reach)));
        // The other riders: the nearest three in full, one with signs.
        let riders = world
            .get_resource::<ocw_render::riders::RiderBudget>()
            .copied()
            .unwrap_or(ocw_render::riders::RiderBudget::LOW);
        world.insert_resource(guard_riders(riders));
    }
    let line = format!(
        "memory guard: {:.0} of {:.0} MB used – {}",
        used as f64 / 1048576.0,
        guard.budget as f64 / 1048576.0,
        match step {
            GuardStep::Shrink => "fewer world tiles kept, smaller shadows",
            GuardStep::Least => "only the tiles around the rider",
        }
    );
    warn!("{line}");
    if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
        c.print(line);
    }
}

/// The other riders' budget after the guard's last step: at most the
/// three nearest in full, one with signs, one built a frame.
pub fn guard_riders(now: ocw_render::riders::RiderBudget) -> ocw_render::riders::RiderBudget {
    ocw_render::riders::RiderBudget {
        full: Some(now.full.unwrap_or(3).min(3)),
        signs: Some(now.signs.unwrap_or(1).min(1)),
        per_frame: now.per_frame.min(1),
        ..now
    }
}

/// When the guard looked last (s of app time).
#[derive(Resource, Debug, Clone, Copy)]
struct GuardClock(f64);

/// How much memory the world may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryMode {
    /// The desktop's (as before).
    Normal,
    /// A phone or tablet.
    Phone,
    /// Less: after the page died in a ride.
    Saver,
    /// The least: after the page died in the saver mode too (one ring of
    /// tiles, the smallest shadow map; the page draws at pixel ratio 1).
    Minimal,
}

impl MemoryMode {
    /// The page option `memory=normal|phone|saver|auto` (`auto`: `None`,
    /// by the device).
    pub fn parse(s: &str) -> Option<Option<Self>> {
        match s {
            "auto" => Some(None),
            "normal" => Some(Some(Self::Normal)),
            "phone" => Some(Some(Self::Phone)),
            "saver" => Some(Some(Self::Saver)),
            "minimal" => Some(Some(Self::Minimal)),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Phone => "phone",
            Self::Saver => "saver",
            Self::Minimal => "minimal",
        }
    }

    /// The largest sun shadow map (`None`: the quality preset's). A
    /// 2048² map takes 16 MB of GPU memory, 1024² 4 MB.
    pub fn shadow_map_cap(self) -> Option<usize> {
        match self {
            Self::Normal => None,
            Self::Phone | Self::Saver => Some(ocw_render::quality::PHONE_SHADOW_MAP_PX),
            Self::Minimal => Some(512),
        }
    }

    /// How many tiles are meshed at once (each holds 14 – 28 MB of heap
    /// until its upload, and the wasm memory keeps its highest mark).
    pub fn tile_pace(self) -> ocw_render::package::TileBuildPace {
        match self {
            Self::Normal => ocw_render::package::TileBuildPace::default(),
            _ => ocw_render::package::TileBuildPace::PHONE,
        }
    }

    /// The rings around the course within which the world's per-tile
    /// parts are kept (`None`: the whole world): one more than the tiles
    /// kept around the rider (the renderer reads their neighbours).
    pub fn course_rings(self, residency: Residency) -> Option<i32> {
        (self != Self::Normal).then_some(residency.keep_radius + 1)
    }

    /// Every how many trees one is drawn (0: all; phones every second, the
    /// least every third).
    pub fn plant_thinning(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Phone | Self::Saver => 2,
            Self::Minimal => 3,
        }
    }

    /// How far from the rider the neighbour tiles are meshed (m; `None`:
    /// the whole 3 × 3 ring): the saver mode (iOS' default) meshes those
    /// within 300 m and those the road enters within 600 m ahead, the
    /// minimal one within 200 / 400 m – the first tiles' GPU
    /// buffers were 120 – 134 MB on Andorra in WebKit with all nine (spec
    /// 14 Phase 10, 10G *The first tiles' GPU memory*). Desktops and the
    /// phone mode (Android) keep the ring.
    pub fn near_reach_m(self) -> Option<f64> {
        match self {
            Self::Normal | Self::Phone => None,
            Self::Saver => Some(SAVER_REACH_M),
            Self::Minimal => Some(MINIMAL_REACH_M),
        }
    }

    /// The other riders' models (spec 14 Phase 10, 10G *Other riders'
    /// memory*): phones build the nearest few in full, a couple a frame,
    /// the rest as the shared far model.
    pub fn rider_budget(self) -> ocw_render::riders::RiderBudget {
        use ocw_render::riders::RiderBudget;
        match self {
            Self::Normal => RiderBudget::default(),
            Self::Phone | Self::Saver => RiderBudget::LOW,
            Self::Minimal => RiderBudget {
                full: Some(4),
                signs: Some(2),
                ..RiderBudget::LOW
            },
        }
    }

    /// The ride photos' size (`None`: 2560 × 1440).
    pub fn photo_size(self) -> Option<ocw_render::photographer::PhotoSize> {
        match self {
            Self::Normal => None,
            _ => Some(ocw_render::photographer::PhotoSize::PHONE),
        }
    }

    /// The point lights' shadow cube map (`None`: Bevy's 1024², 24 MB of
    /// GPU memory that Bevy allocates although no light of ours casts a
    /// point shadow).
    pub fn point_shadow_px(self) -> Option<usize> {
        match self {
            Self::Normal => None,
            _ => Some(ocw_render::quality::PHONE_POINT_SHADOW_PX),
        }
    }

    /// The page's choice, else Saver on iOS / iPadOS (WebKit: the iPhone
    /// of 2026-11-27 rode with shadows only in the saver mode, spec 14
    /// Phase 10, 10G), Phone on another phone or tablet, else Normal.
    pub fn resolve(page: Option<Self>, device: &DeviceInfo) -> Self {
        page.unwrap_or(if device.ios {
            Self::Saver
        } else if device.handheld() {
            Self::Phone
        } else {
            Self::Normal
        })
    }

    /// The ring of near tiles the renderer meshes at most (`None`: the
    /// render distance decides, up to 5 × 5).
    pub fn ring_cap(self) -> Option<i32> {
        match self {
            Self::Normal => None,
            Self::Phone | Self::Saver | Self::Minimal => Some(1),
        }
    }

    /// The streaming's policy: the page's, made smaller on phones (never
    /// larger than the page asked for).
    pub fn residency(self, page: Residency) -> Residency {
        let (fetch, keep, budget) = match self {
            Self::Normal => return page,
            Self::Phone => (2, 3, 48 << 20),
            Self::Saver => (1, 2, 32 << 20),
            Self::Minimal => (1, 1, 16 << 20),
        };
        Residency {
            fetch_radius: page.fetch_radius.min(fetch),
            keep_radius: page.keep_radius.min(keep).max(page.fetch_radius.min(fetch)),
            budget_bytes: page.budget_bytes.min(budget),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(json: &str) -> DeviceInfo {
        DeviceInfo::from_json(json)
    }

    #[test]
    fn phones_take_less_and_desktops_stay() {
        let android = device(r#"{"mobile": true, "coarse_pointer": true, "max_touch_points": 5}"#);
        let tablet = device(r#"{"coarse_pointer": true, "max_touch_points": 5}"#);
        let pc =
            device(r#"{"mobile": false, "coarse_pointer": false, "cores": 12, "memory_gb": 8}"#);
        assert_eq!(MemoryMode::resolve(None, &android), MemoryMode::Phone);
        assert_eq!(MemoryMode::resolve(None, &tablet), MemoryMode::Phone);
        // iOS / iPadOS (WebKit): the saver mode from the start (10G).
        let iphone = device(
            r#"{"mobile": true, "coarse_pointer": true, "max_touch_points": 5, "user_agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) FxiOS/145.0 Mobile/15E148 Safari/605.1.15"}"#,
        );
        let ipad = device(
            r#"{"coarse_pointer": true, "max_touch_points": 5, "ipad_as_mac": true, "platform": "MacIntel", "user_agent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.7 Safari/605.1.15"}"#,
        );
        assert_eq!(MemoryMode::resolve(None, &iphone), MemoryMode::Saver);
        assert_eq!(MemoryMode::resolve(None, &ipad), MemoryMode::Saver);
        assert_eq!(
            MemoryMode::resolve(Some(MemoryMode::Phone), &iphone),
            MemoryMode::Phone
        );
        assert_eq!(MemoryMode::resolve(None, &pc), MemoryMode::Normal);
        assert_eq!(
            MemoryMode::resolve(None, &DeviceInfo::default()),
            MemoryMode::Normal
        );
        // The page's choice wins.
        assert_eq!(
            MemoryMode::resolve(Some(MemoryMode::Normal), &iphone),
            MemoryMode::Normal
        );
        assert_eq!(
            MemoryMode::resolve(Some(MemoryMode::Saver), &pc),
            MemoryMode::Saver
        );
        // A desktop: as before (5 × 5 meshed, fetch 3, keep 5, 96 MB).
        let page = Residency::default();
        assert_eq!(MemoryMode::Normal.residency(page), page);
        assert_eq!(MemoryMode::Normal.ring_cap(), None);
        // A phone: 3 × 3 meshed, fetch 2, keep 3, 48 MB.
        let phone = MemoryMode::Phone.residency(page);
        assert_eq!(
            (phone.fetch_radius, phone.keep_radius, phone.budget_bytes),
            (2, 3, 48 << 20)
        );
        assert_eq!(MemoryMode::Phone.ring_cap(), Some(1));
        let saver = MemoryMode::Saver.residency(page);
        assert_eq!(
            (saver.fetch_radius, saver.keep_radius, saver.budget_bytes),
            (1, 2, 32 << 20)
        );
        // Never more than the page asked for (`tiles=1&keep=2&memory-mb=16`).
        let small = Residency {
            fetch_radius: 1,
            keep_radius: 2,
            budget_bytes: 16 << 20,
        };
        assert_eq!(MemoryMode::Phone.residency(small), small);
        // The minimal mode after a second death: one ring, the least.
        let minimal = MemoryMode::Minimal.residency(page);
        assert_eq!(
            (
                minimal.fetch_radius,
                minimal.keep_radius,
                minimal.budget_bytes
            ),
            (1, 1, 16 << 20)
        );
        // Shadow maps: the desktop's untouched, phones smaller.
        assert_eq!(MemoryMode::Normal.shadow_map_cap(), None);
        assert_eq!(MemoryMode::Normal.point_shadow_px(), None);
        assert_eq!(MemoryMode::Phone.shadow_map_cap(), Some(1024));
        assert_eq!(MemoryMode::Minimal.shadow_map_cap(), Some(512));
        assert_eq!(MemoryMode::Saver.point_shadow_px(), Some(16));
        // Tiles meshed one at a time on phones, as before on desktops.
        use ocw_render::package::TileBuildPace;
        assert_eq!(
            MemoryMode::Normal.rider_budget(),
            ocw_render::riders::RiderBudget::default()
        );
        assert_eq!(MemoryMode::Saver.rider_budget().full, Some(6));
        assert_eq!(MemoryMode::Minimal.rider_budget().full, Some(4));
        let last = guard_riders(MemoryMode::Saver.rider_budget());
        assert_eq!(
            (last.full, last.signs, last.per_frame),
            (Some(3), Some(1), 1)
        );
        assert_eq!(MemoryMode::Normal.tile_pace(), TileBuildPace::default());
        assert_eq!(MemoryMode::Phone.tile_pace(), TileBuildPace::PHONE);
        // The world's per-tile parts along the course on phones only.
        assert_eq!(MemoryMode::Normal.course_rings(page), None);
        assert_eq!(MemoryMode::Phone.course_rings(phone), Some(4));
        assert_eq!(MemoryMode::Minimal.course_rings(minimal), Some(2));
        // The neighbour tiles meshed near the rider only in the saver and
        // minimal modes (10G).
        assert_eq!(MemoryMode::Normal.near_reach_m(), None);
        assert_eq!(MemoryMode::Phone.near_reach_m(), None);
        assert_eq!(MemoryMode::Saver.near_reach_m(), Some(300.0));
        assert_eq!(MemoryMode::Minimal.near_reach_m(), Some(200.0));
        // Every second tree on phones, all on desktops.
        assert_eq!(MemoryMode::Normal.plant_thinning(), 0);
        assert_eq!(MemoryMode::Phone.plant_thinning(), 2);
        // Photos at a quarter of the pixels on phones.
        assert_eq!(MemoryMode::Normal.photo_size(), None);
        let p = MemoryMode::Phone.photo_size().expect("a phone's");
        assert_eq!((p.width, p.height), (1280, 720));
    }

    /// The guard steps down near the budget, once per step, and never on
    /// a desktop.
    #[test]
    fn the_guard_steps_down_near_the_budget() {
        assert_eq!(MemoryGuard::for_mode(MemoryMode::Normal), None);
        let mut g = MemoryGuard::for_mode(MemoryMode::Phone).expect("a phone");
        assert_eq!(g.budget, 450 << 20);
        let mb = |m: u64| m << 20;
        assert_eq!(g.check(mb(300)), None);
        assert_eq!(g.check(mb(390)), Some(GuardStep::Shrink));
        assert_eq!(g.check(mb(395)), None, "each step once");
        assert_eq!(g.check(mb(430)), Some(GuardStep::Least));
        assert_eq!(g.check(mb(900)), None);
        assert_eq!(g.check(mb(100)), None, "never back up");
        // Straight to the last step when the memory jumps.
        let mut g = MemoryGuard::for_mode(MemoryMode::Saver).expect("saver");
        assert_eq!(g.check(mb(399)), Some(GuardStep::Least));
        // The residency only shrinks.
        let page = MemoryMode::Phone.residency(Residency::default());
        let r = MemoryGuard::residency(GuardStep::Shrink, page);
        assert_eq!(
            (r.fetch_radius, r.keep_radius, r.budget_bytes),
            (1, 2, 24 << 20)
        );
        let small = Residency {
            fetch_radius: 1,
            keep_radius: 1,
            budget_bytes: 4 << 20,
        };
        assert_eq!(MemoryGuard::residency(GuardStep::Least, small), small);
    }

    /// The user's log of 2026-12-14 (Firefox, `memory=saver`): the wasm
    /// memory had grown to 1.6 GB while the whole zone loaded and never
    /// shrinks, so the guard took its last step and the world dropped
    /// every tile ("0 of 8199 tiles resident"). It counts the live heap
    /// now, and at its last step with the smallest budget the tiles under
    /// and around the rider stay, the ring beyond them too while it fits.
    #[test]
    fn the_guard_at_a_low_budget_keeps_the_riders_tiles() {
        use ocw_world::package::TileKey;
        use std::collections::{BTreeMap, BTreeSet};
        // The live heap, not the wasm memory that never shrinks.
        assert_eq!(
            MemoryGuard::used(300 << 20, Some(1691 << 20), 20 << 20),
            Some(320 << 20)
        );
        assert_eq!(MemoryGuard::used(0, Some(200 << 20), 0), Some(200 << 20));
        assert_eq!(MemoryGuard::used(0, None, 5), None);
        let mut g = MemoryGuard::for_mode(MemoryMode::Saver).expect("saver");
        assert_eq!(
            g.check(320 << 20),
            None,
            "a held 320 MB is under 85 % of 400"
        );
        // The last step from the saver mode's residency.
        let page = MemoryMode::Saver.residency(Residency::default());
        let least = MemoryGuard::residency(GuardStep::Least, page);
        assert_eq!((least.fetch_radius, least.keep_radius), (1, 2));
        assert_eq!(least.budget_bytes, GUARD_FLOOR_BYTES);
        // 7 × 7 tiles of 3 MB each resident (a grid tile with its
        // details), the rider in the middle.
        let available: BTreeMap<TileKey, ()> = (-3..=3)
            .flat_map(|x| (-3..=3).map(move |z| (TileKey { x, z }, ())))
            .collect();
        let resident: BTreeMap<TileKey, u64> = available.keys().map(|k| (*k, 3 << 20)).collect();
        let centre = TileKey { x: 0, z: 0 };
        let plan = least.plan_ahead(
            &available,
            &resident,
            &BTreeSet::new(),
            centre,
            &[],
            3 << 20,
        );
        let kept: BTreeSet<TileKey> = resident
            .keys()
            .filter(|k| !plan.drop.contains(k))
            .copied()
            .collect();
        for x in -1..=1 {
            for z in -1..=1 {
                assert!(
                    kept.contains(&TileKey { x, z }),
                    "the rider's tile {x},{z} stays"
                );
            }
        }
        assert!(plan.fetch.is_empty());
        // Only what is beyond went (the ring beyond as far as the budget
        // lets it, the farther ones all).
        assert!(kept.iter().all(|k| k.ring(centre) <= 2), "{kept:?}");
        assert!(kept.len() >= 9);
        // Even a budget of one byte keeps the rider's ring.
        let none = Residency {
            budget_bytes: 1,
            ..least
        };
        let plan = none.plan_ahead(
            &available,
            &resident,
            &BTreeSet::new(),
            centre,
            &[],
            3 << 20,
        );
        assert_eq!(resident.len() - plan.drop.len(), 9);
    }

    #[test]
    fn the_page_option_parses() {
        assert_eq!(MemoryMode::parse("auto"), Some(None));
        assert_eq!(MemoryMode::parse("saver"), Some(Some(MemoryMode::Saver)));
        assert_eq!(MemoryMode::parse("phone"), Some(Some(MemoryMode::Phone)));
        assert_eq!(MemoryMode::parse("normal"), Some(Some(MemoryMode::Normal)));
        assert_eq!(MemoryMode::parse("lots"), None);
        for m in [
            MemoryMode::Normal,
            MemoryMode::Phone,
            MemoryMode::Saver,
            MemoryMode::Minimal,
        ] {
            assert_eq!(MemoryMode::parse(m.name()), Some(Some(m)));
        }
    }
}
