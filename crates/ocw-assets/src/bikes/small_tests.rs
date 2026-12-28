//! Shape rules for the cockpit, the saddle and the small parts of the close
//! level (spec 14 Phase 15, 15T), on every bike and with every variant that
//! changes them: they show their outsides, hold together, keep the places
//! the rider and the lamps' light count on, and keep to their share.

use std::collections::{BTreeMap, HashMap};

use glam::{Vec2, Vec3};

use super::*;

/// The eight bikes: name, profile, what they are built with.
fn eight() -> Vec<(String, ProfileId, Vec<&'static str>)> {
    let mut list: Vec<(String, ProfileId, Vec<&'static str>)> = ProfileId::ALL
        .into_iter()
        .map(|p| (format!("{p:?}"), p, vec![]))
        .collect();
    list.push((
        "newkit".into(),
        ProfileId::RoadAero,
        vec![crate::livery::FRAME_VARIANT],
    ));
    list
}

/// Every bike as it is sold and once with each variant of the slots here.
fn builds() -> Vec<(String, ProfileId, Vec<&'static str>)> {
    let mut out = Vec::new();
    for (name, p, own) in eight() {
        out.push((name.clone(), p, own.clone()));
        for v in VARIANTS.iter().filter(|v| {
            v.fits.contains(&p.bike())
                && matches!(
                    v.slot,
                    "cockpit"
                        | "bar_tape"
                        | "saddle"
                        | "seatpost"
                        | "pedals"
                        | "bottle_cages"
                        | "lights"
                        | "computer"
                        | "bag"
                )
        }) {
            let mut with = own.clone();
            with.push(v.id);
            out.push((format!("{name} + {}", v.id), p, with));
        }
    }
    out
}

fn close(p: ProfileId, with: &[&str]) -> Model {
    build_close(p, crate::shipped::rider_model(), with)
}

type Tri = [Vec3; 3];

/// The triangles of `m` per rig node and paint slot, in the bike's frame.
fn parts(m: &Model) -> BTreeMap<(String, String), Vec<Tri>> {
    let mut out: BTreeMap<(String, String), Vec<Tri>> = BTreeMap::new();
    for i in 0..m.nodes.len() {
        let w = m.world(i);
        for prim in &m.nodes[i].primitives {
            let slot = m.materials[prim.material].name.clone();
            let list = out.entry((m.nodes[i].name.clone(), slot)).or_default();
            for t in prim.indices.chunks(3) {
                list.push(
                    [0, 1, 2]
                        .map(|k| w.transform_point3(Vec3::from(prim.positions[t[k] as usize]))),
                );
            }
        }
    }
    out
}

/// Looks at `own` from all round, with `rest` in the way: how many cells of
/// the pictures show it, and where they show the inside of a face.
fn insides(own: &[Tri], rest: &[Tri]) -> (usize, Vec<Vec3>) {
    const CELL: f32 = 0.0012;
    let (lo, hi) = own.iter().flatten().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(a, b), p| (a.min(*p), b.max(*p)),
    );
    let mid = 0.5 * (lo + hi);
    let n = ((hi - lo).length() / CELL) as usize + 4;
    let (mut seen, mut inside) = (0, Vec::new());
    for (yaw, pitch) in (0..8)
        .map(|k| (k as f32 * 45.0 + 11.0, 8.0f32))
        .chain((0..4).map(|k| (k as f32 * 90.0 + 25.0, 42.0)))
        .chain((0..4).map(|k| (k as f32 * 90.0 + 60.0, -38.0)))
    {
        let (y, q) = (yaw.to_radians(), pitch.to_radians());
        let look = -Vec3::new(y.sin() * q.cos(), q.sin(), y.cos() * q.cos());
        let right = look.cross(Vec3::Y).normalize();
        let up = right.cross(look);
        let half = 0.5 * n as f32;
        // Per cell: how far, whose, which side.
        let mut depth = vec![(f32::MAX, false, false); n * n];
        for (t, mine) in own
            .iter()
            .map(|t| (t, true))
            .chain(rest.iter().map(|t| (t, false)))
        {
            let v = t.map(|v| {
                let v = v - mid;
                Vec3::new(
                    v.dot(right) / CELL + half,
                    v.dot(up) / CELL + half,
                    v.dot(look),
                )
            });
            let area = (v[1] - v[0]).truncate().perp_dot((v[2] - v[0]).truncate());
            let (lo, hi) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
            if area.abs() < 1e-6 || hi.x < 0.0 || hi.y < 0.0 {
                continue;
            }
            for j in lo.y.max(0.0) as usize..(hi.y as usize + 1).min(n) {
                for i in lo.x.max(0.0) as usize..(hi.x as usize + 1).min(n) {
                    let q = Vec2::new(i as f32 + 0.5, j as f32 + 0.5);
                    let e = |a: Vec3, b: Vec3| (b - a).truncate().perp_dot(q - a.truncate()) / area;
                    let w = [e(v[1], v[2]), e(v[2], v[0]), e(v[0], v[1])];
                    if w.iter().any(|w| *w < 0.0) {
                        continue;
                    }
                    let z = w[0] * v[0].z + w[1] * v[1].z + w[2] * v[2].z;
                    let c = &mut depth[j * n + i];
                    if z < c.0 {
                        *c = (z, mine, area < 0.0);
                    }
                }
            }
        }
        for (k, (z, mine, back)) in depth.into_iter().enumerate() {
            if mine {
                seen += 1;
                if back {
                    let (x, y) = ((k % n) as f32 + 0.5 - half, (k / n) as f32 + 0.5 - half);
                    inside.push(mid + right * x * CELL + up * y * CELL + look * z);
                }
            }
        }
    }
    (seen, inside)
}

