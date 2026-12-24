//! The rider of an account (spec 14 Phase 4, 4O W5b; 4N): one rider per
//! account – its name (unique on the backend, the name rules of
//! `ocw_core::name`), and the rider profile the apps keep (weight, height,
//! FTP, bike profile, the character and the kit's look), stored as the
//! apps' own document so that a newer app's keys survive an older one.
//! `GET /account/rider` reads it, `PUT /account/rider` writes it.

use serde::{Deserialize, Serialize};

/// The largest rider document the backend keeps (bytes of JSON).
pub const MAX_RIDER_BYTES: usize = 16 * 1024;

/// `GET` / `PUT /account/rider`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiderDoc {
    /// The rider name (checked and normalised by the backend; it becomes
    /// the account's display name, the name others see).
    pub name: String,
    /// The apps' rider profile (`ocw_client::riders::Rider` as JSON; its
    /// `name` is the one above).
    pub rider: serde_json::Value,
    /// When it was saved (Unix s; set by the backend).
    #[serde(default)]
    pub updated_at: i64,
    /// The revision (spec 9.2.1 P3): a counter the backend raises with
    /// every save, sent as the `ETag` of `GET /account/rider`. In a `PUT`
    /// the apps put here the revision their change is based on and send it
    /// as `If-Match` ([`etag`]); 0: none (an older app, or the account's
    /// first rider) – then last write wins as before.
    #[serde(default)]
    pub revision: u64,
}

/// The `ETag` / `If-Match` value of a revision: `"r7"`.
pub fn etag(revision: u64) -> String {
    format!("\"r{revision}\"")
}

/// The revision an `If-Match` names (`"r7"`, also weak `W/"r7"`); `*` and
/// anything else: `None` (no check).
pub fn parse_if_match(v: &str) -> Option<u64> {
    let v = v.trim();
    let v = v.strip_prefix("W/").unwrap_or(v);
    v.strip_prefix("\"r")?.strip_suffix('"')?.parse().ok()
}

/// The body of a `412 Precondition Failed` (`error = "stale"`): another
/// device saved in between; `rider` is the account's rider now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stale {
    pub error: String,
    #[serde(default)]
    pub error_description: String,
    pub rider: RiderDoc,
}

/// The parts of a rider a merge keeps or takes whole (spec 9.2.1 P3): the
/// keys of [`crate::profile::Rider`] grouped as the rider sees them – the
/// name; weight, height and FTP; the bike; the character; the kit's
/// design; the kit's colours. A key of none of them (a newer app's) is a
/// part of its own.
pub const PARTS: &[(&str, &[&str])] = &[
    ("name", &["name"]),
    ("body", &["weight_kg", "height_cm", "ftp_w"]),
    ("bike", &["bike", "frame_color"]),
    (
        "character",
        &[
            "body_build",
            "skin",
            "face",
            "hair",
            "hair_color",
            "glasses",
            "character_version",
            "body",
            "shape",
            "age",
            "hair_style",
            "greying",
            "moustache",
            "beard",
            "eyes",
            "face_shape",
            "hairline",
            "facial_hair_color",
            "lens",
            "glasses_frame",
            "skin_tone",
            "face_slider",
            "lip_color",
            "eyeliner",
            "fringe",
            "hair_tie",
        ],
    ),
    (
        "kit design",
        &[
            "kit",
            "kit_second",
            "kit_third",
            "race_number",
            "helmet_pattern",
            "helmet_finish",
            "shoe_finish",
            "kit_cut",
        ],
    ),
    (
        "kit colours",
        &[
            "jersey_color",
            "helmet_color",
            "shorts_color",
            "socks_color",
            "shoes_color",
            "gloves_color",
        ],
    ),
];

/// The part a key belongs to (its own name when none).
pub fn part_of(key: &str) -> &str {
    PARTS
        .iter()
        .find(|(_, keys)| keys.contains(&key))
        .map_or(key, |(p, _)| p)
}

