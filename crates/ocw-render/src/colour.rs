//! The colour look of the ride and flight views (spec 11.4.5 *Vivid color
//! mode*, *Looks in the app*): a graded tonemapper table with a strength,
//! and for comparisons other tonemappers and Bevy's colour grading.
//!
//! [`ColourLook`] holds the look; [`apply_look`] puts it on the
//! [`FollowCamera`], and the ride photographer's and the headset's cameras
//! copy it from there. The workshop, dressing room, portrait and thumbnail
//! cameras have no part in it: they keep Bevy's TonyMcMapface with its own
//! table.
//!
//! **The table** ([`Table`]) is the finished picture for every light: the
//! tonemapper with the grade in one. The one of the setting "Vivid color
//! mode" ([`vivid`], the default at 100 %) is made from its few numbers
//! when the first ride camera shows, under the start cover, also at 0 %: the
//! slider's first move then has it ready. It goes into the slot of Bevy's
//! `Tonemapping::BlenderFilmic`, which nothing else here uses, and the
//! cameras switch to that tonemapper. So it costs one texture read as
//! before, and it also reaches the views without HDR (WebGL 2), whose
//! tonemapper runs inside the mesh shaders. At a strength between 0 and 1
//! each texel is blended with today's; **at 0 the camera has its plain
//! tonemapper**, not a table that looks like it.
//!
//! **No hitch** ([`Slot`]): another strength is mixed in parts of a
//! millisecond over [`FRAMES`] frames and written into the same texture.
//! From and to 0 the tonemapping pass changes its pipeline: both are
//! compiled under the start cover ([`apply_look`]). Without HDR every mesh
//! pipeline has the tonemapper in it: there the change waits until the
//! value has rested for [`REST_S`].
//!
//! **At night** the grade's darker blacks would swallow the road: with the
//! daylight the brightness of the grade fades to today's, its colour to
//! [`NIGHT_COLOUR`] ([`weights`]).
//!
//! The picture is graded before the HUD is drawn, so the HUD never is.
//! In a view without HDR the clouds, rain, snow and spray do not pass the
//! tonemapper: they keep their colours (realism plan C4b).
//!
//! Commands: `look.vivid` (the setting), and for developers
//! `look.tonemapper`, `look.table`, `look.strength`, `look.grade`.

pub mod table;
mod vivid;

use std::sync::{Arc, Mutex};

use bevy::camera::Hdr;
use bevy::core_pipeline::tonemapping::{Tonemapping, TonemappingLuts};
use bevy::prelude::*;
use bevy::render::view::{ColorGrading, ColorGradingSection};
use clap::{Arg, Command};

use crate::RideView;
use crate::camera::FollowCamera;
use crate::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use crate::warmup::PipelineWarmup;
pub use table::{Blend, Table, Weights};

/// The tonemappers `look.tonemapper` takes, today's first.
pub const TONEMAPPERS: [(&str, Tonemapping); 3] = [
    ("tony", Tonemapping::TonyMcMapface),
    ("agx", Tonemapping::AgX),
    ("neutral", Tonemapping::KhronosPbrNeutral),
];

/// How much of the grade's colour stays at night.
pub const NIGHT_COLOUR: f32 = 0.5;
/// The daylight's steps between day and night: each is far below what an
/// eye sees, and the table is written only this often.
const NIGHT_STEPS: f32 = 16.0;
/// Another strength is mixed over this many frames (under a millisecond
/// each).
const FRAMES: usize = 8;
/// Without HDR: how long the strength rests before the tonemapper changes
/// between plain and table (s).
const REST_S: f32 = 0.5;

/// How much of the grade shows at a strength, by the night (0 by day, 1
/// with the sun 8° down: `ocw_sky::light::Light::darkness`).
pub fn weights(strength: f32, night: f32) -> Weights {
    let night = (night.clamp(0.0, 1.0) * NIGHT_STEPS).round() / NIGHT_STEPS;
    Weights {
        light: strength * (1.0 - night),
        colour: strength * (1.0 - night * (1.0 - NIGHT_COLOUR)),
    }
}

/// The look of the ride and flight cameras.
#[derive(Resource, Debug, Clone)]
pub struct ColourLook {
    /// Without a table, or at strength 0.
    tonemapper: Tonemapping,
    grading: ColorGrading,
    source: Source,
    /// Of the table, 0 – 1.
    strength: f32,
}

