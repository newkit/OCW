//! The workshop's photo wall: which of the rider's photographer photos
//! hang (spec 14 Phase 4, 4P W-P4; Q39 (a): picked automatically only –
//! the best by the *iconic score*, with variety, a third kept for the
//! newest, rotating as new photos come).
//!
//! **Iconic score** = the photo's view score (2.11: open view, relief,
//! water, landmark, light, weather, framing; 0 … 1) + 0.15 when a named
//! peak or viewpoint is in the frame (the landmark part = 1) + 0.10 for
//! golden hour or sunset (the light part ≥ 0.95 with the sun under 12°),
//! 0.10 more for a group (two or more other riders in the frame), 0.05 for
//! a drone's aerial view. Rendered photos are never blurred: instead of
//! sharpness, an **exposure check** on the thumbnail (mean brightness
//! 0.15 – 0.85; too dark or washed out is left out). **Variety:** at most
//! 3 from one world and 1 per ride, every world ridden on the wall where
//! it has a photo, no two of the same place (within 1 km). A third of the
//! frames goes to the best photos of the last 30 days, so the wall
//! rotates.

/// A photo the wall can hang (from its sidecar and its thumbnail).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The photo's id (the hash of its ride, time and world).
    pub id: String,
    pub ride: String,
    pub world: String,
    pub taken_unix: i64,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// The view score's total and the parts the bonuses use.
    pub score: f64,
    pub landmark: f64,
    pub light: f64,
    /// The sun's elevation at the take (°), if known.
    pub sun_deg: Option<f64>,
    /// Other riders in the frame (a count, never names; older sidecars: 0).
    pub riders_in_frame: u32,
    pub drone: bool,
    /// The thumbnail's mean brightness (0 … 1), if measured.
    pub brightness: Option<f32>,
}

