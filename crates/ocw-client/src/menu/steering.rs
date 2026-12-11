//! Settings → Devices → Steering (spec 3.2.1 *Devices*, 3.4.3; decision of
//! 2026-12-11: one Devices menu), Bevy-free and shared by both apps: the
//! steering plate (an Elite Sterzo Smart), its state, the front-wheel
//! angle now and its battery; *Calibrate* (the guided calibration),
//! *Centre now*, the settings *Sensitivity*, *Dead zone* and *Invert*,
//! *Connect* and *Disconnect and forget*; without a plate *No steering
//! device* and the search.
//!
//! [`fill`] builds [`SteeringInfo`] from the Devices list (the plate the
//! search found, role *steering*) and the ride client's
//! [`Steerer`](crate::steering::Steerer) (link, angle, battery,
//! calibration); `ocw_ui::menu` calls it for the Devices pages. Every row
//! is a console line (`devices.scan`, `devices.connect <id>`,
//! `steer.forget [<id>]`, `steer.calibrate start|cancel`, `steer.centre`,
//! `set steering.*`).

use super::devices::{DevicesInfo, Link, Role, battery_low, battery_text};
use super::pages::{Activate, Row, info_row, setting_row, short_label};
use crate::settings::Settings;
use crate::steering::{
    SETTING_DEAD_ZONE, SETTING_INVERT, SETTING_SENSITIVITY, SteerLink, Steerer, WizardState,
};

/// The page's note.
pub const NOTE: &str = "Steer with the bars on a steering plate (Elite Sterzo Smart). Calibrate it once; Search for devices finds it.";

/// The steering plate as the Devices pages show it ([`fill`]; the default:
/// none).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SteeringInfo {
    /// The steering plate in use or remembered (`None`: none yet).
    pub device: Option<SteeringDevice>,
    /// Why steering plates cannot be used here (`None`: they can), e.g.
    /// "no Web Bluetooth in this browser".
    pub unavailable: Option<String>,
    /// The guided calibration runs (the row cancels it).
    pub calibrating: bool,
    /// The calibration's prompt while it runs, else the last result
    /// ("Calibrated: centre +0.4 deg, …", "Calibration failed: …").
    pub calibration: Option<String>,
    /// The connected plate has a stored calibration.
    pub calibrated: bool,
}

/// One steering plate.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SteeringDevice {
    /// The platform's id (`devices.connect <id>`); empty for a plate the
    /// Devices list does not have (the simulated one, `dev.steer`).
    pub id: String,
    /// "Elite Sterzo Smart 1234".
    pub name: String,
    pub link: Link,
    /// The ride's view of the angles ("steering", "Steering lost").
    pub state: Option<String>,
    /// The front-wheel angle now (degrees, + right), while angles arrive.
    pub angle_deg: Option<f32>,
    /// Its battery (%), if it tells.
    pub battery: Option<u8>,
    /// In the remembered devices.
    pub remembered: bool,
}

/// "connected" / "searching" / "not connected" (the Devices page's short
/// state of any device).
pub fn link_short(link: &Link) -> &'static str {
    match link {
        Link::Connected(_) => "connected",
        Link::Connecting | Link::Reconnecting | Link::Failed(_) => "searching",
        Link::Idle => "not connected",
    }
}

/// "-3.5°" (one decimal), "-" without an angle.
pub fn angle_text(deg: Option<f32>) -> String {
    match deg {
        Some(a) => format!("{a:+.1}°"),
        None => "-".into(),
    }
}

/// Fills [`DevicesInfo::steering`] from the Devices list (the plate the
/// search found or remembered) and the ride client's plate (`steerer` at
/// app time `now_s`; `None`: no ride).
pub fn fill(info: &mut DevicesInfo, steerer: Option<&Steerer>, now_s: f64) {
    let entry = info
        .entries
        .iter()
        .filter(|e| e.role == Role::Steering && (e.remembered || e.link.running()))
        .max_by_key(|e| (matches!(e.link, Link::Connected(_)), e.link.running()))
        .cloned();
    let out = steerer.map(|s| s.output(now_s));
    let live = out.is_some_and(|o| matches!(o.link, SteerLink::Live | SteerLink::Holding));
    let seen = out.is_some_and(|o| o.link != SteerLink::Off);
    let device = match entry {
        Some(e) => Some(SteeringDevice {
            battery: steerer
                .and_then(|s| s.info().battery_pct)
                .or_else(|| info.battery(&e.id)),
            id: e.id,
            name: e.name,
            link: e.link,
            state: None,
            angle_deg: None,
            remembered: e.remembered,
        }),
        // A plate the list does not have (the simulated one): its angles.
        None if seen => Some(SteeringDevice {
            name: match steerer.and_then(|s| s.info().serial) {
                Some(sn) => format!("Steering plate {sn}"),
                None => "Steering plate".into(),
            },
            link: if live {
                Link::Connected("steering plate".into())
            } else {
                Link::Reconnecting
            },
            battery: steerer.and_then(|s| s.info().battery_pct),
            ..Default::default()
        }),
        None => None,
    };
    info.steering.device = device.map(|mut d| {
        if let Some(o) = out
            && o.link != SteerLink::Off
        {
            d.state = Some(o.link.text().to_owned());
            if live {
                d.angle_deg = Some(o.delta_deg as f32);
            }
        }
        d
    });
    if let Some(s) = steerer {
        info.steering.calibrating = s.calibrating();
        info.steering.calibration = s.calibration_state().map(|c| c.text());
        info.steering.calibrated = s.calibration().is_some();
        // A finished calibration counts at once (the plate without a
        // serial keeps it for this ride only).
        if matches!(s.calibration_state(), Some(WizardState::Done(_))) {
            info.steering.calibrated = true;
        }
    }
}

