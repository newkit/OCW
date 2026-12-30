//! Rider profiles (spec 3.2.1, Settings → Account → Rider profiles, where
//! the riding one is chosen): name, weight, optional height and FTP, and
//! the bike and look (spec 2.5, the workshop). Stored in `riders.toml` next to
//! `settings.toml`:
//!
//! ```toml
//! active = "Alex"
//!
//! [[rider]]
//! name = "Alex"
//! weight_kg = 78.0
//! height_cm = 182.0
//! ftp_w = 250
//! bike = "road-aero"
//! frame_color = "#1E88E5"
//! jersey_color = "#FF1472"
//! helmet_color = "#F2F2EE"
//! kit = "band"
//! body_build = "slim"
//! skin = 6
//! face = 1
//! hair = 3
//! hair_color = "#6B4426"
//! glasses = 2
//! kit_second = "#FDD835"
//! kit_third = "#1E1E22"
//! race_number = 42
//! helmet_pattern = true
//! shorts_color = "#3949AB"
//! helmet_finish = "matte"
//! ```
//!
//! The bike and look keys are optional (files from before Phase 4 have
//! none: the default road bike and colours). The active rider's weight is
//! the rider mass of the physics (sent to the server in the hello, §6.1)
//! and, with the bike, the trainer's SIM mass; `bike` names one of the
//! curated physics profiles (`ocw_core::ProfileId`), which also picks the
//! bike model; the colours and kit are cosmetic only. The character keys
//! (`body_build`, `skin`, `face`, `hair`, `hair_color`, `glasses`; with
//! `height_cm` the body height, spec §14 Phase 4, 4C) are free looks and
//! never physics. The kit design keys (`kit_second`, `kit_third`,
//! `race_number`, `helmet_pattern`, `shorts_color`, `socks_color`,
//! `shoes_color`, `gloves_color`, `helmet_finish`, `shoe_finish`; spec §14
//! Phase 8 T6, the jersey designer) are free looks too; unset: the plain
//! kit. Bevy-free.

use std::path::Path;

use ocw_core::{KitPattern, ProfileId, Rgb, RiderLook};
use serde::{Deserialize, Serialize};

pub use ocw_account_api::profile::{
    FTP_RANGE_W, HEIGHT_RANGE_CM, MAX_NAME_CHARS, Rider, check_name, check_weight,
};

/// Changes to a rider (`riders.edit`); `None` leaves a field as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RiderEdit {
    pub name: Option<String>,
    pub weight_kg: Option<f64>,
    /// `Some(None)` clears the height.
    pub height_cm: Option<Option<f64>>,
    pub ftp_w: Option<Option<u32>>,
    pub bike: Option<ProfileId>,
    pub frame: Option<Rgb>,
    pub jersey: Option<Rgb>,
    pub helmet: Option<Rgb>,
    pub pattern: Option<KitPattern>,
}

/// The rider profiles and which one is active.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Riders {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    #[serde(default, rename = "rider")]
    pub riders: Vec<Rider>,
}

impl Riders {
    /// Reads the profiles; returns them and warnings for entries that had to
    /// be repaired (weight clamped, nameless or duplicate riders dropped).
    pub fn parse(text: &str) -> Result<(Self, Vec<String>), String> {
        let mut r: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        let warnings = r.repair();
        Ok((r, warnings))
    }