/// Where the table comes from.
#[derive(Debug, Clone)]
enum Source {
    /// The game's own, "Vivid color mode".
    Vivid,
    /// A file's (`look.table`), drawn as it is, also at night.
    File(String, Arc<Table>),
    None,
}

impl Source {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Vivid, Self::Vivid) | (Self::None, Self::None) => true,
            (Self::File(_, a), Self::File(_, b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Default for ColourLook {
    /// "Vivid color mode" at 100 %.
    fn default() -> Self {
        Self {
            tonemapper: Tonemapping::default(),
            grading: ColorGrading::default(),
            source: Source::Vivid,
            strength: 1.0,
        }
    }
}

impl ColourLook {
    /// The tonemapper the cameras get.
    pub fn tonemapping(&self) -> Tonemapping {
        if self.strength() > 0.0 {
            Tonemapping::BlenderFilmic
        } else {
            self.tonemapper
        }
    }

    pub fn grading(&self) -> &ColorGrading {
        &self.grading
    }

    /// The table's strength (0 without one).
    pub fn strength(&self) -> f32 {
        match self.source {
            Source::None => 0.0,
            _ => self.strength,
        }
    }

    /// "Vivid color mode" at a strength (0 – 1); a comparison's tonemapper
    /// or table goes.
    pub fn set_vivid(&mut self, strength: f32) {
        self.tonemapper = Tonemapping::default();
        self.source = Source::Vivid;
        self.strength = strength.clamp(0.0, 1.0);
    }

    /// A plain tonemapper; a table goes.
    pub fn set_tonemapper(&mut self, t: Tonemapping) {
        self.tonemapper = t;
        self.source = Source::None;
    }

    /// A table at a strength (0 – 1). Its strength 0 is today's
    /// tonemapper, so that one comes back too.
    pub fn set_table(&mut self, name: impl Into<String>, table: Table, strength: f32) {
        self.tonemapper = Tonemapping::default();
        self.source = Source::File(name.into(), Arc::new(table));
        self.strength = strength.clamp(0.0, 1.0);
    }

    pub fn clear_table(&mut self) {
        self.source = Source::None;
    }

    /// Another strength for the table; false without one.
    pub fn set_strength(&mut self, strength: f32) -> bool {
        if matches!(self.source, Source::None) {
            return false;
        }
        self.strength = strength.clamp(0.0, 1.0);
        true
    }

    pub fn set_grading(&mut self, g: ColorGrading) {
        self.grading = g;
    }

    /// How much of the grade shows now.
    fn weights(&self, night: f32) -> Weights {
        match self.source {
            Source::Vivid => weights(self.strength, night),
            _ => Weights::even(self.strength()),
        }
    }

    /// What runs, in words.
    pub fn describe(&self) -> String {
        let name = |t: Tonemapping| {
            TONEMAPPERS
                .iter()
                .find(|(_, k)| *k == t)
                .map_or_else(|| format!("{t:?}"), |(n, _)| (*n).to_owned())
        };
        let percent = 100.0 * self.strength;
        let mut s = match &self.source {
            Source::Vivid => format!("Vivid color mode {percent:.0} %"),
            Source::File(name, _) => format!("table {name} at {percent:.0} %"),
            Source::None => format!("tonemapper {}, no table", name(self.tonemapper)),
        };
        if self.grading != ColorGrading::default() {
            s += "; graded: ";
            s += &grade_words(&self.grading);
        }
        s
    }
}

/// The texture of the graded table and what is in it.
#[derive(Resource, Default)]
struct Slot {
    /// The table that is mixed, with today's.
    blend: Option<(Source, Arc<Blend>)>,
    /// What the texture holds.
    shown: Option<Weights>,
    /// The next one, layer by layer.
    work: Option<(Weights, Vec<u8>)>,
    /// It cannot be made: the plain tonemapper stays.
    broken: bool,
    /// It was filled since the strength was last 0: what an earlier strength
    /// left in it is never seen.
    fresh: bool,
    /// A camera reads it.
    in_use: bool,
    /// The strength last seen and for how long (s).
    rested: (f32, f32),
    /// Both pipelines of the tonemapping pass were asked for.
    warmed: bool,
}

/// Fetches a table's file where there are no files (the browser): the app
/// inserts it; the answer goes into the [`TableInbox`].
#[derive(Resource, Clone, Copy)]
pub struct FetchTable(pub fn(String, TableInbox));

type Fetched = (String, Result<Vec<u8>, String>);

/// Where [`FetchTable`]'s answers arrive.
#[derive(Resource, Clone, Default)]
pub struct TableInbox {
    answers: Arc<Mutex<Vec<Fetched>>>,
    /// The file asked for last, with its strength.
    asked: Option<(String, f32)>,
}

impl TableInbox {
    pub fn put(&self, name: String, answer: Result<Vec<u8>, String>) {
        if let Ok(mut v) = self.answers.lock() {
            v.push((name, answer));
        }
    }
}

pub struct ColourPlugin;

impl Plugin for ColourPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ColourLook>()
            .init_resource::<TableInbox>()
            .init_resource::<Slot>()
            .add_systems(
                Update,
                take_fetched
                    .run_if(|i: Res<TableInbox>| i.answers.lock().is_ok_and(|v| !v.is_empty())),
            )
            .add_systems(PostUpdate, (fill_slot, apply_look).chain());
        register_commands(app);
    }
}

