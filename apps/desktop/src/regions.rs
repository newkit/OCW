//! The desktop's region downloader (spec 4.7.4 R-2): the engine of
//! `ocw_worldstore::regions` on its own thread, the regions kept in
//! `<world cache>/regions/` (`--world-cache` / `$OCW_WORLD_CACHE` move it;
//! where the streamed world reads them first, S-2). A world's package
//! comes from this computer's world files when it has one – the cache,
//! `--world` and the files beside it, the data folders (the World menu's
//! discovery) – else from the files site (S-2's `HttpRegionSource`: the
//! catalogue's `pkg/` – `$OCW_WORLD_CATALOGUE` moves it –, pinned hosts
//! with `worlds.extra_hosts`, the manifest verified by the trust store,
//! every chunk by its SHA-256).

use std::path::{Path, PathBuf};

use bevy::prelude::World;
use ocw_client::menu::pages::{Activate, Page, Row};
use ocw_client::menu::regions::{self, Selection};
use ocw_ui::regions::RegionDownloads;
use ocw_world::area_index::format_size;
use ocw_worldstore::discover::{SummaryMemo, WorldEntry};
use ocw_worldstore::region_http::{HttpRegionSource, packages_base};
use ocw_worldstore::regions::FirstOf;
use ocw_worldstore::regions::files::{DirStore, PackageFiles, Worker};

use crate::Args;

/// Whether a found package is the area index's world `world`: its
/// manifest id, or a local file named after the id's last part
/// (`black-forest--middle.ocwpkg`).
fn matches(world: &str, id: &str, path: Option<&Path>) -> bool {
    if id == world {
        return true;
    }
    let last = world.rsplit('/').next().unwrap_or(world);
    path.and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem == last || stem == world.replace('/', "-"))
}

/// The ready-made region (4.7.4 Q10 (a)) a listed world belongs to: the
/// one whose worlds hold its package (`None`: a world the area index does
/// not have, e.g. a test build).
pub fn ready_region_of(index: &ocw_world::area_index::AreaIndex, w: &WorldEntry) -> Option<String> {
    index
        .ready_made
        .iter()
        .find(|r| {
            r.tiles.iter().any(|t| {
                std::iter::once(w)
                    .chain(w.parts.iter())
                    .any(|e| matches(&t.world, &e.id, e.path.as_deref()))
            })
        })
        .map(|r| r.id.clone())
}

/// The World menu's direct link for a listed world (World → Change world
/// → the world): *Download* (keep it for offline rides: its ready-made
/// region from the region downloads, spec 4.7.4 R-2) while it is not
/// kept, else its state, opening its page in the download list.
pub fn world_download_row(world: &World, w: &WorldEntry) -> Option<Row> {
    let index = ocw_client::region_selection::bundled_index().ok()?;
    let id = ready_region_of(&index, w)?;
    let sel = Selection::Ready(id);
    let rid = sel.region_id();
    let dl = world.get_resource::<RegionDownloads>()?;
    let listed = dl.status.regions.iter().position(|r| r.id == rid);
    Some(match listed {
        Some(i) => Row {
            label: "Offline copy".into(),
            value: Some(regions::progress(&dl.status.regions[i])),
            left: None,
            right: None,
            confirm: Some(Activate::Open(Page::RegionDownload(i))),
        },
        None => {
            let size = regions::download_set(&index, &sel).map_or(0, |s| s.bytes);
            Row {
                value: Some(format!("{} for offline rides", format_size(size))),
                ..Row::action("Download", format!("region download {rid}"))
            }
        }
    })
}

/// The downloader the menu talks to.
pub fn downloads(args: &Args) -> RegionDownloads {
    let d = crate::ride::discovery(args, None);
    let mut memo = SummaryMemo::default();
    let resolve = move |world: &str| -> Option<PathBuf> {
        let found = ocw_worldstore::discover::discover(&d, &mut memo);
        found
            .iter()
            .flat_map(|w| std::iter::once(w).chain(w.parts.iter()))
            .find(|w| w.blocked.is_none() && matches(world, &w.id, w.path.as_deref()))
            .and_then(|w| w.path.clone())
    };
    let files = PackageFiles::new(Box::new(resolve));
    let store = DirStore::new(crate::worlds::cache(args).root().join("regions"));
    RegionDownloads::with(Box::new(match files_site(args) {
        Some(site) => Worker::spawn(FirstOf::new(files, site), store),
        None => Worker::spawn(files, store),
    }))
}

