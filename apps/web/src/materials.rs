//! The material library in the browser (realism plan E1, spec 4.6 *The
//! browser's texture set*): the glue between the page and
//! [`ocw_render::material_stream`], which decides what to load and when.
//!
//! - The page configuration's `materials` names the folder of the set
//!   (`ocw-assets materials web`: `index.json` and the KTX2 packs). A page
//!   without the key has no library, as before.
//! - The page option `materials=` is for comparisons: `off` (the flat
//!   colours of before), `on`, `phone` or `full` (the sizes, whatever the
//!   device), `bc`, `astc` or `etc2` (only this format); several with
//!   commas, e.g. `materials=phone,etc2`.
//! - Files are fetched with `fetch(…, {integrity})`: the browser checks
//!   the SHA-256 of the index off the main thread.
//! - Phones take the small sizes ([`tier_for`]) and give all textures up
//!   at the memory guard's first step ([`crate::memory::guard_memory`]).

use bevy::prelude::*;
use ocw_assets::web_set::{Family, Tier};
use ocw_render::material_stream::{Inbox, MaterialStream, Request, next_request};

use crate::memory::MemoryMode;

/// The page option `materials=` and the page configuration's folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MaterialsOptions {
    /// Where the set is (ends in `/`); `None`: this page has none.
    pub base: Option<String>,
    pub off: bool,
    pub tier: Option<Tier>,
    pub only: Option<Family>,
}

impl MaterialsOptions {
    /// Takes the page option's value; `None` for one that says nothing
    /// known (nothing is changed then).
    pub fn parse(&self, value: &str) -> Option<Self> {
        let mut o = self.clone();
        for word in value.split(',') {
            match word.trim() {
                "off" => o.off = true,
                "on" => o.off = false,
                "phone" => o.tier = Some(Tier::Phone),
                "full" => o.tier = Some(Tier::Full),
                w => o.only = Some(Family::ALL.into_iter().find(|f| f.name() == w)?),
            }
        }
        Some(o)
    }
}

/// The sizes for a device: a phone, tablet or headset (every memory mode
/// but the desktop's) the small ones.
pub fn tier_for(options: &MaterialsOptions, memory: MemoryMode) -> Tier {
    options.tier.unwrap_or(if memory == MemoryMode::Normal {
        Tier::Full
    } else {
        Tier::Phone
    })
}

/// Fetches `url` (checked against the integrity, if given) and puts the
/// answer to the request into the inbox.
pub type FetchFn = fn(String, Option<String>, Request, Inbox);

/// Where the set is and how it is fetched.
#[derive(Resource)]
pub struct MaterialSource {
    pub base: String,
    pub fetch: FetchFn,
}

/// The stream of this visit (before the render plugins: they ask it for
/// the look at their first frame), or none.
pub fn install(app: &mut App, options: &MaterialsOptions, memory: MemoryMode, fetch: FetchFn) {
    let Some(base) = options.base.clone().filter(|_| !options.off) else {
        return;
    };
    let mut stream = MaterialStream::new(tier_for(options, memory));
    stream.only = options.only;
    app.insert_resource(stream)
        .insert_resource(MaterialSource { base, fetch })
        .add_systems(Update, load_materials);
}

/// Asks for the next file once the ride is on the screen.
pub fn load_materials(world: &mut World) {
    let covered = world
        .get_resource::<ocw_ui::start_cover::StartCover>()
        .is_some_and(|c| c.covered());
    let riding = !covered && world.contains_resource::<crate::plugin::Session>();
    let Some(mut stream) = world.get_resource_mut::<MaterialStream>() else {
        return;
    };
    if riding && !stream.riding {
        stream.riding = true;
    }
    let inbox = stream.inbox.clone();
    if let Some(request) = next_request(world) {
        let source = world.resource::<MaterialSource>();
        let (name, integrity) = match &request {
            Request::Index => ("index.json", None),
            Request::File(f) => (f.file.as_str(), f.integrity()),
        };
        (source.fetch)(format!("{}{name}", source.base), integrity, request, inbox);
    }
    *REPORT.lock().expect("not poisoned") =
        world
            .get_resource::<MaterialStream>()
            .map_or(serde_json::Value::Null, |s| {
                serde_json::json!({
                    "family": s.family().map(Family::name),
                    "tier": s.tier.name(),
                    "bytes": s.bytes(),
                    "packs": s.drawn(),
                    "stopped": s.stopped(),
                })
            });
}

static REPORT: std::sync::Mutex<serde_json::Value> = std::sync::Mutex::new(serde_json::Value::Null);

/// What is loaded, for `window.ocw.heap().materials` (the browser tests);
/// `null` without a set.
pub fn report_json() -> serde_json::Value {
    REPORT.lock().expect("not poisoned").clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_option_chooses_sizes_and_format() {
        let page = MaterialsOptions {
            base: Some("materials/".into()),
            ..default()
        };
        assert!(page.parse("off").unwrap().off);
        let o = page.parse("phone,etc2").unwrap();
        assert_eq!((o.tier, o.only), (Some(Tier::Phone), Some(Family::Etc2)));
        assert_eq!(o.base, page.base);
        assert_eq!(page.parse("on").unwrap(), page);
        assert_eq!(page.parse("webp"), None);
        assert_eq!(tier_for(&page, MemoryMode::Normal), Tier::Full);
        for m in [MemoryMode::Phone, MemoryMode::Saver, MemoryMode::Minimal] {
            assert_eq!(tier_for(&page, m), Tier::Phone);
        }
        assert_eq!(tier_for(&o, MemoryMode::Normal), Tier::Phone);
    }

    fn no_fetch(_: String, _: Option<String>, _: Request, _: Inbox) {}

    /// Without the configuration's folder, or with `materials=off`, there
    /// is no stream: the page draws as before.
    #[test]
    fn a_page_without_the_set_has_no_stream() {
        let page = MaterialsOptions {
            base: Some("materials/".into()),
            ..default()
        };
        for (o, some) in [
            (MaterialsOptions::default(), false),
            (page.parse("off").unwrap(), false),
            (page, true),
        ] {
            let mut app = App::new();
            install(&mut app, &o, MemoryMode::Saver, no_fetch);
            assert_eq!(app.world().contains_resource::<MaterialStream>(), some);
        }
    }
}