/// Puts the look on the ride and flight camera; writes only what differs.
/// Under the start cover an HDR camera has the other tonemapper for one
/// frame, so the pass's pipeline for it is compiled there too.
fn apply_look(
    look: Res<ColourLook>,
    mut slot: ResMut<Slot>,
    warmup: Option<Res<PipelineWarmup>>,
    time: Option<Res<Time>>,
    mut cameras: Query<(
        Ref<FollowCamera>,
        Has<Hdr>,
        &mut Tonemapping,
        &mut ColorGrading,
    )>,
) {
    if slot.rested.0 == look.strength() {
        slot.rested.1 += time.map_or(0.0, |t| t.delta_secs());
    } else {
        slot.rested = (look.strength(), 0.0);
    }
    let want = match look.tonemapping() {
        Tonemapping::BlenderFilmic if !slot.fresh => look.tonemapper,
        t => t,
    };
    let plain_or_table = [Tonemapping::default(), Tonemapping::BlenderFilmic];
    let warm = !slot.warmed
        && plain_or_table.contains(&want)
        && warmup.is_some_and(|w| w.holds() && w.scene_ready);
    let mut in_use = false;
    for (camera, hdr, mut tonemapping, mut grading) in &mut cameras {
        let to = if hdr && warm {
            slot.warmed = true;
            plain_or_table[usize::from(want == plain_or_table[0])]
        } else if !hdr
            && !camera.is_added()
            && plain_or_table.contains(&want)
            && plain_or_table.contains(&tonemapping)
            && slot.rested.1 < REST_S
        {
            // Every mesh pipeline is built again: not while a slider moves.
            *tonemapping
        } else {
            want
        };
        tonemapping.set_if_neq(to);
        in_use |= to == Tonemapping::BlenderFilmic;
        if *grading != look.grading {
            *grading = look.grading.clone();
        }
    }
    slot.in_use = in_use;
    if !in_use && look.strength() <= 0.0 {
        slot.fresh = false;
        slot.work = None;
    }
}

