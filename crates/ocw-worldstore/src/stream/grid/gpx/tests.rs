//! GPX import on a streamed grid (spec 2.7 *GPX routes for hosted
//! rides*, stage 1) on the made-up Liechtenstein strip
//! ([`crate::stream::made_up`]): only the blocks the track crosses are
//! fetched, a track leaving the world is cut where it leaves, one outside
//! every world is refused, a route is matched again on a new version.
//! Made-up tracks only.

use std::ops::Range;
use std::sync::Mutex;

use super::*;
use crate::stream::HttpResponse;
use crate::stream::cache::ready;
use crate::stream::file::LocalFiles;
use crate::stream::made_up;
use crate::stream::{MemoryStore, RangeFetch};
use ocw_world::gpx::Gpx;
use ocw_world::manifest::{TrustStore, UnsignedPolicy};

/// Local files, recording every path asked for.
#[derive(Default)]
struct Counting {
    files: LocalFiles,
    asked: Mutex<Vec<String>>,
}

impl RangeFetch for Counting {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        self.asked.lock().unwrap().push(url.to_string());
        self.files.get(url, range).await
    }
}

impl Counting {
    fn blocks_asked(&self) -> Vec<String> {
        let mut b: Vec<String> = self
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.ends_with(".ocwblock"))
            .cloned()
            .collect();
        b.sort();
        b.dedup();
        b
    }
}

fn params() -> IndexParams {
    IndexParams {
        trust: TrustStore::default(),
        now_unix_s: crate::load::tests::NOW,
        policy: UnsignedPolicy::Warn,
    }
}

/// A made-up GPX along the strip's road from x `a` to `b` (km), a point
/// every 20 m, with times and heart rate as a watch writes them.
fn gpx_along(a_km: f64, b_km: f64, z: f64) -> String {
    let frame = made_up::frame();
    let n = ((b_km - a_km).abs() * 50.0).ceil() as usize;
    let mut s = String::from(
        "<?xml version=\"1.0\"?>\n<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><name>Ada's strip ride</name><trkseg>\n",
    );
    for i in 0..=n {
        let x = (a_km + (b_km - a_km) * i as f64 / n as f64) * 1000.0;
        let (lat, lon) = frame.unproject([x, z]);
        s.push_str(&format!(
            "<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"><ele>{:.1}</ele><time>2026-12-15T08:{:02}:{:02}Z</time><extensions><hr>140</hr></extensions></trkpt>\n",
            420.0 + x * 0.01,
            (i / 60) % 60,
            i % 60
        ));
    }
    s.push_str("</trkseg></trk></gpx>\n");
    s
}

fn spec(index: &std::path::Path) -> String {
    format!("{}#32N", index.display())
}

#[test]
fn a_gpx_across_three_blocks_is_matched_on_only_those_blocks() {
    let tmp = tempfile::tempdir().unwrap();
    let (index, zone) = made_up::write_grid(tmp.path(), "2026.12.15", 4000.0, 100);
    assert_eq!(zone.blocks.len(), 7, "the strip spans seven 8 km blocks");
    // From E 530 km to E 566 km: the blocks from 528, 536, … 560 km.
    let fetch = Counting::default();
    let keep = MemoryStore::default();
    let mut lines = Vec::new();
    let got = ready(import_gpx(
        &fetch,
        &[spec(&index)],
        &params(),
        Some(&keep),
        &gpx_along(4.0, 40.0, made_up::ROAD_Z + 4.0),
        &ImportOptions::default(),
        &mut |b| lines.push(b.line()),
    ))
    .unwrap();
    assert_eq!(
        got.blocks,
        vec![
            "32N/528/5216/8".to_string(),
            "32N/536/5216/8".into(),
            "32N/544/5216/8".into(),
            "32N/552/5216/8".into(),
            "32N/560/5216/8".into()
        ],
        "{}",
        got.summary()
    );
    assert_eq!(fetch.blocks_asked().len(), 5, "{:?}", fetch.blocks_asked());
    assert!(
        !fetch
            .blocks_asked()
            .iter()
            .any(|u| u.contains("/520_") || u.contains("/568_")),
        "the western and the eastern block are never fetched"
    );
    assert!(
        lines.last().unwrap().contains("map blocks 5 of 5"),
        "{lines:?}"
    );
    // The report: the length, the climb, all on the roads, nothing cut.
    let imp = &got.import;
    assert!(
        (imp.length_m() - 36_000.0).abs() < 100.0,
        "{}",
        imp.length_m()
    );
    assert!(imp.climb_m > 300.0, "{}", imp.climb_m);
    assert!((imp.matched.matched_pct - 100.0).abs() < 1e-6);
    assert!(imp.cut.is_none() && !imp.trimmed.any());
    assert!(imp.preview.len() > 1000);
    let s = got.summary();
    assert!(s.contains("5 of 7 map blocks fetched"), "{s}");
    assert_eq!(got.world_id, "grid/32n/liechtenstein-made-up-strip");
    // Stripped: what is kept has no times or heart rate.
    assert!(!imp.kept_gpx.contains("<time>") && !imp.kept_gpx.contains("hr>"));
    assert!(!imp.kept_gpx.contains("Made-up watch"));
    // The route text rides on the whole zone: its fingerprint and edges.
    let net = made_up::network(4000.0, 100);
    let (route, pkg) = ocw_world::GraphRoute::parse(&imp.route_text).unwrap();
    assert_eq!(pkg, Some((made_up::NAME.to_string(), net.fingerprint())));
    assert_eq!(got.fingerprint, net.fingerprint());
    let plan = route.resolve(&net).unwrap();
    assert!((plan.length_m() - imp.length_m()).abs() < 0.1);
    // A second import reads the blocks from the store.
    let again = Counting::default();
    ready(import_gpx(
        &again,
        &[spec(&index)],
        &params(),
        Some(&keep),
        &gpx_along(4.0, 40.0, made_up::ROAD_Z),
        &ImportOptions::default(),
        &mut |_| {},
    ))
    .unwrap();
    assert!(
        again.blocks_asked().is_empty(),
        "{:?}",
        again.blocks_asked()
    );
}