/// What a three-way merge did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Merged {
    /// The merged rider (JSON object).
    pub rider: serde_json::Value,
    /// Parts only this device changed: kept.
    pub kept: Vec<String>,
    /// Parts only the other device changed: taken.
    pub taken: Vec<String>,
    /// Parts both changed differently: the account's wins, this one's is
    /// dropped.
    pub dropped: Vec<String>,
}

impl Merged {
    /// The one line the app says about a conflict (`None`: nothing of this
    /// device was dropped).
    pub fn note(&self) -> Option<String> {
        (!self.dropped.is_empty()).then(|| {
            format!(
                "Your {} change from another device kept; this one dropped",
                self.dropped.join(" and ")
            )
        })
    }
}

/// The values of `part` in `v` (absent and null keys left out).
fn part_values<'a>(
    v: &'a serde_json::Value,
    part: &str,
) -> std::collections::BTreeMap<&'a str, &'a serde_json::Value> {
    v.as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, val)| part_of(k) == part && !val.is_null())
                .map(|(k, val)| (k.as_str(), val))
                .collect()
        })
        .unwrap_or_default()
}

/// The parts of the keys of `values`, each once, in order.
fn parts_of(values: &[&serde_json::Value]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for v in values {
        if let Some(o) = v.as_object() {
            for k in o.keys() {
                let p = part_of(k).to_owned();
                if !parts.contains(&p) {
                    parts.push(p);
                }
            }
        }
    }
    // In the order of [`PARTS`], other keys after them by name.
    let rank = |p: &String| {
        PARTS
            .iter()
            .position(|(n, _)| n == p)
            .unwrap_or(PARTS.len())
    };
    parts.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    parts
}

/// Merges two devices' riders field by field (spec 9.2.1 P3): `base` is
/// the account's rider this device last read, `mine` this device's rider
/// now, `theirs` the account's rider now. Per [`PARTS`]: changed only here
/// – kept; only there – taken; on both, differently – the account's wins
/// (`dropped`). The name rules are the backend's to apply again.
pub fn merge(
    base: &serde_json::Value,
    mine: &serde_json::Value,
    theirs: &serde_json::Value,
) -> Merged {
    let mut out = Merged {
        rider: theirs.clone(),
        ..Merged::default()
    };
    if !out.rider.is_object() {
        out.rider = serde_json::Value::Object(Default::default());
    }
    for p in parts_of(&[base, mine, theirs]) {
        let (b, m, t) = (
            part_values(base, &p),
            part_values(mine, &p),
            part_values(theirs, &p),
        );
        if t != b {
            if m != b && m != t {
                out.dropped.push(p);
            } else {
                out.taken.push(p);
            }
            continue;
        }
        if m == b {
            continue;
        }
        // Only here: this device's values of the part.
        let o = out.rider.as_object_mut().expect("an object");
        o.retain(|k, _| part_of(k) != p);
        for (k, v) in m {
            o.insert(k.to_owned(), v.clone());
        }
        out.kept.push(p);
    }
    out
}

impl RiderDoc {
    /// Checks the document's size and object shape; the name is the
    /// backend's to check (`ocw_core::name::check`).
    pub fn check_shape(&self) -> Result<(), String> {
        if !self.rider.is_object() {
            return Err("the rider is not an object".into());
        }
        let len = serde_json::to_string(&self.rider).map_or(usize::MAX, |s| s.len());
        if len > MAX_RIDER_BYTES {
            return Err(format!(
                "the rider takes {len} bytes, at most {MAX_RIDER_BYTES}"
            ));
        }
        Ok(())
    }

