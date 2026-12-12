//! The Elite Sterzo Smart steering plate (spec 3.4.3): its private GATT
//! service and the challenge handshake that unlocks the fast angle stream.
//!
//! Verified on the user's device (hardware revision 8, software 19,
//! 2026-12-11): the angle is a little-endian `f32` in degrees (negative =
//! left) on [`ANGLE_UUID`]; commands go to [`COMMAND_UUID`] and the answers
//! come as indications on [`REPLY_UUID`]:
//!
//! 1. write `03 10` → indication `03 10 c2 c3`: the challenge, read
//!    **big-endian** `(c2 << 8) | c3`;
//! 2. write `03 11 t[2i] t[2i+1]` with `i` = the challenge and `t` the
//!    answer table ([`CHALLENGE_TABLE`]) → `03 11 ff` accepted, `03 11 fe`
//!    refused (after two wrong answers in one connection the plate stops
//!    answering; the challenge repeats within a connection);
//! 3. after acceptance write `02 02`: the angles then come at ~33 Hz
//!    (~16 Hz before).
//!
//! The answer table is pycycling's `sterzo-challenge-codes.dat` (MIT,
//! © 2020 Zachary Bull; `data/manifest.toml` has the source, licence and
//! SHA-256).

use super::ParseError;

/// The plate's private service.
pub const SERVICE_UUID: &str = "347b0001-7635-408b-8918-8ff3949ce592";
/// The steering angle (notify, `f32` LE degrees).
pub const ANGLE_UUID: &str = "347b0030-7635-408b-8918-8ff3949ce592";
/// Commands (write).
pub const COMMAND_UUID: &str = "347b0031-7635-408b-8918-8ff3949ce592";
/// Answers to commands (indicate).
pub const REPLY_UUID: &str = "347b0032-7635-408b-8918-8ff3949ce592";

/// Asks for the challenge.
pub const REQUEST_CHALLENGE: [u8; 2] = [0x03, 0x10];
/// After acceptance: the fast angle stream (~33 Hz).
pub const ENABLE_FAST: [u8; 2] = [0x02, 0x02];

/// The answer table's notice (MIT: it travels with every copy of the
/// table, so with every binary; `steer.licence` prints it).
pub const TABLE_NOTICE: &str = concat!(
    "The Elite Sterzo answer table (sterzo-challenge-codes.dat) is from pycycling ",
    "(https://github.com/zacharyedwardbull/pycycling), used under the MIT licence:\n\n",
    include_str!("../../data/LICENSE-pycycling")
);

/// The answer table: two bytes per challenge (65,536 challenges).
pub static CHALLENGE_TABLE: &[u8; 131_072] =
    include_bytes!("../../data/sterzo-challenge-codes.dat");

/// The angle in degrees (negative = left).
pub fn parse_angle(value: &[u8]) -> Result<f32, ParseError> {
    let b: [u8; 4] =
        value
            .get(..4)
            .and_then(|s| s.try_into().ok())
            .ok_or(ParseError::TooShort {
                offset: 0,
                needed: 4,
                len: value.len(),
            })?;
    Ok(f32::from_le_bytes(b))
}

/// The answer to `challenge`: the bytes to write to [`COMMAND_UUID`].
pub fn answer(challenge: u16) -> [u8; 4] {
    let i = usize::from(challenge) * 2;
    [0x03, 0x11, CHALLENGE_TABLE[i], CHALLENGE_TABLE[i + 1]]
}

/// An indication on [`REPLY_UUID`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// `03 10 c2 c3`: the challenge.
    Challenge(u16),
    /// `03 11 ff`.
    Accepted,
    /// `03 11 fe` (or any other result byte).
    Refused,
    /// Something else (logged, ignored).
    Other,
}

impl Reply {
    pub fn parse(value: &[u8]) -> Self {
        match value {
            [0x03, 0x10, hi, lo, ..] => Self::Challenge(u16::from_be_bytes([*hi, *lo])),
            [0x03, 0x11, 0xFF, ..] => Self::Accepted,
            [0x03, 0x11, _, ..] => Self::Refused,
            _ => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_decode_as_little_endian_floats() {
        assert_eq!(parse_angle(&(-32.5f32).to_le_bytes()).unwrap(), -32.5);
        assert_eq!(parse_angle(&34.4f32.to_le_bytes()).unwrap(), 34.4);
        assert_eq!(parse_angle(&[0, 0, 0, 0]).unwrap(), 0.0);
        assert!(parse_angle(&[0, 0, 0]).is_err());
    }

    #[test]
    fn replies_and_the_big_endian_challenge() {
        assert_eq!(
            Reply::parse(&[0x03, 0x10, 0xC2, 0xC3]),
            Reply::Challenge(0xC2C3)
        );
        assert_eq!(Reply::parse(&[0x03, 0x11, 0xFF]), Reply::Accepted);
        assert_eq!(Reply::parse(&[0x03, 0x11, 0xFE]), Reply::Refused);
        assert_eq!(Reply::parse(&[0x03]), Reply::Other);
        assert_eq!(Reply::parse(&[0x02, 0x02]), Reply::Other);
    }

    /// The table is pycycling's file as recorded in the manifest, and the
    /// answer takes the two bytes at twice the challenge.
    #[test]
    fn the_answer_table_is_the_recorded_file() {
        assert_eq!(CHALLENGE_TABLE.len(), 131_072);
        // The first bytes of the file (`xxd`: 9696 969f 9618 …).
        assert_eq!(&CHALLENGE_TABLE[..6], &[0x96, 0x96, 0x96, 0x9F, 0x96, 0x18]);
        assert_eq!(answer(0), [0x03, 0x11, 0x96, 0x96]);
        assert_eq!(answer(1), [0x03, 0x11, 0x96, 0x9F]);
        assert_eq!(answer(2), [0x03, 0x11, 0x96, 0x18]);
        assert!(TABLE_NOTICE.contains("Copyright (c) 2020 Zachary Bull"));
        assert!(TABLE_NOTICE.contains("MIT License"));
        let last = answer(u16::MAX);
        assert_eq!(&last[2..], &CHALLENGE_TABLE[131_070..]);
    }
}
