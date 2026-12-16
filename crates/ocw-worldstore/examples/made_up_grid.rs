//! Writes the made-up Liechtenstein strip as a grid world and two made-up
//! GPX files beside it, for picture runs of Host a ride → *Import GPX …*
//! (spec 2.7 *GPX routes for hosted rides*):
//!
//! ```text
//! cargo run -p ocw-worldstore --example made_up_grid -- DIR
//! ```
//!
//! prints the grid spec (`DIR/2026.12.15/grid.json#32N`); `DIR/ada-bow.gpx`
//! rides the road from 38 km with an off-road bow 150 m beside it (38.4 –
//! 40.6 km) and
//! leaves the world at its end (cut); `DIR/bea-short.gpx` stays on the road.

use std::path::PathBuf;

use ocw_worldstore::stream::made_up;

/// A GPX along the strip's road from `a_km` to `b_km`, `away(x)` metres
/// beside it, with the times and heart rate a watch writes.
fn gpx(name: &str, a_km: f64, b_km: f64, away: impl Fn(f64) -> f64) -> String {
    let frame = made_up::frame();
    let mut s = format!(
        "<?xml version=\"1.0\"?>\n<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><name>{name}</name><trkseg>\n"
    );
    let mut x = a_km * 1000.0;
    let mut i = 0;
    while x <= b_km * 1000.0 {
        let (lat, lon) = frame.unproject([x, made_up::ROAD_Z + away(x)]);
        s.push_str(&format!(
            "<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"><ele>{:.1}</ele><time>2026-12-16T08:{:02}:{:02}Z</time><extensions><hr>131</hr></extensions></trkpt>\n",
            420.0 + x * 0.01,
            (i / 60) % 60,
            i % 60
        ));
        x += 20.0;
        i += 1;
    }
    s.push_str("</trkseg></trk></gpx>\n");
    s
}

/// 150 m beside the road between `from` and `to` (m), ramps of 100 m.
fn bow(from: f64, to: f64) -> impl Fn(f64) -> f64 {
    move |x| {
        if x < from || x > to {
            2.0
        } else {
            (2.0 + (x - from).min(to - x) * 1.48).min(150.0)
        }
    }
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("usage: made_up_grid DIR"));
    let (index, _) = made_up::write_grid(&dir, "2026.12.15", 4000.0, 100);
    std::fs::write(
        dir.join("ada-bow.gpx"),
        gpx("Ada's morning bow", 38.0, 56.0, bow(38_400.0, 40_600.0)),
    )
    .expect("ada-bow.gpx");
    std::fs::write(
        dir.join("bea-short.gpx"),
        gpx("Bea's short spin", 10.0, 16.0, bow(12_000.0, 13_500.0)),
    )
    .expect("bea-short.gpx");
    println!("{}#32N", index.display());
}
