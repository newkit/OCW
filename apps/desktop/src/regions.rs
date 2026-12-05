//! The desktop's region downloader (spec 4.7.4 R-2): the engine of
//! `ocw_worldstore::regions` on its own thread, the regions kept in
//! `<world cache>/regions/` (`$OCW_WORLD_CACHE` moves it), the packages
//! from this computer's world files – the cache, `--world` and the files
//! beside it, the data folders (the World menu's discovery). Over HTTP
//! from the files site comes with 4.7.1 W1 (its signed catalogue and
//! signing root, 4.7.1 Q5) as the next `RegionSource`.

use std::path::{Path, PathBuf};

use ocw_ui::regions::RegionDownloads;
use ocw_worldstore::discover::SummaryMemo;
use ocw_worldstore::regions::files::{DirStore, PackageFiles, Worker, default_dir};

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
    RegionDownloads::with(Box::new(Worker::spawn(
        PackageFiles::new(Box::new(resolve)),
        DirStore::new(default_dir()),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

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
