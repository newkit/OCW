//! `world-builder route-index` (spec 2.7 *The route library*, 4.7.1
//! *Routes*): a route library tree from the GPX files of a folder –
//! `OUT/<id>/<version>/route.gpx` and `OUT/routes.json`, signed with the
//! key given (unsigned without; the apps refuse an unsigned one from the
//! network). For local libraries and the apps' tests; the files site's
//! own library is published by the deploy kit with the same format.
//!
//! Each GPX file becomes the route `<world's last segment>/<file stem>`
//! (`europe/liechtenstein` + `vaduz-malbun.gpx` → `liechtenstein/
//! vaduz-malbun`), named by its track name, its length and climb from the
//! track. An index already in OUT is read first: its other routes stay, a
//! route whose file is unchanged keeps its version, a changed one gets the
//! next version (versions never change their bytes).

use std::path::PathBuf;

use ocw_worldstore::route_library::{LibraryRoute, ROUTES_FILE, RouteIndex};

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1);
}

pub struct Args {
    pub world: String,
    pub gpx_dir: PathBuf,
    pub out: PathBuf,
    pub key: Option<PathBuf>,
}

/// Climbing of a track from its elevations (m; 0 without them), over a
/// 2 m dead band against GPS noise.
fn climb_m(gpx: &ocw_world::gpx::Gpx) -> f64 {
    let mut climb = 0.0;
    let mut base: Option<f64> = None;
    for e in gpx.points.iter().filter_map(|p| p.ele) {
        match base {
            None => base = Some(e),
            Some(b) if e > b + 2.0 => {
                climb += e - b;
                base = Some(e);
            }
            Some(b) if e < b - 2.0 => base = Some(e),
            Some(_) => {}
        }
    }
    climb
}

pub fn run(a: Args) {
    ocw_worldstore::catalogue::check_path(&a.world).unwrap_or_else(|e| fail(e));
    let short = a.world.rsplit('/').next().unwrap_or(&a.world).to_string();
    let index_path = a.out.join(ROUTES_FILE);
    let old: Option<RouteIndex> = std::fs::read(&index_path).ok().map(|b| {
        ocw_worldstore::route_library::read(&b)
            .unwrap_or_else(|e| fail(format!("{}: {e}", index_path.display())))
            .index
    });
    let mut files: Vec<PathBuf> = std::fs::read_dir(&a.gpx_dir)
        .unwrap_or_else(|e| fail(format!("{}: {e}", a.gpx_dir.display())))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gpx")))
        .collect();
    files.sort();
    if files.is_empty() {
        fail(format!("{}: no GPX files", a.gpx_dir.display()));
    }
    let mut routes: Vec<LibraryRoute> = old
        .as_ref()
        .map(|o| {
            o.routes
                .iter()
                .filter(|r| r.world != a.world)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    for file in &files {
        let bytes =
            std::fs::read(file).unwrap_or_else(|e| fail(format!("{}: {e}", file.display())));
        let text = String::from_utf8_lossy(&bytes);
        let gpx = ocw_world::gpx::Gpx::parse(&text)
            .unwrap_or_else(|e| fail(format!("{}: {e}", file.display())));
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let id = format!("{short}/{stem}");
        let sha256 = ocw_world::manifest::sha256(&bytes).to_string();
        let before = old.as_ref().and_then(|o| o.route(&id));
        let version = match before {
            Some(b) if b.sha256 == sha256 => b.version,
            Some(b) => b.version + 1,
            None => 1,
        };
        let name = gpx.name.clone().unwrap_or_else(|| stem.clone());
        let r = LibraryRoute {
            path: LibraryRoute::standard_path(&id, version),
            id,
            version,
            world: a.world.clone(),
            name,
            length_m: (gpx.length_m() * 10.0).round() / 10.0,
            climb_m: climb_m(&gpx).round(),
            sha256,
            size: bytes.len() as u64,
        };
        let dest = a.out.join(&r.path);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)
                .unwrap_or_else(|e| fail(format!("{}: {e}", dir.display())));
        }
        std::fs::write(&dest, &bytes).unwrap_or_else(|e| fail(format!("{}: {e}", dest.display())));
        println!(
            "{} v{}: {} ({:.2} km, {:.0} m up) -> {}",
            r.id,
            r.version,
            r.name,
            r.length_m / 1000.0,
            r.climb_m,
            dest.display()
        );
        routes.push(r);
    }
    routes.sort_by(|x, y| x.id.cmp(&y.id));
    let index = RouteIndex::new(ocw_worldstore::now_unix_s(), routes);
    index.check().unwrap_or_else(|e| fail(e));
    let text = match &a.key {
        Some(k) => {
            let key = ocw_worldstore::keys::read_signing_key(k).unwrap_or_else(|e| fail(e));
            index.to_signed_json(&key)
        }
        None => {
            eprintln!("warning: routes.json unsigned (no --key): the apps refuse it");
            index.to_unsigned_json()
        }
    };
    std::fs::write(&index_path, text)
        .unwrap_or_else(|e| fail(format!("{}: {e}", index_path.display())));
    println!(
        "{}: {} route(s){}",
        index_path.display(),
        index.routes.len(),
        if a.key.is_some() { ", signed" } else { "" }
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn climb_counts_rises_over_the_dead_band() {
        let p = |ele: f64| ocw_world::gpx::GpxPoint {
            lat: 47.0,
            lon: 9.0,
            ele: Some(ele),
        };
        let g = ocw_world::gpx::Gpx {
            name: None,
            points: [100.0, 101.0, 100.5, 110.0, 105.0, 120.0]
                .into_iter()
                .map(p)
                .collect(),
            segments: Vec::new(),
        };
        assert!((climb_m(&g) - 25.0).abs() < 1e-9, "{}", climb_m(&g));
    }
}
