//! `world-builder catalogue` and `world-builder serve` (spec 4.7.1 W1,
//! 4.7.4 S-2).
//!
//! - **catalogue** writes the signed world catalogue of a `publish` tree:
//!   every `…/<id>/<version>/manifest.json` under DIR, the newest version
//!   of each id as its world and the older ones as its previous versions,
//!   paths relative to DIR, signed with the signing key given (the beta:
//!   the preview key, 4.7.1 Q5 (c)). `--mirror-url BASE` adds a mirror
//!   with the same file names; `--mirror-github REPO@TAG` the release
//!   assets of a GitHub release (flat names `<id with dashes>-<version>-
//!   <file>`).
//! - **serve** serves a directory over HTTP with range requests,
//!   `If-Range` and CORS (`ocw_worldstore::serve::RangeServer`): a local
//!   files site for the apps' end-to-end tests. Never a public server.

use std::path::{Path, PathBuf};

use ocw_worldstore::catalogue::{CATALOGUE_FILE, Mirror, catalogue_of, world_of_manifest};

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1);
}

pub struct Args {
    pub dir: PathBuf,
    pub key: Option<PathBuf>,
    pub root: String,
    pub mirror_url: Vec<String>,
    pub mirror_github: Vec<String>,
}

/// The manifests under `dir` (relative paths with `/`).
fn manifests(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n == "manifest.json")
                && let Ok(rel) = p.strip_prefix(dir)
            {
                out.push(
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/"),
                );
            }
        }
    }
    out.sort();
    out
}

