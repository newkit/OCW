//! A stream can cross tile boundaries and several runs of fitted bed.

use super::*;

#[test]
fn a_stream_across_two_tiles_covers_each_point_once() {
    // WATR repeats a span. It can start on either side of x=100.
    for x in [98., 102.] {
        for backwards in [false, true] {
            let mut points = [90., x, 105., 110.].map(|x| [x, 400. - x * 0.05, 45., 2.]);
            if backwards {
                for p in &mut points {
                    p[0] = 200. - p[0];
                }
            }
            let pkg = package(vec![WaterLine {
                width_m: 2.,
                points: points.into(),
            }]);
            let mut area = 0.;
            let mut intervals = Vec::new();
            for x_key in [0, 1] {
                let key = TileKey { x: x_key, z: 0 };
                let m = draped_arrays(&pkg, key, None, &|_, _| Some(400.), None);
                assert_upward(&m);
                let mut lo = f32::MAX;
                let mut hi = f32::MIN;
                for t in m.indices.as_chunks::<3>().0 {
                    let [a, b, c] = t.map(|i| Vec3::from(m.positions[i as usize]));
                    area += (b - a).cross(c - a).y * 0.5;
                    for p in [a, b, c] {
                        lo = lo.min(p.x);
                        hi = hi.max(p.x);
                        assert!((p.y - (400. + RIBBON_LIFT_M)).abs() < 0.001);
                    }
                }
                intervals.push((lo, hi));
            }
            assert_eq!(intervals[0].0, 90.);
            assert_eq!(intervals[0].1, intervals[1].0);
            assert_eq!(intervals[1].1, 110.);
            assert!((area - 40.).abs() < 0.001, "area {area}");
        }
    }
}

/// The tributary ends on the middle of a second line. One case
/// shares the exact sample, including its height and depth.
#[test]
fn only_the_incoming_stream_softens_at_a_confluence() {
    let line = |points: &[[f32; 2]]| WaterLine {
        width_m: 2.,
        points: points.iter().map(|&[x, z]| [x, 395., z, 2.]).collect(),
    };
    let build = |lines| {
        let p = package(lines);
        draped_arrays(&p, TileKey { x: 0, z: 0 }, None, &|_, _| Some(400.), None)
    };
    for x in [40., 42.5] {
        for reverse in [true, false] {
            let mut lines = vec![
                line(&[[35., 50.], [40., 50.], [45., 50.], [50., 50.]]),
                line(&[[x, 40.], [x, 45.], [x, 50.]]),
            ];
            if reverse {
                lines.reverse();
            }
            let m = build(lines);
            let mut mouth = false;
            let mut channel = false;
            for &id in &m.indices {
                let i = id as usize;
                let [px, _, pz] = m.positions[i];
                let alpha = m.colors[i][3];
                if (px - x).abs() < 0.001 && (pz - 50.).abs() < 0.001 {
                    mouth |= alpha == 0.;
                    channel |= alpha == 1.;
                }
                if pz < 45.01 || (px - x).abs() > 1.01 {
                    assert_eq!(alpha, 1.);
                }
            }
            assert_eq!(mouth, detail::banks_enabled());
            if x == 40. {
                assert!(channel);
            }
        }
    }

    // Two lines meeting end to end carry one continuous stream.
    // Nearby parallel banks also give no reason to fade the surface.
    let m = build(vec![
        line(&[[35., 50.], [40., 50.], [45., 50.]]),
        line(&[[45., 50.], [50., 50.], [55., 50.]]),
        line(&[[35., 51.2], [40., 51.2], [42.5, 51.2]]),
    ]);
    assert!(m.colors.iter().all(|c| c[3] == 1.));
}