/// Seen from all round, the bars, the saddle and the pedals show their
/// outsides: no open end, no face turned the wrong way.
#[test]
fn the_new_parts_show_their_outsides() {
    let mut wrong = Vec::new();
    for (name, p, with) in builds() {
        let own = with
            .last()
            .and_then(|v| VARIANTS.iter().find(|w| w.id == *v));
        let nodes: &[&str] = match own.map(|v| v.slot) {
            None | Some("frame") => &[HANDLEBAR, SADDLE, PEDAL[0], PEDAL[1], ROOT],
            Some("saddle" | "seatpost") => &[SADDLE],
            Some("pedals") => &PEDAL,
            Some("bottle_cages" | "bag" | "lights") => &[ROOT],
            Some(_) => &[HANDLEBAR],
        };
        let all = parts(&close(p, &with));
        for node in nodes {
            let node = crate::model::close_name(node);
            let of = |mine: bool| -> Vec<Tri> {
                all.iter()
                    .filter(|((n, _), _)| (*n == node) == mine)
                    .flat_map(|(_, t)| t.iter().copied())
                    .collect()
            };
            let (seen, mut inside) = insides(&of(true), &of(false));
            // (The chain's far plates are sheets: one looks on their inner
            // sides past the near ones. `drivetrain` tests the chain.)
            inside.retain(|q| !(0.036..0.060).contains(&q.x) || q.y > 0.46);
            let share = inside.len() as f32 / seen as f32;
            println!(
                "{name} {node}: {} of {seen} cells show an inside ({:.2} %)",
                inside.len(),
                share * 100.0
            );
            if share > 0.0025 {
                // Where most of them are.
                let mut spots: BTreeMap<[i32; 3], usize> = BTreeMap::new();
                for q in &inside {
                    *spots
                        .entry((*q * 100.0).round().to_array().map(|x| x as i32))
                        .or_default() += 1;
                }
                let mut spots: Vec<_> = spots.into_iter().collect();
                spots.sort_by_key(|s| std::cmp::Reverse(s.1));
                spots.truncate(6);
                wrong.push(format!(
                    "{name} {node}: {:.2} %, at (cm) {spots:?}",
                    share * 100.0
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// No part floats: on every bike and with every variant all pieces of the
/// close bike touch each other in one body (looked at in boxes of 2 mm).
#[test]
fn nothing_floats() {
    const BOX: f32 = 0.002;
    const STEP: f32 = 0.0016;
    let mut wrong = Vec::new();
    for (name, p, with) in builds() {
        // (Tape and the short nose change a skin, nothing it hangs on.)
        if with.last().is_some_and(|v| v.starts_with("bar-tape")) {
            continue;
        }
        let all = parts(&close(p, &with));
        let mut tris: Vec<(Tri, &str)> = Vec::new();
        for ((node, _), list) in &all {
            // (The wheels turn on their hubs, tested in `wheel`.)
            if !node.contains("wheel") {
                tris.extend(list.iter().map(|t| (*t, node.as_str())));
            }
        }
        // Pieces: triangles that share a corner.
        let mut of: Vec<usize> = (0..tris.len()).collect();
        fn root(of: &mut [usize], mut i: usize) -> usize {
            while of[i] != i {
                of[i] = of[of[i]];
                i = of[i];
            }
            i
        }
        let join = |of: &mut Vec<usize>, a: usize, b: usize| {
            let (a, b) = (root(of, a), root(of, b));
            of[a.max(b)] = a.min(b);
        };
        let mut corner: HashMap<[i32; 3], usize> = HashMap::new();
        for (i, (t, _)) in tris.iter().enumerate() {
            for v in t {
                let key = (*v * 2e4).round().to_array().map(|x| x as i32);
                match corner.get(&key) {
                    Some(&j) => join(&mut of, i, j),
                    None => {
                        corner.insert(key, i);
                    }
                }
            }
        }
        // Pieces whose surfaces come into one box, or into neighbours.
        let mut boxes: HashMap<[i32; 3], usize> = HashMap::new();
        for (i, (t, _)) in tris.iter().enumerate() {
            let [a, b, c] = *t;
            let long = (b - a).length().max((c - a).length()).max((c - b).length());
            let n = (long / STEP).ceil().max(1.0) as usize;
            for j in 0..=n {
                for k in 0..=n - j {
                    let q = a + (b - a) * (j as f32 / n as f32) + (c - a) * (k as f32 / n as f32);
                    let key = (q / BOX).floor().to_array().map(|x| x as i32);
                    match boxes.get(&key) {
                        Some(&j) => join(&mut of, i, j),
                        None => {
                            boxes.insert(key, i);
                        }
                    }
                }
            }
        }
        let keys: Vec<([i32; 3], usize)> = boxes.iter().map(|(k, v)| (*k, *v)).collect();
        for (k, i) in keys {
            for d in [[1, 0, 0], [0, 1, 0], [0, 0, 1]] {
                if let Some(&j) = boxes.get(&[k[0] + d[0], k[1] + d[1], k[2] + d[2]]) {
                    join(&mut of, i, j);
                }
            }
        }
        let mut pieces: BTreeMap<usize, (usize, Vec3, &str)> = BTreeMap::new();
        for (i, tri) in tris.iter().enumerate() {
            let r = root(&mut of, i);
            let e = pieces.entry(r).or_insert((0, tri.0[0], tri.1));
            e.0 += 1;
        }
        if pieces.len() > 1 {
            let body = pieces.values().map(|p| p.0).max().unwrap_or(0);
            for (n, at, node) in pieces.values().filter(|p| p.0 != body) {
                wrong.push(format!("{name}: {n} triangles of {node} at {at}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What the rider and the lights count on stays where it was: the lamps'
/// lenses, the screen of the computer, the pedals' bodies and the top of
/// the saddle where the sit bones rest, at the close level where the group
/// level has them.
#[test]
fn lamps_pedals_and_saddle_stay_where_they_were() {
    let (rider, low) = (
        crate::shipped::rider_model(),
        crate::rider::build(crate::rider::Detail::Low),
    );
    let box_of = |list: &[Tri]| {
        list.iter().flatten().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(a, b), p| (a.min(*p), b.max(*p)),
        )
    };
    for (name, p, with) in builds() {
        let near = parts(&close(p, &with));
        let group = parts(&build_with(p, rider, &low, &with));
        for ((node, slot), list) in &group {
            if !matches!(slot.as_str(), "light_front" | "light_rear" | "lens")
                || node.contains("lod")
            {
                continue;
            }
            let key = (crate::model::close_name(node), slot.clone());
            let own = near
                .get(&key)
                .unwrap_or_else(|| panic!("{name}: {key:?} is not there close"));
            let ((a0, a1), (b0, b1)) = (box_of(list), box_of(own));
            let off = (0.5 * (a0 + a1)).distance(0.5 * (b0 + b1));
            assert!(off < 0.016, "{name}: {node} {slot} moved by {off:.4} m");
        }
        for node in PEDAL {
            let all = |m: &BTreeMap<(String, String), Vec<Tri>>, n: &str| -> Vec<Tri> {
                m.iter()
                    .filter(|((node, _), _)| node == n)
                    .flat_map(|(_, t)| t.iter().copied())
                    .collect()
            };
            let (_, was) = box_of(&all(&group, node));
            let (_, now) = box_of(&all(&near, &crate::model::close_name(node)));
            assert!(
                (was.y - now.y).abs() < 0.0065,
                "{name}: {node}'s tread at {} was at {}",
                now.y,
                was.y
            );
        }
        // Beside the middle, under the sit bones.
        let rig = RiderRig::from_model(rider).unwrap();
        let at = Frame::new(&design(p), &rig).saddle;
        let top = |m: &BTreeMap<(String, String), Vec<Tri>>, node: &str| {
            let mut y = f32::MIN;
            for ((n, _), list) in m {
                if n != node {
                    continue;
                }
                for x in [-0.035f32, 0.035] {
                    for t in list {
                        let q = Vec2::new(at.x + x, at.z);
                        let [a, b, c] = t.map(|v| Vec2::new(v.x, v.z));
                        let area = (b - a).perp_dot(c - a);
                        if area.abs() < 1e-9 {
                            continue;
                        }
                        let u = (q - a).perp_dot(c - a) / area;
                        let v = (b - a).perp_dot(q - a) / area;
                        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
                            y = y.max(t[0].y + u * (t[1].y - t[0].y) + v * (t[2].y - t[0].y));
                        }
                    }
                }
            }
            y
        };
        let (was, now) = (
            top(&group, SADDLE),
            top(&near, &crate::model::close_name(SADDLE)),
        );
        println!(
            "{name}: the saddle's top {:.1} mm over its anchor, was {:.1}",
            (now - at.y) * 1e3,
            (was - at.y) * 1e3
        );
        assert!((was - now).abs() < 0.007, "{name}: saddle {now} was {was}");
    }
}

/// The bottles stand in their cages beside the tubes, clear of the frame
/// and of each other.
#[test]
fn bottles_stand_clear_of_the_frame() {
    let rig = RiderRig::from_model(crate::shipped::rider_model()).unwrap();
    for (name, p, with) in eight() {
        let (d, kit) = configure(p, &with);
        if d.bottles == 0 {
            continue;
        }
        let f = Frame::new(&design(p), &rig);
        let shape = frame::FrameShape::new(frame::lines(p, kit.newkit_frame), &d, &f);
        let all = parts(&close(p, &with));
        let bottle = all
            .iter()
            .find(|((_, s), _)| s == "bottle" || s == crate::livery::BOTTLE_BLACK)
            .map(|(_, t)| t)
            .expect("a bottle");
        let least = bottle
            .iter()
            .flatten()
            .map(|v| shape.frame.distance(*v))
            .fold(f32::MAX, f32::min);
        println!("{name}: {:.1} mm between bottle and frame", least * 1e3);
        assert!(least > 0.0010, "{name}: {least}");
        // Two bottles: one's corners are not in the other.
        let half = bottle.len() / d.bottles as usize;
        assert_eq!(bottle.len() % d.bottles as usize, 0, "{name}");
        if d.bottles == 2 {
            let (a, b) = bottle.split_at(half);
            let near = a
                .iter()
                .flatten()
                .flat_map(|p| b.iter().flatten().map(move |q| p.distance(*q)))
                .fold(f32::MAX, f32::min);
            println!("{name}: {:.1} mm between the bottles", near * 1e3);
            assert!(near > 0.004, "{name}: the bottles {near} apart");
        }
    }
}

/// The whole close bike keeps to its budget (spec 15T): 32,000 triangles
/// in 28 draw calls, the "newk it" bike with its letters 38,000 in 45; and
/// the parts here to theirs.
#[test]
fn the_close_bike_keeps_its_budget() {
    let mut wrong = Vec::new();
    for (name, p, with) in eight() {
        let m = close(p, &with);
        let count = |node: &str| -> usize {
            m.nodes
                .iter()
                .filter(|n| node.is_empty() || n.name == crate::model::close_name(node))
                .map(|n| {
                    n.primitives
                        .iter()
                        .map(|p| p.indices.len() / 3)
                        .sum::<usize>()
                })
                .sum()
        };
        let draws: usize = m.nodes.iter().map(|n| n.primitives.len()).sum();
        let all = count("");
        println!(
            "{name}: {all} triangles in {draws} draws (bar {}, saddle {}, a pedal {})",
            count(HANDLEBAR),
            count(SADDLE),
            count(PEDAL[0])
        );
        let (most, calls) = if name == "newkit" {
            (38_000, 45)
        } else {
            (32_000, 28)
        };
        for (what, is, most) in [
            ("triangles", all, most),
            ("draws", draws, calls),
            ("triangles in the bar", count(HANDLEBAR), 3_700),
            ("triangles in the saddle", count(SADDLE), 2_000),
            ("triangles in a pedal", count(PEDAL[0]), 450),
        ] {
            if is > most {
                wrong.push(format!("{name}: {is} {what}, at most {most}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
