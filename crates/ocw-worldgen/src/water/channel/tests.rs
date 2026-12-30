use super::*;
use crate::spatial::foot_on_segment;
use crate::water::network::Node;

fn network() -> Network {
    let mut net = Network::default();
    for (id, point) in [
        (1, [0., 0.]),
        (2, [8., 0.]),
        (3, [12., 8.]),
        (4, [12., 16.]),
        (5, [0., 8.]),
    ] {
        net.nodes.insert(
            id,
            Node {
                point,
                control: None,
                incoming: vec![],
                outgoing: vec![],
            },
        );
    }
    for (way, nodes) in [(12, vec![1, 2, 3, 4]), (13, vec![5, 3])] {
        for w in nodes.windows(2) {
            net.nodes.get_mut(&w[0]).unwrap().outgoing.push(way);
            net.nodes.get_mut(&w[1]).unwrap().incoming.push(way);
        }
        net.channels.insert(
            way,
            Channel {
                way,
                kind: "stream".into(),
                nodes,
                width_m: 2.,
                measured_width: true,
                layer: 0,
                covered: false,
                engineered: false,
                intermittent: false,
                seasonal: None,
                tidal: false,
            },
        );
    }
    net
}

fn survey() -> Survey<'static> {
    Survey {
        ground: &|[x, z]| Some(102. - (x + z) * 0.065),
        level: &|id| (id == 4).then_some(100.2),
        blocked: &|_, _, _| false,
    }
}

#[test]
fn rounding_stays_in_the_corridor_and_the_bed_meets_both_shores() {
    let net = network();
    let fitted = net.profiles(&survey());
    assert!(fitted.skipped.is_empty(), "{:?}", fitted.skipped);
    assert_eq!(fitted.reaches.len(), 3);
    let [top, tail, branch] = fitted.reaches.as_slice() else {
        unreachable!()
    };
    let end = top.sections.last().unwrap();
    assert_eq!(end.centre, [12., 8.]);
    assert_eq!(end.level, branch.sections.last().unwrap().level);
    assert_eq!(end.level, tail.sections[0].level);
    assert_eq!(tail.sections.last().unwrap().level, 100.2);
    let mut moved = false;
    for s in &top.sections {
        let d = foot_on_segment(s.centre, [0., 0.], [8., 0.])
            .0
            .min(foot_on_segment(s.centre, [8., 0.], [12., 8.]).0);
        assert!(d <= 0.5);
        moved |= d > 0.1;
        let [a, b, c, d, e] = s.bed();
        assert!(a[1] > b[1] && e[1] > d[1] && c[1] < b[1]);
        assert_eq!(b[1], s.level);
        assert_eq!(b[1], d[1]);
        assert!(((b[0] - d[0]).hypot(b[2] - d[2]) - 2.).abs() < 1e-8);
    }
    assert!(moved);
    assert!(
        top.sections
            .windows(2)
            .all(|s| s[0].level >= s[1].level && s[0].distance_m < s[1].distance_m)
    );
}

#[test]
fn distant_sections_of_a_loop_cannot_overlap() {
    let rows = [[0., 0.], [8., 0.], [4., 5.], [4., -5.]].map(|centre| Section {
        centre,
        right: [0., 1.],
        level: 10.,
        half_width: 1.,
        depth: 0.2,
        distance_m: 0.,
    });
    assert!(bends::overlaps(&rows, 1.5));
}

#[test]
fn a_separate_channel_beside_a_bend_prevents_rounding() {
    let mut net = network();
    let mut other = net.channels[&13].clone();
    other.way = 14;
    other.nodes = vec![6, 7];
    for (id, point) in [(6, [6., -2.]), (7, [9., -2.])] {
        net.nodes.insert(
            id,
            Node {
                point,
                control: None,
                incoming: vec![],
                outgoing: vec![],
            },
        );
    }
    net.channels.insert(14, other);
    let p = net.profiles(&survey());
    assert!(p.reaches[0].sections.iter().any(|s| s.centre == [8., 0.]));
}

#[test]
fn a_turn_too_tight_for_the_inner_bank_stays_in_place() {
    let sharp = [DVec2::ZERO, DVec2::new(8., 0.), DVec2::new(8., 8.)];
    let path = bends::path(&sharp, 1., |_, _| false).unwrap();
    assert!(path.contains(&sharp[1]));
    let mut net = network();
    net.nodes.get_mut(&3).unwrap().point = [0., 0.];
    assert!(
        net.profiles(&survey())
            .skipped
            .iter()
            .any(|s| s.2 == Exception::FoldedBank)
    );
}

