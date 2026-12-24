//! The rider profile as the apps keep it and the account stores it (spec
//! 3.2.1, 14 Phase 4, 4C / 4N / 4O W5b): name, weight, optional height and
//! FTP, the bike and the look – the document of `PUT /account/rider`
//! ([`crate::rider::RiderDoc::rider`]). Moved here from
//! `ocw_client::riders` (which re-exports it) so the accounts service can
//! read the look too: the portrait's flat drawing (spec 9.2.1 P2) and the
//! field-wise merge of two devices' changes (P3). Pure and wasm-safe.

use ocw_core::{
    BaseBody, BodyBuild, BodyShape, Character, Finish, KitDesign, KitPattern, MAX_RIDER_WEIGHT_KG,
    MIN_RIDER_WEIGHT_KG, ProfileId, Rgb, RiderLook, RiderProfile,
};
use serde::{Deserialize, Serialize};

/// Accepted body heights in cm.
pub const HEIGHT_RANGE_CM: (f64, f64) = (100.0, 250.0);
/// Accepted FTP values in W.
pub const FTP_RANGE_W: (u32, u32) = (30, 700);
/// Longest rider name in characters.
pub const MAX_NAME_CHARS: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rider {
    pub name: String,
    pub weight_kg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_cm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ftp_w: Option<u32>,
    /// Bike and look (spec §2.5); `None` = the default. Kept as the
    /// file's text and checked on loading ([`Riders::parse`] drops
    /// invalid values with a warning); read them with [`Rider::bike`] and
    /// [`Rider::look`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bike: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jersey_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helmet_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit: Option<String>,
    /// The character (spec 4C; `None` = the default's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glasses: Option<u8>,
    /// The refined character (spec §14 Phase 4, 4N N11): version 2 of
    /// the character keys, readable ids. `body_build`, `face` and `hair`
    /// above stay written for older apps (the nearest build, the W4 face
    /// of the facial hair, the style's index); a file without
    /// `character_version` is version 1 and is migrated on reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greying: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moustache: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beard: Option<String>,
    /// The eye colour's id (4N *Faces*: "brown", "dark-brown", "hazel",
    /// "amber", "green", "blue", "grey"; absent: brown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eyes: Option<String>,
    /// The face's shape's id (4N Q35 (b): "classic", "fine", "square",
    /// "round", "long"; absent: classic). `face` above is the W4 face of
    /// the facial hair, written for older apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face_shape: Option<String>,
    /// The hairline picked by hand (4N Q36 (c): "full", "receding",
    /// "thinning-crown", "both"; absent: the one the age proposes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hairline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facial_hair_color: Option<String>,
    /// The glasses' lens (spec 14 Phase 4, 4C *Dressing room*, v7.96):
    /// "clear", "smoke", "brown", "yellow", "rose", "mirror-blue",
    /// "mirror-red", "mirror-gold", "mirror-green" or `#RRGGBB`; absent:
    /// the glasses' own lens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<String>,
    /// The frame colour of the glasses that cost hearts (4C *Cycling
    /// glasses*; `#RRGGBB`; absent: the colour the pair comes with).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glasses_frame: Option<String>,
    /// The skin tone in the 16-step palette (spec §14 Phase 4, 4N, v4.51);
    /// `skin` above keeps the 12-step palette's nearest for older apps,
    /// and a file without `skin_tone` is migrated from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_tone: Option<u8>,
    /// The kit design (spec §14 Phase 8 T6; `None` = the plain kit's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit_second: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit_third: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub race_number: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helmet_pattern: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shorts_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socks_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shoes_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloves_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helmet_finish: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shoe_finish: Option<String>,
    /// The kit's cut (4S F2): "standard" or "women"; unset: auto (the
    /// women's cut on the feminine bodies).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit_cut: Option<String>,
    /// The face's female-to-male slider (4S F3): 0 the female end … 10
    /// the male end; unset: 10 (every face as drawn before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face_slider: Option<u8>,
    /// The lip colour of the make-up (4S F3): "nude", "rose", "red",
    /// "berry" or "coral"; unset: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lip_color: Option<String>,
    /// The eyeliner (4S F3): "black", "brown", "navy" or "green"; unset:
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eyeliner: Option<String>,
    /// A fringe over the forehead, on any hair style (4S F4); unset: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fringe: Option<bool>,
    /// The hair tie's colour (4S F4): "black", "white", "red", "pink",
    /// "blue", "green" or "yellow"; unset: the hair's own, darker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_tie: Option<String>,
}

