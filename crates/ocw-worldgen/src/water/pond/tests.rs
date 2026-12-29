use super::*;
use crate::landuse::Area;
use ocw_world::landuse::LandClass;

fn basin(rings: Vec<Vec<Point>>) -> Basin {
    Basin {
        id: 8,
        shape: Area::new(LandClass::Water, rings),
        outer_count: 1,
        connections: vec![],
        flowing: false,
        engineered: false,
        intermittent: false,
        seasonal: None,
    }
}

fn square(x: f64, z: f64, size: f64) -> Vec<Point> {
    vec![[x, z], [x + size, z], [x + size, z + size], [x, z + size]]
}

fn fit(b: &Basin) -> Result<Pond, Exception> {
    b.fit(Some(395.), &|_, _| false)
}

#[test]
fn a_mapped_corner_is_rounded_within_a_metre_and_a_road_keeps_it_as_mapped() {
    let b = basin(vec![square(0., 0., 20.)]);
    let turns = |p: &Pond| {
        let ring: Vec<DVec2> = p.rings[0]
            .iter()
            .map(|&i| p.vertices[i as usize].point.into())
            .collect();
        let n = ring.len();
        (0..n)
            .map(|i| {
                let (a, b, c) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
                (b - a).angle_to(c - b).abs().to_degrees()
            })
            .fold(0., f64::max)
    };
    let round = b.pond(Some(395.), |_, _| false).unwrap();
    assert!(turns(&round) < 30., "{}", turns(&round));
    let area = round.area_m2();
    assert!((394. ..400.).contains(&area), "{area}");
    for &i in &round.rings[0] {
        assert!(distance(&b, round.vertices[i as usize].point) <= ROUND_M + 1e-9);
    }
    // What the curve must not touch: the shore stays where it is mapped.
    let on_curve = |a: Point, _: Point| a[0] > 0.1 && a[0] < 1.5 && a[1] > 0.1 && a[1] < 1.5;
    let mapped = b.pond(Some(395.), on_curve).unwrap();
    assert!((mapped.area_m2() - 400.).abs() < 1e-6);
}

fn check(b: &Basin, area: f64) -> Pond {
    let p = fit(b).unwrap();
    assert_eq!(fit(b).unwrap(), p);
    assert!((p.area_m2() - area).abs() < 1e-6);
    assert_eq!(p.level, 395.);
    let bank: BTreeSet<_> = p
        .rings
        .iter()
        .flat_map(|r| edges(r).map(|(a, b)| key(a, b)))
        .collect();
    let mut counted = BTreeMap::<_, usize>::new();
    for &ids in &p.triangles {
        let q = p.points(ids);
        assert!(orient(q) < 0.);
        assert!(b.contains(((q[0] + q[1] + q[2]) / 3.).into()));
        let vertices = ids.map(|i| p.vertices[i as usize]);
        assert!(vertices.iter().any(|v| v.depth > 0.));
        for (i, j) in edges(&ids) {
            let at_bank = bank.contains(&key(i, j));
            let (a, c) = (p.vertices[i as usize], p.vertices[j as usize]);
            assert_eq!(a.depth == 0. && c.depth == 0., at_bank);
            *counted.entry(key(i, j)).or_default() += 1;
        }
    }
    for k in &bank {
        assert_eq!(counted.get(k), Some(&1));
    }
    for (k, n) in counted {
        assert_eq!(n, if bank.contains(&k) { 1 } else { 2 });
    }
    for ring in &p.rings {
        for (a, c) in edges(ring) {
            let [u, v] = [a, c].map(|i| DVec2::from(p.vertices[i as usize].point));
            assert!(u.distance(v) <= BANK_STEP + 1e-8);
            for k in 0..=10 {
                assert!(distance(b, u.lerp(v, k as f64 / 10.).into()) < 1e-7);
            }
        }
    }
    p
}

#[test]
fn a_concave_shore_and_an_island_keep_every_edge_and_exact_area() {
    // Deliberately use the same winding for the island and outer ring.
    let mut outside = square(0., 0., 20.);
    outside.splice(3..3, [[13., 20.], [13., 14.], [12., 14.], [12., 20.]]);
    let b = basin(vec![outside, square(3., 4., 6.)]);
    let p = check(&b, 400. - 6. - 36.);
    assert!(p.vertices.iter().any(|v| v.shore_m > 3. && v.depth == 1.5));
}

#[test]
fn ponds_below_the_terrain_spacing_have_a_wet_bed() {
    let x = 432181.375;
    let z = 5404002.625;
    let p = check(&basin(vec![square(x, z, 1.5)]), 2.25);
    assert!(p.vertices.iter().any(|v| v.depth > 0.2));
    check(
        &basin(vec![vec![[x, z], [x + 1., z], [x, z + 0.6], [x, z]]]),
        0.3,
    );
}

#[test]
fn a_narrow_pool_and_separate_banks_do_not_need_a_grid_vertex() {
    let mut b = basin(vec![
        vec![[0., 0.], [38., 0.], [38., 1.2], [0., 1.2]],
        square(2., 2., 1.),
    ]);
    b.outer_count = 2;
    check(&b, 38. * 1.2 + 1.);
}

#[test]
fn protect_existing_structures_and_reject_uncertain_or_broken_outlines() {
    let mut b = basin(vec![square(0., 0., 10.)]);
    assert_eq!(
        b.pond(Some(1.), |a, _| a[0] == 0.),
        Err(Exception::Protected)
    );
    assert_eq!(b.pond(None, |_, _| false), Err(Exception::MissingLevel));
    b.intermittent = true;
    assert_eq!(fit(&b), Err(Exception::Seasonal));
    b.intermittent = false;
    b.engineered = true;
    assert_eq!(fit(&b), Err(Exception::Engineered));
    b.engineered = false;
    b.flowing = true;
    assert_eq!(fit(&b), Err(Exception::Flowing));
    let crossing = basin(vec![vec![[0., 0.], [6., 6.], [6., 0.], [0., 4.]]]);
    assert_eq!(fit(&crossing), Err(Exception::InvalidOutline));
    assert_eq!(
        fit(&basin(vec![square(0., 0., 2.), square(7., 7., 1.)])),
        Err(Exception::InvalidOutline)
    );
    assert_eq!(
        fit(&basin(vec![square(0., 0., 1024.)])),
        Err(Exception::TooLarge)
    );
}

#[test]
fn subdividing_a_slanted_bank_never_fills_an_exterior_sliver() {
    // At a large offset the bank samples can land a few ulps either
    // side of their mathematical line. The narrow triangles outside
    // that bank must stay dry.
    for offset in [0., 2900., 458000.] {
        let start = DVec2::new(offset + 0.125, offset + 9899.75);
        let edge = DVec2::new(13.82, -3.21);
        let width = DVec2::new(2., 11.);
        let b = basin(vec![
            [start, start + edge, start + edge + width, start + width]
                .map(Into::into)
                .to_vec(),
        ]);
        check(&b, edge.perp_dot(width));
    }
}
