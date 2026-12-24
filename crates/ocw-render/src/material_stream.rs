//! The material library's textures over the network (realism plan E1, spec
//! 4.6 *The browser's texture set*): the browser app inserts a
//! [`MaterialStream`]; the ride starts with the library's look (sizes, mean
//! colours, class mixes, all in the program) and flat surfaces, and takes
//! the textures one file at a time while riding.
//!
//! - **Which:** the format family the GPU reads
//!   ([`Family::choose`] from Bevy's `CompressedImageFormats`), in the
//!   sizes of the device's [`Tier`]; only the packs this place needs – the
//!   ground set of the worlds ridden, the roads, the trees' crowns where the
//!   quality level draws their patterns, the houses, the gear.
//! - **When:** from [`MaterialStream::riding`] on, nearest to the rider's
//!   eye first (road, ground, crowns, houses, gear), one request at a time, one
//!   upload a frame.
//! - **Under a phone's graphics memory limit** ([`TextureRoom`]): they load
//!   only when all of them fit below it with [`ROOM_MARGIN`] to spare, and
//!   then stay for the ride; when the world itself needs the room they
//!   make way ([`make_way`]) and come back once they fit again.
//! - **Until then, or without them,** the surfaces are drawn in the
//!   materials' mean colours; no tile is built again when they come or go
//!   ([`crate::materials::sync_maps`]).
//!
//! No network here: the app asks [`MaterialStream::next`] what to fetch and
//! puts the answers into the [`Inbox`].

use std::sync::{Arc, Mutex};

use bevy::image::CompressedImageFormats;
use bevy::prelude::*;
use ocw_assets::materials::{MaterialManifest, SHIPPED, UNKNOWN_MEAN};
use ocw_assets::web_set::{
    BUILDING_PACK, CROWN_PACK, Family, GEAR_PACK, Map, Pack, ROAD_PACK, Tier, WebFile, WebIndex,
    crown_pack, ground_pack, packs, read_pack,
};

use crate::materials::{ANISOTROPY, MaterialLibrary, pack_image};
use crate::package::PackageWorld;

/// Anisotropic filtering of a phone's textures (each step costs samples).
pub const PHONE_ANISOTROPY: u16 = 2;
/// Textures are asked for only while all that are still missing fit under
/// the limit with this much to spare (bytes): what the world's own sum
/// moves while riding along.
pub const ROOM_MARGIN: u64 = 2 << 20;
/// How often the textures make way for the world before they stay away for
/// the rest of the ride (a place that keeps needing the room would switch
/// the look back and forth).
pub const MOST_RETURNS: u8 = 3;
/// How often a file is tried.
const TRIES: u8 = 2;

/// The graphics memory left under a phone's limit, the textures' own
/// counted as used (bytes; negative: over it; `None`: no limit).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextureRoom(pub Option<i64>);

/// What the app is to fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `index.json`.
    Index,
    File(WebFile),
}

/// An answer: the request and its bytes.
pub type Answer = (Request, Result<Vec<u8>, String>);

/// Where the app's fetch tasks put their answers.
#[derive(Clone, Default)]
pub struct Inbox(Arc<Mutex<Vec<Answer>>>);

impl Inbox {
    pub fn put(&self, request: Request, answer: Result<Vec<u8>, String>) {
        if let Ok(mut v) = self.0.lock() {
            v.push((request, answer));
        }
    }

    fn take(&self) -> Option<Answer> {
        let mut v = self.0.lock().ok()?;
        (!v.is_empty()).then(|| v.remove(0))
    }
}

/// One pack's way to the GPU.
#[derive(Debug, Default)]
struct Loading {
    albedo: Option<Handle<Image>>,
    normal: Option<Handle<Image>>,
    tries: u8,
    bytes: u64,
    /// Given up (the surfaces stay flat).
    failed: bool,
    done: bool,
}

