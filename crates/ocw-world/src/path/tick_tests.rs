//! What the simulation tick asks of a path (realism plan O11) against the
//! plain way to work it out: scans over every step, every distance on its
//! own. The same bits, on long seeded rides with U-turns, loops, one-way
//! roads and corrections.

use super::*;
use crate::network::splitmix;
use crate::riding_line::RoadLayout;

/// [`RidePath::distance_of`] as a scan over the steps.
fn distance_scan(p: &RidePath, edge: usize, forward: bool, offset: f64, near: f64) -> Option<f64> {
    p.steps
        .iter()
        .filter(|s| (s.start_m - near).abs() < 500.0 || (s.end_m() - near).abs() < 500.0)
        .find_map(|s| {
            let Segment::Edge {
                edge: e,
                from_m,
                to_m,
            } = s.seg
            else {
                return None;
            };
            if e != edge || s.forward() != forward {
                return None;
            }
            let along = (offset - from_m).abs();
            let within =
                (offset - from_m) * (to_m - from_m) >= 0.0 && along <= (to_m - from_m).abs();
            within.then_some(s.start_m + s.fillet_len + (along - s.trim_start))
        })
}

/// [`Track::speed_limit`] with every step's slow-down worked out there.
fn speed_limit_scan(p: &RidePath, distance: f64) -> Option<f64> {
    let mut limit: Option<f64> = None;
    for s in &p.steps[p.step_index_at(distance)..] {
        if s.start_m > distance + 250.0 {
            break;
        }
        let Some((v, span)) = p.step_slow(s) else {
            continue;
        };
        let ahead = s.start_m - distance;
        if ahead < -span {
            continue;
        }
        let allowed = (v * v + 2.0 * SLOW_DOWN_MPS2 * ahead.max(0.0)).sqrt();
        limit = Some(limit.map_or(allowed, |l: f64| l.min(allowed)));
    }
    limit
}

/// [`Track::assisted`] by the next loop ahead.
fn assisted_scan(p: &RidePath, d: f64) -> bool {
    p.in_turnaround(d)
        || p.turnaround_ahead(d)
            .is_some_and(|(at, _)| at - d <= UTURN_RUNUP_M)
}

/// [`Route::curvature`] with both ends of every metre sampled.
fn curvature_scan(r: &Route, distance: f64) -> f64 {
    let (mut turn, mut weight) = (0.0, 0.0);
    for j in -8..8 {
        let a = r.sample(distance + f64::from(j)).direction;
        let b = r.sample(distance + f64::from(j + 1)).direction;
        let angle = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
        let w = 1.0 - (f64::from(j) + 0.5).abs() / 8.0;
        turn += angle * w;
        weight += w;
    }
    turn / weight
}

/// A grid with narrow and wide, one-way and cycle roads.
fn network() -> Arc<RoadNetwork> {
    let mut g = crate::bench_kit::grid(7, 90.0);
    for (k, e) in g.edges.iter_mut().enumerate() {
        e.width_m = 2.5 + (k % 7) as f64;
        if k % 5 == 1 {
            e.oneway = crate::graph::Oneway::Forward;
        }
        if k % 9 == 4 {
            e.class = crate::graph::RoadClass::Cycleway;
        }
    }
    Arc::new(RoadNetwork::new(g))
}

fn bits(x: Option<f64>) -> Option<u64> {
    x.map(f64::to_bits)
}