/// The Devices page's *Steering* value: "Sterzo, connected, +2.0°",
/// "not set".
pub fn summary(info: &SteeringInfo) -> String {
    let Some(d) = &info.device else {
        return "not set".into();
    };
    let mut parts = vec![short_label(&d.name, 16), link_short(&d.link).to_owned()];
    if let Some(a) = d.angle_deg {
        parts.push(angle_text(Some(a)));
    }
    if battery_low(d.battery) {
        parts.push("battery low".into());
    }
    parts.join(", ")
}

/// The Steering page's rows without its settings ([`settings_rows`]).
pub fn rows(info: &SteeringInfo, search: Row) -> Vec<Row> {
    let Some(d) = &info.device else {
        let mut out = vec![info_row("No steering device", None)];
        match &info.unavailable {
            Some(why) => out.push(Row {
                label: "Search for devices".into(),
                value: Some(short_label(why, 32)),
                left: None,
                right: None,
                confirm: Some(Activate::Disabled),
            }),
            None => out.push(search),
        }
        return out;
    };
    let state = d.state.as_deref().unwrap_or(link_short(&d.link));
    let mut out = vec![
        info_row(&short_label(&d.name, 24), Some(short_label(state, 28))),
        info_row("Angle", Some(angle_text(d.angle_deg))),
    ];
    if let Some(b) = d.battery {
        out.push(info_row("Battery", Some(battery_text(b))));
    }
    // The guided calibration (straight, full left, full right).
    if info.calibrating {
        // The prompt is in the status line (a value would wrap the row).
        out.push(Row::action(
            "Cancel the calibration",
            "steer.calibrate cancel",
        ));
    } else {
        let mut r = Row::action("Calibrate", "steer.calibrate start");
        r.value = Some(
            match (&info.calibration, info.calibrated) {
                (Some(c), _) if c.starts_with("Calibration failed") => "failed, again",
                (_, true) => "calibrated",
                (_, false) => "not yet",
            }
            .into(),
        );
        out.push(r);
    }
    out.push(Row::action("Centre now", "steer.centre"));
    if !d.id.is_empty() && matches!(d.link, Link::Idle | Link::Failed(_)) {
        out.push(Row::action("Connect", format!("devices.connect {}", d.id)));
    }
    out.push(Row {
        label: "Disconnect and forget".into(),
        value: None,
        left: None,
        right: None,
        confirm: Some(Activate::Command(if d.id.is_empty() {
            "steer.forget".into()
        } else {
            format!("steer.forget {}", d.id)
        })),
    });
    out
}

/// The Steering page's settings rows (after the plate's rows).
pub fn settings_rows(settings: &Settings) -> Vec<Row> {
    vec![
        setting_row(settings, SETTING_SENSITIVITY, "Sensitivity (%)"),
        setting_row(settings, SETTING_DEAD_ZONE, "Dead zone (deg)"),
        setting_row(settings, SETTING_INVERT, "Invert"),
    ]
}

