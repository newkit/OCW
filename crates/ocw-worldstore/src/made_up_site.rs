//! A made-up files site with an earth on it, for the tests of every crate
//! that reads the server's world list (spec 4.7.5): regions of made-up
//! blocks, routes and names merged into one earth root as
//! `world-builder earth merge` writes it, in memory. Made-up land and
//! keys only.

use std::collections::BTreeMap;

use ocw_world::WorldPackage;
use ocw_world::grid::GridBlock;
use ocw_world::grid::earth::{
    self, EARTH_DIR, EARTH_ROOT_FILE, EarthRoot, RegionSquares, VERSIONS_DIR, object_path,
};
use ocw_world::grid::files::{BlockEntry, GridIndex, INDEX_FORMAT, grid_files};
use ocw_world::grid::names::{self, NameIndex};
use ocw_world::grid::root::{self, BlockManifest, BuiltRoot, RootManifest, Square};
use ocw_world::grid::routes::ZoneRoute;
use ocw_world::manifest::{SigningKeyPair, sha256};

use crate::world_list::{Answer, ListFetch, ListTrust, ListedWorld};

/// The site's catalogue (the address the world list is asked for).
pub const CATALOGUE: &str = "https://files.invalid/worlds/catalogue.json";
/// The site's earth.
pub const EARTH: &str = "https://files.invalid/worlds/earth/root.json";
/// When the made-up earth was signed (2026-12-20 UTC).
pub const AT: i64 = 1_797_724_800;

/// A region of the made-up earth.
#[derive(Debug, Clone, Default)]
pub struct Region {
    pub name: String,
    /// Its graph blocks ("32N/448/5408/16"), all of one or more zones.
    pub blocks: Vec<String>,
    pub routes: Vec<ZoneRoute>,
    pub names: Vec<NameIndex>,
}

impl Region {
    pub fn new(name: &str, blocks: &[&str]) -> Self {
        Self {
            name: name.into(),
            blocks: blocks.iter().map(|b| (*b).to_owned()).collect(),
            ..Self::default()
        }
    }

    pub fn with_names(mut self, names: Vec<NameIndex>) -> Self {
        self.names = names;
        self
    }

    /// With a route `name` from `start` to `end` that begins in the
    /// region's first block.
    pub fn with_route(mut self, name: &str, start: (f64, f64), end: (f64, f64)) -> Self {
        self.routes.push(ZoneRoute {
            name: name.into(),
            slug: ocw_world::grid::routes::slug(name),
            length_km: 12.0,
            climb_m: 800.0,
            start_block: self.blocks[0].clone(),
            start,
            end,
            edges_sha256: None,
        });
        self
    }

    fn squares(&self) -> (RegionSquares, Vec<Vec<u8>>) {
        let mut by: BTreeMap<Square, BlockManifest> = BTreeMap::new();
        for b in &self.blocks {
            let g = GridBlock::parse(b).expect("a block's name");
            let sq = Square::of_block(&g);
            by.entry(sq)
                .or_insert_with(|| BlockManifest::empty(&sq))
                .blocks
                .push(BlockEntry {
                    name: b.clone(),
                    path: g.path(),
                    size: 100,
                    sha256: sha256(b.as_bytes()),
                    tiles: 64,
                });
        }
        let (names, objects) = name_refs(&self.names);
        let manifests = by
            .into_values()
            .map(|mut m| {
                m.set_min_app();
                let bytes = m.to_bytes();
                (m, bytes)
            })
            .collect();
        let r = region(&self.name, self.routes.clone(), manifests, names);
        (r, objects)
    }
}

fn region(
    title: &str,
    routes: Vec<ZoneRoute>,
    manifests: Vec<(BlockManifest, Vec<u8>)>,
    names: Vec<root::NamesRef>,
) -> RegionSquares {
    RegionSquares {
        name: ocw_world::grid::routes::slug(title),
        title: title.into(),
        routes,
        version: "v1".into(),
        root_sha256: sha256(title.as_bytes()),
        source: "Made up".into(),
        manifests,
        names,
        licences: Vec::new(),
        border: Vec::new(),
        built: None,
        enrich: true,
    }
}