/// Everything the tick asks of `p` for a rider at `d`, both ways.
fn check(p: &RidePath, d: f64, r: u64, hits: &mut usize, twice: &mut usize) {
    // Riders all over the network, those on the path among them.
    for k in 0..12u64 {
        let q = splitmix(r ^ (k << 32));
        let near = d + (q % 1400) as f64 - 700.0;
        let (edge, forward, offset) = match p.locate(near) {
            Some(at) if k < 8 => at,
            _ => {
                let edge = (q >> 20) as usize % p.net.graph().edges.len();
                (edge, q & 1 == 0, (q >> 40) as f64 % 90.0)
            }
        };
        let slow = distance_scan(p, edge, forward, offset, d);
        assert_eq!(
            bits(p.distance_of(edge, forward, offset, d)),
            bits(slow),
            "edge {edge} {forward} {offset} near {d}"
        );
        // The way the session maps everyone at once: the first near step.
        let passes: Vec<f64> = p
            .edge_steps_near(d)
            .filter(|s| (s.edge, s.forward) == (edge, forward))
            .filter_map(|s| s.distance_at(offset))
            .collect();
        assert_eq!(bits(passes.first().copied()), bits(slow));
        *hits += usize::from(slow.is_some());
        *twice += usize::from(passes.len() > 1);
    }
    for at in [
        d,
        d + 0.37,
        d + 40.0,
        d - 25.0,
        p.begin_m() - 3.0,
        p.end_m(),
    ] {
        assert_eq!(bits(p.speed_limit(at)), bits(speed_limit_scan(p, at)));
        assert_eq!(p.assisted(at), assisted_scan(p, at), "at {at}");
        let r = p.route();
        assert_eq!(
            p.curvature(at).to_bits(),
            curvature_scan(r, at - p.begin_m()).to_bits(),
            "at {at}"
        );
        let window: Vec<f64> = (0..31).map(|k| at + f64::from(k)).collect();
        let mut lines = [0.0; 31];
        p.lines_at(&window, &mut lines);
        if let Some(eased) = p.eased_line(window[0], window[30]) {
            assert_eq!(eased.to_bits(), crate::riding_line::eased(&lines).to_bits());
        }
        for (d, line) in window.iter().zip(lines) {
            assert_eq!(line.to_bits(), p.line_layout(*d).line().to_bits());
        }
    }
}

/// The path extended for a rider at `d` is the one extended without
/// remembering that it waits at a junction.
fn extend_both(p: &mut RidePath, d: f64, speed: f64, r: u64, skipped: &mut usize) {
    let mut plain = p.clone();
    plain.junction = None;
    *skipped += usize::from(p.known_junction().is_some());
    assert_eq!(p.next_junction(), plain.next_junction());
    for lead in [0.0, 4.0] {
        let needs = |p: &RidePath| {
            p.needs_extend(d, speed, lead, &mut |j| (r >> 7) as usize % j.exits.len())
        };
        assert_eq!(needs(p), needs(&plain), "at {d}, lead {lead}");
    }
    // The look-ahead passes junctions without making the geometry each time.
    if r.is_multiple_of(5) {
        let ahead = |p: &RidePath| p.preview(d, 900.0, Some((r >> 9) as usize % 2));
        let (a, b) = (ahead(p), ahead(&plain));
        assert_eq!(a.is_some(), b.is_some());
        if let (Some(a), Some(b)) = (a, b) {
            assert_eq!(a.segments_from(0), b.segments_from(0));
            assert_eq!(a.sample(d + 700.0), b.sample(d + 700.0));
            assert_eq!(a.next_junction(), b.next_junction());
        }
    }
    // Asked for the same junctions as often.
    let mut asked = [Vec::new(), Vec::new()];
    let mut extend = |p: &mut RidePath, k: usize| {
        p.extend_at_speed(d, speed, &mut |j| {
            asked[k].push(j.clone());
            (r >> 7) as usize % j.exits.len()
        })
    };
    assert_eq!(extend(p, 0), extend(&mut plain, 1), "at {d}");
    assert_eq!(asked[0], asked[1], "at {d}");
    assert_eq!(p.segments_from(0), plain.segments_from(0));
    assert_eq!(p.end_m().to_bits(), plain.end_m().to_bits());
}

#[test]
fn the_ticks_fast_ways_give_the_same_bits_on_seeded_rides() {
    let net = network();
    let (mut hits, mut twice, mut skipped, mut turns) = (0, 0, 0, 0);
    for seed in 0..12u64 {
        let edge = splitmix(seed) as usize % net.graph().edges.len();
        let mut p = RidePath::start(net.clone(), edge, 20.0, seed % 2 == 0, 0.0, 0);
        let mut d = 0.0;
        for k in 0..260u64 {
            let r = splitmix((seed << 32) | k);
            let speed = 3.0 + (r % 100) as f64 / 8.0;
            extend_both(&mut p, d, speed, splitmix(r ^ (k / 9)), &mut skipped);
            if r.is_multiple_of(17) && p.u_turn(d, speed).is_some() {
                turns += 1;
                extend_both(&mut p, d, speed, r, &mut skipped);
            }
            // A server's correction from some step on.
            if r % 23 == 3 && p.next_index() > p.first_index() + 2 {
                let from = p.next_index() - 1;
                let steps = p.segments_from(from);
                let mut q = p.clone();
                q.replace_from(from, &steps).unwrap();
                q.replace_from(from, &[Segment::Turnaround(TurnReason::Manual)])
                    .unwrap();
                check(&q, d, r, &mut hits, &mut twice);
                // A refused segment leaves the index of what was kept.
                let lost = Segment::Edge {
                    edge: usize::MAX,
                    from_m: 0.0,
                    to_m: 1.0,
                };
                assert!(q.replace_from(from, &[steps[0], lost]).is_err());
                let at = q.locate(d);
                if let Some((e, f, o)) = at {
                    assert_eq!(
                        bits(q.distance_of(e, f, o, d)),
                        bits(distance_scan(&q, e, f, o, d))
                    );
                }
            }
            p.trim_behind(d);
            check(&p, d, r, &mut hits, &mut twice);
            d += speed * 0.8;
        }
    }
    assert!(hits > 10_000, "points on the path: {hits}");
    assert!(twice > 100, "points the path passes twice: {twice}");
    assert!(turns > 50, "U-turns: {turns}");
    assert!(skipped > 500, "waited at a junction: {skipped}");
}