/// The files site's catalogue (`$OCW_WORLD_CATALOGUE`, else the public
/// one; the same as *Download on join*'s).
pub fn catalogue_url() -> String {
    std::env::var("OCW_WORLD_CATALOGUE")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| ocw_worldstore::http::DEFAULT_CATALOGUE_URL.into())
}

/// The files site as a region source (`None`: the trust store cannot be
/// read – then only this computer's packages).
fn files_site(args: &Args) -> Option<HttpRegionSource> {
    use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
    let opts = crate::worlds::load_options(args)
        .map_err(|e| bevy::log::warn!("region downloads: no files site ({e})"))
        .ok()?;
    let hosts = ocw_client::public::world_hosts(&args.world_extra_hosts);
    Some(
        HttpRegionSource::new(
            HttpRangeFetch::new(HttpConfig {
                hosts,
                ..HttpConfig::default()
            }),
            &packages_base(&catalogue_url()),
            opts.trust,
            opts.now_unix_s,
        )
        .with_meta(ocw_worldstore::stream::disk::meta_dir(opts.cache.root())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, file: &str) -> WorldEntry {
        WorldEntry {
            spec: format!("/data/{file}"),
            id: id.into(),
            version: 1,
            name: file.into(),
            path: Some(PathBuf::from(format!("/data/{file}"))),
            source: ocw_worldstore::discover::Source::Folder,
            size_bytes: 1,
            created_unix_s: None,
            status: ocw_worldstore::discover::Status::Unsigned,
            blocked: None,
            summary: None,
            attributions: Vec::new(),
            parts: Vec::new(),
            also: Vec::new(),
        }
    }

    /// A listed world not kept offers *Download* (its ready-made region);
    /// once in the list, its state opening its download page; a world the
    /// index lacks, nothing (spec 4.7.4 R-2, the World menu's link).
    #[test]
    fn a_listed_world_links_its_download() {
        use ocw_worldstore::regions::{Command, RegionDownloader, RegionStatus, State, Status};
        struct Fixed(Status);
        impl RegionDownloader for Fixed {
            fn send(&self, _: Command) {}
            fn status(&self) -> Status {
                self.0.clone()
            }
        }
        let mut world = World::new();
        world.insert_resource(RegionDownloads::with(Box::new(Fixed(Status::default()))));
        let tf = entry("local/x", "tenerife.ocwpkg");
        let row = world_download_row(&world, &tf).unwrap();
        assert_eq!(row.label, "Download");
        assert_eq!(
            row.confirm,
            Some(Activate::Command("region download ready:tenerife".into()))
        );
        assert!(row.value.unwrap().ends_with("for offline rides"));
        assert!(world_download_row(&world, &entry("local/x", "test-hills.ocwpkg")).is_none());
        // In the list: its state, opening its page there.
        let s = Status {
            regions: vec![RegionStatus {
                id: "ready:tenerife".into(),
                name: "Tenerife".into(),
                state: Some(State::Downloading),
                done: 50,
                total: 100,
                update: None,
                worlds: Vec::new(),
                tiles: Default::default(),
            }],
            ..Status::default()
        };
        world.insert_resource(RegionDownloads::with(Box::new(Fixed(s))));
        let row = world_download_row(&world, &tf).unwrap();
        assert_eq!(row.confirm, Some(Activate::Open(Page::RegionDownload(0))));
        assert!(row.value.unwrap().starts_with("50 %"));
    }

    #[test]
    fn index_worlds_find_their_files() {
        let p = Path::new("/data/pilot/black-forest--middle.ocwpkg");
        assert!(matches("black-forest--middle", "local/x", Some(p)));
        assert!(matches(
            "europe/germany/black-forest",
            "europe/germany/black-forest",
            None
        ));
        let q = Path::new("/data/pilot/black-forest.ocwpkg");
        assert!(matches("europe/germany/black-forest", "local/x", Some(q)));
        assert!(!matches("europe/andorra", "local/x", Some(q)));
    }
}