#[test]
fn at_a_path_the_water_fades_at_the_actual_ground_height() {
    // At Malbun the join between a cut and a flat face has just 56 mm
    // of lift. Assuming 80 mm left a straight line of deep water where
    // that face went under the grass.
    let pkg = package(Vec::new());
    let mut m = MeshArrays {
        positions: vec![[2., 400.08, 2.], [2., 400.036, 3.], [7., 400.056, 3.]],
        uvs: vec![[STREAM_DEPTH_M, KIND_DRAPED]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    let road = MeshArrays {
        positions: vec![[6.8, 400.04, 1.], [6.8, 400.04, 5.], [9., 400.04, 3.]],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    fit_crossings(&mut m, &road, Some(&pkg));
    assert_eq!(m.uvs[0][0], STREAM_DEPTH_M);
    let end = m.positions[2][1];
    assert!(end < 400.);
    for i in [0, 1] {
        let start = m.positions[i][1];
        assert!(start > 400.);
        let t = (start - 400.) / (start - end);
        let depth = m.uvs[i][0] * (1. - t) + m.uvs[2][0] * t;
        assert!(depth <= BANK_DEPTH_M + 1e-6, "edge {i}, depth {depth}");
    }
}

#[test]
fn the_culvert_fade_stops_at_the_last_mapped_section() {
    // The next row is only half a metre away and the terrain
    // splits its edge differently on each side. It stays wet.
    let key = TileKey { x: 0, z: 0 };
    let pkg = package(vec![WaterLine {
        width_m: 2.,
        points: [40., 40.5, 45.].map(|x| [x, 395., 45., 2.]).into(),
    }]);
    let mut m = MeshArrays::default();
    for x in [40., 40.5] {
        for (z, d) in [(44., -0.1), (44.5, 0.165), (45., STREAM_DEPTH_M)] {
            m.positions.push([x, 400., z]);
            m.uvs.push([d, KIND_DRAPED]);
        }
    }
    m.positions.push([40., 400., 45.]);
    m.uvs.push([1., KIND_RIVER]);
    fade_ends(&mut m, &pkg, key);
    assert!(m.uvs[..3].iter().all(|uv| uv[0] <= BANK_DEPTH_M));
    assert_eq!(m.uvs[4][0], 0.165);
    assert_eq!(m.uvs[5][0], STREAM_DEPTH_M);
    assert_eq!(m.uvs[6], [1., KIND_RIVER]);
}

#[test]
fn the_bank_at_a_culvert_softens_only_the_last_face() {
    // At Malbun the corner on the grass and a buried corner on
    // the same grid edge were 53 mm apart.
    let key = TileKey { x: 0, z: 0 };
    let pkg = package(vec![WaterLine {
        width_m: 2.,
        points: [40., 40.5, 45.].map(|x| [x, 395., 45., 2.]).into(),
    }]);
    let mut m = MeshArrays {
        positions: vec![
            [40., 399.9, 44.],
            [40.3, 399.98, 44.6],
            [40.3, 400.08, 44.653],
            [40.3, 400.08, 44.56],
            [40.5, 400.08, 45.],
        ],
        uvs: vec![[STREAM_DEPTH_M, KIND_DRAPED]; 5],
        indices: vec![0, 2, 1, 1, 4, 3],
        ..Default::default()
    };
    m.uvs[1][0] = -0.13;
    fade_ends(&mut m, &pkg, key);
    assert_eq!(m.uvs[2][0], STREAM_DEPTH_M);
    m.uvs[0][0] = -0.65;
    fade_ends(&mut m, &pkg, key);
    assert!(m.uvs[2][0] < 0.025);
    assert_eq!(m.uvs[1][0], -0.13);
    assert_eq!(m.uvs[3][0], STREAM_DEPTH_M);
    assert_eq!(m.uvs[4][0], STREAM_DEPTH_M);
}

fn staged_stream(pkg: &WorldPackage, key: TileKey, late: bool) -> (MeshArrays, Vec<edges::Edge>) {
    let mut here = pkg.clone();
    if late {
        here.tiles.retain(|&k, _| k == key);
        here.look
            .water_lines
            .as_mut()
            .unwrap()
            .tiles
            .retain(|&k, _| k == key);
    }
    let mut wait = Vec::new();
    let (m, _) = draped_with_joins(
        &here,
        key,
        None,
        &|x, z| here.surface_height(x, z),
        None,
        Some((&MeshArrays::default(), &mut wait)),
    );
    (m, wait)
}

fn area_on_flat_ground(m: &MeshArrays) -> f32 {
    assert_upward(m);
    let mut area = 0.;
    for t in m.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| Vec3::from(m.positions[i as usize]));
        assert!(
            [a, b, c]
                .iter()
                .all(|v| (v.y - 400. - RIBBON_LIFT_M).abs() < 0.001)
        );
        area += (b - a).cross(c - a).y * 0.5;
    }
    area
}

#[test]
fn a_diagonal_stream_passing_through_a_third_tile_covers_the_corner_once() {
    // At (99,101) the stream is on neither tile that owns a span.
    // The 5 m spans pass from (0,0) to (1,1) by way of (0,1).
    let mut pkg = package(vec![WaterLine {
        width_m: 2.,
        points: (0..4)
            .map(|i| {
                let t = i as f32;
                [96. + 3. * t, 395. - 0.1 * t, 97. + 4. * t, 2.]
            })
            .collect(),
    }]);
    let keys = [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(x, z)| TileKey { x, z });
    for &key in &keys[1..] {
        let mut tile = pkg.tiles[&keys[0]].clone();
        tile.key = key;
        pkg.tiles.insert(key, tile);
    }
    for late in [false, true] {
        let mut area = 0.;
        for key in [keys[0], keys[3]] {
            let (mut m, wait) = staged_stream(&pkg, key, late);
            for mut edge in wait {
                append(&mut m, edge.finish(&pkg));
            }
            area += area_on_flat_ground(&m);
        }
        assert!((area - 30.).abs() < 0.001, "late {late}, area {area}");
    }
}

#[test]
fn a_spring_just_outside_its_tile_keeps_the_first_half_span() {
    // Both sorts of first row occur in the Earth tiles. Until
    // the west tile arrives the east tile cannot tell them apart.
    let [west, east] = [0, 1].map(|x| TileKey { x, z: 0 });
    for repeated in [false, true] {
        let points = [94.9, 99.9, 104.9, 109.9].map(|x| [x, 400. - 0.05 * x, 45., 2.]);
        let mut both = package(vec![WaterLine {
            width_m: 2.,
            points: points[usize::from(!repeated)..].to_vec(),
        }]);
        let mut t = both.tiles[&west].clone();
        t.key = east;
        both.tiles.insert(east, t);
        let (mut arrived, mut wait) = staged_stream(&both, east, true);
        assert_eq!(wait.len(), 1);
        let finish = wait[0].finish(&both);
        assert_eq!(finish.indices.is_empty(), repeated);
        append(&mut arrived, finish);
        let together = draped_arrays(&both, east, None, &|x, z| both.surface_height(x, z), None);
        let midpoint = |m: &MeshArrays| {
            let i = m
                .positions
                .iter()
                .position(|p| (p[0] - 102.4).abs() < 0.001 && p[2] == 45.)
                .unwrap();
            m.uvs_b.get(i).copied().unwrap_or_default()
        };
        assert_eq!(midpoint(&arrived), midpoint(&together));
        for m in [arrived, together] {
            let area = area_on_flat_ground(&m);
            let length = if repeated { 7.5 } else { 10. };
            assert!((area - 2. * length).abs() < 0.001, "area {area}");
        }
    }
}

#[test]
fn only_an_exposed_stream_tip_softens_while_waiting_for_the_previous_tile() {
    let [west, east] = [0, 1].map(|x| TileKey { x, z: 0 });
    for x in [99.9, 102.4] {
        let mut pkg = package(vec![WaterLine {
            width_m: 2.,
            points: [-5., 0., 5., 10.]
                .map(|d| [x + d, 398. - 0.02 * d, 45., 2.])
                .into(),
        }]);
        let mut tile = pkg.tiles[&west].clone();
        tile.key = east;
        pkg.tiles.insert(east, tile);

        let (_, mut wait) = staged_stream(&pkg, east, true);
        assert_eq!(wait.len(), 1);
        let half = wait[0].on_own_ground(&pkg);
        let cover = |at: f32| {
            half.positions
                .iter()
                .zip(&half.colors)
                .find(|(p, _)| (p[0] - at).abs() < 0.001 && p[2] == 45.)
                .unwrap()
                .1[3]
        };
        let fade = x > 100. && detail::banks_enabled();
        assert_eq!(cover(x), if fade { 0. } else { 1. });
        assert_eq!(cover(x + 2.5), 1.);
        assert!(wait[0].finish(&pkg).indices.is_empty());
        // When the preceding tile is present, it draws the entire
        // approach with no transparency along the centre line.
        let (approach, _) = staged_stream(&pkg, west, false);
        assert!(approach.colors.iter().all(|c| c[3] == 1.));
    }
}

#[test]
fn a_stream_crossing_at_a_shallow_angle_keeps_the_near_bank() {
    // At a shallow crossing the downstream half is mostly on the
    // east tile. Its west bank stays on the west tile past z = 49.
    let [west, east] = [0, 1].map(|x| TileKey { x, z: 0 });
    let mut pkg = package(vec![WaterLine {
        width_m: 2.,
        points: [-1., 0., 1., 2.]
            .map(|s| [99.9 + 0.5 * s, 399. - 0.1 * s, 45. + 4.9 * s, 2.])
            .into(),
    }]);
    let mut tile = pkg.tiles[&west].clone();
    tile.key = east;
    pkg.tiles.insert(east, tile);

    let near_bank = |m: &MeshArrays| {
        m.indices.iter().any(|&i| {
            let [x, _, z] = m.positions[i as usize];
            x < 100. && z > 49.
        })
    };
    for late in [false, true] {
        let (m, wait) = staged_stream(&pkg, west, late);
        assert!(!near_bank(&m));
        let mut restored = 0;
        for mut edge in wait {
            let temporary = edge.on_own_ground(&pkg);
            if near_bank(&temporary) {
                restored += 1;
                assert!(
                    temporary
                        .indices
                        .iter()
                        .all(|&i| temporary.positions[i as usize][0] <= 100.)
                );
                assert!(edge.finish(&pkg).indices.is_empty());
            }
        }
        assert_eq!(restored, 1);
    }
}

#[test]
fn an_uphill_approach_to_a_tile_boundary_stays_quiet() {
    // At five Black Forest tile cuts, the first point on the new
    // tile came after a rise. Do not animate uphill or introduce a
    // step in the current where the two halves of the descent meet.
    let [west, east] = [0, 1].map(|x| TileKey { x, z: 0 });
    let mut pkg = package(vec![WaterLine {
        width_m: 2.,
        points: vec![
            [96., 394., 45., 2.],
            [101., 395., 45., 2.],
            [106., 394., 45., 2.],
        ],
    }]);
    let mut tile = pkg.tiles[&west].clone();
    tile.key = east;
    pkg.tiles.insert(east, tile);
    for late in [false, true] {
        let [left, right] = [west, east].map(|k| {
            let (mut m, wait) = staged_stream(&pkg, k, late);
            for mut edge in wait {
                append(&mut m, edge.finish(&pkg));
            }
            m
        });
        let velocity = |m: &MeshArrays, x| {
            let i = m
                .positions
                .iter()
                .position(|p| p[0] == x && p[2] == 45.)
                .unwrap();
            m.uvs_b.get(i).copied().unwrap_or_default()
        };
        // The rise stays still. Halfway along the descending span
        // both sides know its slope even though only one saw the rise.
        assert_eq!(velocity(&left, 101.), [0.; 2]);
        let shared = velocity(&left, 103.5);
        assert_eq!(shared, velocity(&right, 103.5));
        if currents_enabled() && detail::banks_enabled() {
            assert!(shared[0] > 0.);
            assert!(velocity(&right, 106.)[0] > 0.);
        }
    }
}

#[test]
fn a_bend_two_millimetres_from_the_border_shares_a_section_and_current() {
    // A 68-degree turn at the edge of two Black Forest tiles. Using
    // the outgoing normal on the preceding span pinched one bank.
    let points = [
        [96.326, 395.2, 69.723, 2.],
        [99.998, 395.0, 66.329, 2.],
        [103.133, 394.6, 67.856, 2.],
        [106.514, 394.4, 71.473, 2.],
    ];
    let pkg = package(vec![WaterLine {
        width_m: 2.,
        points: points.into(),
    }]);
    let both = [0, 1].map(|x| {
        draped_arrays(
            &pkg,
            TileKey { x, z: 0 },
            None,
            &|x, z| Some(400. + (x - z) * 0.03),
            None,
        )
    });
    let turn = ocw_world::water_lines::ribbon_rows(&points);
    for [x, _, z] in turn[1] {
        assert!(
            both[0]
                .positions
                .iter()
                .any(|&[px, _, pz]| [px, pz] == [x, z])
        );
    }
    let shared = ocw_world::water_lines::ribbon_rows(&points[1..3]);
    for i in [0, 1, 2] {
        let at = [0, 2].map(|c| (shared[0][i][c] + shared[1][i][c]) * 0.5);
        let [a, b] = both.each_ref().map(|m| {
            let j = m
                .positions
                .iter()
                .position(|&[x, _, z]| [x, z] == at)
                .unwrap();
            (m.positions[j][1], m.uvs[j], m.uvs_b.get(j).copied())
        });
        assert_eq!(a, b);
        if currents_enabled() && detail::banks_enabled() {
            assert!(a.2.unwrap()[0] > 0.);
        }
    }
}

#[test]
fn draped_flow_follows_the_fall_through_terrain_cuts() {
    let line = |x, end, y, z, width| WaterLine {
        width_m: width,
        points: vec![[x, 395., z, width], [end, y, z, width]],
    };
    let key = TileKey { x: 0, z: 0 };
    let pkg = package(vec![
        line(5., 95., 390., 20., 2.),
        line(95., 5., 390., 40., 2.),
        line(5., 95., 399., 60., 2.),
        line(5., 95., 390., 80., 8.),
    ]);
    let ground = |x: f64, _: f64| Some(400. + (x - 50.).abs() * 0.1);
    let raw = ribbon_arrays(&pkg, key, None, &ground);
    assert!(raw.uvs_b.is_empty());
    assert!(raw.uvs.iter().all(|uv| uv[1] == KIND_RIVER));
    let m = draped_arrays(&pkg, key, None, &ground, None);
    assert!(m.positions.len() > raw.positions.len());
    if !currents_enabled() || !detail::banks_enabled() {
        assert!(m.uvs_b.is_empty());
        return;
    }
    assert_eq!(m.positions.len(), m.uvs_b.len());
    for (&[_, _, z], &[vx, vz]) in m.positions.iter().zip(&m.uvs_b) {
        assert_eq!(vz, 0.);
        if z < 30. {
            assert!(vx > 0. && vx <= 1.8);
        } else if z < 50. {
            assert!((-1.8..0.).contains(&vx));
        } else {
            assert_eq!(vx, 0., "uphill and wide spans have no current");
        }
    }
}

#[test]
fn a_dip_cannot_start_a_backwards_current() {
    let line = [
        [20., 400., 0., 2.],
        [25., 396., 0., 2.],
        [30., 397., 0., 2.],
    ];
    assert!(stream_current(&line, 0).x > 0.);
    assert_eq!(stream_current(&line, 1), Vec2::ZERO);
    assert_eq!(stream_current(&line, 2), Vec2::ZERO);
    let turn = [line[0], line[1], [21., 394., 1., 2.]];
    assert_eq!(stream_current(&turn, 1), Vec2::ZERO);
}

#[test]
fn a_grid_cut_on_a_fitted_end_follows_the_shared_edge() {
    use ocw_world::water_detail::WaterTile;
    let key = TileKey { x: 0, z: 0 };
    let pkg = package(vec![WaterLine {
        width_m: 4.,
        points: [10., 20., 30., 40.]
            .map(|x| [x, 397. - x * 0.1, 49., 4.])
            .into(),
    }]);
    // Both outer spans have a fitted bed. On the intervening
    // ribbon, z=50 cuts each centre-to-bank edge in half. The
    // old grid is 30 cm higher there, but has already been
    // replaced along those edges. Inside the span it still matters.
    let patch = WaterTile {
        size_m: 100.,
        replaced: [[0, 0], [0, 2]].into(),
        ..default()
    };
    let ground = |_: f64, z: f64| Some(400. - (z - 50.).abs() * 0.3);
    let w = draped_arrays(&pkg, key, None, &ground, Some(&patch));
    let at = |x: f32| {
        w.positions
            .iter()
            .position(|&[a, _, b]| (a - x).abs() < 0.001 && (b - 50.).abs() < 0.001)
            .unwrap()
    };
    for x in [20., 30.] {
        let i = at(x);
        assert!((w.positions[i][1] - (399.7 + RIBBON_LIFT_M)).abs() < 0.001);
        assert!((w.uvs[i][0] - 0.165).abs() < 0.001);
    }
    // The clipped diagonal from one row to the other still drapes.
    assert!((w.positions[at(25.)][1] - (400. + RIBBON_LIFT_M)).abs() < 0.001);
}

#[test]
fn the_blend_follows_a_bend_across_cells_and_stays_on_its_own_stream() {
    use ocw_world::water_detail::{Cell, Face, Surface, Vertex, WaterTile};
    // Half a channel, leaving the end section at x=9 and crossing
    // the grid at x=10. At Rennbach the outside of a bend left the
    // straight strip ahead of the join well before the bank faded.
    let mut patch = WaterTile {
        size_m: 20.,
        ..default()
    };
    for (x, z, station_m) in [
        (9., 3., 12.),
        (9., 4., 12.),
        (10., 3.8, 13.),
        (10., 4.8, 13.),
        (11., 4.7, 14.),
        (11., 5.7, 14.),
        // A separate triangle has stations in the same range.
        (10., 1.5, 13.),
        (10., 2., 13.),
        (11., 2., 14.),
    ] {
        patch.vertices.push(Vertex {
            bed: [x, 400., z],
            level: 400.08,
            flow: [0.; 2],
            station_m,
            shore_m: 0.,
        });
    }
    for (key, indices) in [
        (0, vec![[0, 1, 2], [2, 1, 3]]),
        (1, vec![[2, 3, 4], [4, 3, 5], [6, 7, 8]]),
    ] {
        let faces = indices
            .into_iter()
            .map(|indices| Face {
                indices,
                surface: Surface::Stream,
            })
            .collect();
        patch.cells.insert(key, Cell { faces, ..default() });
    }
    let joins = [Join {
        row: 0,
        centre: Vec2::new(9., 3.),
        half: 1.,
        velocity: Vec2::X,
    }];
    let weights = detail::transitions(&patch, &joins, Vec2::ZERO, 2);
    if !detail::banks_enabled() {
        assert!(weights.is_empty());
        return;
    }
    let t = |i: usize| weights[i].unwrap().1;
    assert_eq!(t(0), 1.);
    assert_eq!(t(1), 1.);
    assert!(t(0) > t(2) && t(2) > t(4) && t(4) > 0.);
    assert_eq!(t(2), t(3));
    assert_eq!(t(4), t(5));
    assert!(weights[6..].iter().all(Option::is_none));
}

#[test]
fn stream_joins_match_on_both_banks_and_in_the_middle() {
    use ocw_world::water_detail::{Cell, Face, Surface, Vertex, WaterTile};
    let key = TileKey { x: 0, z: 0 };
    let pkg = package(vec![WaterLine {
        width_m: 2.,
        points: [30., 40., 50., 60.]
            .map(|x| [x, 395. - 0.1 * x, 45., 2.])
            .into(),
    }]);
    // The middle span has a bed. Its first and last sections meet
    // the original ground. The stored flow at the end rows is zero.
    let mut patch = WaterTile {
        size_m: 100.,
        replaced: [[0, 1]].into(),
        ..default()
    };
    let mut cell = Cell::default();
    for x in [40., 45., 50.] {
        for z in [40., 43.5, 44., 45., 46., 46.5, 50.] {
            let level = 400. + RIBBON_LIFT_M;
            let bed = if z == 45. {
                level - STREAM_DEPTH_M
            } else {
                400.
            };
            patch.vertices.push(Vertex {
                bed: [x, bed, z],
                level,
                flow: if x == 45. { [0.6, 0.] } else { [0.; 2] },
                station_m: x,
                shore_m: 1. - (z - 45.).abs(),
            });
        }
    }
    for i in [0, 7] {
        for j in 0..6 {
            let a = i + j;
            for indices in [[a, a + 1, a + 7], [a + 7, a + 1, a + 8]] {
                let surface = if j == 2 || j == 3 {
                    Surface::Stream
                } else {
                    Surface::Bank
                };
                cell.faces.push(Face { indices, surface });
            }
        }
    }
    patch.cells.insert(44, cell);
    patch.check(pkg.samples).unwrap();
    let mut ground = crate::package::terrain_arrays(&pkg, &pkg.tiles[&key]);
    let (mut water, joins) =
        draped_with_joins(&pkg, key, None, &|_, _| Some(400.), Some(&patch), None);
    let first = water.positions.len();
    assert_eq!(joins.len(), 2);
    assert_eq!(
        water.uvs_b.is_empty(),
        !detail::banks_enabled() || !currents_enabled()
    );
    detail::apply(&patch, 11, &mut ground, &mut water, &joins);
    let banks = detail::banks_enabled();
    let kind = if banks { KIND_DRAPED } else { KIND_RIVER };
    // Both the wet edge and the last half metre of dry bank
    // meet the ordinary ground on the far side of the join.
    let base = pkg.samples.pow(2) as usize;
    for (&[x, _, z], uv) in ground.positions[base..].iter().zip(&ground.uvs_b[base..]) {
        if z == 40. || z == 50. {
            assert!(uv[1] <= 0.);
        } else if x == 45. && banks {
            assert!(uv[1] > 0.);
        } else {
            assert_eq!(uv[1], 0.);
        }
    }
    for x in [40., 50.] {
        for z in [44., 45., 46.] {
            let p = [x, 400. + RIBBON_LIFT_M, z];
            let a = water.positions[..first]
                .iter()
                .position(|&q| q == p)
                .unwrap();
            let b = first
                + water.positions[first..]
                    .iter()
                    .position(|&q| q == p)
                    .unwrap();
            assert_eq!(water.uvs[a][1], kind);
            assert_eq!(water.uvs[b][1], kind);
            assert!((water.uvs[a][0] - water.uvs[b][0]).abs() < 0.0001);
            if currents_enabled() {
                assert_eq!(water.uvs_b[a], water.uvs_b[b]);
                assert_eq!(water.uvs_b[a][0] > 0., banks);
                assert_eq!(water.uvs_b[a][1], 0.);
            }
        }
    }
    let mid = water
        .positions
        .iter()
        .position(|&[x, _, z]| x == 45. && z == 45.)
        .unwrap();
    assert_eq!(
        water.uvs[mid][1],
        // The middle of this short bed is five metres from either end.
        if banks {
            (KIND_STREAM + KIND_DRAPED) * 0.5
        } else {
            KIND_RIVER
        }
    );
    assert_eq!(water.uvs_b.is_empty(), !currents_enabled());
}

#[test]
fn stream_ribbon_replaces_the_coarse_water_tint_without_a_bed() {
    use ocw_world::landuse::{LandClass, LandUseTile};
    let key = TileKey { x: 0, z: 0 };
    let line = |z, width| WaterLine {
        width_m: width,
        points: [10., 90.].map(|x| [x, 395., z, width]).into(),
    };
    let pkg = package(vec![line(25., 2.), line(75., 8.)]);
    let mut lu = LandUseTile {
        classes: vec![LandClass::Forest; 400],
        // A real area underneath the line at x 30..40, z 20..30.
        water: [25, 26, 36, 37].map(|i| (i, 401.)).into(),
    };
    // A 2 m line colours both 5 m cells it runs between. The last
    // three samples are an area, a wide river and unrelated water.
    let cells = [4 * 20 + 4, 5 * 20 + 4, 4 * 20 + 6, 14 * 20 + 4, 4];
    for i in cells {
        lu.classes[i] = LandClass::Water;
    }
    let colours = detail::bank_colours(&pkg, key, None, &lu, 20);
    assert_eq!(colours.is_some(), detail::banks_enabled());
    for (j, i) in cells.into_iter().enumerate() {
        let expected = if j < 2 && detail::banks_enabled() {
            LandClass::Forest
        } else {
            LandClass::Water
        };
        assert_eq!(colours.as_ref().unwrap_or(&lu).classes[i], expected);
        assert_eq!(lu.classes[i], LandClass::Water);
    }
}

/// Between two beds close by the plain ribbon keeps the stream's clear
/// colour with and without the builder marker (Ruggell, 2026-12-30).
#[test]
fn a_short_break_keeps_the_streams_colour() {
    use ocw_world::water_detail::{Cell, Face, Surface, Vertex, WaterTile};
    if !detail::banks_enabled() {
        return;
    }
    // Spans of 5 m along z = 10: beds on 1 - 2 and 5 - 6, plain between
    // them and beyond.
    let points: Vec<_> = (0..10).map(|i| [i as f32 * 5., 3., 10., 2.]).collect();
    let mut patch = WaterTile {
        size_m: 50.,
        replaced: [1, 2, 5, 6].map(|j| [0, j]).into(),
        ..Default::default()
    };
    let mut faces = Vec::new();
    for (from, to) in [(5., 15.), (25., 35.)] {
        for x in [from, 0.5 * (from + to), to] {
            let end = x == from || x == to;
            let i = patch.vertices.len() as u32;
            for z in [9., 10., 11.] {
                patch.vertices.push(Vertex {
                    bed: [x, 2.7, z],
                    level: 3.,
                    flow: if end { [0.; 2] } else { [0.5, 0.] },
                    station_m: x,
                    shore_m: 0.,
                });
            }
            faces.push(Face {
                indices: [i, i + 1, i + 2],
                surface: Surface::Stream,
            });
        }
    }
    patch.cells.insert(
        0,
        Cell {
            replace_area: false,
            faces,
        },
    );
    let pkg = package(vec![WaterLine {
        width_m: 2.,
        points,
    }]);
    let surface = |patch: &WaterTile| {
        let w = draped_arrays(
            &pkg,
            TileKey { x: 0, z: 0 },
            None,
            &|_, _| Some(400.),
            Some(patch),
        );
        let mut inside = false;
        for &i in &w.indices {
            let x = w.positions[i as usize][0];
            inside |= (15.1..24.9).contains(&x);
            assert_eq!(w.uvs[i as usize][1], KIND_DRAPED);
        }
        assert!(inside);
        w
    };
    let old = surface(&patch);
    assert!(!patch.ends().runs_on(15., 10.));
    patch.run_on(15., 10., 1.);
    patch.run_on(25., 10., 1.);
    let new = surface(&patch);
    assert_eq!(old.uvs, new.uvs);
    assert_eq!(old.uvs_b, new.uvs_b);
    assert_eq!(old.positions, new.positions);
    assert_eq!(old.indices, new.indices);
    assert!(patch.ends().runs_on(15., 10.));
    let ends = patch.ends();
    assert_eq!((ends.shows(15., 10.), ends.colour(15., 10.)), (0., 1.));
    assert_eq!(ends.colour(5., 10.), 0.);
}