/// On a route that goes round a block again and again.
#[test]
fn a_loop_route_maps_the_same() {
    let net = network();
    let whole = |a: u32, b: u32| {
        (0..net.graph().edges.len())
            .find_map(|i| {
                let e = net.edge(i);
                ((e.from.0, e.to.0) == (a, b))
                    .then(|| Segment::whole(&net, i, true))
                    .or(((e.from.0, e.to.0) == (b, a)).then(|| Segment::whole(&net, i, false)))
            })
            .unwrap()
    };
    let steps = vec![whole(0, 1), whole(1, 8), whole(8, 7), whole(7, 0)];
    let plan = Arc::new(RoutePlan::new(&net, "Block", steps, true).unwrap());
    let mut p = RidePath::on_route(net, plan, 0.0, 0);
    let (mut hits, mut twice) = (0, 0);
    let mut d = 0.0;
    for k in 0..400u64 {
        let r = splitmix(k);
        let mut choose = |j: &Junction| j.default;
        p.extend_at_speed(d, 9.0, &mut choose);
        p.trim_behind(d);
        check(&p, d, r, &mut hits, &mut twice);
        d += 7.3;
    }
    assert!(hits > 1500 && twice > 500, "{hits} {twice}");
}

/// Grown by new blocks, offline and back: what was known about the end of
/// the path is worked out again.
#[test]
fn the_end_of_the_path_is_asked_again_when_the_ways_on_change() {
    let net = network();
    let mut p = RidePath::start(net.clone(), 20, 10.0, true, 0.0, 0);
    p.extend(0.0, &mut |j| j.default);
    assert!(p.known_junction().is_some());
    assert_eq!(p.rebased(net.clone()).known_junction(), None);
    let plan = RoutePlan::new(&net, "One", vec![Segment::whole(&net, 20, true)], false).unwrap();
    let follows = p.clone().with_plan(Some(Arc::new(plan)));
    assert_eq!(follows.known_junction(), None);
    let area = crate::cached_area::CachedArea::new(1000.0, [(0, 0)]);
    net.set_cached_area(Some(area));
    assert_eq!(p.known_junction(), None, "offline");
    p.extend(0.0, &mut |j| j.default);
    net.set_cached_area(None);
    assert_eq!(p.known_junction(), None, "worked out offline");
}

/// The curvature of a loop's seam and of points that coincide.
#[test]
fn curvature_walks_the_line_as_it_samples_it() {
    let mut pts: Vec<[f64; 3]> = (0..60)
        .map(|i| {
            let a = f64::from(i) * 0.11;
            [40.0 * a.sin(), 0.0, 40.0 * a.cos() + f64::from(i) * 0.4]
        })
        .collect();
    pts.insert(20, pts[20]);
    pts.insert(20, pts[20]);
    for looped in [false, true] {
        let r = Route::from_points("c", "C", pts.clone(), looped, 5.0).unwrap();
        for k in -200..2200 {
            let d = f64::from(k) * 0.25;
            assert_eq!(
                r.curvature(d).to_bits(),
                curvature_scan(&r, d).to_bits(),
                "{looped} {d}"
            );
        }
        let at = RoadLayout::two_way(5.0).line();
        assert!((crate::riding_line::riding_line(&r, 50.0) - at).abs() < 1e-12);
    }
}
