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
//! `pixelRatioCap`: WebKit cannot take the preset's cap). Which mode a
//! ride takes is the page's decision (`ocw-gpu.js` `ocwLight`: the light
//! version; iPhones and iPads start in the saver mode, after a page died
//! in a ride the next one takes a lighter mode, down to `minimal`), handed
//! over in `window.ocwRideLevel` ([`page_choice`]); [`MemoryMode::resolve`]
//! is the rule without it. `memory=normal` is the desktop's.

use bevy::prelude::*;
use ocw_client::quality::{DeviceInfo, QualitySetting};
use ocw_worldstore::stream::resident::Residency;

/// The memory guard (v5.42, the iPhone's memory): what a phone's tab may
/// use – the wasm memory (it never shrinks) and what the app holds on the
/// GPU – before iOS kills it (an iPhone 15 kills a tab well below its RAM;
/// ~450 MB is taken as safe). Near the budget the guard steps down instead
/// of letting the tab die: first the world keeps fewer tiles, a shorter
/// road ahead and the smallest shadow map, then only the tiles around the
/// rider, then (at the budget) no tiles ahead at all, no far plants and no
/// ground detail, and when that was not enough only the rider's own
/// surroundings ([`GuardStep::Core`]). Each step once, logged and printed to the console; never
/// back up within a ride. Past the budget after its last step it says so
/// (every [`OVER_STEP_SHARE`] of the budget more), never silently (the
/// iPhone of 2026-12-18 passed it by 30 MB with nothing in the log).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryGuard {
    /// The budget (bytes).
    pub budget: u64,
    /// Steps taken (0 – 4).
    pub stage: u8,
    /// The most bytes it reported over the budget (0: none yet).
    pub over_mark: u64,
    /// Looks in a row at or over the budget since [`GuardStep::Bare`].
    pub over_looks: u8,
}

/// What the guard does at a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardStep {
    /// 85 % of the budget: fewer tiles kept, a shorter road ahead, the
    /// minimal mode's shadow map.
    Shrink,
    /// 95 %: only the tiles around the rider and a few ahead.
    Least,
    /// 100 %: no tiles ahead, the least residency, no far plants and no
    /// ground detail.
    Bare,
    /// Still over the budget [`CORE_LOOKS`] looks after [`GuardStep::Bare`]
    /// (or 5 % over it): the neighbour tiles only within [`CORE_REACH_M`],
    /// one other rider in full, the least plants. In the minimal mode the
    /// steps before it cut hardly anything the mode had not cut already, so
    /// on the iPhone of 2026-12-26 (360 of 350 MB) none was left.
    Core,
    /// Still over the budget after every step: said again each
    /// [`OVER_STEP_SHARE`] of the budget more.
    Over,
}

/// New content is admitted up to this share of the budget
/// ([`MemoryGuard::headroom`]; the guard's first step is at 85 %).
pub const ADMIT_SHARE: f64 = 0.85;

/// How many looks in a row over the budget [`GuardStep::Bare`] gets to give
/// its memory back before [`GuardStep::Core`] (5 s).
pub const CORE_LOOKS: u8 = 20;

/// The neighbour tiles' reach after [`GuardStep::Core`] (m).
pub const CORE_REACH_M: f64 = 40.0;

/// The guard reports again when the memory passed its last report by this
/// share of the budget (5 %: 20 MB of the saver mode's 400).
pub const OVER_STEP_SHARE: f64 = 0.05;

impl MemoryGuard {
    /// Phones and their saver modes get a guard; desktops none.
    pub fn for_mode(mode: MemoryMode) -> Option<Self> {
        let mb = match mode {
            MemoryMode::Normal => return None,
            MemoryMode::Phone => 450,
            MemoryMode::Saver => 400,
            MemoryMode::Minimal => 350,
        };
        Some(Self::with_budget(mb << 20))
    }

    /// A guard for `budget` bytes (the page option `guard-mb`: a test's).
    pub fn with_budget(budget: u64) -> Self {
        Self {
            budget,
            stage: 0,
            over_mark: 0,
            over_looks: 0,
        }
    }

    /// The bytes new content may still take (`projected`: what is used
    /// and on its way): up to [`ADMIT_SHARE`] of the budget – the point
    /// where the guard starts to cut – so what a crossing admits never
    /// passes it, also after the guard's steps (measured in WebKit as the
    /// iPhone: with room up to the whole budget after the first step a
    /// neighbour tile's build still took the live heap from 302 to 326 MB
    /// and the wasm memory, which never shrinks, from 355 to 366 MB).
    pub fn headroom(&self, projected: u64) -> u64 {
        ((self.budget as f64 * ADMIT_SHARE) as u64).saturating_sub(projected)
    }