/// Keeps the slot's texture at the look's strength: a new table whole
/// (nothing is seen before it), another strength a part each frame. At
/// strength 0 the table is made too (tens of milliseconds: under the start
/// cover, not at the slider's first move), but nothing is mixed. The slot
/// keeps the last one when the table goes: no camera reads it then.
fn fill_slot(
    look: Res<ColourLook>,
    mut slot: ResMut<Slot>,
    view: Option<Res<RideView>>,
    cameras: Query<(), With<FollowCamera>>,
    luts: Option<ResMut<TonemappingLuts>>,
    images: Option<ResMut<Assets<Image>>>,
) {
    let slot = &mut *slot;
    if cameras.is_empty() {
        return;
    }
    let (Some(mut luts), Some(mut images)) = (luts, images) else {
        return;
    };
    let new = !matches!(look.source, Source::None)
        && !slot
            .blend
            .as_ref()
            .is_some_and(|(s, _)| s.same(&look.source));
    if slot.broken && !new {
        return;
    }
    if new {
        let started = bevy::platform::time::Instant::now();
        let blend = blend_of(&look.source, images.get(&luts.tony_mc_mapface));
        slot.work = None;
        slot.shown = None;
        slot.fresh = false;
        slot.broken = blend.is_err();
        match blend {
            Ok(b) => slot.blend = Some((look.source.clone(), Arc::new(b))),
            Err(e) => {
                error!("colour table: {e}. The picture stays plain");
                // Asked for once, not every frame.
                slot.blend = Some((look.source.clone(), Arc::new(Blend::empty())));
                return;
            }
        }
        info!(
            "colour look: {}, table made in {:.1} ms",
            look.describe(),
            started.elapsed().as_secs_f64() * 1e3
        );
    }
    // At 0 a view without HDR reads the table until it has rested.
    if look.strength() <= 0.0 && !slot.in_use {
        return;
    }
    let Some((source, blend)) = &slot.blend else {
        return;
    };
    let night = view
        .as_ref()
        .and_then(|v| v.sky.as_ref())
        .map_or(0.0, |s| s.sky.light.darkness);
    let want = look.weights(night);
    if slot.work.is_none() {
        if slot.shown == Some(want) {
            slot.fresh = true;
            return;
        }
        slot.work = Some((want, Vec::with_capacity(table::TEXELS * 8)));
    }
    let Some((weights, mut data)) = slot.work.take() else {
        return;
    };
    let layer = table::SIZE * table::SIZE * 8;
    let first = data.len() / layer;
    let last = if new {
        table::SIZE
    } else {
        table::SIZE.min(first + table::SIZE.div_ceil(FRAMES))
    };
    for l in first..last {
        blend.put_layer(l, weights, &mut data);
    }
    if last < table::SIZE {
        slot.work = Some((weights, data));
        return;
    }
    // A file's own values at full strength, to the bit.
    let image = match source {
        Source::File(_, t) if weights == Weights::even(1.0) => t.image(),
        _ => table::texture(data),
    };
    slot.shown = Some(weights);
    slot.fresh = true;
    // A texture of its own: Bevy's table goes, and where the page shares it
    // with another one (`ocw-web`'s memory) that one stays as it is.
    if images.get(&luts.blender_filmic).is_some_and(table::is_ours) {
        if let Err(e) = images.insert(luts.blender_filmic.id(), image) {
            error!("the colour table's slot: {e}");
        }
    } else {
        luts.blender_filmic = images.add(image);
    }
}

fn blend_of(source: &Source, tony: Option<&Image>) -> Result<Blend, String> {
    let tony = tony.ok_or("today's tonemapper table is missing")?;
    let today = Table::of_tony(tony)?;
    Ok(match source {
        Source::File(_, t) => Blend::new(&today, t),
        _ => Blend::new(&today, &vivid::table(tony)?),
    })
}

/// Reads a table's bytes and shows it; a wrong file changes nothing.
pub fn use_table(
    world: &mut World,
    name: &str,
    bytes: &[u8],
    strength: f32,
) -> Result<String, String> {
    let table = Table::from_ktx2(bytes)
        .map_err(|e| format!("look.table {name}: {e}. The picture stays as it was"))?;
    world
        .resource_mut::<ColourLook>()
        .set_table(name, table, strength);
    Ok(world.resource::<ColourLook>().describe() + &view_note(world))
}

/// The fetched tables (the browser); only the one asked for last counts.
fn take_fetched(world: &mut World) {
    let answers = match world.resource::<TableInbox>().answers.lock() {
        Ok(mut v) if !v.is_empty() => std::mem::take(&mut *v),
        _ => return,
    };
    for (name, answer) in answers {
        let Some((_, strength)) = world
            .resource::<TableInbox>()
            .asked
            .clone()
            .filter(|(n, _)| *n == name)
        else {
            continue;
        };
        world.resource_mut::<TableInbox>().asked = None;
        let said = answer
            .map_err(|e| format!("look.table {name}: {e}. The picture stays as it was"))
            .and_then(|b| use_table(world, &name, &b, strength));
        let line = match said {
            Ok(s) => {
                info!("{s}");
                s
            }
            Err(e) => {
                error!("{e}");
                format!("error: {e}")
            }
        };
        if let Some(mut console) = world.get_resource_mut::<ConsoleState>() {
            console.print(line);
        }
    }
}

