//! What a bike part's surface is made of (spec 14 Phase 15, 15T
//! *Finishes*): a number per vertex. A paint slot is one material and one
//! draw; within it chrome-plated cogs, an oiled chain and a brushed rotor
//! are told apart by this number, so no part needs a material or a draw of
//! its own.
//!
//! The generators write it with [`crate::mesh::Parts::pen`],
//! [`crate::mesh::Parts::ink`] and [`crate::mesh::Shape::finish_from`]; it
//! is a primitive's `TEXCOORD_0`: the finish's code, and a coordinate of
//! its own ([`Finish`] says which). `ocw-render`'s `gear` packs both into
//! one number of the mesh ([`pack`]); `gear.wesl` has the same codes.

/// The finishes; their numbers are in the model files and in `gear.wesl`
/// (`FINISH_*`): never reuse one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Finish {
    /// The paint slot's own surface.
    #[default]
    Own = 0,
    /// Polished alloy or steel.
    Polished = 1,
    /// Silver alloy, blasted or finely brushed.
    Satin = 2,
    /// Black anodised alloy.
    Black = 3,
    /// Nickel-plated cogs; the coordinate: 0 at the ring's inside, 1 at
    /// the teeth's tips.
    Cog = 4,
    /// The oiled chain's plates.
    Chain = 5,
    /// The brake rotor; the coordinate: its outer radius (m).
    Rotor = 6,
    /// Spokes; the coordinate: how far from the rim (m).
    Spoke = 7,
    /// The heads of bolts and screws.
    Bolt = 8,
    /// Hoods, grips, boots.
    Rubber = 9,
    /// The saddle's cover.
    Cover = 10,
    /// Cables' housings and hoses.
    Housing = 11,
    /// Matt black plastic.
    Plastic = 12,
    /// Tyres; the coordinate: the angle round the section from the crown
    /// (rad).
    Tyre = 13,
    /// Handlebar tape; the coordinate: how far along the bar (m), 0 where
    /// its turns are shapes of their own.
    Tape = 14,
    /// A chain drawn on a plain rod; the coordinate: how far along (m).
    ChainRun = 15,
    /// A chainring: dark inside, its teeth worn bright; the coordinate: its
    /// pitch circle's radius (m).
    Ring = 16,
    /// [`Finish::Ring`] whose teeth and bolts are drawn, not built.
    RingDrawn = 17,
    /// [`Finish::Rotor`] whose cut-outs are drawn, not built.
    RotorDrawn = 18,
    /// The cogs of a cassette drawn on a stepped cone.
    CogsDrawn = 19,
    /// [`Finish::Tyre`] whose blocks are drawn, not built.
    KnobsDrawn = 20,
    /// Woven cloth: the bag, the arm cups' pads.
    Cloth = 21,
    /// [`Finish::Tyre`] with one drawn row of blocks down its middle.
    CentreDrawn = 22,
    /// A knobby tyre's casing between its built blocks: in their shade.
    Casing = 23,
}

impl Finish {
    pub const ALL: [Finish; 24] = [
        Finish::Own,
        Finish::Polished,
        Finish::Satin,
        Finish::Black,
        Finish::Cog,
        Finish::Chain,
        Finish::Rotor,
        Finish::Spoke,
        Finish::Bolt,
        Finish::Rubber,
        Finish::Cover,
        Finish::Housing,
        Finish::Plastic,
        Finish::Tyre,
        Finish::Tape,
        Finish::ChainRun,
        Finish::Ring,
        Finish::RingDrawn,
        Finish::RotorDrawn,
        Finish::CogsDrawn,
        Finish::KnobsDrawn,
        Finish::Cloth,
        Finish::CentreDrawn,
        Finish::Casing,
    ];

    pub const fn code(self) -> f32 {
        self as u8 as f32
    }

    pub fn from_code(code: f32) -> Option<Finish> {
        Self::ALL.into_iter().find(|f| f.code() == code)
    }

    /// The name of its constant in `gear.wesl`.
    pub fn shader_name(self) -> String {
        let mut name = String::from("FINISH");
        for c in format!("{self:?}").chars() {
            if c.is_uppercase() {
                name.push('_');
            }
            name.extend(c.to_uppercase());
        }
        name
    }
}

/// What the shader draws at the size it is built: the blocks round a trail
/// and a gravel tyre, the chain's pitch, the width of a brake rotor's band
/// and of a turn of the handlebar's tape (m).
pub const TRAIL_BLOCKS: u32 = 35;
pub const GRAVEL_BLOCKS: u32 = 67;
pub const COG_STEP: f32 = 0.2;
pub const CHAIN_PITCH: f32 = 0.0127;
pub const ROTOR_BAND: f32 = 0.0145;
pub const TAPE_WINDING: f32 = 0.018;

/// A vertex whose finish nobody has said yet ([`crate::mesh::Parts::pen`]).
pub const PENDING: f32 = -1000.0;
/// The largest coordinate of a finish that [`pack`] keeps apart from the
/// next one.
pub const ALONG_MAX: f32 = 2.9;
/// What [`pack`] multiplies the code by.
pub const PACK: f32 = 4.0;

/// A finish and its coordinate in one number: interpolated over a triangle
/// of one finish both can be read back. (0 – 3: none, the riders' body
/// regions.)
pub fn pack([code, along]: [f32; 2]) -> f32 {
    if code < 0.5 {
        return 0.0;
    }
    code * PACK + along.clamp(0.0, ALONG_MAX) + 0.5
}

/// [`pack`] back: the code and the coordinate.
pub fn unpack(v: f32) -> [f32; 2] {
    let code = (v / PACK).floor();
    if code < 0.5 {
        [0.0, 0.0]
    } else {
        [code, v - code * PACK - 0.5]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishes_are_packed_and_read_back() {
        assert_eq!(Finish::from_code(PENDING), None);
        for (i, f) in Finish::ALL.into_iter().enumerate() {
            assert_eq!(f.code(), i as f32);
            assert_eq!(Finish::from_code(f.code()), Some(f));
            if f == Finish::Own {
                assert_eq!(pack([0.0, 1.0]), 0.0);
                continue;
            }
            for along in [0.0, 0.0127, 1.5, ALONG_MAX] {
                let [code, a] = unpack(pack([f.code(), along]));
                assert_eq!(code, f.code());
                assert!((a - along).abs() < 1e-5, "{f:?} {along} {a}");
            }
        }
        assert_eq!(Finish::ChainRun.shader_name(), "FINISH_CHAIN_RUN");
    }
}