/// The textures of the page's set: what is wanted, asked for and here.
#[derive(Resource)]
pub struct MaterialStream {
    pub tier: Tier,
    /// Only this family (the page option `materials=…,etc2`; a test).
    pub only: Option<Family>,
    /// The ride is on the screen: textures may load.
    pub riding: bool,
    pub inbox: Inbox,
    family: Option<Family>,
    all: Vec<Pack>,
    index: Option<WebIndex>,
    asked: Option<Request>,
    index_tries: u8,
    loading: std::collections::BTreeMap<String, Loading>,
    /// How often they made way.
    returns: u8,
    /// Why no (more) textures come.
    stopped: Option<String>,
}

impl MaterialStream {
    pub fn new(tier: Tier) -> Self {
        Self {
            tier,
            only: None,
            riding: false,
            inbox: Inbox::default(),
            family: None,
            all: Vec::new(),
            index: None,
            asked: None,
            index_tries: 0,
            loading: Default::default(),
            returns: 0,
            stopped: None,
        }
    }

    /// The family for a GPU with `support` and the library's look; an
    /// error where it reads none (the flat land-use colours stay).
    pub fn start(&mut self, support: CompressedImageFormats) -> Result<MaterialLibrary, String> {
        let has = |f: Family| {
            support.contains(match f {
                Family::Bc => CompressedImageFormats::BC,
                Family::Astc => CompressedImageFormats::ASTC_LDR,
                Family::Etc2 => CompressedImageFormats::ETC2,
            })
        };
        let family = match self.only {
            Some(f) if has(f) => f,
            Some(f) => return Err(format!("the GPU has no {} textures", f.name())),
            None => Family::choose(has(Family::Bc), has(Family::Astc), has(Family::Etc2))
                .ok_or("the GPU has no compressed textures")?,
        };
        let manifest = MaterialManifest::parse(SHIPPED).map_err(|e| e.join("; "))?;
        self.family = Some(family);
        self.all = packs(&manifest);
        self.all.push(crown_pack());
        MaterialLibrary::look_only(&manifest, |m| m.mean.unwrap_or(UNKNOWN_MEAN))
    }

    pub fn family(&self) -> Option<Family> {
        self.family
    }

    /// Why no (more) textures come, if so.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// Whether every pack of `wanted` is drawn (or given up).
    pub fn complete(&self, wanted: &[String]) -> bool {
        self.stopped.is_some()
            || wanted
                .iter()
                .all(|p| self.loading.get(p).is_some_and(|l| l.done || l.failed))
    }

    /// Bytes of the textures drawn now (GPU memory, and what was
    /// downloaded for them).
    pub fn bytes(&self) -> u64 {
        let done = self.loading.values().filter(|l| l.done);
        done.map(|l| l.bytes).sum()
    }

    /// The packs drawn now.
    pub fn drawn(&self) -> Vec<&str> {
        let done = self.loading.iter().filter(|(_, l)| l.done);
        done.map(|(p, _)| p.as_str()).collect()
    }

    /// One line for the console and the tests.
    pub fn status(&self) -> String {
        let family = self.family.map_or("no format", Family::name);
        let here = self.drawn();
        let mut s = format!(
            "{family}, {} size, {:.1} MB: {}",
            self.tier.name(),
            self.bytes() as f64 / 1e6,
            if here.is_empty() {
                "no textures yet".to_owned()
            } else {
                here.join(", ")
            }
        );
        if let Some(why) = &self.stopped {
            s.push_str(&format!("; stopped: {why}"));
        }
        s
    }

