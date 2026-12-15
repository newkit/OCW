//! The ride as a GPX 1.1 file, saved next to its FIT file (spec 3.2.4a
//! *Every saved ride also gets a GPX file*): one `<trk>` with one
//! `<trkseg>`; per recorded sample `lat`, `lon`, `<ele>`, `<time>` (UTC),
//! the power as `<power>` and heart rate and cadence in the Garmin
//! TrackPointExtension v2 (`gpxtpx:hr`, `gpxtpx:cad`), as Strava and
//! Garmin read them. The samples are the FIT recorder's records, the
//! positions the same lat / lon the FIT holds (the virtual GPS track).
//! Pure and wasm-safe: both apps share it.

use ocw_fit::Activity;

/// The setting that switches the GPX files off (on by default).
pub const SETTING: &str = "recording.gpx";

/// The GPX file of a FIT file: the same name with `.gpx` (`ride.fit` →
/// `ride.gpx`; `ride.fit.part` is never paired).
pub fn gpx_name(fit_name: &str) -> String {
    match fit_name.strip_suffix(".fit") {
        Some(stem) => format!("{stem}.gpx"),
        None => format!("{fit_name}.gpx"),
    }
}

/// Whether the settings ask for the GPX files (on unless `recording.gpx`
/// is off).
pub fn enabled(s: &crate::settings::Settings) -> bool {
    !matches!(s.get(SETTING), Ok(crate::settings::Value::Bool(false)))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `2026-11-18T10:05:03Z`.
fn iso(unix_s: i64) -> String {
    let (y, mo, d, h, mi, s) = ocw_core::timestamp::civil(unix_s);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// The ride's GPX 1.1 document named `name`; `None` when no record has a
/// position (nothing to draw). Records without a position are left out.
pub fn gpx_text(name: &str, a: &Activity) -> Option<String> {
    let mut points = String::new();
    let mut n = 0usize;
    for r in &a.records {
        let Some((lat, lon)) = r.position else {
            continue;
        };
        n += 1;
        let time = iso(a.start_unix_s + r.elapsed_s.round() as i64);
        points.push_str(&format!(
            "      <trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\">\n"
        ));
        if let Some(e) = r.altitude_m {
            points.push_str(&format!("        <ele>{e:.1}</ele>\n"));
        }
        points.push_str(&format!("        <time>{time}</time>\n"));
        if let Some(p) = r.power_w {
            points.push_str(&format!("        <power>{}</power>\n", p.round() as i64));
        }
        if r.heart_rate_bpm.is_some() || r.cadence_rpm.is_some() {
            points.push_str("        <extensions>\n          <gpxtpx:TrackPointExtension>\n");
            if let Some(h) = r.heart_rate_bpm {
                points.push_str(&format!(
                    "            <gpxtpx:hr>{}</gpxtpx:hr>\n",
                    h.round() as i64
                ));
            }
            if let Some(c) = r.cadence_rpm {
                points.push_str(&format!(
                    "            <gpxtpx:cad>{}</gpxtpx:cad>\n",
                    c.round() as i64
                ));
            }
            points.push_str("          </gpxtpx:TrackPointExtension>\n        </extensions>\n");
        }
        points.push_str("      </trkpt>\n");
    }
    if n == 0 {
        return None;
    }
    let name = escape(name);
    Some(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<gpx version=\"1.1\" creator=\"Open Cycling World\" xmlns=\"http://www.topografix.com/GPX/1/1\" \
xmlns:gpxtpx=\"http://www.garmin.com/xmlschemas/TrackPointExtension/v2\">\n\
  <metadata>\n    <name>{name}</name>\n    <time>{}</time>\n  </metadata>\n\
  <trk>\n    <name>{name}</name>\n    <type>cycling</type>\n    <trkseg>\n{points}    </trkseg>\n  </trk>\n</gpx>\n",
        iso(a.start_unix_s)
    ))
}

/// The GPX of the FIT file `fit` (bytes); `None` if it does not decode or
/// has no positions (the browser's history export).
pub fn gpx_from_fit(name: &str, fit: &[u8]) -> Option<String> {
    gpx_text(name, &ocw_fit::decode(fit).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_fit::Record;
    use ocw_world::gpx::Gpx;

    fn activity() -> Activity {
        let records = (0..5)
            .map(|i| Record {
                elapsed_s: f64::from(i),
                distance_m: f64::from(i) * 8.0,
                speed_mps: 8.0,
                power_w: Some(200.0 + f64::from(i)),
                cadence_rpm: (i != 2).then_some(90.0),
                heart_rate_bpm: Some(140.0),
                altitude_m: Some(100.0 + f64::from(i)),
                position: Some((28.4 + f64::from(i) * 1e-4, -16.5 + f64::from(i) * 1e-4)),
            })
            .collect();
        Activity {
            start_unix_s: 1_800_000_000,
            records,
            product_name: "Open Cycling World".into(),
            software_version: 1,
            laps: vec![],
            markers: vec![],
            devices: vec![],
        }
    }

    #[test]
    fn the_gpx_parses_and_matches_the_fit_points_and_times() {
        let a = activity();
        let text = gpx_text("Ride on Loop & more", &a).unwrap();
        let g = Gpx::parse(&text).unwrap();
        assert_eq!(g.points.len(), 5);
        assert_eq!(g.name.as_deref(), Some("Ride on Loop & more"));
        for (p, r) in g.points.iter().zip(&a.records) {
            let (lat, lon) = r.position.unwrap();
            assert!((p.lat - lat).abs() < 1e-6 && (p.lon - lon).abs() < 1e-6);
            assert!((p.ele.unwrap() - r.altitude_m.unwrap()).abs() < 0.06);
        }
        // Times: start + elapsed, UTC.
        let (y, mo, d, h, mi, s) = ocw_core::timestamp::civil(a.start_unix_s + 3);
        assert!(text.contains(&format!(
            "<time>{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z</time>"
        )));
        assert!(text.contains("creator=\"Open Cycling World\""));
        assert!(text.contains("<power>203</power>"));
        assert!(text.contains("<gpxtpx:hr>140</gpxtpx:hr>"));
        assert_eq!(text.matches("<gpxtpx:cad>").count(), 4, "no cadence at 2");
        assert_eq!(text.matches("<trkseg>").count(), 1);
        // A sample for the test archive (`OCW_GPX_SAMPLE=path`).
        if let Ok(path) = std::env::var("OCW_GPX_SAMPLE") {
            std::fs::write(path, &text).unwrap();
        }
    }

    #[test]
    fn the_gpx_of_a_decoded_fit_has_the_same_points() {
        let a = activity();
        let g = gpx_from_fit("x", &ocw_fit::encode(&a)).unwrap();
        assert_eq!(Gpx::parse(&g).unwrap().points.len(), 5);
    }

    #[test]
    fn no_positions_no_gpx_and_names_pair_up() {
        let mut a = activity();
        a.records.iter_mut().for_each(|r| r.position = None);
        assert!(gpx_text("x", &a).is_none());
        assert_eq!(gpx_name("2026-11-18_10-05.fit"), "2026-11-18_10-05.gpx");
    }
}