/// The global grid's versions in the tree (spec 4.7.4 S-3e): every signed
/// `grid/<version>/root.json` – the same layout as the files site's
/// `worlds/grid/` (`deploy-server.sh publish-grid` sends each version
/// there, the catalogue goes after it) – and `grid/latest`. Unsigned roots
/// are left out with a warning.
fn grid_versions(dir: &Path) -> Option<ocw_worldstore::catalogue::CatalogueGrid> {
    use ocw_worldstore::catalogue::{CatalogueGrid, GRID_DIR, grid_version_of_root};
    let grid = dir.join(GRID_DIR);
    let mut versions = Vec::new();
    let mut names: Vec<String> = std::fs::read_dir(&grid)
        .ok()?
        .flatten()
        .filter(|e| e.path().join(ocw_world::grid::root::ROOT_FILE).is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for v in names {
        let rel = format!("{GRID_DIR}/{v}/{}", ocw_world::grid::root::ROOT_FILE);
        let bytes = std::fs::read(dir.join(&rel)).unwrap_or_else(|e| fail(format!("{rel}: {e}")));
        match grid_version_of_root(&rel, &bytes) {
            Ok(r) => {
                println!(
                    "  grid {} (zones {}, {:.1} MB, root {}…)",
                    r.version,
                    r.zones.join(", "),
                    r.bytes as f64 / 1e6,
                    &r.root.sha256[..12]
                );
                versions.push(r);
            }
            Err(e) => eprintln!("warning: {e} – left out"),
        }
    }
    if versions.is_empty() {
        return None;
    }
    let latest = format!("{GRID_DIR}/{}", ocw_world::grid::root::LATEST_FILE);
    match std::fs::read_to_string(dir.join(&latest)) {
        Ok(t) if versions.iter().any(|v| v.version == t.trim()) => {}
        _ => eprintln!(
            "warning: {latest} does not name a version listed here (publish-grid moves it on the site)"
        ),
    }
    Some(CatalogueGrid { latest, versions })
}

/// The GitHub release asset name of a file of a world (flat).
pub fn github_asset(id: &str, version: u64, file: &str) -> String {
    format!("{}-{version}-{file}", id.replace('/', "-"))
}

pub fn run(a: Args) {
    let mut worlds = Vec::new();
    for rel in manifests(&a.dir) {
        let text = std::fs::read_to_string(a.dir.join(&rel))
            .unwrap_or_else(|e| fail(format!("{rel}: {e}")));
        match world_of_manifest(&rel, &text, &a.root) {
            Ok(mut w) => {
                for base in &a.mirror_url {
                    let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
                    w.mirrors.push(Mirror {
                        kind: "url".into(),
                        repo: String::new(),
                        tag: String::new(),
                        base: format!("{}/{dir}", base.trim_end_matches('/')),
                        assets: Default::default(),
                    });
                }
                for gh in &a.mirror_github {
                    let (repo, tag) = gh.split_once('@').unwrap_or_else(|| {
                        fail(format!("--mirror-github {gh}: expected REPO@TAG"))
                    });
                    let names = [
                        "manifest.json".to_string(),
                        ocw_worldstore::catalogue::file_name(&w.package.path).to_string(),
                    ];
                    w.mirrors.push(Mirror {
                        kind: "github".into(),
                        repo: repo.into(),
                        tag: tag.into(),
                        base: String::new(),
                        assets: names
                            .iter()
                            .map(|n| (n.clone(), github_asset(&w.id, w.version, n)))
                            .collect(),
                    });
                }
                println!(
                    "  {}@{} {} ({:.1} MB)",
                    w.id,
                    w.version,
                    w.name,
                    w.package.size as f64 / 1e6
                );
                worlds.push(w);
            }
            Err(e) => eprintln!("warning: {rel}: {e} – left out"),
        }
    }
    let grid = grid_versions(&a.dir);
    if worlds.is_empty() && grid.is_none() {
        fail(format!(
            "{}: no published worlds (…/<id>/<version>/manifest.json) and no grid (grid/<version>/root.json)",
            a.dir.display()
        ));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut catalogue = catalogue_of(now, worlds);
    catalogue.grid = grid;
    catalogue.check().unwrap_or_else(|e| fail(e));
    let text = match &a.key {
        Some(k) => {
            let key = ocw_worldstore::keys::read_signing_key(k).unwrap_or_else(|e| fail(e));
            catalogue.to_signed_json(&key)
        }
        None => {
            eprintln!("warning: an unsigned catalogue (the apps refuse it from the network)");
            catalogue.to_unsigned_json()
        }
    };
    let out = a.dir.join(CATALOGUE_FILE);
    std::fs::write(&out, text).unwrap_or_else(|e| fail(format!("{}: {e}", out.display())));
    println!(
        "{}: {} worlds{}{}",
        out.display(),
        catalogue.worlds.len(),
        catalogue
            .grid
            .as_ref()
            .map(|g| format!(", {} grid version(s)", g.versions.len()))
            .unwrap_or_default(),
        if a.key.is_some() { ", signed" } else { "" }
    );
}

/// Serves `dir` on `bind` until killed (a local test files site).
pub fn serve(dir: &Path, bind: &str) {
    let server = ocw_worldstore::serve::RangeServer::dir(dir, bind).unwrap_or_else(|e| fail(e));
    println!(
        "serving {} at {}/ (Ctrl+C stops)",
        dir.display(),
        server.url()
    );
    loop {
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifests_of_a_publish_tree_are_found() {
        let dir = std::env::temp_dir().join(format!("wb-catalogue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for v in ["3", "4"] {
            let d = dir.join("pkg/test/valley").join(v);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("manifest.json"), "{}").unwrap();
        }
        assert_eq!(
            manifests(&dir),
            vec![
                "pkg/test/valley/3/manifest.json".to_string(),
                "pkg/test/valley/4/manifest.json".to_string()
            ]
        );
        assert_eq!(
            github_asset("europe/andorra", 7, "andorra.ocwpkg"),
            "europe-andorra-7-andorra.ocwpkg"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spec 4.7.4 S-3e: the tree's signed grid versions are listed (an
    /// unsigned one left out), with `grid/latest`; no grid folder: none.
    #[test]
    fn the_grid_versions_of_a_publish_tree_are_listed() {
        use ocw_world::grid::root;
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let dir = std::env::temp_dir().join(format!("wb-catalogue-grid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(grid_versions(&dir).is_none());
        let r = RootKeyPair::from_seed("Fictional grid root", [7; 32]);
        let s = [8; 32];
        let cert = r.certify(
            "fictional",
            SigningKeyPair::public_key_of(s),
            0,
            i64::MAX / 2,
        );
        let key = SigningKeyPair::new(s, cert).unwrap();
        for (v, signed) in [
            ("2026.12.05", true),
            ("2026.12.06", true),
            ("test-unsigned", false),
        ] {
            let built = root::build(None, None, v, 10).unwrap();
            let text = if signed {
                root::to_signed_json(&built.root, &key)
            } else {
                root::to_unsigned_json(&built.root)
            };
            let d = dir.join("grid").join(v);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(root::ROOT_FILE), text).unwrap();
        }
        std::fs::write(dir.join("grid/latest"), "2026.12.06\n").unwrap();
        let g = grid_versions(&dir).unwrap();
        assert_eq!(g.latest, "grid/latest");
        assert_eq!(
            g.versions
                .iter()
                .map(|v| v.version.as_str())
                .collect::<Vec<_>>(),
            ["2026.12.05", "2026.12.06"]
        );
        assert_eq!(g.versions[1].root.path, "grid/2026.12.06/root.json");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
