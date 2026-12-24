//! The colour look of the ride and flight views (spec 11.4.5 *Looks in the
//! app*): the tonemapper, Bevy's colour grading and a graded tonemapper
//! table with a strength.
//!
//! [`ColourLook`] holds the look; [`apply_look`] puts it on the
//! [`FollowCamera`], and the ride photographer's and the headset's cameras
//! copy it from there. The workshop, dressing room, portrait and thumbnail
//! cameras have no part in it: they keep Bevy's TonyMcMapface with its own
//! table. The default look is what the cameras have anyway, so without a
//! change nothing is written.
//!
//! **The table** ([`Table`]) is the finished picture for every light: the
//! tonemapper with the grade in one. It goes into the slot of Bevy's
//! `Tonemapping::BlenderFilmic`, which nothing else here uses, and the
//! cameras switch to that tonemapper. So it costs one texture read as
//! before, and it also reaches the views without HDR (WebGL 2), whose
//! tonemapper runs inside the mesh shaders. At a strength between 0 and 1
//! each texel is blended with today's; **at 0 the camera has its plain
//! tonemapper**, not a table that looks like it.
//!
//! The picture is graded before the HUD is drawn, so the HUD never is.
//! In a view without HDR the clear colour (the sky), the cloud dome, rain,
//! snow and spray do not pass the tonemapper: they keep their colours
//! (realism plan C4b).
//!
//! Developer commands: `look.tonemapper`, `look.table`, `look.strength`,
//! `look.grade`.

pub mod table;

use std::sync::{Arc, Mutex};

use bevy::camera::Hdr;
use bevy::core_pipeline::tonemapping::{Tonemapping, TonemappingLuts};
use bevy::prelude::*;
use bevy::render::view::{ColorGrading, ColorGradingSection};
use clap::{Arg, Command};

use crate::camera::FollowCamera;
use crate::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
pub use table::{Blend, Table};

/// The tonemappers `look.tonemapper` takes, today's first.
pub const TONEMAPPERS: [(&str, Tonemapping); 3] = [
    ("tony", Tonemapping::TonyMcMapface),
    ("agx", Tonemapping::AgX),
    ("neutral", Tonemapping::KhronosPbrNeutral),
];

/// The look of the ride and flight cameras.
#[derive(Resource, Debug, Clone, Default)]
pub struct ColourLook {
    /// Without a table, or at strength 0.
    tonemapper: Tonemapping,
    grading: ColorGrading,
    table: Option<GradedTable>,
}

/// A table with its strength.
#[derive(Debug, Clone)]
struct GradedTable {
    name: String,
    table: Arc<Table>,
    /// With today's table; made when a strength in between is first used.
    blend: Option<Arc<Blend>>,
    strength: f32,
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
        self.table.as_ref().map_or(0.0, |t| t.strength)
    }

    /// A plain tonemapper; a table goes.
    pub fn set_tonemapper(&mut self, t: Tonemapping) {
        self.tonemapper = t;
        self.table = None;
    }

    /// A table at a strength (0 – 1). Its strength 0 is today's
    /// tonemapper, so that one comes back too.
    pub fn set_table(&mut self, name: impl Into<String>, table: Table, strength: f32) {
        self.tonemapper = Tonemapping::default();
        self.table = Some(GradedTable {
            name: name.into(),
            table: Arc::new(table),
            blend: None,
            strength: strength.clamp(0.0, 1.0),
        });
    }

    pub fn clear_table(&mut self) {
        self.table = None;
    }

    /// Another strength for the table; false without one.
    pub fn set_strength(&mut self, strength: f32) -> bool {
        let Some(t) = &mut self.table else {
            return false;
        };
        t.strength = strength.clamp(0.0, 1.0);
        true
    }

    pub fn set_grading(&mut self, g: ColorGrading) {
        self.grading = g;
    }

    /// The texture for the slot; `None` when no table shows. `tony`:
    /// Bevy's TonyMcMapface table.
    fn slot_image(&mut self, tony: Option<&Image>) -> Result<Option<Image>, String> {
        let Some(t) = self.table.as_mut().filter(|t| t.strength > 0.0) else {
            return Ok(None);
        };
        if t.strength >= 1.0 {
            return Ok(Some(t.table.image()));
        }
        let blend = match &t.blend {
            Some(b) => b.clone(),
            None => {
                let today = Table::of_tony(tony.ok_or("today's tonemapper table is missing")?)?;
                let b = Arc::new(Blend::new(&today, &t.table));
                t.blend = Some(b.clone());
                b
            }
        };
        Ok(Some(blend.at(t.strength).image()))
    }

    /// What runs, in words.
    pub fn describe(&self) -> String {
        let name = |t: Tonemapping| {
            TONEMAPPERS
                .iter()
                .find(|(_, k)| *k == t)
                .map_or_else(|| format!("{t:?}"), |(n, _)| (*n).to_owned())
        };
        let mut s = match &self.table {
            Some(t) => format!("table {} at {:.0} %", t.name, 100.0 * t.strength),
            None => format!("tonemapper {}, no table", name(self.tonemapper)),
        };
        if self.grading != ColorGrading::default() {
            s += "; graded: ";
            s += &grade_words(&self.grading);
        }
        s
    }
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
fn apply_look(
    look: Res<ColourLook>,
    mut cameras: Query<(Ref<FollowCamera>, &mut Tonemapping, &mut ColorGrading)>,
) {
    for (camera, mut tonemapping, mut grading) in &mut cameras {
        if look.is_changed() || camera.is_added() {
            tonemapping.set_if_neq(look.tonemapping());
            if *grading != look.grading {
                *grading = look.grading.clone();
            }
        }
    }
}

/// The table into its slot whenever the look changed. The slot keeps the
/// last one when the table goes: no camera reads it then.
fn fill_slot(
    mut look: ResMut<ColourLook>,
    luts: Option<Res<TonemappingLuts>>,
    images: Option<ResMut<Assets<Image>>>,
) {
    if !look.is_changed() || look.strength() <= 0.0 {
        return;
    }
    let (Some(luts), Some(mut images)) = (luts, images) else {
        return;
    };
    let started = bevy::platform::time::Instant::now();
    // The blend kept inside is no change of the look.
    let made = look
        .bypass_change_detection()
        .slot_image(images.get(&luts.tony_mc_mapface));
    match made {
        Ok(Some(image)) => {
            if let Err(e) = images.insert(luts.blender_filmic.id(), image) {
                error!("the colour table's slot: {e}");
            }
            info!(
                "colour look: {} ({:.1} ms)",
                look.describe(),
                started.elapsed().as_secs_f64() * 1e3
            );
        }
        Ok(None) => {}
        Err(e) => {
            error!("colour table: {e}");
            look.clear_table();
        }
    }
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
        " (this view is not HDR: the tonemapper runs in the mesh shaders, all their pipelines are built again; the sky, clouds, rain and spray stay as they are, and of look.grade only exposure and post_saturation act)".into()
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
            .about("A graded tonemapper table for the ride and flight views: a KTX2 file of `scripts/colour_fit.py bake` (in the browser its address), with the strength in % (default 100); off: the plain tonemapper again; without an argument: what runs")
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
            .about("The strength of the look.table table in % (0: the plain tonemapper, 100: the whole table); without an argument: what runs")
            .arg(Arg::new("percent")),
        |world, m| {
            if let Some(p) = m.get_one::<String>("percent") {
                let s = percent(p)?;
                if !world.resource_mut::<ColourLook>().set_strength(s) {
                    return Err("no table (look.table FILE)".into());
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