    /// The step for `used` bytes (live heap + GPU), if one is due now.
    pub fn check(&mut self, used: u64) -> Option<GuardStep> {
        let share = used as f64 / self.budget.max(1) as f64;
        self.over_looks = if self.stage == 3 && share >= 1.0 {
            self.over_looks.saturating_add(1)
        } else {
            0
        };
        let farther = share >= 1.0
            && used
                >= self.over_mark.max(self.budget) + (self.budget as f64 * OVER_STEP_SHARE) as u64;
        let step = match self.stage {
            0..=2 if share >= 1.0 => GuardStep::Bare,
            0 | 1 if share >= 0.95 => GuardStep::Least,
            0 if share >= 0.85 => GuardStep::Shrink,
            3 if farther || self.over_looks >= CORE_LOOKS => GuardStep::Core,
            4 if farther => GuardStep::Over,
            _ => return None,
        };
        self.stage = match step {
            GuardStep::Shrink => 1,
            GuardStep::Least => 2,
            GuardStep::Bare => 3,
            GuardStep::Core | GuardStep::Over => 4,
        };
        if share >= 1.0 {
            self.over_mark = self.over_mark.max(used);
        }
        Some(step)
    }

    /// The residency after `step` (never more than before). Its floor
    /// (the user's log of 2026-12-14: "0 of 8199 tiles resident … 41
    /// loaded, 41 dropped" after the last step): the tiles under and
    /// around the rider (the fetch ring) always stay
    /// ([`Residency::plan_ahead`] never drops them, whatever the budget),
    /// and up to its last step one ring beyond them is kept, so a tile
    /// that arrives just after the rider crossed into the next one is not
    /// dropped at once.
    pub fn residency(step: GuardStep, now: Residency) -> Residency {
        let (fetch, keep, budget) = match step {
            GuardStep::Shrink => (1, 2, 24 << 20),
            GuardStep::Least => (1, 2, GUARD_FLOOR_BYTES),
            GuardStep::Bare | GuardStep::Core | GuardStep::Over => (1, 1, GUARD_FLOOR_BYTES),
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

    /// The most tiles of the road ahead streamed after `step`
    /// ([`AheadCap`]; never more than before).
    pub fn ahead_cap(step: GuardStep, now: Option<usize>) -> Option<usize> {
        let cap = match step {
            GuardStep::Shrink => 12,
            GuardStep::Least => 4,
            GuardStep::Bare | GuardStep::Core | GuardStep::Over => 0,
        };
        Some(now.map_or(cap, |n| n.min(cap)))
    }

    /// The plant caps after `step` (never more than before): the minimal
    /// mode's ([`ocw_render::vegetation::PlantCap::MINIMAL`]), after
    /// [`GuardStep::Core`] the three nearest.
    pub fn plant_cap(
        step: GuardStep,
        now: ocw_render::vegetation::PlantCap,
    ) -> ocw_render::vegetation::PlantCap {
        use ocw_render::vegetation::PlantCap;
        let least = match step {
            GuardStep::Core | GuardStep::Over => PlantCap {
                far: Some(0),
                near: Some(3),
            },
            _ => PlantCap::MINIMAL,
        };
        now.min(least)
    }

    /// How far the neighbour tiles are meshed after `step` (m; never
    /// farther than before).
    pub fn reach(step: GuardStep, now: Option<f64>) -> Option<f64> {
        let least = match step {
            GuardStep::Shrink => return now,
            GuardStep::Least | GuardStep::Bare => MINIMAL_REACH_M,
            GuardStep::Core | GuardStep::Over => CORE_REACH_M,
        };
        Some(now.map_or(least, |r| r.min(least)))
    }

    /// The renderer's cuts after `step`: from [`GuardStep::Least`] on no
    /// far plants (their meshes go at once: on the iPhone of 2026-12-19
    /// they grew from 5.6 to 15.1 MB after that step), from
    /// [`GuardStep::Bare`] on no ground detail either.
    pub fn cut(step: GuardStep) -> ocw_render::quality::MemoryCut {
        let bare = !matches!(step, GuardStep::Shrink | GuardStep::Least);
        ocw_render::quality::MemoryCut {
            no_far_plants: step != GuardStep::Shrink,
            no_ground_detail: bare,
        }
    }
}

/// The most tiles of the road ahead (spec 4.7.4 *Prefetch*) the browser
/// streams beyond the tiles around the rider (`None`: all of them). A
/// free ride's road ahead is every exit of the junctions within 5 km –
/// on the Black Forest north grid 100 – 200 tiles, each decoded with its
/// details (buildings, land use, plants, obstacles) – and the residency's
/// budget counts only a tile's heights and roads (~70 KB), so on the
/// iPhone of 2026-12-18 the tiles kept grew from 110 to 220 after the
/// guard's last step and the wasm memory with them. Phones cap it
/// ([`MemoryMode::ahead_cap`]), the guard lowers it.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AheadCap(pub Option<usize>);

/// How often the guard looks (s): a tile crossing brings its content
/// within a second (the iPhone of 2026-12-20: +40 MB, the page dead 2 s
/// later; every 2 s before), and a look only reads counters.
const GUARD_INTERVAL_S: f64 = 0.25;

/// The least tile budget the guard sets (bytes; the fetch ring stays
/// over it anyway).
pub const GUARD_FLOOR_BYTES: u64 = 16 << 20;

/// [`MemoryMode::near_reach_m`] of the saver mode (m; the road ahead twice
/// as far, `ocw_render::package::REACH_AHEAD`).
pub const SAVER_REACH_M: f64 = 300.0;
/// … of the minimal mode and after the guard's last step (m).
pub const MINIMAL_REACH_M: f64 = 200.0;

/// The GPU as the phone counts it: everything the renderer allocated
/// (render targets and shadow maps too), at least the meshes and textures
/// summed (75 of 79 MB on the iPhone of 2026-12-19).
fn gpu_now() -> u64 {
    let g = crate::gpu_memory::GpuMemory::now();
    (g.slab_bytes.max(g.mesh_bytes) + g.image_bytes)
        .max(bevy::render::render_resource::gpu_allocated().total_bytes())
}

/// Of [`gpu_limit`], what new tiles leave free: the material library's
/// textures (at most 6 MB, spec 4.6 *The browser's texture set*) come after
/// the first tiles, and a mesh slab that grows is there twice for a moment.
pub const GPU_RESERVE: u64 = 8 << 20;

/// The room for new world content: the guard's ([`MemoryGuard::headroom`]),
/// and no more than what `gpu` (with the tiles on their way) leaves of the
/// graphics memory's `limit`. Since the page's heap is far below the
/// guard's budget the guard no longer cuts the world, and the neighbours of
/// a dense tile would pass the limit (Black Forest, 2026-12-23: 102 MB).
pub fn room_left(guard_room: u64, gpu: u64, limit: Option<u64>) -> u64 {
    match limit {
        Some(l) => guard_room.min(l.saturating_sub(GPU_RESERVE).saturating_sub(gpu)),
        None => guard_room,
    }
}

/// What the guard counts now ([`MemoryGuard::used`]) and the tile builds
/// running will add (`ocw_render::package::tile_build_bytes`): the
/// projected total (spec 14 Phase 10 B7 *A tile crossing on a phone*).
fn projected_now() -> Option<u64> {
    MemoryGuard::used(crate::heap::live(), crate::wasm_memory_bytes(), gpu_now())
        .map(|u| u + ocw_render::package::tile_build_bytes())
}

/// The room the guard leaves for new world content, every frame
/// (`ocw_render::package::MemoryHeadroom`; spec 14 Phase 10 B7 *A tile
/// crossing on a phone*): new tiles beyond the rider's own and the far
/// plants built ahead are admitted only while the projected total stays
/// under the budget ([`MemoryGuard::headroom`]).
pub fn headroom(world: &mut World) {
    let Some(guard) = world.get_resource::<MemoryGuard>().copied() else {
        return;
    };
    let Some(projected) = projected_now() else {
        return;
    };
    let limit = world.get_resource::<GpuLimit>().map(|l| l.0);
    let gpu = gpu_now() + ocw_render::package::tile_build_bytes();
    let left = room_left(guard.headroom(projected), gpu, limit);
    let room = ocw_render::package::MemoryHeadroom(Some(left));
    if world.get_resource::<ocw_render::package::MemoryHeadroom>() != Some(&room) {
        world.insert_resource(room);
    }
}

/// The graphics memory of a whole ride, textures included (bytes; `None`:
/// no limit): 80 MB on an iPhone, which rides in the saver mode (spec 10.77,
/// 10G *Phone memory budget*). The phone mode (Android, headsets) meshes
/// the whole 3 × 3 ring, 120 – 134 MB of it on Andorra before any texture.
pub fn gpu_limit(mode: MemoryMode) -> Option<u64> {
    let mb = match mode {
        MemoryMode::Normal => return None,
        MemoryMode::Phone => 140,
        MemoryMode::Saver | MemoryMode::Minimal => 80,
    };
    Some(mb << 20)
}

/// [`gpu_limit`] of this visit.
#[derive(Resource, Debug, Clone, Copy)]
pub struct GpuLimit(pub u64);

/// The visit's limits: the guard and the graphics memory's, whatever the
/// page draws (a visit without the material library had no [`GpuLimit`]
/// until 2026-12-23).
pub fn install_limits(app: &mut App, mode: MemoryMode) {
    if let Some(guard) = MemoryGuard::for_mode(mode) {
        app.insert_resource(guard);
    }
    if let Some(limit) = gpu_limit(mode) {
        app.insert_resource(GpuLimit(limit));
    }
}

/// Lets the table of the Blender Filmic tonemapping go: 2 MB of graphics
/// memory and 2 MB of heap. Its slot is the ride's colours'
/// (`ocw_render::colour`), which bring a table of their own; at "Vivid color
/// mode" 0 % and in the workshop nothing reads it. The small AgX
/// table stays: views without a table bind it.
pub fn drop_unused_tonemapping(app: &mut App) {
    if let Some(mut luts) = app
        .world_mut()
        .get_resource_mut::<bevy::core_pipeline::tonemapping::TonemappingLuts>()
    {
        luts.blender_filmic = luts.agx.clone();
    }
}

/// The graphics memory left under the limit, every frame: the material
/// library's textures load and stay by it, not by the guard's steps – they
/// are a small fixed part (about 1 % of what the guard counts) and cutting
/// them would not save a ride that is over its budget by its world
/// (`ocw_render::material_stream::TextureRoom`; spec 4.6 *The browser's
/// texture set*).
pub fn texture_room(world: &mut World) {
    let Some(limit) = world.get_resource::<GpuLimit>().map(|l| l.0) else {
        return;
    };
    let used = bevy::render::render_resource::gpu_allocated().total_bytes();
    let room = ocw_render::material_stream::TextureRoom(Some(limit as i64 - used as i64));
    world.insert_resource(room);
}

/// The guard's system: every [`GUARD_INTERVAL_S`] the live heap and the
/// GPU sums with the tile builds running against the budget
/// ([`projected_now`]) – so it steps down before what a crossing builds
/// has landed, not after.
pub fn guard_memory(world: &mut World) {
    let now = world.resource::<Time>().elapsed_secs_f64();
    if !world.contains_resource::<MemoryGuard>() {
        return;
    }
    let last = world.get_resource::<GuardClock>().map_or(f64::MIN, |c| c.0);
    if now - last < GUARD_INTERVAL_S {
        return;
    }
    world.insert_resource(GuardClock(now));
    if let Some(used) = projected_now() {
        look(world, used);
    }
}

/// One look of the guard at `used` bytes: the step that is due, done.
fn look(world: &mut World, used: u64) {
    let mut guard = world.resource_mut::<MemoryGuard>();
    // Also without a step: the guard counts its looks over the budget.
    let step = guard.check(used);
    let guard = *guard;
    report(&guard, used);
    let Some(step) = step else {
        return;
    };
    if let Some(mut stream) = world.get_resource_mut::<crate::world::WorldStream>() {
        stream.options.residency = MemoryGuard::residency(step, stream.options.residency);
    }
    world.insert_resource(ocw_render::quality::ShadowMapCap(Some(512)));
    let cap = world.get_resource::<AheadCap>().and_then(|c| c.0);
    world.insert_resource(AheadCap(MemoryGuard::ahead_cap(step, cap)));
    // Fewer plant meshes from the first step on (B7 *A tile crossing on a
    // phone*).
    let caps = world
        .get_resource::<ocw_render::vegetation::PlantCap>()
        .copied()
        .unwrap_or_default();
    world.insert_resource(MemoryGuard::plant_cap(step, caps));
    let cut = MemoryGuard::cut(step);
    if cut != ocw_render::quality::MemoryCut::default() {
        world.insert_resource(cut);
    }
    if step != GuardStep::Shrink {
        // New tiles with a third of the trees, only the nearest meshed.
        world.insert_resource(ocw_render::package::PlantThinning(3));
        let reach = world
            .get_resource::<ocw_render::package::NearTileReach>()
            .and_then(|r| r.0);
        world.insert_resource(ocw_render::package::NearTileReach(MemoryGuard::reach(
            step, reach,
        )));
        // The other riders: the nearest two in full, one with signs; at
        // last one.
        let riders = world
            .get_resource::<ocw_render::riders::RiderBudget>()
            .copied()
            .unwrap_or(ocw_render::riders::RiderBudget::LOW);
        world.insert_resource(guard_riders(step, riders));
    }
    let line = format!(
        "memory guard: {:.0} of {:.0} MB used – {}",
        used as f64 / 1048576.0,
        guard.budget as f64 / 1048576.0,
        match step {
            GuardStep::Shrink => "fewer world tiles kept, a shorter road ahead, smaller shadows",
            GuardStep::Least => "only the tiles around the rider and a few ahead",
            GuardStep::Bare => "no tiles ahead, no far plants, no ground detail",
            GuardStep::Core =>
                "only the rider's surroundings: neighbour tiles at the edge, one other rider in full",
            GuardStep::Over => "over its budget after every step",
        }
    );
    warn!("{line}");
    if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
        c.print(line);
    }
}

/// What the guard saw last (`window.ocw.heap().guard`: the browser test
/// of the phone's ride checks the guard's budget with it).
static LAST_LOOK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LAST_STAGE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static BUDGET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn report(guard: &MemoryGuard, used: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    LAST_LOOK.store(used, Relaxed);
    LAST_STAGE.store(guard.stage, Relaxed);
    BUDGET.store(guard.budget, Relaxed);
}

/// The guard's last look as JSON (`null` without a guard):
/// `{"budget":…,"used":…,"stage":…}` (bytes).
pub fn guard_json() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    let budget = BUDGET.load(Relaxed);
    if budget == 0 {
        return serde_json::Value::Null;
    }
    serde_json::json!({
        "budget": budget,
        "used": LAST_LOOK.load(Relaxed),
        "stage": LAST_STAGE.load(Relaxed),
    })
}

