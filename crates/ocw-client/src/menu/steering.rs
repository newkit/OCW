//! Settings → Devices → Steering (spec 3.2.1 *Devices*, decision of
//! 2026-12-11: one Devices menu), Bevy-free and shared by both apps: the
//! steering device (an Elite Sterzo Smart), its state, the angle now and
//! its battery; connect, forget, and the search when there is none.
//!
//! The menu frame only: the device layer that finds and runs a steering
//! device fills [`SteeringInfo`] (`DevicesInfo::steering`) – until then
//! the page says *No steering device* and offers the search. Every row is
//! a console line (`devices.scan`, `devices.connect <id>`,
//! `devices.forget <id>`), the same path as the other devices.

use super::devices::{Link, battery_low, battery_text};
use super::pages::{Activate, Row, info_row, short_label};

/// The page's note.
pub const NOTE: &str = "Steer with a steering device on the front wheel (Elite Sterzo Smart). Search for devices finds it.";

/// The steering device as the Devices pages show it (filled by the app's
/// device layer; the default: none).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SteeringInfo {
    /// The steering device in use or remembered (`None`: none yet).
    pub device: Option<SteeringDevice>,
    /// Why steering devices cannot be used here (`None`: they can), e.g.
    /// "no Web Bluetooth in this browser".
    pub unavailable: Option<String>,
}

/// One steering device.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SteeringDevice {
    /// The platform's id (`devices.connect <id>`, `devices.forget <id>`).
    pub id: String,
    /// "Elite Sterzo Smart 1234".
    pub name: String,
    pub link: Link,
    /// The steering angle now (degrees, + right), while connected.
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

/// The Devices page's *Steering* value: "Sterzo, connected, +2.0°",
/// "not set".
pub fn summary(info: &SteeringInfo) -> String {
    let Some(d) = &info.device else {
        return "not set".into();
    };
    let mut parts = vec![short_label(&d.name, 16), link_short(&d.link).to_owned()];
    if matches!(d.link, Link::Connected(_))
        && let Some(a) = d.angle_deg
    {
        parts.push(angle_text(Some(a)));
    }
    if battery_low(d.battery) {
        parts.push("battery low".into());
    }
    parts.join(", ")
}

/// The Steering page's rows.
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
    let mut out = vec![
        info_row(&short_label(&d.name, 24), Some(link_short(&d.link).into())),
        info_row("State", Some(short_label(&d.link.text(), 40))),
        info_row("Angle", Some(angle_text(d.angle_deg))),
    ];
    if let Some(b) = d.battery {
        out.push(info_row("Battery", Some(battery_text(b))));
    }
    if matches!(d.link, Link::Idle | Link::Failed(_)) {
        out.push(Row::action("Connect", format!("devices.connect {}", d.id)));
    }
    if d.remembered || d.link.running() {
        out.push(Row {
            label: "Disconnect and forget".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Command(format!("devices.forget {}", d.id))),
        });
    }
    out
}

/// The status line over the Steering page.
pub fn status(info: &SteeringInfo) -> Option<String> {
    let d = info.device.as_ref()?;
    Some(short_label(&format!("{}: {}", d.name, d.link.text()), 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search() -> Row {
        Row::action("Search for devices", "devices.scan")
    }

    #[test]
    fn without_a_device_the_page_offers_the_search() {
        let info = SteeringInfo::default();
        let r = rows(&info, search());
        assert_eq!(r[0].label, "No steering device");
        assert_eq!(r[1].label, "Search for devices");
        assert_eq!(r[1].confirm, Some(Activate::Command("devices.scan".into())));
        assert_eq!(summary(&info), "not set");
        assert_eq!(status(&info), None);
        // Where there is no way to reach one, the row says why.
        let none = SteeringInfo {
            unavailable: Some("no Web Bluetooth in this browser".into()),
            ..Default::default()
        };
        let r = rows(&none, search());
        assert_eq!(r[1].confirm, Some(Activate::Disabled));
    }

    #[test]
    fn a_connected_device_shows_its_angle_and_battery() {
        let mut info = SteeringInfo {
            device: Some(SteeringDevice {
                id: "ble:sterzo".into(),
                name: "Elite Sterzo Smart 0042".into(),
                link: Link::Connected("Sterzo".into()),
                angle_deg: Some(-3.46),
                battery: Some(64),
                remembered: true,
            }),
            unavailable: None,
        };
        let r = rows(&info, search());
        let labels: Vec<&str> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Elite Sterzo Smart 0042",
                "State",
                "Angle",
                "Battery",
                "Disconnect and forget"
            ]
        );
        assert_eq!(r[2].value.as_deref(), Some("-3.5°"));
        assert_eq!(r[3].value.as_deref(), Some("64 %"));
        assert_eq!(
            r[4].confirm,
            Some(Activate::Command("devices.forget ble:sterzo".into()))
        );
        assert_eq!(summary(&info), "Elite Sterzo ..., connected, -3.5°");
        // Low battery: a warning on the page and in the summary.
        let d = info.device.as_mut().unwrap();
        d.battery = Some(12);
        d.link = Link::Idle;
        let r = rows(&info, search());
        assert!(
            r.iter()
                .any(|r| r.value.as_deref() == Some("12 %, low: charge it"))
        );
        assert!(r.iter().any(|r| r.label == "Connect"));
        assert!(summary(&info).ends_with("not connected, battery low"));
    }
}