#[test]
fn a_gpx_leaving_the_world_is_cut_and_one_outside_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let (index, _) = made_up::write_grid(tmp.path(), "2026.12.15", 4000.0, 100);
    // From E 566 km east to E 596 km: the strip ends at E 576 km.
    let got = ready(import_gpx(
        &LocalFiles::default(),
        &[spec(&index)],
        &params(),
        None::<&MemoryStore>,
        &gpx_along(40.0, 70.0, made_up::ROAD_Z),
        &ImportOptions::default(),
        &mut |_| {},
    ))
    .unwrap();
    let cut = got.import.cut.clone().expect("cut");
    assert!((cut.leaves_at_m - 10_000.0).abs() < 100.0, "{cut:?}");
    assert!((cut.end_cut_m - 20_000.0).abs() < 100.0, "{cut:?}");
    assert_eq!(cut.leaves_near, "Madeupberg");
    let s = got.summary();
    assert!(
        s.contains(
            "leaves the built world after 9.9 km near Madeupberg; the last 20 km are not built yet"
        ),
        "{s}"
    );
    assert!((got.import.length_m() - 9_900.0).abs() < 150.0, "{s}");
    // Entirely outside (40 km east of the strip): refused, naming it.
    let e = ready(import_gpx(
        &LocalFiles::default(),
        &[spec(&index)],
        &params(),
        None::<&MemoryStore>,
        &gpx_along(90.0, 100.0, made_up::ROAD_Z),
        &ImportOptions::default(),
        &mut |_| {},
    ))
    .unwrap_err();
    assert!(
        e.contains("entirely outside every known world")
            && e.contains("the nearest is Liechtenstein made-up strip (32N), 40 km away"),
        "{e}"
    );
}

#[test]
fn a_route_is_matched_again_from_its_gpx_on_a_new_version() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, _) = made_up::write_grid(tmp.path(), "2026.12.15", 4000.0, 100);
    let got = ready(import_gpx(
        &LocalFiles::default(),
        &[spec(&a)],
        &params(),
        None::<&MemoryStore>,
        &gpx_along(4.0, 20.0, made_up::ROAD_Z),
        &ImportOptions::default(),
        &mut |_| {},
    ))
    .unwrap();
    let text = got.route_file_text("Ada_s_strip_ride.source.gpx", true);
    let kept = got.import.kept_gpx.clone();
    assert!(Gpx::parse(&kept).unwrap().points.len() > 700);
    // The same version: nothing to do.
    let same = ready(rematch_on_grid(
        &LocalFiles::default(),
        &spec(&a),
        &params(),
        None::<&MemoryStore>,
        &text,
        &kept,
    ))
    .unwrap();
    assert!(same.is_none());
    // A new version, its road rebuilt (other edges and ids): the old route
    // no longer fits; matched again from the kept GPX.
    let (b, _) = made_up::write_grid(tmp.path(), "2026.12.20", 3000.0, 7000);
    let new_net = made_up::network(3000.0, 7000);
    let (old, _) = ocw_world::GraphRoute::parse(&text).unwrap();
    assert!(old.resolve(&new_net).is_err());
    let (new_text, imp) = ready(rematch_on_grid(
        &LocalFiles::default(),
        &spec(&b),
        &params(),
        None::<&MemoryStore>,
        &text,
        &kept,
    ))
    .unwrap()
    .expect("matched again");
    let o = RouteOrigin::read(&new_text).unwrap();
    assert_eq!(o.version, "2026.12.20");
    assert_eq!(o.fingerprint, new_net.fingerprint());
    assert_eq!(o.gpx_file, "Ada_s_strip_ride.source.gpx");
    let (r, pkg) = ocw_world::GraphRoute::parse(&new_text).unwrap();
    assert_eq!(r.name, "Ada's strip ride");
    assert_eq!(pkg.unwrap().1, new_net.fingerprint());
    assert!((r.resolve(&new_net).unwrap().length_m() - 16_000.0).abs() < 100.0);
    assert_eq!(imp.version, "2026.12.20");
}
