//! The verdict of the runs over the UDP relay (spec 6.2.1 *Pass / fail*,
//! 11.4.2 Q5 and its ride rules; N12): the thresholds per network profile,
//! applied to what a real client measured on its screen – the desktop
//! app's `net.stats json`, the browser's `window.ocw.netStats().net`
//! (`ClientCore::net_json`). Bevy-free: it reads the JSON.
//!
//! | Profile | Checks |
//! |---|---|
//! | `lan`, `home-wifi` | no other rider steps more than 0.1 m in a frame beyond its own movement; no stop; no own correction > 0.25 m (`home-wifi`: one a minute); no snap; delay ≤ 150 ms |
//! | `reference`, `reordering`, `transatlantic`, `mobile-4g` | no step over 0.3 m; no stop; no own snap; the drawn speed within 10 % of the steps at p99; delay ≤ 250 ms (`mobile-4g`: 300 ms, the R2 bound, for its outage); own corrections > 0.25 m at most 3 a minute (`transatlantic`, `mobile-4g`), 1 a minute otherwise |
//! | `bad` (the limit of 6.3) | no own snap, no snap of the others, no stop ("no snap, no freeze") |
//! | `drop-5s` (the network gone for 5 s) | no own snap; the others stand without data and are drawn at their place after it |

use serde_json::Value;

/// One check's outcome.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct NetCheck {
    pub name: String,
    pub pass: bool,
    pub value: String,
}

/// The thresholds of a profile (`None`: not checked).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_jump_m: Option<f64>,
    pub no_stops: bool,
    pub large_corrections_per_min: Option<f64>,
    pub no_own_snap: bool,
    pub no_others_snap: bool,
    pub p99_speed_dev_pct: Option<f64>,
    pub max_delay_ms: Option<f64>,
}

/// The profiles the relay runs know.
pub const PROFILES: [&str; 8] = [
    "lan",
    "home-wifi",
    "reference",
    "reordering",
    "transatlantic",
    "mobile-4g",
    "bad",
    "drop-5s",
];

/// The thresholds of `profile` (None: an unknown profile).
pub fn limits(profile: &str) -> Option<Limits> {
    let everyday = Limits {
        max_jump_m: Some(0.3),
        no_stops: true,
        large_corrections_per_min: Some(1.0),
        no_own_snap: true,
        no_others_snap: false,
        p99_speed_dev_pct: Some(10.0),
        max_delay_ms: Some(250.0),
    };
    Some(match profile {
        "lan" => Limits {
            max_jump_m: Some(0.1),
            large_corrections_per_min: Some(0.0),
            p99_speed_dev_pct: None,
            max_delay_ms: Some(150.0),
            ..everyday
        },
        "home-wifi" => Limits {
            max_jump_m: Some(0.1),
            p99_speed_dev_pct: None,
            max_delay_ms: Some(150.0),
            ..everyday
        },
        "reference" | "reordering" => everyday,
        "transatlantic" => Limits {
            large_corrections_per_min: Some(3.0),
            ..everyday
        },
        "mobile-4g" => Limits {
            large_corrections_per_min: Some(3.0),
            max_delay_ms: Some(300.0),
            ..everyday
        },
        "bad" => Limits {
            max_jump_m: None,
            large_corrections_per_min: None,
            no_others_snap: true,
            p99_speed_dev_pct: None,
            max_delay_ms: None,
            ..everyday
        },
        // Without data for 5 s the others roll out to a stand and are drawn
        // at their place when it is over (R5): only the own ride is judged.
        "drop-5s" => Limits {
            max_jump_m: None,
            no_stops: false,
            large_corrections_per_min: None,
            p99_speed_dev_pct: None,
            max_delay_ms: None,
            ..everyday
        },
        _ => return None,
    })
}

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