    /// The maps `pack` has.
    fn maps(&self, pack: &str) -> &'static [Map] {
        let known = self.all.iter().find(|p| p.id == pack);
        known.map_or(&Map::ALL, Pack::maps)
    }

    /// The next thing to fetch for the packs `wanted` (most visible first),
    /// if any now: nothing before the ride is on, while an answer is
    /// awaited, or while what is missing does not fit into `room`
    /// ([`TextureRoom`]).
    pub fn next(&mut self, wanted: &[String], room: Option<i64>) -> Option<Request> {
        let family = self.family?;
        if !self.riding || self.asked.is_some() || self.stopped.is_some() {
            return None;
        }
        let request = match &self.index {
            None => Request::Index,
            Some(index) => {
                let (pack, map) = wanted.iter().find_map(|p| {
                    let l = self.loading.get(p);
                    if l.is_some_and(|l| l.done || l.failed) {
                        return None;
                    }
                    let map = if l.is_none_or(|l| l.albedo.is_none()) {
                        Map::Albedo
                    } else {
                        Map::Normal
                    };
                    Some((p.clone(), map))
                })?;
                let Some(f) = index.find(&pack, map, family, self.tier) else {
                    warn!(
                        "materials: the set has no {pack} {} ({})",
                        map.name(),
                        family.name()
                    );
                    self.loading.entry(pack).or_default().failed = true;
                    return None;
                };
                let missing = self.missing(index, family, wanted);
                if room.is_some_and(|r| r < (missing + ROOM_MARGIN) as i64) {
                    return None;
                }
                Request::File(f.clone())
            }
        };
        self.asked = Some(request.clone());
        Some(request)
    }

    /// The bytes of `wanted` that are not on the GPU yet.
    fn missing(&self, index: &WebIndex, family: Family, wanted: &[String]) -> u64 {
        let mut sum = 0;
        for p in wanted {
            let l = self.loading.get(p);
            if l.is_some_and(|l| l.done || l.failed) {
                continue;
            }
            for map in self.maps(p).iter().copied() {
                let here = l.is_some_and(|l| match map {
                    Map::Albedo => l.albedo.is_some(),
                    Map::Normal => l.normal.is_some(),
                });
                if !here {
                    let f = index.find(p, map, family, self.tier);
                    sum += f.map_or(0, |f| f.bytes);
                }
            }
        }
        sum
    }

    /// Takes an answer; a pack whose textures are here is returned.
    fn answer(
        &mut self,
        (request, answer): Answer,
        images: &mut Assets<Image>,
    ) -> Option<(String, Handle<Image>, Option<Handle<Image>>)> {
        // (An answer to a question of before a stop is let go.)
        if self.asked.as_ref() != Some(&request) || self.stopped.is_some() {
            self.asked = None;
            return None;
        }
        self.asked = None;
        let f = match request {
            Request::Index => {
                let index = answer.and_then(|b| {
                    WebIndex::parse(std::str::from_utf8(&b).map_err(|e| e.to_string())?)
                });
                match index {
                    Ok(i) => self.index = Some(i),
                    Err(e) => {
                        self.index_tries += 1;
                        if self.index_tries >= TRIES {
                            warn!("materials: {e}; the surfaces stay flat");
                            self.stopped = Some(e);
                        }
                    }
                }
                return None;
            }
            Request::File(f) => f,
        };
        let layers = self
            .all
            .iter()
            .find(|p| p.id == f.pack)
            .map(|p| p.materials.clone())
            .unwrap_or_default();
        let both = self.maps(&f.pack).contains(&Map::Normal);
        let l = self.loading.entry(f.pack.clone()).or_default();
        match answer.and_then(|b| read_pack(&f, &layers, &b)) {
            Ok(t) => {
                l.bytes += t.bytes() as u64;
                let anisotropy = match self.tier {
                    Tier::Full => ANISOTROPY,
                    Tier::Phone => PHONE_ANISOTROPY,
                };
                let image = images.add(pack_image(t, anisotropy));
                match f.map {
                    Map::Albedo => l.albedo = Some(image),
                    Map::Normal => l.normal = Some(image),
                }
            }
            Err(e) => {
                l.tries += 1;
                if l.tries >= TRIES {
                    warn!("materials: {e}; {} stays flat", f.pack);
                    l.failed = true;
                    (l.albedo, l.normal) = (None, None);
                }
            }
        }
        if l.albedo.is_none() || (both && l.normal.is_none()) {
            return None;
        }
        l.done = true;
        // (The library holds them from here on, so that dropping it there
        // frees them.)
        Some((f.pack, l.albedo.take()?, l.normal.take()))
    }
}

