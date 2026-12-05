//! `OCW_AUDIO`: may this process open real audio devices? (spec 11.4
//! *Tests are local and self-contained*.)
//!
//! Automated tests and test runs never play sound on a real speaker and
//! never open a real microphone: on 2026-12-05 a build account's PipeWire
//! had found an AirPlay speaker on the LAN and made it the default output,
//! so test rides played there. Every script that starts an app
//! (`scripts/remote.sh run`, `drive.sh`, the test scripts) exports
//! `OCW_AUDIO=off`; the apps then use their null backends (the desktop's
//! game sounds as with `--no-audio`, voice and the echo test without cpal
//! streams). Only an explicit `OCW_AUDIO=on` (a deliberate audio hardware
//! test) or no variable at all (a rider's own run) opens devices.
//!
//! Pure: on `wasm32-unknown-unknown` the variable is never set (the
//! browser tests mute Chromium with `--mute-audio` instead).

/// The environment variable's name.
pub const ENV: &str = "OCW_AUDIO";

/// Whether a value of `OCW_AUDIO` turns the audio devices off: `off`, `0`,
/// `false`, `no`, `none`, `null` (any case, spaces trimmed). Anything else
/// – unset, empty, `on` – leaves them on.
pub fn off_value(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no" | "none" | "null"
        )
    })
}

/// Whether this process must not open audio devices (`OCW_AUDIO=off`).
pub fn devices_off() -> bool {
    off_value(std::env::var(ENV).ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_values_turn_the_devices_off() {
        for v in ["off", "OFF", " Off ", "0", "false", "no", "none", "null"] {
            assert!(off_value(Some(v)), "{v:?}");
        }
    }

    #[test]
    fn unset_empty_and_on_leave_them_on() {
        assert!(!off_value(None));
        for v in ["", "on", "1", "true", "device"] {
            assert!(!off_value(Some(v)), "{v:?}");
        }
    }
}