/// The checks of client `who` (its `net_json`) under `profile`; an
/// unknown profile or a client without counted frames fails.
pub fn check(profile: &str, who: &str, net: &Value) -> Vec<NetCheck> {
    let mut out = Vec::new();
    let mut add = |name: String, pass: bool, value: String| {
        out.push(NetCheck { name, pass, value });
    };
    let Some(l) = limits(profile) else {
        add(format!("{who}: known profile"), false, profile.to_owned());
        return out;
    };
    let frames = num(net, "frames");
    let minutes = (num(net, "counted_s") / 60.0).max(1.0 / 60.0);
    add(
        format!("{who}: frames measured"),
        frames >= 100.0,
        format!("{frames:.0} frames in {:.0} s", num(net, "counted_s")),
    );
    if let Some(m) = l.max_jump_m {
        let j = num(net, "max_jump_m");
        add(
            format!("{who}: no other rider steps over {m} m in a frame"),
            j <= m,
            format!("max {j:.3} m, p99 {:.3} m", num(net, "p99_jump_m")),
        );
    }
    if l.no_stops {
        let s = num(net, "stop_frames");
        add(
            format!("{who}: no other rider stops"),
            s == 0.0,
            format!(
                "{s:.0} frames standing, longest {:.2} s",
                num(net, "longest_stop_s")
            ),
        );
    }
    if let Some(per_min) = l.large_corrections_per_min {
        let c = num(net, "large_corrections");
        add(
            format!("{who}: own corrections over 0.25 m at most {per_min} a minute"),
            c / minutes <= per_min + 1e-9,
            format!("{c:.0} (largest {:.3} m)", num(net, "max_correction_m")),
        );
    }
    if l.no_own_snap {
        let s = num(net, "own_snapped");
        add(
            format!("{who}: no own snap"),
            s == 0.0,
            format!("{s:.0} (retaken {:.0})", num(net, "retaken")),
        );
    }
    if l.no_others_snap {
        let s = num(net, "others_snapped");
        add(
            format!("{who}: no other rider snapped"),
            s == 0.0,
            format!("{s:.0}"),
        );
    }
    if let Some(p) = l.p99_speed_dev_pct {
        let d = num(net, "p99_speed_dev_pct");
        add(
            format!("{who}: drawn speed within {p} % at p99"),
            d <= p,
            format!("{d:.1} %"),
        );
    }
    if let Some(ms) = l.max_delay_ms {
        let d = num(net, "delay_max_ms");
        add(
            format!("{who}: playback delay at most {ms} ms"),
            d <= ms,
            format!("max {d:.0} ms"),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smooth() -> Value {
        serde_json::json!({
            "frames": 3000, "counted_s": 50.0, "max_jump_m": 0.02, "p99_jump_m": 0.01,
            "stop_frames": 0, "longest_stop_s": 0.0, "large_corrections": 0,
            "max_correction_m": 0.03, "own_snapped": 0, "retaken": 0, "others_snapped": 0,
            "p99_speed_dev_pct": 2.0, "delay_max_ms": 140.0,
        })
    }

    #[test]
    fn a_smooth_ride_passes_every_profile() {
        for p in PROFILES {
            let c = check(p, "browser", &smooth());
            assert!(c.iter().all(|c| c.pass), "{p}: {c:?}");
        }
        assert!(!check("moon", "browser", &smooth())[0].pass);
    }

    /// The table's numbers: a 0.2 m step fails a LAN and passes the
    /// reference; a snap fails even the bad profile; 200 ms of delay
    /// passes the reference only; two large corrections in 50 s pass the
    /// transatlantic profile but not the reference.
    #[test]
    fn the_thresholds_of_the_table() {
        let failed = |p: &str, v: Value| -> Vec<String> {
            check(p, "desktop", &v)
                .into_iter()
                .filter(|c| !c.pass)
                .map(|c| c.name)
                .collect()
        };
        let mut v = smooth();
        v["max_jump_m"] = 0.2.into();
        assert_eq!(failed("lan", v.clone()).len(), 1);
        assert!(failed("reference", v).is_empty());
        let mut v = smooth();
        v["own_snapped"] = 1.into();
        assert_eq!(failed("bad", v), vec!["desktop: no own snap"]);
        let mut v = smooth();
        v["delay_max_ms"] = 200.0.into();
        assert_eq!(failed("home-wifi", v.clone()).len(), 1);
        assert!(failed("reference", v).is_empty());
        let mut v = smooth();
        v["large_corrections"] = 2.into();
        assert!(failed("transatlantic", v.clone()).is_empty());
        assert_eq!(failed("reference", v).len(), 1);
        let mut v = smooth();
        v["frames"] = 10.into();
        assert_eq!(failed("bad", v), vec!["desktop: frames measured"]);
    }
}