impl Default for Rider {
    /// The default rider: 75 kg, as the physics default (§3.2.1), on the
    /// folding bike – the bike of every new rider (the user, 2026-12-01;
    /// [`ocw_core::NEW_RIDER_BIKE`]): a new profile, the first start
    /// without one and the browser's signed-out rider. A profile read from
    /// a file without a `bike` key keeps the road bike (existing riders
    /// keep their bike).
    fn default() -> Self {
        Self {
            name: "Rider".into(),
            weight_kg: RiderProfile::default().rider_mass_kg,
            height_cm: None,
            ftp_w: None,
            bike: Some(ocw_core::NEW_RIDER_BIKE.id().into()),
            frame_color: None,
            jersey_color: None,
            helmet_color: None,
            kit: None,
            body_build: None,
            skin: None,
            face: None,
            hair: None,
            hair_color: None,
            glasses: None,
            character_version: None,
            body: None,
            shape: None,
            age: None,
            hair_style: None,
            greying: None,
            moustache: None,
            beard: None,
            eyes: None,
            face_shape: None,
            hairline: None,
            facial_hair_color: None,
            lens: None,
            glasses_frame: None,
            skin_tone: None,
            kit_second: None,
            kit_third: None,
            race_number: None,
            helmet_pattern: None,
            shorts_color: None,
            socks_color: None,
            shoes_color: None,
            gloves_color: None,
            helmet_finish: None,
            shoe_finish: None,
            kit_cut: None,
            face_slider: None,
            lip_color: None,
            eyeliner: None,
            fringe: None,
            hair_tie: None,
        }
    }
}

impl Rider {
    /// The physics profile this rider rides with (spec §2.5): the curated
    /// profile of the bike with the rider's (clamped) weight.
    pub fn physics(&self) -> RiderProfile {
        RiderProfile::curated(self.bike(), self.weight_kg)
    }

    /// The bike's physics profile (the default road bike if none is set).
    pub fn bike(&self) -> ProfileId {
        self.bike
            .as_deref()
            .and_then(ProfileId::parse)
            .unwrap_or_default()
    }

    /// The cosmetic look; unset parts are the default look's.
    pub fn look(&self) -> RiderLook {
        let d = RiderLook::default();
        let colour = |v: &Option<String>, d| v.as_deref().and_then(Rgb::parse).unwrap_or(d);
        RiderLook {
            frame: colour(&self.frame_color, d.frame),
            jersey: colour(&self.jersey_color, d.jersey),
            helmet: colour(&self.helmet_color, d.helmet),
            pattern: self
                .kit
                .as_deref()
                .and_then(KitPattern::parse)
                .unwrap_or(d.pattern),
            character: self.character(),
            design: self.design(),
        }
    }

    /// The kit design (spec §14 Phase 8 T6): unset keys are the plain
    /// kit's.
    pub fn design(&self) -> KitDesign {
        let colour = |v: &Option<String>| v.as_deref().and_then(Rgb::parse);
        let finish = |v: &Option<String>| v.as_deref().and_then(Finish::parse).unwrap_or_default();
        KitDesign {
            second: colour(&self.kit_second),
            third: colour(&self.kit_third),
            number: self.race_number.unwrap_or(0),
            helmet_pattern: self.helmet_pattern.unwrap_or(false),
            shorts: colour(&self.shorts_color),
            socks: colour(&self.socks_color),
            shoes: colour(&self.shoes_color),
            gloves: colour(&self.gloves_color),
            helmet_finish: finish(&self.helmet_finish),
            shoe_finish: finish(&self.shoe_finish),
            cut: self
                .kit_cut
                .as_deref()
                .and_then(ocw_core::KitCut::parse)
                .unwrap_or_default(),
        }
        .validated()
    }