/// The other riders' budget after the guard's second step on: at most
/// the minimal mode's ([`ocw_render::riders::RiderBudget::MINIMAL`]: the
/// two nearest in full, one with signs, one built a frame, none beyond
/// 800 m), after [`GuardStep::Core`] one in full, none with signs or
/// beyond 300 m.
pub fn guard_riders(
    step: GuardStep,
    now: ocw_render::riders::RiderBudget,
) -> ocw_render::riders::RiderBudget {
    let mut min = ocw_render::riders::RiderBudget::MINIMAL;
    if matches!(step, GuardStep::Core | GuardStep::Over) {
        (min.full, min.signs, min.drop_m) = (Some(1), Some(0), Some(300.0));
    }
    ocw_render::riders::RiderBudget {
        full: Some(now.full.unwrap_or(usize::MAX).min(min.full.unwrap_or(2))),
        signs: Some(now.signs.unwrap_or(usize::MAX).min(min.signs.unwrap_or(1))),
        per_frame: now.per_frame.min(min.per_frame),
        drop_m: Some(
            now.drop_m
                .unwrap_or(f32::INFINITY)
                .min(min.drop_m.unwrap_or(800.0)),
        ),
        ..now
    }
}

/// When the guard looked last (s of app time).
#[derive(Resource, Debug, Clone, Copy)]
struct GuardClock(f64);

