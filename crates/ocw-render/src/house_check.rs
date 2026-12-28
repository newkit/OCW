//! The world check of the houses on slopes (spec 4.8.11 (d)): the openings
//! of a package's buildings as both apps draw them, against the drawn
//! ground ([`crate::house_site::count_buried`]), and the plain bases
//! taller than a storey and the plinth (`building.base_over_storey`).

use crate::house_site::{BuriedCount, count_buried};

/// How the houses are drawn for a measure: as both apps draw them, or as
/// an earlier rule did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseDrawing {
    /// Before spec 4.8.11 (`OCW_HOUSE_SITES=0`).
    Before,
    /// On their sites with one base up to the ground floor
    /// (`OCW_HOUSE_BASE_PER_SIDE=0`).
    OneBase,
    /// As drawn: the base per side.
    PerSide,
}

/// What a tile's houses are drawn from: its buildings, their looks and
/// sites, and the drawn ground.
pub fn with_tile_houses<R>(
    pkg: &ocw_world::WorldPackage,
    key: ocw_world::package::TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    drawing: HouseDrawing,
    f: impl FnOnce(
        &[ocw_world::buildings::Building],
        &crate::houses::TileSpecs,
        &crate::package::TileGround,
    ) -> R,
) -> Option<R> {
    let tile = pkg.tiles.get(&key)?;
    let bs = pkg.buildings.as_ref()?.get(&key)?;
    if bs.is_empty() {
        return None;
    }
    let terrain = crate::package::drawn_terrain(pkg, key, tile, None, junctions);
    let ground = crate::package::TileGround::new(pkg, key, Some(&terrain));
    let roofs: Vec<_> = (0..bs.len()).map(|i| pkg.look.roof(key, i)).collect();
    let look = crate::house_style::HouseLook::default();
    let mut specs = if drawing == HouseDrawing::Before {
        crate::houses::house_specs(pkg, bs, &roofs, &look)
    } else {
        crate::package::tile_house_specs(pkg, key, bs, &roofs, &look, &ground)
    };
    for h in specs
        .specs
        .iter_mut()
        .chain(specs.parts.iter_mut().flatten())
    {
        h.footing.per_side = drawing == HouseDrawing::PerSide;
    }
    Some(f(bs, &specs, &ground))
}

/// Triangles of a tile's houses in their near, mid and far level.
pub fn tile_triangles(
    pkg: &ocw_world::WorldPackage,
    key: ocw_world::package::TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    drawing: HouseDrawing,
) -> [usize; 3] {
    with_tile_houses(pkg, key, junctions, drawing, |bs, specs, _| {
        crate::houses::tile_houses(bs, specs, [0.0; 2], pkg.tile_size_m).triangles()
    })
    .unwrap_or_default()
}

/// The buried openings and the too tall bases of one package tile, its
/// houses drawn as `drawing`.
pub fn tile_buried(
    pkg: &ocw_world::WorldPackage,
    key: ocw_world::package::TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    drawing: HouseDrawing,
) -> BuriedCount {
    with_tile_houses(pkg, key, junctions, drawing, |bs, specs, ground| {
        count_tile(bs, specs, ground)
    })
    .unwrap_or_default()
}

fn count_tile(
    bs: &[ocw_world::buildings::Building],
    specs: &crate::houses::TileSpecs,
    ground: &crate::package::TileGround,
) -> BuriedCount {
    let mut out = BuriedCount::default();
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
/// `pkg` (or of `tiles`) and those under the drawn ground, and the plain
/// bases taller than a storey and the plinth, on all cores.
pub fn measure_package(
    pkg: &ocw_world::WorldPackage,
    tiles: Option<&std::collections::BTreeSet<ocw_world::package::TileKey>>,
    drawing: HouseDrawing,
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
                        c.add(&tile_buried(pkg, *k, junctions.as_ref(), drawing));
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
    out.base_places
        .sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0[0].total_cmp(&b.0[0])));
    out
}