    /// Sets the kit design; default values leave their keys out.
    pub fn set_design(&mut self, d: KitDesign) {
        let d = d.validated();
        let colour = |c: Option<Rgb>| c.map(|c| c.to_string());
        let finish = |f: Finish| (f != Finish::default()).then(|| f.id().to_string());
        self.kit_second = colour(d.second);
        self.kit_third = colour(d.third);
        self.race_number = (d.number > 0).then_some(d.number);
        self.helmet_pattern = d.helmet_pattern.then_some(true);
        self.shorts_color = colour(d.shorts);
        self.socks_color = colour(d.socks);
        self.shoes_color = colour(d.shoes);
        self.gloves_color = colour(d.gloves);
        self.helmet_finish = finish(d.helmet_finish);
        self.shoe_finish = finish(d.shoe_finish);
        self.kit_cut = (d.cut != ocw_core::KitCut::Auto).then(|| d.cut.id().to_string());
    }

    /// Whether the character keys are version 2 (4N N11).
    fn character_v2(&self) -> bool {
        self.character_version.is_some_and(|v| v >= 2)
    }

    /// The character (spec 4C, 4N): the height from the profile, the rest
    /// from the character keys (unset: the default's); a version-1 file
    /// is migrated (N11: the build to the shape, the face's facial hair
    /// to moustache and beard). Any shape (4N Q23: weight and height only
    /// propose one, [`Rider::weight_shape`]).
    pub fn character(&self) -> Character {
        use ocw_core::character::{self as ch, Age, BEARDS, MOUSTACHES};
        let d = Character::default();
        let v2 = self.character_v2();
        let shape = self
            .shape
            .as_deref()
            .and_then(BodyShape::parse)
            .or_else(|| {
                self.body_build
                    .as_deref()
                    .and_then(BodyBuild::parse)
                    .map(BodyShape::from_build)
            })
            .unwrap_or(d.shape);
        let (moustache, beard) = if v2 {
            let pick = |v: &Option<String>, list: &[&str]| {
                v.as_deref()
                    .and_then(|v| ch::list_parse(list, v))
                    .unwrap_or(0)
            };
            (
                pick(&self.moustache, &MOUSTACHES),
                pick(&self.beard, &BEARDS),
            )
        } else {
            ch::legacy_face(self.face.unwrap_or(0))
        };
        Character {
            height_cm: d.height_cm,
            base: self
                .body
                .as_deref()
                .and_then(BaseBody::parse)
                .unwrap_or(d.base),
            shape,
            age: self.age.as_deref().and_then(Age::parse).unwrap_or(d.age),
            skin: self
                .skin_tone
                .or_else(|| {
                    self.skin
                        .filter(|s| usize::from(*s) < ocw_core::character::LEGACY_SKIN_TONES.len())
                        .map(ocw_core::character::skin_from_legacy)
                })
                .unwrap_or(d.skin),
            // (Not `face`: that is the W4 face of the facial hair.)
            face: self
                .face_shape
                .as_deref()
                .and_then(|s| ch::list_parse(&ch::FACES, s))
                .unwrap_or(d.face),
            hair: self
                .hair_style
                .as_deref()
                .and_then(ch::hair_parse)
                .or(self.hair)
                .unwrap_or(d.hair),
            hair_colour: self
                .hair_color
                .as_deref()
                .and_then(Rgb::parse)
                .unwrap_or(d.hair_colour),
            greying: self.greying.unwrap_or(d.greying),
            moustache,
            beard,
            facial_hair_colour: self.facial_hair_color.as_deref().and_then(Rgb::parse),
            glasses: self.glasses.unwrap_or(d.glasses),
            eyes: self
                .eyes
                .as_deref()
                .and_then(|s| ch::list_parse(&ch::EYES, s))
                .unwrap_or(d.eyes),
            hairline: self.hairline.as_deref().and_then(ch::Hairline::parse),
            lens: self.lens.as_deref().and_then(ch::lens_parse),
            glasses_frame: self.glasses_frame.as_deref().and_then(Rgb::parse),
            face_slider: self.face_slider.unwrap_or(d.face_slider),
            lip_makeup: self
                .lip_color
                .as_deref()
                .and_then(|s| ch::makeup_parse(&ch::LIP_MAKEUP, s))
                .unwrap_or(0),
            eyeliner: self
                .eyeliner
                .as_deref()
                .and_then(|s| ch::makeup_parse(&ch::EYELINERS, s))
                .unwrap_or(0),
            fringe: self.fringe.unwrap_or(false),
            hair_tie: self
                .hair_tie
                .as_deref()
                .and_then(ch::hair_tie_parse)
                .unwrap_or(0),
        }
        .with_height(self.height_cm)
    }