    /// Reads the file; a missing file means no profiles (the default rider).
    pub fn load(path: &Path) -> Result<(Self, Vec<String>), String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Self::default(), Vec::new())),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("riders serialize")
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, self.to_toml()).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn repair(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut kept: Vec<Rider> = Vec::new();
        for mut r in std::mem::take(&mut self.riders) {
            if let Err(e) = check_name(&r.name) {
                warnings.push(format!("rider {:?} dropped: {e}", r.name));
                continue;
            }
            if kept.iter().any(|k| k.name.eq_ignore_ascii_case(&r.name)) {
                warnings.push(format!(
                    "rider {:?} dropped: the name is used twice",
                    r.name
                ));
                continue;
            }
            if check_weight(r.weight_kg).is_err() {
                let w = ocw_core::clamp_rider_weight(r.weight_kg);
                warnings.push(format!(
                    "rider {:?}: weight {} kg out of range, using {w} kg",
                    r.name, r.weight_kg
                ));
                r.weight_kg = w;
            }
            if r.height_cm
                .is_some_and(|h| !(HEIGHT_RANGE_CM.0..=HEIGHT_RANGE_CM.1).contains(&h))
            {
                warnings.push(format!("rider {:?}: height ignored (out of range)", r.name));
                r.height_cm = None;
            }
            if r.ftp_w
                .is_some_and(|f| !(FTP_RANGE_W.0..=FTP_RANGE_W.1).contains(&f))
            {
                warnings.push(format!("rider {:?}: FTP ignored (out of range)", r.name));
                r.ftp_w = None;
            }
            warnings.extend(r.repair_look());
            kept.push(r);
        }
        self.riders = kept;
        if let Some(a) = &self.active
            && self.find(a).is_none()
        {
            warnings.push(format!("active rider {a:?} not found, using the first"));
            self.active = None;
        }
        warnings
    }

    /// Index of the rider named `name` (case does not matter).
    pub fn find(&self, name: &str) -> Option<usize> {
        self.riders
            .iter()
            .position(|r| r.name.eq_ignore_ascii_case(name))
    }

    /// The active rider: the selected one, else the first, else the
    /// default rider (75 kg).
    pub fn active(&self) -> Rider {
        self.active
            .as_deref()
            .and_then(|a| self.find(a))
            .or(if self.riders.is_empty() {
                None
            } else {
                Some(0)
            })
            .map(|i| self.riders[i].clone())
            .unwrap_or_default()
    }

    /// Whether `name` is the active rider.
    pub fn is_active(&self, name: &str) -> bool {
        !self.riders.is_empty() && self.active().name.eq_ignore_ascii_case(name)
    }

    /// Adds a rider; the first one added becomes the active one. A new
    /// name follows the rules of `ocw_core::name` (spec §14 Phase 4, 4N
    /// N1: 2–20 characters of any script, no invisible characters, not
    /// reserved), normalized.
    pub fn add(&mut self, rider: Rider) -> Result<(), String> {
        let mut rider = rider;
        rider.name = ocw_core::name::check(&rider.name).map_err(|e| e.to_string())?;
        rider.validate()?;
        // A new rider starts with the shape weight and height propose
        // (4N Q23), unless it brings one.
        if rider.shape.is_none() && rider.body_build.is_none() {
            rider.shape = Some(rider.weight_shape().id().into());
        }
        if self.find(&rider.name).is_some() {
            return Err(format!("there is already a rider {:?}", rider.name));
        }
        if self.riders.is_empty() {
            self.active = Some(rider.name.clone());
        }
        self.riders.push(rider);
        Ok(())
    }

    /// Changes a rider; returns the changed profile.
    pub fn edit(&mut self, name: &str, edit: RiderEdit) -> Result<Rider, String> {
        let i = self.find(name).ok_or_else(|| no_rider(name))?;
        let mut r = self.riders[i].clone();
        if let Some(n) = &edit.name {
            // A new name follows the 4N rules (old names still load).
            let n = ocw_core::name::check(n).map_err(|e| e.to_string())?;
            if self.find(&n).is_some_and(|j| j != i) {
                return Err(format!("there is already a rider {n:?}"));
            }
            r.name = n;
        }
        if let Some(w) = edit.weight_kg {
            r.weight_kg = w;
        }
        if let Some(h) = edit.height_cm {
            r.height_cm = h;
        }
        if let Some(f) = edit.ftp_w {
            r.ftp_w = f;
        }
        if let Some(b) = edit.bike {
            r.set_bike(b);
        }
        if edit.frame.is_some()
            || edit.jersey.is_some()
            || edit.helmet.is_some()
            || edit.pattern.is_some()
        {
            let l = r.look();
            r.set_look(RiderLook {
                frame: edit.frame.unwrap_or(l.frame),
                jersey: edit.jersey.unwrap_or(l.jersey),
                helmet: edit.helmet.unwrap_or(l.helmet),
                pattern: edit.pattern.unwrap_or(l.pattern),
                ..l
            });
        }
        r.validate()?;
        if self.is_active(name) {
            self.active = Some(r.name.clone());
        }
        self.riders[i] = r.clone();
        Ok(r)
    }

    /// Deletes a rider. Deleting the active rider makes the first one
    /// active.
    pub fn remove(&mut self, name: &str) -> Result<Rider, String> {
        let i = self.find(name).ok_or_else(|| no_rider(name))?;
        let was_active = self.is_active(name);
        let r = self.riders.remove(i);
        if was_active {
            self.active = self.riders.first().map(|r| r.name.clone());
        }
        Ok(r)
    }

    /// Makes `name` the active rider.
    pub fn select(&mut self, name: &str) -> Result<Rider, String> {
        let i = self.find(name).ok_or_else(|| no_rider(name))?;
        self.active = Some(self.riders[i].name.clone());
        Ok(self.riders[i].clone())
    }

    /// A name for a new rider that is not taken: a made-up name from the
    /// dice (spec §14 Phase 4, 4N N1: "Swift Climber"; "Rider N" is the
    /// servers' reserved fallback).
    pub fn new_name(&self) -> String {
        (self.riders.len() as u64..)
            .map(ocw_core::name::dice)
            .find(|n| self.find(n).is_none())
            .expect("a free name")
    }

    /// The dice's proposal for renaming rider `i` (4N N1): free, and not
    /// the name *Add a rider* proposes.
    pub fn dice_name(&self, i: usize) -> String {
        let add = self.new_name();
        (1000 + 7 * i as u64..)
            .map(ocw_core::name::dice)
            .find(|n| self.find(n).is_none() && *n != add)
            .expect("a free name")
    }
}

