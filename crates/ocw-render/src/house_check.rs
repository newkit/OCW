//! The world check of the houses on slopes (spec 4.8.11 (d)): the openings
//! of a package's buildings as both apps draw them, against the drawn
//! ground ([`crate::house_site::count_buried`]).

use crate::house_site::{BuriedCount, count_buried};

/// The buried openings of one package tile as both apps draw its houses
/// (`sited`: on their sites, spec 4.8.11; else as before).
pub fn tile_buried(
    pkg: &ocw_world::WorldPackage,
    key: ocw_world::package::TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    sited: bool,
) -> BuriedCount {
    let mut out = BuriedCount::default();
    let (Some(tile), Some(bs)) = (
        pkg.tiles.get(&key),
        pkg.buildings.as_ref().and_then(|b| b.get(&key)),
    ) else {
        return out;
    };
    if bs.is_empty() {
        return out;
    }
    let terrain = crate::package::drawn_terrain(pkg, key, tile, None, junctions);
    let ground = crate::package::TileGround::new(pkg, key, Some(&terrain));
    let roofs: Vec<_> = (0..bs.len()).map(|i| pkg.look.roof(key, i)).collect();
    let look = crate::house_style::HouseLook::default();
    let specs = if sited {
        crate::package::tile_house_specs(pkg, key, bs, &roofs, &look, &ground)
    } else {
        crate::houses::house_specs(pkg, bs, &roofs, &look)
    };
    let height = |x: f32, z: f32| ground.height(f64::from(x), f64::from(z)).map(|h| h as f32);
    let windows = &crate::house_style::STYLES.windows;
    for (j, b) in bs.iter().enumerate() {
        let parts = specs.parts.get(j).map(Vec::as_slice).unwrap_or(&[]);
        let whole = b.parts.cover && parts.len() == b.parts.list.len() && !parts.is_empty();
        if !whole {
            out.add(&count_buried(
                &b.outline,
                &b.holes,
                &specs.specs[j],
                windows,
                specs.site(j),
                &height,
            ));
        }
        for (k, (p, h)) in b.parts.list.iter().zip(parts).enumerate() {
            let mut c = count_buried(
                &p.outline,
                &p.holes,
                h,
                windows,
                specs.part_site(j, k),
                &height,
            );
            c.buildings = 0;
            out.add(&c);
        }
    }
    out
}

/// The world check (spec 4.8.11 (d)): the openings of every building of
/// `pkg` (or of `tiles`) and those under the drawn ground, on all cores.
pub fn measure_package(
    pkg: &ocw_world::WorldPackage,
    tiles: Option<&std::collections::BTreeSet<ocw_world::package::TileKey>>,
    sited: bool,
) -> BuriedCount {
    let keys: Vec<ocw_world::package::TileKey> = pkg
        .buildings
        .as_ref()
        .map(|b| {
            b.keys()
                .filter(|k| tiles.is_none_or(|t| t.contains(k)))
                .copied()
                .collect()
        })
        .unwrap_or_default();
    let junctions = crate::junction_mesh::PackageJunctions::new(pkg);
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(keys.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out = BuriedCount::default();
    let parts: Vec<BuriedCount> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut c = BuriedCount::default();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(k) = keys.get(i) else { break };
                        c.add(&tile_buried(pkg, *k, junctions.as_ref(), sited));
                    }
                    c
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for p in &parts {
        out.add(p);
    }
    out.places
        .sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0[0].total_cmp(&b.0[0])));
    out
}