/// The packs the worlds ridden need, the most visible first; `crowns`: with
/// the patterns on the trees' crowns.
pub fn wanted_packs(
    library: &MaterialLibrary,
    world: Option<&PackageWorld>,
    crowns: bool,
) -> Vec<String> {
    let mut v = vec![ROAD_PACK.to_owned()];
    if let Some(w) = world {
        for m in w.set.members() {
            if let Some(p) = m.package() {
                let id = ground_pack(&library.set_for(p.time_zone.as_deref()).id);
                if !v.contains(&id) {
                    v.push(id);
                }
            }
        }
    }
    if crowns {
        v.push(CROWN_PACK.to_owned());
    }
    if world.is_some() {
        v.push(BUILDING_PACK.to_owned());
    }
    v.push(GEAR_PACK.to_owned());
    v
}

/// What the app is to fetch now, if anything ([`MaterialStream::next`]).
pub fn next_request(world: &mut World) -> Option<Request> {
    let library = world.get_resource::<MaterialLibrary>()?;
    let level = world.get_resource::<crate::quality::RenderQuality>();
    let switch = world.get_resource::<crate::crowns::CrownSwitch>();
    let crowns = level
        .is_some_and(|q| crate::crowns::wanted(&q.0, switch.copied().unwrap_or_default(), true));
    let wanted = wanted_packs(library, world.get_resource::<PackageWorld>(), crowns);
    let room = world.get_resource::<TextureRoom>().and_then(|h| h.0);
    world
        .get_resource_mut::<MaterialStream>()?
        .bypass_change_detection()
        .next(&wanted, room)
}

/// Takes one answer a frame: a texture is uploaded alone in its frame, and
/// a pack whose textures are here is given to the library.
pub fn take_textures(
    stream: Option<ResMut<MaterialStream>>,
    library: Option<ResMut<MaterialLibrary>>,
    mut images: ResMut<Assets<Image>>,
) {
    let (Some(mut stream), Some(mut library)) = (stream, library) else {
        return;
    };
    let Some(answer) = stream.inbox.take() else {
        return;
    };
    let Some((pack, albedo, normal)) = stream.answer(answer, &mut images) else {
        return;
    };
    library.put(&pack, albedo, normal);
    info!("materials: {}", stream.status());
}