    /// The document with `name` in both places (what the backend keeps).
    pub fn named(mut self, name: &str, now: i64) -> Self {
        self.name = name.to_owned();
        if let Some(o) = self.rider.as_object_mut() {
            o.insert("name".into(), serde_json::Value::String(name.to_owned()));
        }
        self.updated_at = now;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn etags() {
        assert_eq!(etag(7), "\"r7\"");
        assert_eq!(parse_if_match("\"r7\""), Some(7));
        assert_eq!(parse_if_match(" W/\"r12\" "), Some(12));
        for bad in ["*", "r7", "\"7\"", "\"rx\"", ""] {
            assert_eq!(parse_if_match(bad), None, "{bad}");
        }
    }

    #[test]
    fn disjoint_changes_are_both_kept() {
        let base = json!({"name": "Ada Rider", "weight_kg": 60.0, "hair_style": "bob", "jersey_color": "#112233"});
        // This device: the hair; the other: the jersey and the weight.
        let mine = json!({"name": "Ada Rider", "weight_kg": 60.0, "hair_style": "bun", "jersey_color": "#112233"});
        let theirs = json!({"name": "Ada Rider", "weight_kg": 61.0, "hair_style": "bob", "jersey_color": "#aa0000"});
        let m = merge(&base, &mine, &theirs);
        assert_eq!(m.rider["hair_style"], "bun");
        assert_eq!(m.rider["jersey_color"], "#aa0000");
        assert_eq!(m.rider["weight_kg"], 61.0);
        assert_eq!(m.kept, ["character"]);
        assert_eq!(m.taken, ["body", "kit colours"]);
        assert!(m.dropped.is_empty() && m.note().is_none());
    }

    #[test]
    fn the_same_part_changed_on_both_keeps_the_accounts() {
        let base = json!({"name": "Ada Rider", "hair_style": "bob", "hair_color": "#332211"});
        let mine = json!({"name": "Ada Rider", "hair_style": "bun", "hair_color": "#332211"});
        // The other device changed another key of the same part.
        let theirs = json!({"name": "Ada Rider", "hair_style": "bob", "hair_color": "#ddcc99"});
        let m = merge(&base, &mine, &theirs);
        assert_eq!(m.rider, theirs);
        assert_eq!(m.dropped, ["character"]);
        assert_eq!(
            m.note().as_deref(),
            Some("Your character change from another device kept; this one dropped")
        );
        // The same change on both: no conflict.
        let m = merge(&base, &mine, &mine);
        assert_eq!(m.rider, mine);
        assert!(m.dropped.is_empty() && m.kept.is_empty());
    }

    #[test]
    fn keys_added_removed_and_unknown() {
        // This device removed the beard (the key gone) and added a race
        // number; the other device's newer app wrote a key of its own.
        let base = json!({"name": "Bea Climber", "beard": "full", "kit": "plain"});
        let mine = json!({"name": "Bea Climber", "kit": "plain", "race_number": 7});
        let theirs =
            json!({"name": "Bea Climber", "beard": "full", "kit": "plain", "future_key": [1, 2]});
        let m = merge(&base, &mine, &theirs);
        assert!(m.rider.get("beard").is_none(), "{}", m.rider);
        assert_eq!(m.rider["race_number"], 7);
        assert_eq!(m.rider["future_key"], json!([1, 2]));
        assert_eq!(m.taken, ["future_key"]);
        // The name is a part of its own: renamed here, kept.
        let mine = json!({"name": "Bea Summit", "beard": "full", "kit": "plain"});
        let m = merge(&base, &mine, &theirs);
        assert_eq!(m.rider["name"], "Bea Summit");
        assert_eq!(m.kept, ["name"]);
    }

    #[test]
    fn shape_and_name() {
        let d = RiderDoc {
            name: "x".into(),
            rider: serde_json::json!({"name": "old", "weight_kg": 70.0}),
            updated_at: 0,
            revision: 0,
        };
        assert!(d.check_shape().is_ok());
        let d = d.named("Ida Uphill", 9);
        assert_eq!(d.rider["name"], "Ida Uphill");
        assert_eq!((d.name.as_str(), d.updated_at), ("Ida Uphill", 9));
        let big = RiderDoc {
            name: "x".into(),
            rider: serde_json::json!({"pad": "a".repeat(MAX_RIDER_BYTES)}),
            updated_at: 0,
            revision: 0,
        };
        assert!(big.check_shape().is_err());
        let not = RiderDoc {
            name: "x".into(),
            rider: serde_json::json!([1]),
            updated_at: 0,
            revision: 0,
        };
        assert!(not.check_shape().is_err());
    }
}
