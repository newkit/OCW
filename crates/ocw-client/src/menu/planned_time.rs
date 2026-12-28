//! When a planned ride is, in words (spec 3.2.8 stage 7): the server sends
//! instants, the rider reads the clock of the own computer. The offset is
//! taken at the ride's own instant, so a ride after a clock change is right
//! before it too; "in 19 h" counts the hours that really pass.

use ocw_sky::calendar::{Date, MONTHS, WEEKDAYS, from_day_number, weekday};
use ocw_sky::time::{MS_PER_DAY, MS_PER_MINUTE, UnixMs};
use ocw_sky::zone::Zone;

/// The computer's time zone.
#[derive(Debug, Clone)]
pub enum LocalZone {
    /// Known by name: its abbreviation can be said ("CET").
    Named(Zone),
    /// Only the offset (s) at an instant (Unix s) is known.
    Offset(fn(i64) -> i32),
}

impl Default for LocalZone {
    fn default() -> Self {
        Self::Named(Zone::utc())
    }
}

impl LocalZone {
    /// The zone `id`, if the computer's own clock (`offset`: s at Unix s)
    /// agrees with it round `now` in every season; else the clock.
    pub fn new(id: Option<&str>, offset: fn(i64) -> i32, now: UnixMs) -> Self {
        let named = id.and_then(|id| Zone::get(id).ok()).filter(|z| {
            (0..12).all(|m| {
                let t = now + m * 31 * MS_PER_DAY;
                z.offset_s(t) == offset(t.div_euclid(1000))
            })
        });
        named.map_or(Self::Offset(offset), Self::Named)
    }

    pub fn offset_s(&self, ms: UnixMs) -> i32 {
        match self {
            Self::Named(z) => z.offset_s(ms),
            Self::Offset(f) => f(ms.div_euclid(1000)),
        }
    }

    /// "CET", "UTC+5:30".
    pub fn label(&self, ms: UnixMs) -> String {
        if let Self::Named(z) = self {
            let a = z.abbreviation(ms);
            // (Zones without a name of their own: "+03".)
            if a.chars().all(|c| c.is_ascii_alphabetic()) && !a.is_empty() {
                return a;
            }
        }
        let min = self.offset_s(ms) / 60;
        let sign = if min < 0 { '-' } else { '+' };
        match (min.abs() / 60, min.abs() % 60) {
            (0, 0) => "UTC".into(),
            (h, 0) => format!("UTC{sign}{h}"),
            (h, m) => format!("UTC{sign}{h}:{m:02}"),
        }
    }

    fn wall(&self, ms: UnixMs) -> i64 {
        ms + i64::from(self.offset_s(ms)) * 1000
    }

    /// The day (since 1970-01-01) it is here at `ms`.
    pub fn day(&self, ms: UnixMs) -> i64 {
        self.wall(ms).div_euclid(MS_PER_DAY)
    }

    /// "10:00".
    pub fn clock(&self, ms: UnixMs) -> String {
        let m = self.wall(ms).rem_euclid(MS_PER_DAY) / MS_PER_MINUTE;
        format!("{:02}:{:02}", m / 60, m % 60)
    }

    /// "today 18:00", "Sat 10:00" within the week, "Wed 30 Dec, 18:30" (with
    /// its year when that is far).
    pub fn when(&self, ms: UnixMs, now: UnixMs) -> String {
        let (d, today) = (self.day(ms), self.day(now));
        let clock = self.clock(ms);
        match d - today {
            0 => format!("today {clock}"),
            1..=6 => format!("{} {clock}", day_name(from_day_number(d))),
            _ => format!("{}, {clock}", day_text(d, today)),
        }
    }

    /// The time alone on the same day as `than`, else with its day.
    pub fn clock_beside(&self, ms: UnixMs, than: UnixMs, now: UnixMs) -> String {
        if self.day(ms) == self.day(than) {
            self.clock(ms)
        } else {
            self.when(ms, now)
        }
    }

