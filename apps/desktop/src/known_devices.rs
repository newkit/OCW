//! Remembered Bluetooth and ANT+ devices (spec §3.4: "paired devices are remembered
//! and reconnected automatically"), kept in the local config file
//! (`ocw.toml [devices]`, spec 3.2.4; the old `devices.toml` is migrated
//! into it), or in the file `--devices-file` names.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::Slot;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownDevice {
    /// Platform Bluetooth identifier (from `devices.scan`).
    pub id: String,
    pub name: String,
    /// What it is (`trainer`, `power`, `cadence`, `hr`;
    /// `ocw_client::menu::devices::Role`), for the Devices page before it
    /// connects. Older files have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// How it is reached: `"ant"` (an ANT+ sensor through the ANT stick,
    /// spec 3.4.1; its id `ant:<type>:<number>:<transmission type>`);
    /// missing = Bluetooth (older files are unchanged).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownDevices {
    /// The device chosen with *Use for heart rate* (spec 14 Phase 17 Q6
    /// (c)): with two straps only its heart rate is used.
    /// It is also the **paired heart-rate sensor** of Settings → Heart-rate
    /// sensor (spec 3.4.2): its heart rate wins over a trainer's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heart_rate: Option<String>,
    /// *Reconnect at start* of the paired heart-rate sensor (spec 3.4.2);
    /// missing = on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hr_reconnect: Option<bool>,
    /// The device chosen with *Use for cadence* (the same rule for a
    /// cadence sensor next to a trainer or power meter, spec 14 Phase 17,
    /// 17E).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cadence: Option<String>,
    /// The trainer chosen with *Use as trainer* (spec 14 Phase 17, 17E:
    /// the Q6 (c) rule for trainers): with two trainers – a BLE one and
    /// an ANT+ FE-C one – only its power counts and only it gets SIM /
    /// ERG.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trainer: Option<String>,
    #[serde(default, rename = "device")]
    pub devices: Vec<KnownDevice>,
}

/// Where the devices are kept: `--devices-file` if it exists, else the
/// default (`ocw.toml [devices]`). Regression: the test machine's kiosk
/// passed a file under /tmp, which a reboot deleted; the app then silently
/// rode the virtual trainer and the trainer on the bike had no effect.
pub fn choose_slot(given: Option<PathBuf>, default: Option<Slot>) -> Option<Slot> {
    match given {
        Some(p) if p.exists() => Some(Slot::File(p)),
        Some(p) => {
            tracing::warn!(missing = %p.display(), fallback = ?default, "--devices-file not found, using the default (ocw.toml [devices])");
            default.or(Some(Slot::File(p)))
        }
        None => default,
    }
}