    /// The *Match my weight* shape of this profile (4N Q13, Q23): a
    /// proposal – a new rider starts with it –, never a limit.
    pub fn weight_shape(&self) -> BodyShape {
        ocw_core::character::weight_shape(self.weight_kg, self.height_cm)
    }

    /// Sets the character's free choices (the height stays the profile's).
    /// Writes version 2 of the keys, and the W4 keys for older apps.
    pub fn set_character(&mut self, c: Character) {
        use ocw_core::character::{self as ch, BEARDS, MOUSTACHES};
        let c = c.validated().with_height(self.height_cm);
        self.character_version = Some(2);
        self.body = Some(c.base.id().into());
        self.shape = Some(c.shape.id().into());
        self.age = Some(c.age.id().into());
        self.hair_style = Some(ch::hair_id(c.hair));
        self.greying = (!c.greying).then_some(false);
        self.moustache = Some(ch::list_id(&MOUSTACHES, c.moustache));
        self.beard = Some(ch::list_id(&BEARDS, c.beard));
        self.eyes = (c.eyes != 0).then(|| ch::list_id(&ch::EYES, c.eyes));
        self.face_shape = (c.face != 0).then(|| ch::list_id(&ch::FACES, c.face));
        self.hairline = c.hairline.map(|h| h.id().to_string());
        self.facial_hair_color = c.facial_hair_colour.map(|c| c.to_string());
        self.lens = c.lens.map(ch::lens_id);
        self.glasses_frame = c.glasses_frame.map(|c| c.to_string());
        // The face's slider and the make-up (4S F3): only when set.
        self.face_slider = (c.face_slider != ch::FACE_SLIDER_MALE).then_some(c.face_slider);
        self.lip_color = (c.lip_makeup != 0).then(|| ch::makeup_id(&ch::LIP_MAKEUP, c.lip_makeup));
        self.eyeliner = (c.eyeliner != 0).then(|| ch::makeup_id(&ch::EYELINERS, c.eyeliner));
        // The fringe and the hair tie (4S F4): only when set.
        self.fringe = c.fringe.then_some(true);
        self.hair_tie = (c.hair_tie != 0).then(|| ch::hair_tie_id(c.hair_tie));
        // For older apps (N11).
        self.body_build = Some(c.shape.nearest_build().id().into());
        self.skin = Some(ocw_core::character::skin_to_legacy(c.skin));
        self.skin_tone = Some(c.skin);
        self.face = Some(c.legacy_face());
        // (An app before 4S F4 draws the nearest of the styles it knows.)
        self.hair = Some(ch::hair_fallback(c.hair));
        self.hair_color = Some(c.hair_colour.to_string());
        self.glasses = Some(c.glasses);
    }

    /// Sets the bike's physics profile.
    pub fn set_bike(&mut self, bike: ProfileId) {
        self.bike = Some(bike.id().into());
    }

    /// Sets the look (all parts written to the file).
    pub fn set_look(&mut self, look: RiderLook) {
        self.frame_color = Some(look.frame.to_string());
        self.jersey_color = Some(look.jersey.to_string());
        self.helmet_color = Some(look.helmet.to_string());
        self.kit = Some(look.pattern.id().into());
        self.set_design(look.design);
    }

    /// "Road - aero, frame #1E88E5, jersey #FF1472 (band)".
    pub fn bike_summary(&self) -> String {
        let l = self.look();
        let mut s = format!(
            "{}, frame {}, jersey {}",
            self.bike().name(),
            l.frame,
            l.jersey
        );
        if l.pattern != KitPattern::Plain {
            s.push_str(&format!(" ({})", l.pattern.id()));
        }
        s
    }

    /// "78 kg, 182 cm, FTP 250 W".
    pub fn summary(&self) -> String {
        let mut s = format!("{} kg", fmt_num(self.weight_kg));
        if let Some(h) = self.height_cm {
            s.push_str(&format!(", {} cm", fmt_num(h)));
        }
        if let Some(f) = self.ftp_w {
            s.push_str(&format!(", FTP {f} W"));
        }
        s
    }