    /// "in 25 min", "in 2 h 50 min", "in 19 h", "in 3 days"; past: "25 min
    /// ago". The hours are those that really pass; from two days on the days
    /// are counted on the calendar, as the weekday beside them.
    pub fn distance(&self, ms: UnixMs, now: UnixMs) -> String {
        let gone = ms < now;
        // (Ahead a begun minute counts: the ride is not there yet.)
        let min = if gone {
            (now - ms) / MS_PER_MINUTE
        } else {
            (ms - now + MS_PER_MINUTE - 1) / MS_PER_MINUTE
        };
        let days = (self.day(ms) - self.day(now)).abs();
        let long = match min {
            0 => return "now".into(),
            1..=59 => format!("{min} min"),
            60..=179 if min % 60 == 0 => format!("{} h", min / 60),
            60..=179 => format!("{} h {} min", min / 60, min % 60),
            // (48 hours over a clock change can be the next day still.)
            _ if min < 2880 || days < 2 => format!("{} h", (min + 30) / 60),
            _ => format!("{days} days"),
        };
        if gone {
            format!("{long} ago")
        } else {
            format!("in {long}")
        }
    }
}

fn day_name(d: Date) -> &'static str {
    WEEKDAYS[weekday(d) as usize]
}

/// "Wed 30 Dec"; with its year when that is far.
pub fn day_text(day: i64, today: i64) -> String {
    let d = from_day_number(day);
    let year = if (day - today).abs() > 300 {
        format!(" {}", d.0)
    } else {
        String::new()
    };
    let month = &MONTHS[(d.1 - 1) as usize][..3];
    format!("{} {} {month}{year}", day_name(d), d.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS_PER_HOUR: i64 = 60 * MS_PER_MINUTE;

    fn zone(id: &str) -> LocalZone {
        LocalZone::Named(Zone::get(id).unwrap())
    }

    /// An instant of UTC.
    fn utc(y: i32, m: u32, d: u32, h: i64, min: i64) -> UnixMs {
        ocw_sky::time::utc_midnight(y, m, d) + h * MS_PER_HOUR + min * MS_PER_MINUTE
    }

    /// The same ride read in two time zones: each its own clock, day and
    /// abbreviation, the same hours to go.
    #[test]
    fn one_ride_in_two_time_zones() {
        // Fri 1 Jan 2027, 23:30 in Berlin.
        let ride = utc(2027, 1, 1, 22, 30);
        let now = utc(2026, 12, 29, 12, 0);
        let (berlin, tokyo) = (zone("Europe/Berlin"), zone("Asia/Tokyo"));
        assert_eq!(berlin.when(ride, now), "Fri 23:30");
        assert_eq!(berlin.label(ride), "CET");
        assert_eq!(tokyo.when(ride, now), "Sat 07:30");
        assert_eq!(tokyo.label(ride), "JST");
        assert_eq!(tokyo.day(ride), berlin.day(ride) + 1);
        assert_eq!(berlin.distance(ride, now), "in 3 days");
        // No name, and not a whole hour.
        assert_eq!(zone("Asia/Dubai").label(ride), "UTC+4");
        assert_eq!(zone("America/St_Johns").clock(ride), "19:00");
        assert_eq!(LocalZone::Offset(|_| 20_700).label(ride), "UTC+5:45");
        assert_eq!(LocalZone::Offset(|_| -12_600).label(ride), "UTC-3:30");
        assert_eq!(LocalZone::default().label(ride), "UTC");
    }

    /// Across the spring change (Sun 28 Mar 2027, 02:00 → 03:00 in Berlin):
    /// the ride's own offset counts, and one hour less passes.
    #[test]
    fn a_ride_after_the_clock_change() {
        let z = zone("Europe/Berlin");
        // Sat 27 Mar 18:00 CET; Sun 28 Mar 10:00 CEST.
        let (now, ride) = (utc(2027, 3, 27, 17, 0), utc(2027, 3, 28, 8, 0));
        assert_eq!(z.when(ride, now), "Sun 10:00");
        assert_eq!((z.label(now), z.label(ride)), ("CET".into(), "CEST".into()));
        assert_eq!(z.distance(ride, now), "in 15 h");
        // In autumn (Sun 31 Oct 2027, 03:00 → 02:00) one more.
        let (now, ride) = (utc(2027, 10, 30, 16, 0), utc(2027, 10, 31, 9, 0));
        assert_eq!(z.when(ride, now), "Sun 10:00");
        assert_eq!(z.label(ride), "CET");
        assert_eq!(z.distance(ride, now), "in 17 h");
        // Midnight in Berlin is the day there, not in UTC.
        assert_eq!(
            z.when(utc(2027, 7, 1, 22, 0), utc(2027, 7, 1, 20, 0)),
            "Fri 00:00"
        );
    }

    #[test]
    fn near_and_far() {
        let z = LocalZone::default();
        let now = utc(2026, 12, 28, 9, 0);
        assert_eq!(z.when(now + 9 * MS_PER_HOUR, now), "today 18:00");
        assert_eq!(z.when(now + 6 * MS_PER_DAY, now), "Sun 09:00");
        assert_eq!(z.when(now + 7 * MS_PER_DAY, now), "Mon 4 Jan, 09:00");
        assert_eq!(z.when(now - MS_PER_DAY, now), "Sun 27 Dec, 09:00");
        assert_eq!(z.when(now + 400 * MS_PER_DAY, now), "Tue 1 Feb 2028, 09:00");
        let at = |min: i64| z.distance(now + min * MS_PER_MINUTE, now);
        assert_eq!(
            [0, 1, 59, 60, 120, 170, 180, 1140, 2879, 2880, 7200].map(at),
            [
                "now",
                "in 1 min",
                "in 59 min",
                "in 1 h",
                "in 2 h",
                "in 2 h 50 min",
                "in 3 h",
                "in 19 h",
                "in 48 h",
                "in 2 days",
                "in 5 days"
            ]
        );
        assert_eq!([-25, -120].map(at), ["25 min ago", "2 h ago"]);
        assert_eq!(z.distance(now + 1, now), "in 1 min", "not there yet");
        // Mon 09:00: a ride on Thursday evening is three days away, not four.
        let evening = now + 3 * MS_PER_DAY + 14 * MS_PER_HOUR;
        assert_eq!(z.when(evening, now), "Thu 23:00");
        assert_eq!(z.distance(evening, now), "in 3 days");
        // Early on Wednesday, seen late on Monday: the calendar's days begin
        // with the 48th hour.
        let late = now + 14 * MS_PER_HOUR;
        assert_eq!(z.distance(late + 26 * MS_PER_HOUR, late), "in 26 h");
        assert_eq!(z.distance(late + 49 * MS_PER_HOUR, late), "in 3 days");
        // 48 hours over the autumn change that end on the next day.
        let b = zone("Europe/Berlin");
        let night = utc(2027, 10, 29, 22, 30);
        assert_eq!(b.when(night, night), "today 00:30");
        assert_eq!(b.when(night + 48 * MS_PER_HOUR, night), "Sun 23:30");
        assert_eq!(b.distance(night + 48 * MS_PER_HOUR, night), "in 48 h");
        let other = now - 10 * MS_PER_HOUR;
        assert_eq!(z.clock_beside(now, now, now), "09:00");
        assert_eq!(z.clock_beside(other, now, now), "Sun 27 Dec, 23:00");
    }

    /// The system's zone by name only where the computer's clock agrees.
    #[test]
    fn the_name_must_fit_the_clock() {
        fn berlin(s: i64) -> i32 {
            Zone::get("Europe/Berlin").unwrap().offset_s(s * 1000)
        }
        let now = utc(2026, 12, 28, 9, 0);
        let of = |id| LocalZone::new(id, berlin, now).label(now);
        assert_eq!(of(Some("Europe/Berlin")), "CET");
        // West Africa's time is the same in winter only.
        assert_eq!(of(Some("Africa/Lagos")), "UTC+1");
        assert_eq!(of(Some("Nowhere/Town")), "UTC+1");
        assert_eq!(of(None), "UTC+1");
    }
}