/// What a view without HDR leaves out.
fn view_note(world: &mut World) -> String {
    let mut q = world.query_filtered::<Has<Hdr>, With<FollowCamera>>();
    if q.iter(world).any(|hdr| !hdr) {
        " (this view is not HDR: the tonemapper runs in the mesh shaders, all their pipelines are built again; the clouds, rain and spray stay as they are, and of look.grade only exposure and post_saturation act)".into()
    } else {
        String::new()
    }
}

/// `50`, `50%` or `50 %` → 0.5.
fn percent(text: &str) -> Result<f32, String> {
    text.trim()
        .trim_end_matches('%')
        .trim_end()
        .parse::<f32>()
        .ok()
        .filter(|v| (0.0..=100.0).contains(v))
        .map(|v| v / 100.0)
        .ok_or_else(|| format!("a strength from 0 to 100 (%), not {text:?}"))
}

// --- look.grade --------------------------------------------------------------

const GLOBALS: [&str; 7] = [
    "exposure",
    "temperature",
    "tint",
    "hue",
    "post_saturation",
    "midtones_start",
    "midtones_end",
];
const SECTIONS: [&str; 3] = ["shadows", "midtones", "highlights"];
const FIELDS: [&str; 5] = ["saturation", "contrast", "gamma", "gain", "lift"];

fn section_field<'a>(s: &'a mut ColorGradingSection, name: &str) -> Option<&'a mut f32> {
    Some(match name {
        "saturation" => &mut s.saturation,
        "contrast" => &mut s.contrast,
        "gamma" => &mut s.gamma,
        "gain" => &mut s.gain,
        "lift" => &mut s.lift,
        _ => return None,
    })
}

/// The value a key names (`exposure`, `shadows.lift`, …).
fn grade_field<'a>(g: &'a mut ColorGrading, key: &str) -> Option<&'a mut f32> {
    if let Some((section, name)) = key.split_once('.') {
        let s = match section {
            "shadows" => &mut g.shadows,
            "midtones" => &mut g.midtones,
            "highlights" => &mut g.highlights,
            _ => return None,
        };
        return section_field(s, name);
    }
    let o = &mut g.global;
    Some(match key {
        "exposure" => &mut o.exposure,
        "temperature" => &mut o.temperature,
        "tint" => &mut o.tint,
        "hue" => &mut o.hue,
        "post_saturation" => &mut o.post_saturation,
        "midtones_start" => &mut o.midtones_range.start,
        "midtones_end" => &mut o.midtones_range.end,
        _ => return None,
    })
}

/// `g` with the `KEY=VALUE` words applied; all of them or none.
pub fn graded(g: &ColorGrading, words: &[String]) -> Result<ColorGrading, String> {
    let mut g = g.clone();
    for w in words {
        let (key, value) = w
            .split_once('=')
            .ok_or_else(|| format!("KEY=VALUE, not {w:?}"))?;
        let v: f32 = value
            .parse()
            .ok()
            .filter(|v: &f32| v.is_finite() && v.abs() <= 20.0)
            .ok_or_else(|| format!("{key}: a number from -20 to 20, not {value:?}"))?;
        let field = grade_field(&mut g, key).ok_or_else(|| {
            format!(
                "no {key:?}: {}, or {} followed by .{}",
                GLOBALS.join(", "),
                SECTIONS.join(" | "),
                FIELDS.join(" | .")
            )
        })?;
        *field = v;
    }
    let r = &g.global.midtones_range;
    if r.start >= r.end {
        return Err(format!(
            "the midtones begin at {} and end at {}: the end has to be above the start",
            r.start, r.end
        ));
    }
    Ok(g)
}

/// The values off their defaults, as `look.grade` takes them.
fn grade_words(g: &ColorGrading) -> String {
    let (mut g, mut plain) = (g.clone(), ColorGrading::default());
    let keys = GLOBALS.iter().map(|k| (*k).to_owned()).chain(
        SECTIONS
            .iter()
            .flat_map(|s| FIELDS.iter().map(move |f| format!("{s}.{f}"))),
    );
    keys.filter_map(|k| {
        let v = *grade_field(&mut g, &k)?;
        (v != *grade_field(&mut plain, &k)?).then(|| format!("{k}={v}"))
    })
    .collect::<Vec<_>>()
    .join(" ")
}