fn no_rider(name: &str) -> String {
    format!("no rider {name:?} (riders.list shows them)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_core::{Character, Finish, KitDesign, MAX_RIDER_WEIGHT_KG, RiderProfile};

    fn rider(name: &str, kg: f64) -> Rider {
        Rider {
            name: name.into(),
            weight_kg: kg,
            ..Rider::default()
        }
    }

    #[test]
    fn no_profiles_means_the_default_rider() {
        let r = Riders::default();
        assert_eq!(r.active(), Rider::default());
        // A new rider rides the folding bike (the user, 2026-12-01).
        assert_eq!(r.active().bike(), ProfileId::Folding);
        assert_eq!(
            r.active().physics(),
            RiderProfile::curated(ProfileId::Folding, RiderProfile::default().rider_mass_kg)
        );
        assert!(!r.is_active("Rider"));
    }

    /// The folding bike is a new rider's (the user, 2026-12-01: "make the
    /// default bike for a new rider the foldable bike"); a rider saved
    /// before without a bike key keeps the road bike.
    #[test]
    fn new_riders_get_the_folding_bike_existing_ones_keep_theirs() {
        let mut r = Riders::default();
        r.add(rider("Ada Rider", 64.0)).unwrap();
        assert_eq!(r.active().bike(), ProfileId::Folding);
        let text = r.to_toml();
        assert!(text.contains("bike = \"folding\""), "{text}");
        let (old, warnings) = Riders::parse(
            "active = \"Bea Climber\"\n[[rider]]\nname = \"Bea Climber\"\nweight_kg = 58.0\n",
        )
        .unwrap();
        assert!(warnings.is_empty());
        assert_eq!(old.active().bike(), ProfileId::Road, "kept");
        let (gravel, _) = Riders::parse(
            "active = \"Cleo Sprinter\"\n[[rider]]\nname = \"Cleo Sprinter\"\nweight_kg = 70.0\nbike = \"gravel\"\n",
        )
        .unwrap();
        assert_eq!(gravel.active().bike(), ProfileId::Gravel);
    }

    #[test]
    fn add_select_edit_remove() {
        let mut r = Riders::default();
        r.add(rider("Alex", 78.0)).unwrap();
        // The first rider becomes active.
        assert_eq!(r.active().name, "Alex");
        r.add(rider("Anna", 61.5)).unwrap();
        assert!(r.add(rider("anna", 60.0)).unwrap_err().contains("already"));
        assert!(r.add(rider("Heavy", 250.0)).unwrap_err().contains("weight"));
        assert!(r.add(rider("", 70.0)).is_err());
        assert!(r.add(rider("Say \"hi\"", 70.0)).is_err());
        assert_eq!(r.select("ANNA").unwrap().name, "Anna");
        assert_eq!(r.active().physics().rider_mass_kg, 61.5);
        // A new rider's folding bike (2026-12-01).
        assert_eq!(
            r.active().physics().total_mass_kg(),
            RiderProfile::curated(ProfileId::Folding, 61.5).total_mass_kg()
        );
        // Renaming the active rider keeps it active.
        let e = r
            .edit(
                "anna",
                RiderEdit {
                    name: Some("Anna B".into()),
                    weight_kg: Some(62.0),
                    ftp_w: Some(Some(230)),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(e.summary(), "62 kg, FTP 230 W");
        assert_eq!(r.active().name, "Anna B");
        let bad = RiderEdit {
            weight_kg: Some(10.0),
            ..Default::default()
        };
        assert!(r.edit("Anna B", bad).is_err());
        assert_eq!(r.active().weight_kg, 62.0);
        let clash = RiderEdit {
            name: Some("alex".into()),
            ..Default::default()
        };
        assert!(r.edit("Anna B", clash).is_err());
        assert!(r.edit("Nobody", RiderEdit::default()).is_err());
        // Removing the active rider activates the first.
        r.remove("Anna B").unwrap();
        assert_eq!(r.active().name, "Alex");
        r.remove("Alex").unwrap();
        assert_eq!(r.active(), Rider::default());
        assert!(r.remove("Alex").is_err());
    }

    #[test]
    fn toml_round_trip() {
        let mut r = Riders::default();
        r.add(Rider {
            name: "Alex".into(),
            weight_kg: 78.0,
            height_cm: Some(182.0),
            ftp_w: Some(250),
            ..Rider::default()
        })
        .unwrap();
        r.add(rider("Guest", 70.0)).unwrap();
        let text = r.to_toml();
        assert!(text.contains("active = \"Alex\""), "{text}");
        assert!(
            text.contains("[[rider]]") && text.contains("ftp_w = 250"),
            "{text}"
        );
        // No height / FTP keys for the guest.
        assert_eq!(text.matches("height_cm").count(), 1);
        let (again, warnings) = Riders::parse(&text).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(again, r);
        // New riders are written with their folding bike.
        assert_eq!(text.matches("bike = \"folding\"").count(), 2, "{text}");
    }

    /// Bike and look (spec §2.5): persisted per rider, read back, and only
    /// the bike reaches the physics.
    #[test]
    fn bike_and_look_round_trip_and_only_the_bike_is_physics() {
        let mut r = Riders::default();
        r.add(rider("Alex", 78.0)).unwrap();
        let plain = r.active().physics();
        let e = r
            .edit(
                "Alex",
                RiderEdit {
                    frame: Some(Rgb(0x1E88E5)),
                    jersey: Some(Rgb(0x43A047)),
                    pattern: Some(KitPattern::Band),
                    ..Default::default()
                },
            )
            .unwrap();
        // Cosmetic choices never change the physics profile.
        assert_eq!(e.physics(), plain);
        assert_eq!(e.look().frame, Rgb(0x1E88E5));
        assert_eq!(e.look().helmet, RiderLook::default().helmet);
        let e = r
            .edit(
                "Alex",
                RiderEdit {
                    bike: Some(ProfileId::Mountain),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            e.physics(),
            RiderProfile::curated(ProfileId::Mountain, 78.0)
        );
        assert_eq!(e.look().frame, Rgb(0x1E88E5), "the look stays");
        assert_eq!(
            e.bike_summary(),
            "Mountain bike, frame #1E88E5, jersey #43A047 (band)"
        );
        let text = r.to_toml();
        assert!(text.contains("bike = \"mtb\""), "{text}");
        assert!(text.contains("frame_color = \"#1E88E5\""), "{text}");
        assert!(text.contains("kit = \"band\""), "{text}");
        let (again, warnings) = Riders::parse(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(again, r);
    }

    /// The jersey designer's look is saved in the rider profile (spec
    /// §14 Phase 8 T6): every field round-trips through riders.toml, the
    /// plain kit writes no keys, bad values are dropped with a warning.
    #[test]
    fn the_kit_design_round_trips_in_the_profile() {
        let mut r = Riders::default();
        r.add(rider("Alex", 78.0)).unwrap();
        let plain = r.to_toml();
        assert!(!plain.contains("race_number") && !plain.contains("kit_second"));
        let look = RiderLook {
            pattern: KitPattern::Gradient,
            design: KitDesign {
                second: Some(Rgb(0xFDD835)),
                third: Some(Rgb(0x1E1E22)),
                number: 42,
                helmet_pattern: true,
                shorts: Some(Rgb(0x3949AB)),
                socks: Some(Rgb(0xF2F2EE)),
                shoes: Some(Rgb(0x1E1E22)),
                gloves: Some(Rgb(0xE53935)),
                helmet_finish: Finish::Matte,
                shoe_finish: Finish::Matte,
                cut: ocw_core::KitCut::Women,
            },
            ..r.active().look()
        };
        r.riders[0].set_look(look);
        let text = r.to_toml();
        assert!(text.contains("race_number = 42"), "{text}");
        assert!(text.contains("helmet_finish = \"matte\""), "{text}");
        assert!(text.contains("kit = \"gradient\""), "{text}");
        assert!(text.contains("kit_cut = \"women\""), "{text}");
        let (again, warnings) = Riders::parse(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(again.active().look(), look);
        // Back to the plain kit: the keys go.
        let mut plain_again = again.clone();
        plain_again.riders[0].set_look(RiderLook {
            design: KitDesign::default(),
            ..look
        });
        assert!(!plain_again.to_toml().contains("race_number"));
        let bad = "[[rider]]\nname = \"B\"\nweight_kg = 70.0\nrace_number = 5000\n\
                   kit_second = \"teal\"\nhelmet_finish = \"satin\"\n";
        let (b, warnings) = Riders::parse(bad).unwrap();
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert_eq!(b.active().design(), KitDesign::default());
    }

    /// The feminine bodies and the kit's cut (4S F2) round-trip through
    /// `riders.toml`; an old saved body B stays body B with the automatic
    /// cut; an unknown cut is warned about and is auto.
    #[test]
    fn feminine_bodies_and_the_cut_round_trip() {
        use ocw_core::{BaseBody, KitCut};
        for base in BaseBody::ALL {
            for cut in KitCut::ALL {
                let mut r = Riders::default();
                r.add(rider("Bea Climber", 61.0)).unwrap();
                let mut look = r.active().look();
                look.character.base = base;
                look.design.cut = cut;
                r.riders[0].set_look(look);
                r.riders[0].set_character(look.character);
                let text = r.to_toml();
                assert_eq!(text.contains("kit_cut"), cut != KitCut::Auto, "{text}");
                let (again, warnings) = Riders::parse(&text).unwrap();
                assert!(warnings.is_empty(), "{warnings:?}");
                assert_eq!(again.active().look(), look, "{base:?} {cut:?}");
            }
        }
        let old = "[[rider]]\nname = \"Cleo Sprinter\"\nweight_kg = 58.0\n\
                   character_version = 2\nbody = \"b\"\n";
        let (o, warnings) = Riders::parse(old).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(o.active().look().character.base, BaseBody::B);
        assert_eq!(o.active().design().cut, KitCut::Auto);
        assert!(o.active().design().cut.women_on(BaseBody::B));
        let bad = "[[rider]]\nname = \"Dana Descender\"\nweight_kg = 66.0\nkit_cut = \"baggy\"\n";
        let (b, warnings) = Riders::parse(bad).unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(b.active().design().cut, KitCut::Auto);
    }

    /// The skin tone (spec §14 Phase 4, 4N, v4.51): a file with only the
    /// 12-step `skin` index (versions 1 and 2) loads as the nearest of the
    /// 16 tones; saving writes `skin_tone` and the 12-step index for older
    /// apps; an unknown tone is dropped with a warning.
    #[test]
    fn skin_tones_migrate_from_the_twelve_step_palette() {
        use ocw_core::character::{SKIN_TONES, skin_from_legacy, skin_to_legacy};
        for old in 0..12u8 {
            let text = format!(
                "[[rider]]\nname = \"Ada Rider\"\nweight_kg = 70.0\ncharacter_version = 2\nskin = {old}\n"
            );
            let (r, warnings) = Riders::parse(&text).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(r.riders[0].character().skin, skin_from_legacy(old), "{old}");
        }
        for tone in 0..SKIN_TONES.len() as u8 {
            let mut rider = Rider {
                name: "Ada Rider".into(),
                ..Rider::default()
            };
            let c = Character {
                skin: tone,
                ..Character::default()
            };
            rider.set_character(c);
            assert_eq!(rider.skin_tone, Some(tone));
            assert_eq!(rider.skin, Some(skin_to_legacy(tone)));
            let riders = Riders {
                riders: vec![rider],
                ..Riders::default()
            };
            let (again, warnings) = Riders::parse(&riders.to_toml()).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(again.riders[0].character().skin, tone);
        }
        let bad = "[[rider]]\nname = \"Ada Rider\"\nweight_kg = 70.0\nskin_tone = 40\n";
        let (r, warnings) = Riders::parse(bad).unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(r.riders[0].character().skin, Character::default().skin);
    }

    /// Files from before Phase 4 parse unchanged; invalid bike and look
    /// values are dropped with a warning, valid ones normalised.
    #[test]
    fn bike_values_are_checked_on_loading() {
        let old = "active = \"Alex\"\n[[rider]]\nname = \"Alex\"\nweight_kg = 78.0\n";
        let (r, warnings) = Riders::parse(old).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(r.active().bike(), ProfileId::Road);
        assert_eq!(r.active().look(), RiderLook::default());
        let text = "\
[[rider]]
name = \"Odd\"
weight_kg = 70.0
bike = \"Unicycle\"
frame_color = \"blue\"
jersey_color = \"#00ff00\"
kit = \"stars\"
helmet_color = \"#ABCDEF\"
";
        let (r, warnings) = Riders::parse(text).unwrap();
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        let o = &r.riders[0];
        assert_eq!(o.bike, None);
        assert_eq!(o.frame_color, None);
        assert_eq!(o.jersey_color.as_deref(), Some("#00FF00"));
        assert_eq!(o.kit, None);
        assert_eq!(o.look().helmet, Rgb(0xABCDEF));
        let (r, _) =
            Riders::parse("[[rider]]\nname = \"A\"\nweight_kg = 70.0\nbike = \"TT\"\n").unwrap();
        assert_eq!(r.riders[0].bike.as_deref(), Some("tt"));
    }

    #[test]
    fn broken_entries_are_repaired_with_warnings() {
        let text = "\
active = \"Ghost\"
[[rider]]
name = \"Big\"
weight_kg = 500.0
height_cm = 20.0
[[rider]]
name = \"big\"
weight_kg = 70.0
[[rider]]
name = \"\"
weight_kg = 70.0
[[rider]]
name = \"Fit\"
weight_kg = 65.0
ftp_w = 5000
";
        let (r, warnings) = Riders::parse(text).unwrap();
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        assert_eq!(r.riders.len(), 2);
        assert_eq!(r.riders[0].weight_kg, MAX_RIDER_WEIGHT_KG);
        assert_eq!(r.riders[0].height_cm, None);
        assert_eq!(r.riders[1].ftp_w, None);
        // The missing active rider: the first.
        assert_eq!(r.active().name, "Big");
        assert!(Riders::parse("[[rider]]\nname = 3").is_err());
    }

    #[test]
    fn new_names_are_free() {
        let mut r = Riders::default();
        let first = r.new_name();
        assert!(ocw_core::name::check(&first).is_ok(), "{first}");
        r.add(rider(&first, 70.0)).unwrap();
        let second = r.new_name();
        assert_ne!(first, second);
        r.add(rider(&second, 70.0)).unwrap();
        assert!(r.find(&r.new_name()).is_none());
    }

    /// The shape (spec §14 Phase 4, 4N Q23): a new rider starts with the
    /// shape weight and height propose; any shape can be set and is kept
    /// (saved and loaded) whatever the weight, also after the weight
    /// changes.
    #[test]
    fn any_shape_is_kept_and_a_new_rider_starts_with_the_proposal() {
        use ocw_core::BodyShape;
        let mut r = Riders::default();
        r.add(Rider {
            name: "Ada Rider".into(),
            weight_kg: 120.0,
            height_cm: Some(178.0),
            ..Rider::default()
        })
        .unwrap();
        assert_eq!(r.riders[0].character().shape, BodyShape::Obese);
        for s in BodyShape::ALL {
            let mut a = r.riders[0].clone();
            a.set_character(Character {
                shape: s,
                ..a.character()
            });
            assert_eq!(a.character().shape, s);
            let text = toml::to_string(&Riders {
                riders: vec![a.clone()],
                ..Riders::default()
            })
            .unwrap();
            let (back, _) = Riders::parse(&text).unwrap();
            assert_eq!(back.riders[0].character().shape, s, "{text}");
            a.weight_kg = 55.0;
            assert_eq!(a.character().shape, s, "the weight does not move it");
            assert_eq!(a.weight_shape(), BodyShape::Skinny);
        }
    }

    /// New names follow the 4N rules (spec §14 Phase 4, N1), normalized;
    /// files with old names (the 32-character rule) still load.
    #[test]
    fn new_names_follow_the_4n_rules() {
        let mut r = Riders::default();
        // "Rider N" is the servers' fallback, reserved.
        assert!(r.add(rider("Rider", 70.0)).is_err());
        assert!(r.add(rider("Rider 2", 70.0)).is_err());
        assert!(r.add(rider("Ada \u{1F6B4}", 70.0)).is_err());
        assert!(r.add(rider("An overly long rider name", 70.0)).is_err());
        r.add(rider("  Zoe\u{0308}  Fahrer ", 70.0)).unwrap();
        assert_eq!(r.riders[0].name, "Zoë Fahrer");
        r.add(rider("李小龍", 61.0)).unwrap();
        let rename = |to: &str| RiderEdit {
            name: Some(to.into()),
            ..RiderEdit::default()
        };
        assert!(r.edit("Zoë Fahrer", rename("Echo")).is_err());
        assert!(r.edit("Zoë Fahrer", rename("李小龍")).is_err());
        assert_eq!(
            r.edit("Zoë Fahrer", rename("Ada Rider")).unwrap().name,
            "Ada Rider"
        );
        let old = "[[rider]]\nname = \"Rider\"\nweight_kg = 70.0\n\
                   [[rider]]\nname = \"A rider with a long old name\"\nweight_kg = 71.0\n";
        let (loaded, warnings) = Riders::parse(old).unwrap();
        assert_eq!(loaded.riders.len(), 2, "{warnings:?}");
    }

    #[test]
    fn files_load_and_save() {
        let dir = std::env::temp_dir().join(format!("ocw-riders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("riders.toml");
        assert_eq!(Riders::load(&path).unwrap().0, Riders::default());
        let mut r = Riders::default();
        r.add(rider("Alex", 80.0)).unwrap();
        r.save(&path).unwrap();
        assert_eq!(Riders::load(&path).unwrap().0, r);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The eye colour (4N *Faces*) is kept in the profile as `eyes`; a
    /// rider saved before has none and loads with brown eyes and the rest
    /// of the look as it was; brown is not written.
    #[test]
    fn the_eye_colour_is_saved_and_older_riders_load_with_brown() {
        let mut r = rider("Ada Rider", 62.0);
        let before = Character {
            beard: 4,
            moustache: 2,
            hair: 7,
            glasses: 2,
            ..r.character()
        };
        r.set_character(before);
        assert_eq!(r.eyes, None);
        let saved = toml::to_string(&r).unwrap();
        assert!(!saved.contains("eyes"), "{saved}");
        let old: Rider = toml::from_str(&saved).unwrap();
        assert_eq!(
            old.character(),
            before,
            "a rider saved before loads the same"
        );
        r.set_character(Character { eyes: 5, ..before });
        assert_eq!(r.eyes.as_deref(), Some("blue"));
        let saved = toml::to_string(&r).unwrap();
        let back: Rider = toml::from_str(&saved).unwrap();
        assert_eq!(back.character(), Character { eyes: 5, ..before });
        // A hand-edited file: any spelling of the list, anything else brown.
        let mut odd = back;
        odd.eyes = Some("Dark Brown".into());
        assert_eq!(odd.character().eyes, 1);
        odd.eyes = Some("purple".into());
        assert_eq!(odd.character().eyes, 0);
    }

    /// The face's shape (4N Q35 (b)) is kept in the profile as
    /// `face_shape`; a rider saved before has none and loads with the
    /// Classic face whatever its facial hair (whose W4 face `face` still
    /// holds for older apps – never read as a shape); Classic is not
    /// written; an unknown shape reads as Classic.
    #[test]
    fn the_face_shape_is_saved_and_older_riders_load_classic() {
        use ocw_core::character::FACES;
        let mut r = rider("Bea Climber", 58.0);
        let bearded = Character {
            beard: 4,
            moustache: 1,
            ..r.character()
        };
        r.set_character(bearded);
        assert_eq!((r.face_shape.clone(), r.face), (None, Some(1)));
        let saved = toml::to_string(&r).unwrap();
        assert!(!saved.contains("face_shape"), "{saved}");
        let old: Rider = toml::from_str(&saved).unwrap();
        assert_eq!(old.character(), bearded, "a beard is no shape");
        for face in 0..FACES.len() as u8 {
            let c = Character { face, ..bearded };
            r.set_character(c);
            let saved = toml::to_string(&r).unwrap();
            assert_eq!(saved.contains("face_shape"), face != 0, "{saved}");
            let back: Rider = toml::from_str(&saved).unwrap();
            assert_eq!(back.character(), c, "{}", FACES[face as usize]);
            assert_eq!(back.face, Some(1), "the W4 face stays the beard");
        }
        let mut odd = r.clone();
        odd.face_shape = Some("Square".into());
        assert_eq!(odd.character().face, 2);
        odd.face_shape = Some("triangle".into());
        assert_eq!(odd.character().face, 0);
    }

    /// The fringe and the hair tie (4S F4) are kept as `fringe` and
    /// `hair_tie`, written only when set, and the women's styles in
    /// `hair_style` with the nearest older style in `hair` for older apps;
    /// a rider saved before has neither and loads with no fringe and the
    /// hair's tie; an unknown tie warns and is the hair's.
    #[test]
    fn the_fringe_the_hair_tie_and_the_f4_styles_are_saved() {
        use ocw_core::character::{HAIR_STYLES, hair_fallback, hair_parse};
        let mut riders = Riders::default();
        riders.add(rider("Fay Climber", 58.0)).unwrap();
        let plain = riders.active();
        let saved = riders.to_toml();
        assert!(
            !saved.contains("fringe") && !saved.contains("hair_tie"),
            "{saved}"
        );
        for (hair, fringe, tie) in [
            ("french-braid", true, 3u8),
            ("bob", false, 7),
            ("ponytail", true, 0),
        ] {
            let h = hair_parse(hair).unwrap();
            let mut r = plain.clone();
            let c = Character {
                hair: h,
                fringe,
                hair_tie: tie,
                ..r.character()
            };
            r.set_character(c);
            let text = toml::to_string(&r).unwrap();
            assert_eq!(text.contains("fringe"), fringe, "{text}");
            assert_eq!(text.contains("hair_tie"), tie != 0, "{text}");
            assert!(text.contains(&format!("hair_style = \"{hair}\"")), "{text}");
            assert!(
                text.contains(&format!("hair = {}\n", hair_fallback(h))),
                "{text}"
            );
            let back: Rider = toml::from_str(&text).unwrap();
            assert_eq!(back.character(), c, "{text}");
        }
        let (odd, warnings) = Riders::parse(
            "[[rider]]\nname = \"Gia Rouleur\"\nweight_kg = 61.0\nhair_style = \"long-wavy\"\nfringe = true\nhair_tie = \"glitter\"\n",
        )
        .unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let c = odd.active().character();
        assert_eq!(HAIR_STYLES[c.hair as usize], "Long wavy");
        assert_eq!((c.fringe, c.hair_tie), (true, 0));
    }

    /// The face's slider and the make-up (4S F3) are kept as
    /// `face_slider`, `lip_color` and `eyeliner`, written only when set;
    /// a rider saved before has none and loads with the face as drawn
    /// before (the male end) and no make-up; unknown values warn and are
    /// the default.
    #[test]
    fn the_face_slider_and_the_makeup_are_saved_and_older_riders_keep_their_face() {
        use ocw_core::character::{EYELINERS, FACE_SLIDER_MALE, LIP_MAKEUP};
        let mut riders = Riders::default();
        riders.add(rider("Cleo Sprinter", 61.0)).unwrap();
        let plain = riders.active();
        assert_eq!(plain.character().face_slider, FACE_SLIDER_MALE);
        let saved = riders.to_toml();
        for key in ["face_slider", "lip_color", "eyeliner"] {
            assert!(!saved.contains(key), "{saved}");
        }
        for (slider, lips, liner) in [(0u8, 3u8, 1u8), (5, 0, 4), (FACE_SLIDER_MALE, 5, 0)] {
            let mut r = plain.clone();
            let c = Character {
                face: 6,
                face_slider: slider,
                lip_makeup: lips,
                eyeliner: liner,
                ..r.character()
            };
            r.set_character(c);
            let text = toml::to_string(&r).unwrap();
            assert_eq!(
                text.contains("face_slider"),
                slider != FACE_SLIDER_MALE,
                "{text}"
            );
            assert_eq!(text.contains("lip_color"), lips != 0, "{text}");
            assert_eq!(text.contains("eyeliner"), liner != 0, "{text}");
            let back: Rider = toml::from_str(&text).unwrap();
            assert_eq!(back.character(), c, "{text}");
        }
        let mut red = plain.clone();
        red.set_character(Character {
            lip_makeup: 3,
            ..red.character()
        });
        assert!(
            toml::to_string(&red)
                .unwrap()
                .contains("lip_color = \"red\"")
        );
        let (odd, warnings) = Riders::parse(
            "[[rider]]\nname = \"Dana Descender\"\nweight_kg = 66.0\nface_slider = 40\nlip_color = \"glitter\"\neyeliner = \"Navy\"\n",
        )
        .unwrap();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        let c = odd.active().character();
        assert_eq!(
            (c.face_slider, c.lip_makeup, c.eyeliner),
            (FACE_SLIDER_MALE, 0, 3)
        );
        assert_eq!(LIP_MAKEUP.len(), 5);
        assert_eq!(EYELINERS.len(), 4);
    }

    /// The hairline (4N Q36 (c)) is kept in the profile as `hairline`
    /// only when picked by hand; a rider saved before has none and shows
    /// the one the age proposes – which follows the age as it changes.
    #[test]
    fn the_hairline_is_saved_when_picked_and_follows_the_age_otherwise() {
        use ocw_core::character::{Age, Hairline};
        let mut r = rider("Bea Climber", 70.0);
        let before = Character {
            age: Age::Fifties,
            ..r.character()
        };
        r.set_character(before);
        assert_eq!(r.hairline, None);
        let saved = toml::to_string(&r).unwrap();
        assert!(!saved.contains("hairline"), "{saved}");
        let old: Rider = toml::from_str(&saved).unwrap();
        assert_eq!(old.character(), before);
        assert_eq!(old.character().hairline_shown(), Hairline::Receding);
        // Picked by hand: saved, and kept when the age changes.
        r.set_character(Character {
            hairline: Some(Hairline::ThinningCrown),
            ..before
        });
        assert_eq!(r.hairline.as_deref(), Some("thinning-crown"));
        let back: Rider = toml::from_str(&toml::to_string(&r).unwrap()).unwrap();
        let older = Character {
            age: Age::Seventies,
            ..back.character()
        };
        assert_eq!(older.hairline_shown(), Hairline::ThinningCrown);
        // A hand-edited file: names in any case; anything else follows
        // the age.
        let mut odd = back;
        odd.hairline = Some("Both".into());
        assert_eq!(odd.character().hairline, Some(Hairline::Both));
        odd.hairline = Some("mullet".into());
        assert_eq!(odd.character().hairline, None);
    }
}