/// The page's decision for this ride (`window.ocwRideLevel`, JSON:
/// `{"memory": "saver", "quality": null}`; spec 14 Phase 10, 10G *The light
/// version*) over the address's options: the memory mode it names, and
/// `low` in place of a quality that closed the page before. `null` or
/// missing: the options stay.
pub fn page_choice(config: &mut crate::session::SessionConfig, text: &str) {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    if let Some(Some(m)) = v["memory"].as_str().and_then(MemoryMode::parse) {
        config.memory = Some(m);
    }
    if let Some(q) = v["quality"].as_str().and_then(QualitySetting::parse) {
        config.quality = Some(q.name().into());
    }
}

/// The graphics quality the rider chose in the ride: `now` when it is not
/// what the ride went by (`last`; the first one is the ride's start, no
/// choice).
fn new_quality(last: &mut Option<QualitySetting>, now: QualitySetting) -> Option<QualitySetting> {
    let before = last.replace(now);
    before.is_some_and(|b| b != now).then_some(now)
}

/// Tells the page of a graphics quality chosen in the ride, for its memory
/// of the rides the browser closed (`ocw-gpu.js` `ocwLight`).
pub fn tell_the_page(
    choice: Option<Res<ocw_ui::quality::QualityChoice>>,
    mut last: Local<Option<QualitySetting>>,
) {
    let Some(chosen) = choice.and_then(|c| new_quality(&mut last, c.setting)) else {
        return;
    };
    #[cfg(target_arch = "wasm32")]
    crate::browser::quality_chosen(chosen.name());
    #[cfg(not(target_arch = "wasm32"))]
    let _ = chosen;
}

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
            Self::Minimal => RiderBudget::MINIMAL,
        }
    }

    /// The most plant meshes at a time, nearest first (spec 14 Phase 10
    /// B7 *A tile crossing on a phone*; desktops none): a crossing swaps
    /// the farthest for the new ones instead of adding them.
    pub fn plant_cap(self) -> ocw_render::vegetation::PlantCap {
        use ocw_render::vegetation::PlantCap;
        match self {
            Self::Normal => PlantCap::default(),
            Self::Phone | Self::Saver => PlantCap::PHONE,
            Self::Minimal => PlantCap::MINIMAL,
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

    /// The most tiles of the road ahead streamed ([`AheadCap`]; `None`:
    /// the desktop's, all of them): a phone 24, the saver mode 12, the
    /// minimal one 4 – a few kilometres along one road, not every exit of
    /// every junction 5 km ahead.
    pub fn ahead_cap(self) -> Option<usize> {
        match self {
            Self::Normal => None,
            Self::Phone => Some(24),
            Self::Saver => Some(12),
            Self::Minimal => Some(4),
        }
    }

    /// The page's choice ([`page_choice`]; the address's `memory=`), else
    /// – a page that decides nothing – Saver on iOS / iPadOS (WebKit: the iPhone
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

    /// The Black Forest's start of 2026-12-23: 200 MB left under the
    /// guard's budget, but the graphics memory nearly full – no neighbour
    /// tile then; without a limit the guard's room counts alone.
    #[test]
    fn new_tiles_stay_under_the_graphics_memory_s_limit() {
        let mb = |n: u64| n << 20;
        let limit = gpu_limit(MemoryMode::Saver);
        assert_eq!(room_left(mb(200), mb(60), limit), mb(12));
        assert_eq!(room_left(mb(200), mb(75), limit), 0);
        assert_eq!(room_left(mb(5), mb(20), limit), mb(5));
        assert_eq!(
            room_left(mb(200), mb(300), gpu_limit(MemoryMode::Normal)),
            mb(200)
        );
    }

    /// Every phone visit has its limits, with or without the textures; a
    /// desktop has none.
    #[test]
    fn a_phone_s_limits_do_not_depend_on_the_textures() {
        for (mode, there) in [(MemoryMode::Saver, true), (MemoryMode::Normal, false)] {
            let mut app = App::new();
            install_limits(&mut app, mode);
            assert_eq!(app.world().contains_resource::<GpuLimit>(), there);
        }
    }

    /// The table no view uses leaves the page before anything is drawn; the
    /// two that views bind stay.
    #[test]
    fn the_unused_tonemapping_table_goes() {
        use bevy::core_pipeline::tonemapping::{Tonemapping, TonemappingLuts, TonemappingPlugin};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<bevy::shader::Shader>()
            .add_plugins(TonemappingPlugin);
        let blender = app
            .world()
            .resource::<TonemappingLuts>()
            .blender_filmic
            .id();
        drop_unused_tonemapping(&mut app);
        app.update();
        app.update();
        let luts = app.world().resource::<TonemappingLuts>();
        let images = app.world().resource::<Assets<Image>>();
        assert!(!images.contains(blender));
        assert!(images.contains(&luts.agx) && images.contains(&luts.tony_mc_mapface));
        assert_eq!(Tonemapping::default(), Tonemapping::TonyMcMapface);
    }

    /// The page's decision reaches the ride: its memory mode and the lower
    /// quality win over the address, nothing named changes nothing.
    #[test]
    fn the_pages_decision_is_the_rides() {
        let ride = |q: &str, level: &str| crate::ride_options(q, false, level).0;
        let c = ride("route=hills", r#"{"memory": "saver", "quality": null}"#);
        assert_eq!(
            (c.memory, c.quality.as_deref()),
            (Some(MemoryMode::Saver), None)
        );
        let c = ride(
            "route=hills&memory=phone&quality=high",
            r#"{"memory": "minimal", "quality": "low"}"#,
        );
        assert_eq!(
            (c.memory, c.quality.as_deref()),
            (Some(MemoryMode::Minimal), Some("low"))
        );
        for text in [
            "",
            "null",
            r#"{"memory": null}"#,
            r#"{"memory": "auto", "quality": "ultra"}"#,
        ] {
            let c = ride("route=hills&memory=phone&quality=high", text);
            assert_eq!(
                (c.memory, c.quality.as_deref()),
                (Some(MemoryMode::Phone), Some("high")),
                "{text}"
            );
        }
    }

    /// The quality a ride starts with is no new choice, a later one is –
    /// also the one that closed a page before.
    #[test]
    fn a_quality_chosen_in_the_ride_is_told_once() {
        let [low, high] = ["low", "high"].map(|q| QualitySetting::parse(q).unwrap());
        let mut last = None;
        let told = [low, low, high, high, low].map(|q| new_quality(&mut last, q));
        assert_eq!(told, [None, None, Some(high), None, Some(low)]);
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
        assert_eq!(MemoryMode::Saver.rider_budget().full, Some(4));
        assert_eq!(MemoryMode::Saver.rider_budget().per_frame, 1);
        assert_eq!(MemoryMode::Minimal.rider_budget().full, Some(2));
        let last = guard_riders(GuardStep::Least, MemoryMode::Saver.rider_budget());
        assert_eq!(
            (last.full, last.signs, last.per_frame, last.drop_m),
            (Some(2), Some(1), 1, Some(800.0))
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
        assert_eq!(g.check(mb(440)), None);
        assert_eq!(g.check(mb(100)), None, "never back up");
        // Straight to the step that is due when the memory jumps.
        let mut g = MemoryGuard::for_mode(MemoryMode::Saver).expect("saver");
        assert_eq!(g.check(mb(399)), Some(GuardStep::Least));
        let mut g = MemoryGuard::for_mode(MemoryMode::Saver).expect("saver");
        assert_eq!(g.check(mb(420)), Some(GuardStep::Bare));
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

    /// The iPhone of 2026-12-18 (`memory=saver`, Black Forest north):
    /// after "only the tiles around the rider" at 383 of 400 MB the
    /// memory went on to 432 MB of wasm memory with nothing more in the
    /// log, and the tiles kept grew from 110 to 220 (the free ride's road
    /// ahead). The guard now takes a step at its budget – no tiles ahead,
    /// the least residency, no far plants and no ground detail – and past
    /// it says so every 5 % of the budget more, never silently.
    #[test]
    fn the_guard_holds_its_budget_and_never_passes_it_silently() {
        let mb = |m: u64| m << 20;
        let mut g = MemoryGuard::for_mode(MemoryMode::Saver).expect("saver");
        assert_eq!(g.check(mb(350)), Some(GuardStep::Shrink));
        assert_eq!(g.check(mb(383)), Some(GuardStep::Least));
        assert_eq!(g.check(mb(390)), None);
        // At the budget: the last step.
        assert_eq!(g.check(mb(401)), Some(GuardStep::Bare));
        assert_eq!(g.check(mb(405)), None, "within 5 % of the last report");
        assert_eq!(g.check(mb(421)), Some(GuardStep::Core));
        assert_eq!(g.check(mb(430)), None);
        assert_eq!(g.check(mb(441)), Some(GuardStep::Over));
        // Back under the budget and over it again: said again once it
        // passes the highest report by 5 %.
        assert_eq!(g.check(mb(380)), None);
        assert_eq!(g.check(mb(445)), None);
        assert_eq!(g.check(mb(462)), Some(GuardStep::Over));
        // What the steps do: the road ahead shorter, then none.
        let cap = MemoryMode::Saver.ahead_cap();
        assert_eq!(cap, Some(12));
        assert_eq!(MemoryMode::Normal.ahead_cap(), None);
        assert_eq!(
            MemoryGuard::ahead_cap(GuardStep::Shrink, MemoryMode::Phone.ahead_cap()),
            Some(12)
        );
        assert_eq!(MemoryGuard::ahead_cap(GuardStep::Least, cap), Some(4));
        assert_eq!(MemoryGuard::ahead_cap(GuardStep::Bare, cap), Some(0));
        assert_eq!(MemoryGuard::ahead_cap(GuardStep::Shrink, Some(2)), Some(2));
        assert_eq!(MemoryGuard::ahead_cap(GuardStep::Shrink, None), Some(12));
        // … the residency to the rider's ring and one beyond, the least
        // budget.
        let page = MemoryMode::Saver.residency(Residency::default());
        let bare = MemoryGuard::residency(GuardStep::Bare, page);
        assert_eq!(
            (bare.fetch_radius, bare.keep_radius, bare.budget_bytes),
            (1, 1, GUARD_FLOOR_BYTES)
        );
        // … no far plants from the second step on, no ground detail from
        // the last.
        use ocw_render::quality::{MemoryCut, QualityLevel, QualityPreset, draws_no_far_plants};
        assert_eq!(MemoryGuard::cut(GuardStep::Shrink), MemoryCut::default());
        assert_eq!(
            MemoryGuard::cut(GuardStep::Least),
            MemoryCut {
                no_far_plants: true,
                no_ground_detail: false
            }
        );
        let cut = MemoryGuard::cut(GuardStep::Bare);
        let low = QualityPreset::of(QualityLevel::Low);
        assert!(!draws_no_far_plants(&low));
        let after = cut.apply(low);
        assert!(draws_no_far_plants(&after));
        assert_eq!(after.ground_detail, 0.0);
        assert_eq!(MemoryCut::default().apply(low), low);
    }

    /// The iPhone of 2026-12-26 (`memory=minimal`): 299 of 350 MB at the
    /// ride's start, 360 at a tile crossing, and no step left. The step at
    /// the budget gets 5 s to give memory back; when that was not enough
    /// another one cuts what the minimal mode still has.
    #[test]
    fn at_the_budget_the_guard_has_a_step_left() {
        let mb = |m: u64| m << 20;
        let mut g = MemoryGuard::for_mode(MemoryMode::Minimal).expect("minimal");
        assert_eq!(g.check(mb(299)), Some(GuardStep::Shrink));
        assert_eq!(g.check(mb(360)), Some(GuardStep::Bare));
        let mut calm = g;
        let looks = (1..=100).find(|_| g.check(mb(356)) == Some(GuardStep::Core));
        assert_eq!(looks, Some(u32::from(CORE_LOOKS)));
        // Back under the budget in time: no further step.
        for _ in 0..200 {
            assert_eq!(calm.check(mb(352)), None);
            assert_eq!(calm.check(mb(340)), None);
        }
        assert_eq!(calm.stage, 3);
        // What it cuts is less than the minimal mode has.
        let riders = MemoryMode::Minimal.rider_budget();
        let core = guard_riders(GuardStep::Core, riders);
        assert!(core.full < riders.full && core.signs < riders.signs);
        assert_eq!(guard_riders(GuardStep::Bare, riders), riders);
        let reach = MemoryMode::Minimal.near_reach_m();
        assert_eq!(MemoryGuard::reach(GuardStep::Bare, reach), reach);
        assert_eq!(
            MemoryGuard::reach(GuardStep::Core, reach),
            Some(CORE_REACH_M)
        );
        assert_eq!(MemoryGuard::reach(GuardStep::Shrink, None), None);
        let plants = MemoryMode::Minimal.plant_cap();
        assert!(MemoryGuard::plant_cap(GuardStep::Core, plants).near < plants.near);
    }

    /// The same in the app's world, look by look (the first build kept the
    /// guard only when a step was due, so the count of looks never grew).
    #[test]
    fn the_guards_last_step_comes_in_the_app_too() {
        use ocw_render::package::NearTileReach;
        let mut world = World::new();
        world.insert_resource(MemoryGuard::with_budget(100 << 20));
        world.insert_resource(NearTileReach(MemoryMode::Minimal.near_reach_m()));
        world.insert_resource(MemoryMode::Minimal.rider_budget());
        look(&mut world, 101 << 20);
        assert_eq!(world.resource::<NearTileReach>().0, Some(MINIMAL_REACH_M));
        for _ in 0..CORE_LOOKS {
            assert_eq!(world.resource::<MemoryGuard>().stage, 3);
            look(&mut world, 101 << 20);
        }
        assert_eq!(world.resource::<MemoryGuard>().stage, 4);
        assert_eq!(world.resource::<NearTileReach>().0, Some(CORE_REACH_M));
        let riders = world.resource::<ocw_render::riders::RiderBudget>();
        assert_eq!((riders.full, riders.signs), (Some(1), Some(0)));
    }

    /// The road ahead a phone streams is cut to its nearest tiles (the
    /// free ride's every exit of every junction within 5 km was 100 – 200
    /// tiles on the Black Forest north grid): what stays resident is the
    /// ring around the rider and those few, whatever the residency's
    /// byte budget lets in.
    #[test]
    fn a_phone_keeps_only_the_nearest_tiles_ahead() {
        use ocw_world::package::TileKey;
        use std::collections::{BTreeMap, BTreeSet};
        let available: BTreeMap<TileKey, ()> = (-20..=20)
            .flat_map(|x| (-20..=20).map(move |z| (TileKey { x, z }, ())))
            .collect();
        // Two hundred tiles ahead, nearest first (a fan of exits).
        let mut ahead: Vec<TileKey> = (2..=20)
            .flat_map(|d| (-5..=5).map(move |z| TileKey { x: d, z }))
            .collect();
        assert!(ahead.len() > 200);
        let cap = MemoryMode::Saver.ahead_cap().expect("a phone's cap");
        ahead.truncate(cap);
        let page = MemoryMode::Saver.residency(Residency::default());
        // The decoded tiles are small: the byte budget alone would let
        // every one of them in.
        let plan = page.plan_ahead(
            &available,
            &BTreeMap::new(),
            &BTreeSet::new(),
            TileKey { x: 0, z: 0 },
            &ahead,
            70 << 10,
        );
        assert_eq!(plan.fetch.len(), 9 + cap);
    }

    /// A long ride with the guard at its steps (the iPhone of
    /// 2026-12-18 in the minimal mode: after "only the tiles around the
    /// rider" the resident tiles still grew from 122 to 218, the loaded
    /// ones from 125 to 318): 300 tiles ridden with a fan of every exit
    /// ahead, the tiles fetched arriving at once. Without the road ahead's
    /// cap the decoded tiles' byte budget lets 100 and more stay; with
    /// the guard's caps the resident tiles stay within the rider's ring,
    /// the keep ring and the few ahead, all ride long.
    #[test]
    fn a_long_ride_keeps_the_resident_tiles_bounded_under_the_guard() {
        use ocw_world::package::TileKey;
        use std::collections::{BTreeMap, BTreeSet};
        let available: BTreeMap<TileKey, ()> = (-10..=330)
            .flat_map(|x| (-12..=12).map(move |z| (TileKey { x, z }, ())))
            .collect();
        // Every exit of every junction 5 km ahead: a fan of tiles.
        let fan = |c: i32| -> Vec<TileKey> {
            (1..=6)
                .flat_map(|d| (-d..=d).map(move |z| TileKey { x: c + d, z }))
                .collect()
        };
        let ride = |step: Option<GuardStep>, cap: Option<usize>| -> (usize, u64) {
            let mut policy = MemoryMode::Saver.residency(Residency::default());
            if let Some(step) = step {
                policy = MemoryGuard::residency(step, policy);
            }
            let mut resident: BTreeMap<TileKey, u64> = BTreeMap::new();
            let (mut most, mut loaded) = (0, 0u64);
            for x in 0..300 {
                let mut ahead = fan(x);
                if let Some(c) = cap {
                    ahead.truncate(c);
                }
                let plan = policy.plan_ahead(
                    &available,
                    &resident,
                    &BTreeSet::new(),
                    TileKey { x, z: 0 },
                    &ahead,
                    70 << 10,
                );
                for k in &plan.drop {
                    resident.remove(k);
                }
                for k in plan.fetch {
                    resident.insert(k, 70 << 10);
                    loaded += 1;
                }
                most = most.max(resident.len());
            }
            (most, loaded)
        };
        // Before: the guard's last step and every tile ahead.
        let (before, before_loaded) = ride(Some(GuardStep::Least), None);
        assert!(before > 40, "{before} tiles resident");
        // Now: the saver mode's cap, then each of the guard's steps.
        let saver = MemoryMode::Saver.ahead_cap();
        let (most, _) = ride(None, saver);
        assert!(most <= 25 + 12, "{most}");
        for step in [GuardStep::Shrink, GuardStep::Least, GuardStep::Bare] {
            let cap = MemoryGuard::ahead_cap(step, saver);
            let (most, loaded) = ride(Some(step), cap);
            let keep =
                MemoryGuard::residency(step, MemoryMode::Saver.residency(Residency::default()))
                    .keep_radius;
            let ring = ((2 * keep + 1) * (2 * keep + 1)) as usize;
            assert!(
                most <= ring + cap.unwrap_or(0),
                "{step:?}: {most} tiles resident"
            );
            assert!(loaded < before_loaded, "{step:?}: {loaded} loaded");
        }
        // The last step: the rider's ring and the next one only.
        let (most, _) = ride(Some(GuardStep::Bare), Some(0));
        assert!(most <= 9, "{most}");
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

    /// B7 *A tile crossing on a phone* (the iPhone of 2026-12-20): new
    /// content is admitted up to the guard's first step, then up to its
    /// budget; the projected total counts, and the guard looks four times
    /// a second; phones cap the plant meshes, the guard lowers the caps.
    #[test]
    fn the_guard_leaves_room_up_to_its_first_step_and_caps_the_plants() {
        use ocw_render::vegetation::PlantCap;
        let mut g = MemoryGuard::for_mode(MemoryMode::Saver).expect("a phone");
        let mb = |m: u64| m << 20;
        // 400 MB: room up to 340 MB before the first step.
        assert_eq!(g.headroom(mb(300)), mb(340) - mb(300));
        assert_eq!(g.headroom(mb(345)), 0, "at 86 % nothing new");
        assert_eq!(g.check(mb(345)), Some(GuardStep::Shrink));
        assert_eq!(g.headroom(mb(345)), 0, "after the step still up to 85 %");
        assert_eq!(g.headroom(mb(330)), mb(10));
        assert_eq!(g.headroom(mb(420)), 0);
        const { assert!(GUARD_INTERVAL_S <= 0.25) };
        assert_eq!(MemoryMode::Normal.plant_cap(), PlantCap::default());
        assert_eq!(MemoryMode::Saver.plant_cap(), PlantCap::PHONE);
        assert_eq!(MemoryMode::Minimal.plant_cap(), PlantCap::MINIMAL);
        assert_eq!(
            MemoryGuard::plant_cap(GuardStep::Shrink, PlantCap::PHONE),
            PlantCap::MINIMAL
        );
        assert_eq!(
            MemoryGuard::plant_cap(GuardStep::Shrink, PlantCap::default()),
            PlantCap::MINIMAL
        );
    }
}