impl KnownDevices {
    /// Loads the file; a missing file means no devices.
    #[cfg(test)]
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        Self::load_slot(&Slot::File(path.to_path_buf()))
    }

    #[cfg(test)]
    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        self.save_slot(&Slot::File(path.to_path_buf()))
    }

    /// Loads the devices of `slot`; nothing saved means no devices.
    pub fn load_slot(slot: &Slot) -> Result<Self, String> {
        match slot.read()? {
            Some(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", slot.describe())),
            None => Ok(Self::default()),
        }
    }

    pub fn save_slot(&self, slot: &Slot) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        slot.write(&text)
    }

    /// Adds a device or updates its name.
    pub fn remember(&mut self, device: KnownDevice) {
        match self.devices.iter_mut().find(|d| d.id == device.id) {
            Some(d) => d.name = device.name,
            None => self.devices.push(device),
        }
    }

    /// Whether the paired heart-rate sensor connects at the start.
    pub fn hr_reconnects(&self) -> bool {
        self.hr_reconnect != Some(false)
    }

    /// The devices to connect at the start: all remembered ones, but not
    /// the paired heart-rate sensor while *Reconnect at start* is off.
    pub fn at_start(&self) -> Vec<KnownDevice> {
        self.devices
            .iter()
            .filter(|d| self.hr_reconnects() || self.heart_rate.as_deref() != Some(d.id.as_str()))
            .cloned()
            .collect()
    }

    /// Whether a remembered device may give power (a trainer or power
    /// meter, or of unknown kind): else the virtual trainer starts too (a
    /// heart-rate strap alone does not ride).
    pub fn may_give_power(&self) -> bool {
        self.devices
            .iter()
            .any(|d| !matches!(d.kind.as_deref(), Some("hr") | Some("cadence")))
    }

    /// Removes a device by id; returns whether it was known.
    pub fn forget(&mut self, id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| d.id != id);
        if self.heart_rate.as_deref() == Some(id) {
            self.heart_rate = None;
        }
        if self.cadence.as_deref() == Some(id) {
            self.cadence = None;
        }
        if self.trainer.as_deref() == Some(id) {
            self.trainer = None;
        }
        self.devices.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_devices_file_falls_back_to_the_default() {
        let dir = std::env::temp_dir().join(format!("ocw-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let given = dir.join("devices.toml");
        let default = Some(crate::config::ConfigFiles::in_dir(&dir).section("devices"));
        // Missing: the default.
        assert_eq!(choose_slot(Some(given.clone()), default.clone()), default);
        // Present: the given file.
        std::fs::write(&given, "").unwrap();
        assert_eq!(
            choose_slot(Some(given.clone()), default.clone()),
            Some(Slot::File(given.clone()))
        );
        // Nothing given: the default; no default at all: the given path.
        assert_eq!(choose_slot(None, default.clone()), default);
        std::fs::remove_file(&given).unwrap();
        assert_eq!(
            choose_slot(Some(given.clone()), None),
            Some(Slot::File(given))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ocw-known-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_file_is_empty_and_round_trip_works() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("nested/devices.toml");
        assert_eq!(KnownDevices::load(&path).unwrap(), KnownDevices::default());
        let mut k = KnownDevices::default();
        k.remember(KnownDevice {
            id: "hci0/dev_AA_BB".into(),
            name: "KICKR CORE 1234".into(),
            kind: Some("trainer".into()),
            transport: None,
        });
        k.remember(KnownDevice {
            id: "hci0/dev_CC".into(),
            name: "HRM".into(),
            kind: None,
            transport: None,
        });
        k.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[device]]") && text.contains("KICKR CORE 1234"));
        assert!(text.contains("kind = \"trainer\""), "{text}");
        assert_eq!(KnownDevices::load(&path).unwrap(), k);
        // A file of an older version (no kinds) still reads.
        std::fs::write(&path, "[[device]]\nid = \"x\"\nname = \"KICKR\"\n").unwrap();
        assert_eq!(KnownDevices::load(&path).unwrap().devices[0].kind, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remember_updates_and_forget_removes() {
        let mut k = KnownDevices::default();
        let d = |name: &str| KnownDevice {
            id: "x".into(),
            name: name.into(),
            kind: None,
            transport: None,
        };
        k.remember(d("old"));
        k.remember(d("new"));
        assert_eq!(k.devices, vec![d("new")]);
        assert!(k.forget("x"));
        assert!(!k.forget("x"));
        assert!(k.devices.is_empty());
    }

    /// An ANT+ strap is remembered with `transport = "ant"`, the choice of
    /// *Use for heart rate* with it; an old file reads as Bluetooth.
    #[test]
    fn ant_devices_and_the_heart_rate_choice_round_trip() {
        let dir = temp_dir("ant");
        let path = dir.join("devices.toml");
        let mut k = KnownDevices::default();
        k.remember(KnownDevice {
            id: "ant:120:12345:1".into(),
            name: "ANT+ heart rate 12345".into(),
            kind: Some("hr".into()),
            transport: Some("ant".into()),
        });
        k.remember(KnownDevice {
            id: "hci0/dev_AA".into(),
            name: "TICKR".into(),
            kind: Some("hr".into()),
            transport: None,
        });
        k.heart_rate = Some("ant:120:12345:1".into());
        k.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("transport = \"ant\""), "{text}");
        assert!(text.contains("heart_rate = \"ant:120:12345:1\""), "{text}");
        assert_eq!(KnownDevices::load(&path).unwrap(), k);
        // Forgetting the chosen one drops the choice.
        assert!(k.forget("ant:120:12345:1"));
        assert_eq!(k.heart_rate, None);
        // In ocw.toml's [devices] section too.
        let files = crate::config::ConfigFiles::in_dir(&dir);
        let slot = files.section("devices");
        k.heart_rate = Some("hci0/dev_AA".into());
        k.save_slot(&slot).unwrap();
        assert_eq!(KnownDevices::load_slot(&slot).unwrap(), k);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Settings → Trainer → Heart-rate sensor (spec 3.4.2): the paired sensor and
    /// *Reconnect at start* round-trip through ocw.toml [devices]; off
    /// leaves only it out at the start; a strap alone gives no power.
    #[test]
    fn the_paired_heart_rate_sensor_and_reconnect_round_trip() {
        let dir = temp_dir("hr-pair");
        let slot = crate::config::ConfigFiles::in_dir(&dir).section("devices");
        let mut k = KnownDevices::default();
        k.remember(KnownDevice {
            id: "ant:120:23456:1".into(),
            name: "ANT+ heart rate 23456".into(),
            kind: Some("hr".into()),
            transport: Some("ant".into()),
        });
        k.heart_rate = Some("ant:120:23456:1".into());
        assert!(k.hr_reconnects(), "on by default");
        assert_eq!(k.at_start().len(), 1);
        assert!(
            !k.may_give_power(),
            "a strap alone: the virtual trainer too"
        );
        k.hr_reconnect = Some(false);
        k.save_slot(&slot).unwrap();
        let text = std::fs::read_to_string(dir.join("ocw.toml")).unwrap();
        assert!(text.contains("hr_reconnect = false"), "{text}");
        let back = KnownDevices::load_slot(&slot).unwrap();
        assert_eq!(back, k);
        assert!(back.at_start().is_empty(), "not reconnected at the start");
        // A trainer next to it still connects; an unknown kind may give power.
        k.remember(KnownDevice {
            id: "hci0/dev_AA".into(),
            name: "Made-up trainer".into(),
            kind: None,
            transport: None,
        });
        assert_eq!(k.at_start().len(), 1);
        assert!(k.may_give_power());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_file_is_an_error() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("devices.toml");
        std::fs::write(&path, "[[device]]\nid = 3").unwrap();
        assert!(KnownDevices::load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