/// The status line over the Steering page: the calibration's prompt while
/// it runs, else the plate's state.
pub fn status(info: &SteeringInfo) -> Option<String> {
    if info.calibrating {
        return info.calibration.as_ref().map(|c| short_label(c, 60));
    }
    let d = info.device.as_ref()?;
    let state = d.state.clone().unwrap_or_else(|| d.link.text());
    Some(short_label(&format!("{}: {state}", d.name), 60))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::devices::Entry;
    use ocw_devices::DeviceEvent;
    use std::time::Duration;

    fn search() -> Row {
        Row::action("Search for devices", "devices.scan")
    }

    fn plate(link: Link) -> Entry {
        Entry {
            id: "hci0/dev_00_00_00_00_00_42".into(),
            name: "STERZO 0042".into(),
            role: Role::Steering,
            rssi: Some(-55),
            link,
            remembered: true,
            heart_rate: None,
            cadence: None,
            reading: None,
            calibration: None,
            trainer: None,
        }
    }

    fn labels(r: &[Row]) -> Vec<&str> {
        r.iter().map(|r| r.label.as_str()).collect()
    }

    #[test]
    fn without_a_device_the_page_offers_the_search_and_the_settings() {
        let mut info = DevicesInfo::default();
        fill(&mut info, None, 0.0);
        let r = rows(&info.steering, search());
        assert_eq!(labels(&r), ["No steering device", "Search for devices"]);
        assert_eq!(r[1].confirm, Some(Activate::Command("devices.scan".into())));
        assert_eq!(summary(&info.steering), "not set");
        assert_eq!(status(&info.steering), None);
        let s = settings_rows(&Settings::default());
        assert_eq!(labels(&s), ["Sensitivity (%)", "Dead zone (deg)", "Invert"]);
        assert_eq!(s[0].value.as_deref(), Some("100"));
        assert_eq!(s[1].value.as_deref(), Some("2.5"));
        assert_eq!(
            s[2].confirm,
            Some(Activate::Command("set steering.invert on".into()))
        );
        // Where there is no way to reach one, the row says why.
        let none = SteeringInfo {
            unavailable: Some("no Web Bluetooth in this browser".into()),
            ..Default::default()
        };
        assert_eq!(rows(&none, search())[1].confirm, Some(Activate::Disabled));
    }

    #[test]
    fn a_live_plate_shows_its_angle_battery_and_calibration() {
        let mut info = DevicesInfo {
            entries: vec![plate(Link::Connected("Elite Sterzo Smart".into()))],
            ..Default::default()
        };
        let mut st = Steerer::new();
        st.on_event(&DeviceEvent::Steering {
            angle_deg: 5.0,
            timestamp: Duration::from_secs_f64(1.0),
        });
        st.tick(1.0);
        fill(&mut info, Some(&st), 1.0);
        let d = info.steering.device.as_ref().unwrap();
        assert_eq!(d.state.as_deref(), Some("steering"));
        let a = d.angle_deg.unwrap();
        assert!(a > 0.0, "{a}");
        let r = rows(&info.steering, search());
        assert_eq!(
            labels(&r),
            [
                "STERZO 0042",
                "Angle",
                "Calibrate",
                "Centre now",
                "Disconnect and forget"
            ]
        );
        assert_eq!(r[2].value.as_deref(), Some("not yet"));
        assert_eq!(
            r[2].confirm,
            Some(Activate::Command("steer.calibrate start".into()))
        );
        assert_eq!(r[3].confirm, Some(Activate::Command("steer.centre".into())));
        assert_eq!(
            r[4].confirm,
            Some(Activate::Command(
                "steer.forget hci0/dev_00_00_00_00_00_42".into()
            ))
        );
        assert!(summary(&info.steering).starts_with("STERZO 0042, connected, +"));
        // Calibrating: the row cancels, the status line has the prompt.
        st.start_calibration().unwrap();
        fill(&mut info, Some(&st), 1.0);
        let r = rows(&info.steering, search());
        assert_eq!(r[2].label, "Cancel the calibration");
        assert!(
            status(&info.steering)
                .unwrap()
                .starts_with("Hold the bars straight")
        );
        // A low battery: the warning on the page and in the summary.
        info.steering.device.as_mut().unwrap().battery = Some(12);
        let r = rows(&info.steering, search());
        assert!(
            r.iter()
                .any(|r| r.value.as_deref() == Some("12 %, low: charge it"))
        );
        assert!(summary(&info.steering).ends_with("battery low"));
    }

    #[test]
    fn a_remembered_plate_not_connected_offers_connect_and_the_simulated_one_shows() {
        let mut info = DevicesInfo {
            entries: vec![plate(Link::Idle)],
            ..Default::default()
        };
        fill(&mut info, Some(&Steerer::new()), 0.0);
        let r = rows(&info.steering, search());
        assert!(r.iter().any(|r| r.label == "Connect"
            && r.confirm
                == Some(Activate::Command(
                    "devices.connect hci0/dev_00_00_00_00_00_42".into()
                ))));
        assert_eq!(summary(&info.steering), "STERZO 0042, not connected");
        // Only found by a search (not remembered, not running): not set.
        info.entries[0].remembered = false;
        fill(&mut info, Some(&Steerer::new()), 0.0);
        assert_eq!(info.steering.device, None);
        // The simulated plate (`dev.steer`): no list entry, its angles.
        let mut st = Steerer::new();
        st.on_sample(-4.0, 2.0);
        st.tick(2.0);
        fill(&mut info, Some(&st), 2.0);
        let d = info.steering.device.as_ref().unwrap();
        assert_eq!(d.name, "Steering plate");
        assert!(d.id.is_empty());
        let r = rows(&info.steering, search());
        assert_eq!(
            r.last().unwrap().confirm,
            Some(Activate::Command("steer.forget".into()))
        );
    }
}