    /// Checks a profile entered by the user.
    pub fn validate(&self) -> Result<(), String> {
        check_name(&self.name)?;
        check_weight(self.weight_kg)?;
        if let Some(h) = self.height_cm
            && !(HEIGHT_RANGE_CM.0..=HEIGHT_RANGE_CM.1).contains(&h)
        {
            return Err(format!(
                "height must be {} to {} cm",
                HEIGHT_RANGE_CM.0, HEIGHT_RANGE_CM.1
            ));
        }
        if let Some(f) = self.ftp_w
            && !(FTP_RANGE_W.0..=FTP_RANGE_W.1).contains(&f)
        {
            return Err(format!(
                "FTP must be {} to {} W",
                FTP_RANGE_W.0, FTP_RANGE_W.1
            ));
        }
        Ok(())
    }
}

impl Rider {
    /// Drops bike and look values that are not valid (unknown bike or kit,
    /// not `#RRGGBB`) and writes valid ones in their canonical form;
    /// returns warnings for the dropped ones.
    pub fn repair_look(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        let name = self.name.clone();
        let mut check = |field: &mut Option<String>,
                         what: &str,
                         canon: &dyn Fn(&str) -> Option<String>| {
            if let Some(v) = field.as_deref() {
                match canon(v) {
                    Some(c) => *field = Some(c),
                    None => {
                        warnings.push(format!("rider {name:?}: {what} {v:?} ignored (unknown)"));
                        *field = None;
                    }
                }
            }
        };
        check(&mut self.bike, "bike", &|v| {
            ProfileId::parse(v).map(|p| p.id().into())
        });
        let colour = |v: &str| Rgb::parse(v).map(|c| c.to_string());
        check(&mut self.frame_color, "frame colour", &colour);
        check(&mut self.jersey_color, "jersey colour", &colour);
        check(&mut self.helmet_color, "helmet colour", &colour);
        check(&mut self.kit, "kit", &|v| {
            KitPattern::parse(v).map(|k| k.id().into())
        });
        check(&mut self.body_build, "body build", &|v| {
            BodyBuild::parse(v).map(|b| b.id().into())
        });
        check(&mut self.hair_color, "hair colour", &colour);
        // The 4N keys (N11): unknown values are warned about and take the
        // default.
        {
            use ocw_core::character::{self as ch, Age, BEARDS, MOUSTACHES};
            check(&mut self.facial_hair_color, "facial hair colour", &colour);
            check(&mut self.body, "body", &|v| {
                BaseBody::parse(v).map(|b| b.id().into())
            });
            check(&mut self.shape, "body shape", &|v| {
                BodyShape::parse(v).map(|b| b.id().into())
            });
            check(&mut self.age, "age", &|v| {
                Age::parse(v).map(|a| a.id().into())
            });
            check(&mut self.hair_style, "hair style", &|v| {
                ch::hair_parse(v).map(ch::hair_id)
            });
            check(&mut self.moustache, "moustache", &|v| {
                ch::list_parse(&MOUSTACHES, v).map(|i| ch::list_id(&MOUSTACHES, i))
            });
            check(&mut self.beard, "beard", &|v| {
                ch::list_parse(&BEARDS, v).map(|i| ch::list_id(&BEARDS, i))
            });
            check(&mut self.eyes, "eye colour", &|v| {
                ch::list_parse(&ch::EYES, v).map(|i| ch::list_id(&ch::EYES, i))
            });
            check(&mut self.face_shape, "face shape", &|v| {
                ch::list_parse(&ch::FACES, v).map(|i| ch::list_id(&ch::FACES, i))
            });
            check(&mut self.hairline, "hairline", &|v| {
                ch::Hairline::parse(v).map(|h| h.id().into())
            });
            check(&mut self.lens, "lens", &|v| {
                ch::lens_parse(v).map(ch::lens_id)
            });
            check(&mut self.glasses_frame, "glasses frame colour", &colour);
            // The make-up (4S F3); "none" is the unset key.
            check(&mut self.lip_color, "lip colour", &|v| {
                ch::makeup_parse(&ch::LIP_MAKEUP, v).map(|i| ch::makeup_id(&ch::LIP_MAKEUP, i))
            });
            check(&mut self.eyeliner, "eyeliner", &|v| {
                ch::makeup_parse(&ch::EYELINERS, v).map(|i| ch::makeup_id(&ch::EYELINERS, i))
            });
            for field in [&mut self.lip_color, &mut self.eyeliner] {
                if field.as_deref() == Some("none") {
                    *field = None;
                }
            }
            // The hair tie (4S F4); the hair's colour is the unset key.
            check(&mut self.hair_tie, "hair tie", &|v| {
                ch::hair_tie_parse(v).map(ch::hair_tie_id)
            });
            if self.hair_tie.as_deref() == Some(ch::hair_tie_id(0).as_str()) {
                self.hair_tie = None;
            }
        }
        for (field, what) in [
            (&mut self.kit_second, "second kit colour"),
            (&mut self.kit_third, "third kit colour"),
            (&mut self.shorts_color, "shorts colour"),
            (&mut self.socks_color, "socks colour"),
            (&mut self.shoes_color, "shoes colour"),
            (&mut self.gloves_color, "gloves colour"),
        ] {
            check(field, what, &colour);
        }
        let finish = |v: &str| Finish::parse(v).map(|f| f.id().to_string());
        check(&mut self.helmet_finish, "helmet finish", &finish);
        check(&mut self.shoe_finish, "shoe finish", &finish);
        check(&mut self.kit_cut, "kit cut", &|v| {
            ocw_core::KitCut::parse(v).map(|c| c.id().to_string())
        });
        // The face's slider (4S F3): 0 … 10.
        let male = ocw_core::character::FACE_SLIDER_MALE;
        if let Some(f) = self.face_slider
            && f > male
        {
            warnings.push(format!(
                "rider {name:?}: face slider {f} ignored (0 to {male})"
            ));
            self.face_slider = None;
        }
        if let Some(n) = self.race_number
            && n > ocw_core::kit::MAX_RACE_NUMBER
        {
            warnings.push(format!(
                "rider {name:?}: race number {n} ignored (1 to 999)"
            ));
            self.race_number = None;
        }
        let c = self.character();
        let v = c.validated();
        // `face` is the W4 face (0 … 3: the facial hair) in both versions;
        // the shape is `face_shape` (4N Q35).
        let face_ok = self
            .face
            .filter(|f| (*f as usize) < ocw_core::character::LEGACY_FACES.len())
            .unwrap_or(0);
        let hair_ok = self
            .hair
            .filter(|h| (*h as usize) < HAIR_STYLES_LEN)
            .unwrap_or(v.hair);
        let skin_ok = self
            .skin
            .filter(|s| usize::from(*s) < ocw_core::character::LEGACY_SKIN_TONES.len())
            .unwrap_or(u8::MAX);
        for (what, field, ok) in [
            ("skin", &mut self.skin, skin_ok),
            ("skin tone", &mut self.skin_tone, v.skin),
            ("face", &mut self.face, face_ok),
            ("hair", &mut self.hair, hair_ok),
            ("glasses", &mut self.glasses, v.glasses),
        ] {
            if let Some(x) = *field
                && x != ok
            {
                warnings.push(format!("rider {name:?}: {what} {x} ignored (unknown)"));
                *field = None;
            }
        }
        warnings
    }
}

const HAIR_STYLES_LEN: usize = ocw_core::character::HAIR_STYLES.len();

/// A number without a trailing ".0".
fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

pub fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.trim() != name {
        return Err("a rider name must not be empty or start / end with spaces".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "a rider name has at most {MAX_NAME_CHARS} characters"
        ));
    }
    // Names are quoted in console command lines.
    if name.contains('"') || name.chars().any(char::is_control) {
        return Err("a rider name must not contain quotes".into());
    }
    Ok(())
}

pub fn check_weight(kg: f64) -> Result<(), String> {
    if (MIN_RIDER_WEIGHT_KG..=MAX_RIDER_WEIGHT_KG).contains(&kg) {
        Ok(())
    } else {
        Err(format!(
            "weight must be {MIN_RIDER_WEIGHT_KG} to {MAX_RIDER_WEIGHT_KG} kg"
        ))
    }
}