/// Over a phone's graphics memory limit the textures make way for the
/// world: the surfaces are drawn in their mean colours until the textures
/// fit again (from the browser's cache then). After [`MOST_RETURNS`] they
/// stay away, and tiles built from then on make no splat weights.
pub fn make_way(
    room: Option<Res<TextureRoom>>,
    stream: Option<ResMut<MaterialStream>>,
    library: Option<ResMut<MaterialLibrary>>,
) {
    let (Some(mut stream), Some(mut library)) = (stream, library) else {
        return;
    };
    let Some(over) = room.and_then(|r| r.0).filter(|r| *r < 0) else {
        return;
    };
    if stream.loading.is_empty() {
        return;
    }
    let bytes = stream.bytes();
    stream.loading.clear();
    stream.asked = None;
    stream.returns += 1;
    library.drop_maps();
    if stream.returns > MOST_RETURNS {
        stream.stopped = Some("short of graphics memory".into());
        library.flat = true;
    }
    info!(
        "materials: {:.1} MB of textures made way, {:.1} MB over the graphics memory limit",
        bytes as f64 / 1e6,
        -over as f64 / 1e6
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{MaterialState, MaterialsPlugin};
    use crate::road_material::{RoadMaterial, RoadMaterials};
    use bevy::image::CompressedImageFormatSupport;
    use ocw_assets::ktx2::{Texture, full_chain, write};
    use ocw_assets::web_set::{INDEX_VERSION, META_LAYERS};

    /// A set of tiny textures (one block a layer would be refused: the
    /// tests' index says the real sizes, the files are made on demand).
    fn index(family: Family, tier: Tier) -> WebIndex {
        let manifest = MaterialManifest::parse(SHIPPED).unwrap();
        let mut files = Vec::new();
        for p in packs(&manifest).into_iter().chain([crown_pack()]) {
            for map in p.maps().iter().copied() {
                files.push(WebFile {
                    pack: p.id.clone(),
                    map,
                    family,
                    px: tier.px(family),
                    file: format!("{}.{}.ktx2", p.id, map.name()),
                    bytes: 1000,
                    sha256: "0".repeat(64),
                });
            }
        }
        WebIndex {
            version: INDEX_VERSION,
            files,
        }
    }

    fn file_bytes(f: &WebFile) -> Vec<u8> {
        let manifest = MaterialManifest::parse(SHIPPED).unwrap();
        let pack = packs(&manifest)
            .into_iter()
            .chain([crown_pack()])
            .find(|p| p.id == f.pack)
            .unwrap();
        let format = f.map.format(f.family);
        let layers = pack.materials.len() as u32;
        write(&Texture {
            format,
            width: f.px,
            height: f.px,
            layers,
            levels: (0..full_chain(f.px, f.px))
                .map(|i| vec![0; format.level_bytes(f.px >> i, f.px >> i) * layers as usize])
                .collect(),
            metadata: vec![(META_LAYERS.into(), pack.materials.join(" "))],
        })
        .unwrap()
    }

    /// An app as the browser's: a phone's GPU, a road material made before
    /// any texture is here.
    fn app(support: CompressedImageFormats) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<RoadMaterial>()
            .add_plugins(crate::console::ConsoleCorePlugin)
            .insert_resource(CompressedImageFormatSupport(support))
            .insert_resource(MaterialStream::new(Tier::Phone))
            .add_plugins(MaterialsPlugin);
        app.update();
        app
    }

    fn road(app: &mut App) -> Handle<RoadMaterial> {
        let lib = app.world().resource::<MaterialLibrary>().clone();
        let mut assets = app.world_mut().resource_mut::<Assets<RoadMaterial>>();
        RoadMaterials::new(&mut assets, Some(&lib), &Default::default()).strips
    }

    /// Answers every request until none is left; the packs' files in order.
    fn serve(app: &mut App, family: Family) -> Vec<String> {
        let mut asked = Vec::new();
        while let Some(r) = next_request(app.world_mut()) {
            // Only one request at a time.
            assert_eq!(next_request(app.world_mut()), None);
            let body = match &r {
                Request::Index => index(family, Tier::Phone).to_json().into_bytes(),
                Request::File(f) => {
                    asked.push(f.file.clone());
                    file_bytes(f)
                }
            };
            let inbox = app.world().resource::<MaterialStream>().inbox.clone();
            inbox.put(r, Ok(body));
            app.update();
        }
        asked
    }

    /// A phone's ride: flat with the library's look first, nothing asked
    /// for before the ride is on; then the road, then the gear, into the
    /// materials that are already drawn; they make way for the world and
    /// come back, a few times at most.
    #[test]
    fn a_phone_starts_flat_takes_the_textures_and_makes_way() {
        let mut app = app(CompressedImageFormats::ASTC_LDR | CompressedImageFormats::ETC2);
        assert!(matches!(
            app.world().resource::<MaterialState>(),
            MaterialState::Streaming(_)
        ));
        let handle = road(&mut app);
        let look = |app: &App| {
            let m = app.world().resource::<Assets<RoadMaterial>>();
            let e = &m.get(&handle).unwrap().extension;
            // The colour of a surface is there before its picture and stays
            // when it goes (realism stage TX1c).
            let lib = app.world().resource::<MaterialLibrary>();
            let [r, g, b] = lib.road_tints[0];
            assert!(r < 0.5, "asphalt is darker than its picture");
            assert_eq!(e.look.tints[0], Vec4::new(r, g, b, 1.0));
            assert_eq!(e.look.tints[1], Vec4::ONE, "worn asphalt");
            (e.look.mode.x, e.albedo.is_some(), e.look.sizes[0].x)
        };
        let (textured, maps, size) = look(&app);
        assert_eq!((textured, maps), (0.0, false));
        assert!(size > 0.0);
        assert_eq!(next_request(app.world_mut()), None, "before the ride");

        app.world_mut().resource_mut::<MaterialStream>().riding = true;
        let asked = serve(&mut app, Family::Astc);
        assert_eq!(
            asked,
            [
                "road.albedo.ktx2",
                "road.normal.ktx2",
                "gear.albedo.ktx2",
                "gear.normal.ktx2"
            ]
        );
        assert_eq!(look(&app), (1.0, true, size));
        let stream = app.world().resource::<MaterialStream>();
        assert_eq!(stream.family(), Some(Family::Astc));
        assert!(stream.bytes() > 1_000_000 && stream.bytes() < 2_500_000);
        assert_eq!(app.world().resource::<Assets<Image>>().len(), 4);

        for turn in 0..=MOST_RETURNS {
            // Little room left: they stay.
            app.insert_resource(TextureRoom(Some(0)));
            app.update();
            assert_eq!(look(&app), (1.0, true, size));
            app.insert_resource(TextureRoom(Some(-1)));
            app.update();
            app.update();
            assert_eq!(look(&app), (0.0, false, size));
            assert_eq!(app.world().resource::<Assets<Image>>().len(), 0, "freed");
            assert_eq!(next_request(app.world_mut()), None, "over the limit");
            app.insert_resource(TextureRoom(Some(20 << 20)));
            let again = serve(&mut app, Family::Astc).len();
            assert_eq!(again, if turn < MOST_RETURNS { 4 } else { 0 });
        }
        assert!(app.world().resource::<MaterialLibrary>().flat);
    }

    /// The crowns' patterns come where the level draws them – on a phone's
    /// Low too, in a headset never –, as one texture, and reach the trees'
    /// material; they make way with the others.
    #[test]
    fn the_crowns_patterns_come_as_one_texture_and_reach_the_trees() {
        use crate::quality::{QualityLevel, QualityPreset, RenderQuality};
        use crate::see_through::SeeThroughMaterial;
        let mut app = app(CompressedImageFormats::ASTC_LDR);
        app.init_asset::<SeeThroughMaterial>()
            .add_plugins((crate::bark::BarkPlugin, crate::crowns::CrownPlugin));
        let set = |app: &mut App, l| {
            app.insert_resource(RenderQuality(QualityPreset::of(l)))
                .update()
        };
        let trees = {
            let mut a = app.world_mut().resource_mut::<Assets<SeeThroughMaterial>>();
            a.add(crate::see_through::see_through(StandardMaterial::default()))
        };
        let shown = |app: &App| {
            let a = app.world().resource::<Assets<SeeThroughMaterial>>();
            let e = &a.get(&trees).unwrap().extension;
            assert!(
                e.bark[0].x == 0.0 && e.bark_normal.is_none(),
                "no bark here"
            );
            let mode = e.bark[crate::crowns::LOOK];
            assert_eq!(e.bark_albedo.is_some(), mode.x > 0.0);
            (mode.x > 0.0).then_some([mode.y, mode.z])
        };
        app.world_mut().resource_mut::<MaterialStream>().riding = true;
        set(&mut app, QualityLevel::Headset);
        assert_eq!(serve(&mut app, Family::Astc).len(), 4, "road and gear");
        assert_eq!(shown(&app), None);
        set(&mut app, QualityLevel::Low);
        assert_eq!(serve(&mut app, Family::Astc), ["crowns.albedo.ktx2"]);
        app.update();
        assert_eq!(shown(&app), Some(crate::quality::CROWN_FADE_PHONE_M));
        set(&mut app, QualityLevel::Quest1);
        assert_eq!(shown(&app), None);
        set(&mut app, QualityLevel::High);
        assert_eq!(shown(&app), Some(crate::quality::CROWN_FADE_M));
        app.insert_resource(TextureRoom(Some(-1)));
        app.update();
        app.update();
        assert_eq!(shown(&app), None);
        assert_eq!(app.world().resource::<Assets<Image>>().len(), 0, "freed");
    }

    /// Nothing is asked for before all of it fits.
    #[test]
    fn without_room_nothing_is_loaded() {
        let mut app = app(CompressedImageFormats::ETC2);
        app.world_mut().resource_mut::<MaterialStream>().riding = true;
        let r = next_request(app.world_mut()).unwrap();
        assert_eq!(r, Request::Index);
        let inbox = app.world().resource::<MaterialStream>().inbox.clone();
        let json = index(Family::Etc2, Tier::Phone).to_json();
        inbox.put(r, Ok(json.into_bytes()));
        app.update();
        // Two packs of two files of 1000 bytes.
        let all = ROOM_MARGIN as i64 + 4000;
        app.insert_resource(TextureRoom(Some(all - 1)));
        assert_eq!(next_request(app.world_mut()), None);
        app.insert_resource(TextureRoom(Some(all)));
        assert!(matches!(
            next_request(app.world_mut()),
            Some(Request::File(f)) if f.pack == ROAD_PACK
        ));
    }

    /// A GPU without any of the formats keeps today's flat colours; a site
    /// without the set, or with a broken file, a flat but whole ride.
    #[test]
    fn without_formats_or_files_the_ride_stays_flat() {
        let app1 = app(CompressedImageFormats::NONE);
        assert!(app1.world().get_resource::<MaterialLibrary>().is_none());

        let mut app = app(CompressedImageFormats::BC);
        app.world_mut().resource_mut::<MaterialStream>().riding = true;
        let inbox = app.world().resource::<MaterialStream>().inbox.clone();
        for _ in 0..2 {
            let r = next_request(app.world_mut()).unwrap();
            inbox.put(r, Err("HTTP 404".into()));
            app.update();
        }
        assert_eq!(next_request(app.world_mut()), None);
        let stream = app.world().resource::<MaterialStream>();
        assert_eq!(stream.stopped(), Some("HTTP 404"));
        assert!(app.world().resource::<MaterialLibrary>().road.is_none());
    }

    #[test]
    fn a_broken_file_is_tried_twice_and_left_out() {
        let mut app = app(CompressedImageFormats::ASTC_LDR);
        app.world_mut().resource_mut::<MaterialStream>().riding = true;
        let mut roads = 0;
        while let Some(r) = next_request(app.world_mut()) {
            let body = match &r {
                Request::Index => index(Family::Astc, Tier::Phone).to_json().into_bytes(),
                Request::File(f) if f.pack == ROAD_PACK => {
                    roads += 1;
                    b"not a texture".to_vec()
                }
                Request::File(f) => file_bytes(f),
            };
            let inbox = app.world().resource::<MaterialStream>().inbox.clone();
            inbox.put(r, Ok(body));
            app.update();
        }
        assert_eq!(roads, 2);
        let lib = app.world().resource::<MaterialLibrary>();
        assert!(lib.road.is_none());
        assert!(lib.gear.as_ref().unwrap().maps.is_some());
    }

    /// The shaders read a normal's x and y in both layouts.
    #[test]
    fn every_material_shader_decodes_normals_with_normal_xy() {
        for (name, src) in [
            ("ground", include_str!("ground.wesl")),
            ("road", include_str!("road.wesl")),
            ("building", include_str!("building.wesl")),
            ("gear", include_str!("gear.wesl")),
        ] {
            assert!(src.contains("import ocw_render::maps;"), "{name}");
            for l in src
                .lines()
                .filter(|l| l.contains("(normal_array") || l.contains(".normal],"))
            {
                assert!(l.contains("maps::normal_xy("), "{name}: {l}");
            }
        }
    }
}
