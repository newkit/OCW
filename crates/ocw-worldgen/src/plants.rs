//! The final plants stage (spec 4.6.1, *Plants are placed and checked once
//! at the end*, decision 2026-12-11, stage S1): the stored plants – the
//! tree cells and the planted trees of the section `OBST`, the server's
//! and the prediction's trunks beside the roads – are placed from the
//! finished package, after every section that defines road surface (the
//! junction sections `JNCT` above all), so they match the trees the apps
//! draw. `package` runs it as its last stage before the invariants; the
//! post-steps follow in stage S2.

use ocw_world::WorldPackage;

use crate::obstacles::ObstacleStats;

/// Places the stored plants of `pkg` from its finished sections
/// (replacing what `OBST` has of them; the OSM objects are kept). `None`:
/// the package has no section `OBST` (built without areas).
pub fn finish(pkg: &mut WorldPackage) -> Option<ObstacleStats> {
    crate::obstacles::refresh_trees(pkg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::landuse::LandClass;
    use ocw_world::road_clear::fixture::{FLAT_Y, with_tunnel, world};
    use ocw_world::road_clear::{Source, check_package, tile_plants};
    use ocw_world::{RoadDress, RoadStrip, RoadSurface, TileKey, obstacles::Obstacles};
    use std::sync::Arc;

    /// Tenerife's J9 build (2026-12-14): after the tunnel shaping a
    /// primary road's open stretch ran ~2 m above the ground the shaping
    /// left there; a low tabaiba of the scrub grew under it (its top
    /// below the deck: a plant may), and the final plants stage stored
    /// its trunk in `OBST` – a trunk on the road for the server, and the
    /// plants check refused the package (stored trunk 1.97 m too near).
    /// The stage stores only the trunks the check accepts.
    #[test]
    fn no_stored_trunk_under_a_raised_open_tunnel_road() {
        let mut pkg = world();
        with_tunnel(&mut pkg);
        // Tenerife's coast scrub: tabaibas and the other low succulents.
        pkg.origin = (28.42, -16.54);
        for t in pkg.landuse.as_mut().unwrap().tiles.values_mut() {
            t.classes.fill(LandClass::Scrub);
        }
        // The tunnel's road (open 0 … 150 m, gallery 350 … 500 m of the
        // edge along z = 500) 2.5 m above the ground.
        let g = Arc::make_mut(pkg.graph.as_mut().unwrap());
        let e = g.edges.iter_mut().find(|e| e.id.0 == 9).unwrap();
        e.profile.fill(f64::from(FLAT_Y) + 2.5);
        pkg.obstacles = Some(Obstacles::new(pkg.tile_size_m));
        let key = TileKey { x: 0, z: 0 };
        // A track beside the open and gallery stretches (a strip of the tile, 30 m north): the
        // plants near it are the server's trunks (`OBST` keeps those within
        // the corridor of the tile's strips).
        let class = RoadClass::Track;
        pkg.tiles.get_mut(&key).unwrap().roads.push(RoadStrip {
            class,
            width_m: 3.0,
            points: vec![[100.0, FLAT_Y, 530.0], [600.0, FLAT_Y, 530.0]],
            surface: RoadSurface::of_class(class),
            dress: RoadDress::of_class(class, 3.0),
            lit: Default::default(),
            condition: Default::default(),
        });
        // Low plants are drawn under the raised road (the case of the bug).
        let under: Vec<_> = tile_plants(&pkg, key)
            .into_iter()
            .filter(|p| {
                p.source == Source::Grid
                    && (p.foot[2] - 500.0).abs() < 3.0
                    && ((100.0..250.0).contains(&p.foot[0]) || (450.0..600.0).contains(&p.foot[0]))
            })
            .collect();
        assert!(!under.is_empty(), "no plant under the raised road");
        let st = finish(&mut pkg).expect("OBST");
        assert!(st.trees > 0);
        // The trunks stored near the track: none under the raised road.
        let side = ocw_world::trees::cells_per_side(pkg.tile_size_m);
        let cells = pkg.obstacles.as_ref().unwrap().tiles[&key]
            .tree_cells(side)
            .unwrap();
        let trunks = ocw_world::trees::trunks_from_cells(key, pkg.tile_size_m, &cells);
        assert!(
            trunks
                .iter()
                .any(|(p, _)| p[0] > 100.0 && p[0] < 600.0 && p[1] < 520.0),
            "no trunk near the track"
        );
        assert!(
            !trunks.iter().any(|(p, _)| (p[1] - 500.0).abs() < 4.0
                && ((100.0..250.0).contains(&p[0]) || (450.0..600.0).contains(&p[0]))),
            "a trunk on the tunnel's road"
        );
        let r = check_package(&pkg);
        assert!(r.violations.is_empty(), "{:#?}", r.violations);
    }

    /// A trunk on the corner of a square, beside the lanes of its roads
    /// (Black Forest north, `-22783, 10705`, 2026-12-30): the check knew the
    /// square, the stage that stores the trunks did not.
    #[test]
    fn no_stored_trunk_on_the_corner_of_a_square() {
        use ocw_world::obstacles::{ObstacleKind, PointObstacle};
        use ocw_world::tunnels::{SectionKind, fixture};
        let mut pkg = fixture::square(0.0);
        for s in (pkg.look.tunnels.as_mut().unwrap().edges.values_mut()).flatten() {
            s.kind = SectionKind::Open;
        }
        let key = TileKey { x: 0, z: 0 };
        let tree = |[x, z]: [f64; 2]| PointObstacle {
            pos: [x as f32, z as f32],
            kind: ObstacleKind::PlantedTree,
            flags: 0,
            angle: 0.0,
            width_m: 0.0,
            height_m: 8.0,
        };
        let beside = [fixture::SQUARE_AT[0] + 20.0, fixture::SQUARE_AT[1] + 20.0];
        let points = vec![tree(fixture::SQUARE_CORNER), tree(beside)];
        let (_, kept) = crate::obstacles::stored_trunks_clear(&pkg, key, None, points);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].pos, beside.map(|v| v as f32));
    }
}