// --- commands ------------------------------------------------------------------

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("look.vivid")
            .about("Vivid color mode: how strong the game's colours are in % (0: the colours before, 100: the whole look; setting display.vivid_color_mode); without an argument: what runs")
            .arg(Arg::new("percent")),
        |world, m| {
            if let Some(p) = m.get_one::<String>("percent") {
                let s = percent(p)?;
                world.resource_mut::<TableInbox>().asked = None;
                world.resource_mut::<ColourLook>().set_vivid(s);
            }
            Ok(world.resource::<ColourLook>().describe())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("look.tonemapper")
            .about("The plain tonemapper of the ride and flight views (comparisons): tony (TonyMcMapface, the default), agx or neutral (Khronos PBR Neutral); a table goes; without an argument: what runs")
            .arg(Arg::new("name").value_parser(TONEMAPPERS.map(|(n, _)| n))),
        |world, m| {
            if let Some(name) = m.get_one::<String>("name") {
                let (_, t) = TONEMAPPERS
                    .into_iter()
                    .find(|(n, _)| n == name)
                    .ok_or("tony | agx | neutral")?;
                world.resource_mut::<TableInbox>().asked = None;
                world.resource_mut::<ColourLook>().set_tonemapper(t);
            }
            Ok(world.resource::<ColourLook>().describe() + &view_note(world))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("look.table")
            .about("A graded tonemapper table for the ride and flight views: a KTX2 file of `scripts/colour_fit.py bake` (in the browser its address), with the strength in % (default 100); off: the plain tonemapper (look.vivid brings the game's colours back); without an argument: what runs")
            .arg(Arg::new("file"))
            .arg(Arg::new("strength").help("0 – 100 %; 0 is the plain tonemapper")),
        |world, m| {
            let strength = m
                .get_one::<String>("strength")
                .map_or(Ok(1.0), |s| percent(s))?;
            match m.get_one::<String>("file").map(String::as_str) {
                None => {}
                Some("off") => {
                    world.resource_mut::<TableInbox>().asked = None;
                    world.resource_mut::<ColourLook>().clear_table();
                }
                Some(file) => {
                    if let Some(fetch) = world.get_resource::<FetchTable>().copied() {
                        let mut inbox = world.resource_mut::<TableInbox>();
                        inbox.asked = Some((file.into(), strength));
                        (fetch.0)(file.into(), inbox.clone());
                        return Ok(format!("loading {file}"));
                    }
                    let bytes = std::fs::read(file).map_err(|e| {
                        format!("look.table {file}: {e}. The picture stays as it was")
                    })?;
                    let name = std::path::Path::new(file)
                        .file_stem()
                        .map_or_else(|| file.into(), |s| s.to_string_lossy());
                    return use_table(world, &name, &bytes, strength);
                }
            }
            Ok(world.resource::<ColourLook>().describe() + &view_note(world))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("look.strength")
            .about("The strength of the running table in % (0: the plain tonemapper, 100: the whole table); without an argument: what runs")
            .arg(Arg::new("percent")),
        |world, m| {
            if let Some(p) = m.get_one::<String>("percent") {
                let s = percent(p)?;
                if !world.resource_mut::<ColourLook>().set_strength(s) {
                    return Err("no table (look.table FILE, look.vivid)".into());
                }
            }
            Ok(world.resource::<ColourLook>().describe())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("look.grade")
            .about("Bevy's colour grading in front of the tonemapper of the ride and flight views: KEY=VALUE …, off: none; keys: exposure, temperature, tint, hue, post_saturation, midtones_start, midtones_end, and shadows. | midtones. | highlights. with saturation, contrast, gamma, gain, lift; without an argument: what runs")
            .arg(
                Arg::new("values")
                    .num_args(0..)
                    .allow_hyphen_values(true),
            ),
        |world, m| {
            let words: Vec<String> = m
                .get_many::<String>("values")
                .map(|v| v.cloned().collect())
                .unwrap_or_default();
            let mut look = world.resource_mut::<ColourLook>();
            match words.as_slice() {
                [] => {}
                [w] if w == "off" => look.set_grading(ColorGrading::default()),
                w => {
                    let g = graded(&look.grading, w)?;
                    look.set_grading(g);
                }
            }
            Ok(world.resource::<ColourLook>().describe() + &view_note(world))
        },
    ));
}

#[cfg(test)]
mod tests;