#[test]
fn a_protected_corner_is_fixed_and_a_culvert_has_no_open_surface() {
    let mut net = network();
    net.channels.get_mut(&13).unwrap().covered = true;
    let fitted = net.profiles(&Survey {
        blocked: &|a, b, r| foot_on_segment([8.2, 0.2], a, b).0 <= r,
        ..survey()
    });
    assert_eq!(fitted.reaches.len(), 2);
    let head = &fitted.reaches[0];
    assert!(head.sections.iter().any(|s| s.centre == [8., 0.]));
    assert!(head.protected.contains(&true) && head.protected.contains(&false));
    assert!(!fitted.reaches.iter().any(|r| r.way == 13));
}

#[test]
fn conflicting_or_missing_elevations_do_not_make_a_buried_stream() {
    let d = &[0., 2., 4., 6., 8.];
    let fit = |h: &[f64]| downhill(h, d, [None, None], false, &|_| f64::INFINITY);
    let y = fit(&[11., 10.4, 10.8, 10.4, 10.]).unwrap();
    assert_eq!(y[0], 11.);
    assert_eq!(y[4], 10.);
    assert_eq!(y[1], y[2]);
    assert!(
        y.windows(2)
            .all(|w| (0.0..=0.60000001).contains(&(w[0] - w[1])))
    );
    assert_eq!(fit(&[9., 10., 10., 10., 10.]), Err(Exception::Uphill));
    assert_eq!(fit(&[14., 11., 10., 10., 10.]), Err(Exception::TooSteep));
    assert_eq!(fit(&[11., 10., 15., 10., 10.]), Err(Exception::TooDeep));
    let fit = network().profiles(&Survey {
        ground: &|_| None,
        ..survey()
    });
    assert_eq!(fit.skipped.len(), 3);
    assert!(fit.skipped.iter().all(|s| s.2 == Exception::MissingHeight));
}

/// The greedy profile gave up on streams that fit within the limits, and
/// left a plain gap of 5 - 10 m in the middle of them (Ruggell, 2026-12-30).
#[test]
fn a_profile_is_found_whenever_one_keeps_the_limits() {
    let d: Vec<f64> = (0..12).map(|i| f64::from(i) * 3.).collect();
    // A bump of 1.4 m behind a slope: the level before it stays high.
    let h = [10.8, 10.4, 10., 9.7, 9.4, 9.4, 9.4, 10.7, 9.4, 9.3, 9.2, 9.];
    let y = downhill(&h, &d, [None, None], false, &|_| f64::INFINITY).unwrap();
    for (i, w) in y.windows(2).enumerate() {
        assert!(w[0] + 1e-9 >= w[1], "uphill at {i}: {y:?}");
        assert!(w[0] - w[1] <= 0.9 + 1e-9, "steep at {i}: {y:?}");
    }
    assert!(
        y.iter()
            .zip(h)
            .all(|(y, h)| (-1.25 - 1e-9..=0.75 + 1e-9).contains(&(y - h)))
    );
    // Not above the cap, and refused where the cap leaves no way.
    let low = downhill(&h, &d, [None, None], false, &|i| {
        if i == 3 { 9.98 } else { 99. }
    })
    .unwrap();
    assert!(low[3] <= 9.98);
    let none = downhill(&h, &d, [None, None], false, &|i| {
        if i == 3 { 9.4 } else { 99. }
    });
    assert_eq!(none, Err(Exception::TooDeep));
}

#[test]
fn a_mapped_fall_permits_a_drop_only_on_the_first_span() {
    let y = downhill(
        &[20., 11., 11., 10.8],
        &[0., 1., 2., 3.],
        [None, None],
        true,
        &|_| f64::INFINITY,
    )
    .unwrap();
    assert_eq!(y, [20., 11., 11., 10.8]);
    assert_eq!(
        downhill(
            &[20., 19., 11., 10.8],
            &[0., 1., 2., 3.],
            [None, None],
            true,
            &|_| f64::INFINITY,
        ),
        Err(Exception::TooDeep)
    );
}

#[test]
fn an_unverified_season_or_a_canal_keeps_its_previous_treatment() {
    let mut net = network();
    net.channels.get_mut(&13).unwrap().seasonal = Some("winter".into());
    net.channels.get_mut(&12).unwrap().engineered = true;
    let fitted = net.profiles(&survey());
    assert!(fitted.reaches.is_empty());
    assert_eq!(fitted.skipped[0].2, Exception::Engineered);
    assert_eq!(fitted.skipped[2].2, Exception::Seasonal);
}