/// The photo's id: a hash of its ride, time and world (FNV-1a, hex).
pub fn photo_id(ride: &str, taken_unix: i64, world: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{ride}|{taken_unix}|{world}").bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The iconic score.
pub fn iconic(c: &Candidate) -> f64 {
    let mut s = c.score;
    if c.landmark >= 0.999 {
        s += 0.15;
    }
    if c.light >= 0.95 && c.sun_deg.is_some_and(|d| d < 12.0) {
        s += 0.10;
    }
    if c.riders_in_frame >= 2 {
        s += 0.10;
    }
    if c.drone {
        s += 0.05;
    }
    s
}

/// Whether the exposure is fine (unknown: fine).
pub fn exposed(c: &Candidate) -> bool {
    c.brightness.is_none_or(|b| (0.15..=0.85).contains(&b))
}

/// The distance of two photos' places (m), if both have one.
fn apart_m(a: &Candidate, b: &Candidate) -> Option<f64> {
    let (la1, lo1, la2, lo2) = (a.lat?, a.lon?, b.lat?, b.lon?);
    let r = 6_371_000.0;
    let (p1, p2) = (la1.to_radians(), la2.to_radians());
    let dp = p2 - p1;
    let dl = (lo2 - lo1).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    Some(2.0 * r * h.sqrt().asin())
}

/// Picks up to `n` photos for the wall, best first (indices into
/// `cands`); `now_unix` decides which are new (the last 30 days).
pub fn pick(cands: &[Candidate], n: usize, now_unix: i64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..cands.len()).filter(|i| exposed(&cands[*i])).collect();
    order.sort_by(|a, b| {
        iconic(&cands[*b])
            .total_cmp(&iconic(&cands[*a]))
            .then(cands[*b].taken_unix.cmp(&cands[*a].taken_unix))
            .then(cands[*a].id.cmp(&cands[*b].id))
    });
    let mut out: Vec<usize> = Vec::new();
    let fits = |out: &[usize], i: usize| -> bool {
        let c = &cands[i];
        let same_world = out.iter().filter(|j| cands[**j].world == c.world).count();
        same_world < 3
            && !out.iter().any(|j| cands[*j].ride == c.ride)
            && !out
                .iter()
                .any(|j| apart_m(&cands[*j], c).is_some_and(|d| d < 1000.0))
    };
    // Every world ridden: its best photo first.
    for &i in &order {
        if out.len() >= n {
            break;
        }
        if !out.iter().any(|j| cands[*j].world == cands[i].world) && fits(&out, i) {
            out.push(i);
        }
    }
    // A third for the newest (the last 30 days), then the best.
    let fresh = n / 3;
    let month = now_unix - 30 * 86_400;
    let mut new_taken = out
        .iter()
        .filter(|i| cands[**i].taken_unix >= month)
        .count();
    for &i in &order {
        if out.len() >= n || new_taken >= fresh {
            break;
        }
        if cands[i].taken_unix >= month && !out.contains(&i) && fits(&out, i) {
            out.push(i);
            new_taken += 1;
        }
    }
    for &i in &order {
        if out.len() >= n {
            break;
        }
        if !out.contains(&i) && fits(&out, i) {
            out.push(i);
        }
    }
    out.sort_by(|a, b| iconic(&cands[*b]).total_cmp(&iconic(&cands[*a])));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, world: &str, ride: &str, score: f64, t: i64) -> Candidate {
        Candidate {
            id: id.into(),
            ride: ride.into(),
            world: world.into(),
            taken_unix: t,
            lat: None,
            lon: None,
            score,
            landmark: 0.0,
            light: 0.5,
            sun_deg: Some(40.0),
            riders_in_frame: 0,
            drone: false,
            brightness: Some(0.5),
        }
    }

    const NOW: i64 = 1_796_000_000;

    #[test]
    fn a_peak_at_sunset_beats_a_meadow_at_noon() {
        let meadow = c("m", "w", "r1", 0.6, NOW);
        let mut peak = c("p", "w", "r2", 0.5, NOW);
        peak.landmark = 1.0;
        peak.light = 1.0;
        peak.sun_deg = Some(4.0);
        assert!(iconic(&peak) > iconic(&meadow));
        assert_eq!(pick(&[meadow, peak], 1, NOW), vec![1]);
    }

    #[test]
    fn a_group_and_a_drone_count() {
        let alone = c("a", "w", "r1", 0.5, NOW);
        let mut group = c("g", "w", "r2", 0.5, NOW);
        group.riders_in_frame = 2;
        let mut one = c("o", "w", "r3", 0.5, NOW);
        one.riders_in_frame = 1;
        let mut drone = c("d", "w", "r4", 0.5, NOW);
        drone.drone = true;
        assert!((iconic(&group) - iconic(&alone) - 0.10).abs() < 1e-9);
        assert_eq!(iconic(&one), iconic(&alone), "one other rider is no group");
        assert!((iconic(&drone) - iconic(&alone) - 0.05).abs() < 1e-9);
    }

    #[test]
    fn too_dark_or_washed_out_is_left_out() {
        let mut dark = c("d", "w", "r1", 0.9, NOW);
        dark.brightness = Some(0.1);
        let mut washed = c("x", "w", "r2", 0.9, NOW);
        washed.brightness = Some(0.9);
        let fine = c("f", "w", "r3", 0.3, NOW);
        assert_eq!(pick(&[dark, washed, fine], 3, NOW), vec![2]);
    }

    #[test]
    fn at_most_three_per_world_and_one_per_ride_and_every_world() {
        let mut v = Vec::new();
        for k in 0..10 {
            v.push(c(
                &format!("t{k}"),
                "tenerife",
                &format!("r{k}"),
                0.9 - k as f64 * 0.01,
                NOW,
            ));
        }
        // Two of the same ride.
        v.push(c("t-same", "tenerife", "r0", 0.95, NOW));
        // A weak photo of another world.
        v.push(c("b", "blackforest", "rb", 0.1, NOW));
        let p = pick(&v, 15, NOW);
        let ten = p.iter().filter(|i| v[**i].world == "tenerife").count();
        assert_eq!(ten, 3);
        assert!(
            p.iter().any(|i| v[*i].world == "blackforest"),
            "every world"
        );
        let mut rides: Vec<&str> = p.iter().map(|i| v[*i].ride.as_str()).collect();
        rides.sort();
        rides.dedup();
        assert_eq!(rides.len(), p.len(), "one per ride");
    }

    #[test]
    fn no_two_of_the_same_place() {
        let mut a = c("a", "w1", "r1", 0.9, NOW);
        let mut b = c("b", "w2", "r2", 0.8, NOW);
        (a.lat, a.lon) = (Some(28.27), Some(-16.64));
        (b.lat, b.lon) = (Some(28.2705), Some(-16.6405));
        assert_eq!(pick(&[a, b], 5, NOW), vec![0]);
    }

    /// The wall rotates: a new better photo replaces the weakest one, a
    /// third of the frames goes to the newest.
    #[test]
    fn a_new_better_photo_replaces_the_weakest_and_the_new_get_a_third() {
        let worlds = ["a", "b", "c", "d", "e"];
        let mut v: Vec<Candidate> = (0..15)
            .map(|k| {
                c(
                    &format!("p{k}"),
                    worlds[k % 5],
                    &format!("r{k}"),
                    0.5 + k as f64 * 0.01,
                    NOW - 400 * 86_400,
                )
            })
            .collect();
        let before = pick(&v, 15, NOW);
        assert_eq!(before.len(), 15);
        let weakest = *before.last().unwrap();
        v.push(c("new", "a", "r-new", 0.99, NOW - 86_400));
        // World "a" already has 3: the new one replaces a weaker of it.
        let after = pick(&v, 15, NOW);
        assert!(after.contains(&15));
        assert_eq!(after.len(), 15);
        assert!(!after.contains(&weakest) || v[weakest].world != "a");
        // Many new photos: at least a third of the wall is new.
        for k in 0..10 {
            v.push(c(
                &format!("n{k}"),
                worlds[k % 5],
                &format!("rn{k}"),
                0.2,
                NOW - k as i64 * 3600,
            ));
        }
        let p = pick(&v, 15, NOW);
        let new = p
            .iter()
            .filter(|i| v[**i].taken_unix >= NOW - 30 * 86_400)
            .count();
        assert!(new >= 5, "{new} new");
        assert_eq!(photo_id("r", 5, "w"), photo_id("r", 5, "w"));
        assert_ne!(photo_id("r", 5, "w"), photo_id("r", 6, "w"));
    }
}