/// The name files' references and bytes.
fn name_refs(files: &[NameIndex]) -> (Vec<root::NamesRef>, Vec<Vec<u8>>) {
    let mut b = BuiltRoot {
        root: RootManifest {
            format: 1,
            min_app: None,
            version: "v1".into(),
            created_unix_s: 1,
            source: String::new(),
            zones: Vec::new(),
            manifests: Vec::new(),
            lod: None,
            names: Vec::new(),
        },
        files: Vec::new(),
    };
    b.add_names(files);
    (b.root.names, b.files.into_iter().map(|(_, b)| b).collect())
}

/// The site: the files by URL.
#[derive(Debug, Clone, Default)]
pub struct Site {
    pub files: Vec<(String, Vec<u8>)>,
    /// The earth's version.
    pub version: String,
}

impl Site {
    /// The earth of `regions` at [`EARTH`], unsigned.
    pub fn earth(regions: &[Region]) -> Self {
        Self::signed(regions, None)
    }

    /// Likewise, signed with `key`.
    pub fn signed(regions: &[Region], key: Option<&SigningKeyPair>) -> Self {
        Self::merged(regions.iter().map(Region::squares).collect(), key, AT)
    }

    /// The made-up strip ([`crate::stream::made_up`]) as an earth, with
    /// its blocks, tiles and names to be fetched.
    pub fn strip() -> Self {
        Self::of_package(&crate::stream::made_up::package(400.0, 1))
    }

    /// `pkg` as an earth, with every file of it.
    pub fn of_package(pkg: &WorldPackage) -> Self {
        let (zone, files) = grid_files(pkg).expect("grid files");
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: "v1".into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, "v1", 1).expect("a root");
        let manifests = built
            .files
            .iter()
            .map(|(_, b)| (serde_json::from_slice(b).expect("a manifest"), b.clone()))
            .collect();
        let frame = pkg.projection();
        let ocw_world::geo::Projection::Utm(frame) = frame else {
            panic!("the package has no UTM frame")
        };
        let (names, mut objects) = name_refs(&names::build(
            &frame,
            pkg.graph.as_deref(),
            pkg.places.as_ref(),
        ));
        objects.extend(files.into_iter().map(|(_, b)| b));
        let r = region(&pkg.name, index.zones[0].routes.clone(), manifests, names);
        Self::merged(vec![(r, objects)], None, AT)
    }

    fn merged(
        regions: Vec<(RegionSquares, Vec<Vec<u8>>)>,
        key: Option<&SigningKeyPair>,
        at: i64,
    ) -> Self {
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut prev: Option<(EarthRoot, _)> = None;
        for (r, objects) in regions {
            let read = files.clone();
            let mut read = |p: &str| {
                read.get(p)
                    .cloned()
                    .ok_or_else(|| format!("{p}: not there"))
            };
            let out = earth::merge(prev.as_ref().map(|(r, s)| (r, *s)), &mut read, &r, at)
                .expect("merged");
            files.extend(out.files);
            files.extend(objects.into_iter().map(|b| (object_path(&sha256(&b)), b)));
            let sha = sha256(earth::to_unsigned_json(&out.root).as_bytes());
            prev = Some((out.root, sha));
        }
        let (root, _) = prev.expect("at least one region");
        let json = match key {
            Some(k) => earth::to_signed_json(&root, k),
            None => earth::to_unsigned_json(&root),
        };
        files.insert(
            format!("{VERSIONS_DIR}/{}.json", root.version),
            json.clone().into_bytes(),
        );
        files.insert(EARTH_ROOT_FILE.into(), json.into_bytes());
        Self {
            files: files
                .into_iter()
                .map(|(p, b)| (format!("https://files.invalid/worlds/{EARTH_DIR}/{p}"), b))
                .collect(),
            version: root.version,
        }
    }

    /// The address of the earth's version, as the world list names it.
    pub fn spec(&self) -> String {
        format!(
            "https://files.invalid/worlds/{EARTH_DIR}/{VERSIONS_DIR}/{}.json",
            self.version
        )
    }

    pub fn get(&self, url: &str) -> Answer {
        self.files
            .iter()
            .find(|(u, _)| u == url)
            .map_or(Answer::Missing, |(_, b)| Answer::Body(b.clone()))
    }

    /// The site's worlds as the apps list them (unsigned roots listed).
    pub fn listed(&self) -> Vec<ListedWorld> {
        ListFetch::with(CATALOGUE, ListTrust::default(), Default::default())
            .run(|u| self.get(u))
            .expect("a list")
            .worlds
    }
}
