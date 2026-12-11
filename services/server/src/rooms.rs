//! Rooms (spec 6.2 *Rooms*): one server process runs its default room
//! `main` – the session of its options – and may run more, each a
//! [`GameServer`](crate::GameServer) of its own with its own world, route,
//! riders, bots, clock, weather and voice room. A client names the room in
//! its Hello (`Hello.room`, none: `main`); the join info lists the rooms
//! (`rooms[]`) and answers for one with `/join.json?room=ID`.
//!
//! Rooms besides `main` come from the server's options (`--room`) or from
//! a hosted server's [`RoomControl`] (its scheduled rides), at most
//! `--max-rooms` at once.

use std::time::Duration;

pub use crate::MAIN_ROOM;

/// The longest room id.
pub const MAX_ID_LEN: usize = 40;

/// How many rooms besides `main` a server runs at most, by default.
pub const DEFAULT_MAX_ROOMS: usize = 4;

/// What a room is to ride (a room besides `main`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSpec {
    /// What clients name: `[a-z0-9-]`, 1 – 40 characters, not `main`.
    pub id: String,
    /// What riders see (the id when none was given).
    pub title: String,
    /// The world as `--world` takes it (a package path or a cached id).
    pub world: String,
    /// A route of the package (none: a free ride).
    pub route: Option<String>,
    /// When its ride starts (Unix s), shown in the join info.
    pub starts_at_unix_s: Option<i64>,
    /// Server-side test riders (none: as `main`).
    pub bots: Option<u32>,
}

impl RoomSpec {
    /// `ID=WORLD` or `ID=WORLD#ROUTE` (`--room`).
    pub fn parse_option(s: &str) -> Result<Self, String> {
        let (id, rest) = s
            .split_once('=')
            .ok_or("expected ID=WORLD or ID=WORLD#ROUTE")?;
        check_id(id)?;
        let (world, route) = match rest.rsplit_once('#') {
            Some((w, r)) if !r.is_empty() => (w, Some(r.to_owned())),
            _ => (rest.trim_end_matches('#'), None),
        };
        if world.is_empty() {
            return Err("the room needs a world (ID=WORLD)".into());
        }
        Ok(Self {
            id: id.to_owned(),
            title: id.to_owned(),
            world: world.to_owned(),
            route,
            starts_at_unix_s: None,
            bots: None,
        })
    }
}

/// Whether `id` may name a room besides `main`.
pub fn check_id(id: &str) -> Result<(), String> {
    if id == MAIN_ROOM {
        return Err("`main` is the server's own room".into());
    }
    if id.is_empty()
        || id.len() > MAX_ID_LEN
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(format!(
            "a room id is 1 – {MAX_ID_LEN} of a – z, 0 – 9 and -: {id:?}"
        ));
    }
    Ok(())
}

/// What a [`RoomControl`] tells the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomOrder {
    /// Open this room (its world is loaded first; refused – in the log –
    /// when its id runs already or `--max-rooms` rooms run).
    Open(RoomSpec),
    /// Close this room: its riders get `reason` and are disconnected.
    Close { id: String, reason: String },
}

/// Whether a room takes riders yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomState {
    /// Its world is being loaded.
    Loading,
    /// Riders may join.
    Open,
}

impl RoomState {
    /// The join info's word for it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Open => "open",
        }
    }
}

/// A room besides `main` as it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomStatus {
    pub spec: RoomSpec,
    pub state: RoomState,
    /// The world it rides (when open).
    pub world: Option<crate::cli::JoinWorld>,
    /// Riders (people) in it.
    pub riders: usize,
    /// Its tick's mean work over the last second.
    pub mean_tick: Duration,
}

/// Opens and closes rooms (a hosted server's scheduled rides): asked once
/// a second with the rooms that run besides `main`.
pub trait RoomControl: Send {
    fn poll(&mut self, rooms: &[RoomStatus]) -> Vec<RoomOrder>;
}

/// The connection ids of the `n`th room opened in this process (`main`
/// is 0): ranges that never meet (spec 6.2 *Rooms*).
pub fn connection_base(n: u64) -> u64 {
    n << 40
}

/// A room's voice room: its own LiveKit rooms beside `main`'s (spec §7:
/// `ocw-INSTANCE-ROOM`).
pub fn voice_for(main: &crate::voice::VoiceConfig, room: &str) -> crate::voice::VoiceConfig {
    let mut v = main.clone();
    v.instance = format!("{}-{room}", main.instance);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_options_and_ids() {
        let r = RoomSpec::parse_option("sunday-ride=liechtenstein@10#Vaduz Loop").unwrap();
        assert_eq!(
            (r.id.as_str(), r.world.as_str(), r.route.as_deref()),
            ("sunday-ride", "liechtenstein@10", Some("Vaduz Loop"))
        );
        assert_eq!(r.title, "sunday-ride");
        let r = RoomSpec::parse_option("b=/srv/worlds/x.ocwpkg").unwrap();
        assert_eq!((r.world.as_str(), r.route), ("/srv/worlds/x.ocwpkg", None));
        for bad in ["main=x", "=x", "Big=x", "a b=x", "a", "a=", "a=#r"] {
            assert!(RoomSpec::parse_option(bad).is_err(), "{bad}");
        }
        assert!(check_id(&"a".repeat(MAX_ID_LEN)).is_ok());
        assert!(check_id(&"a".repeat(MAX_ID_LEN + 1)).is_err());
    }

    #[test]
    fn rooms_never_share_connection_ids_or_voice_rooms() {
        assert!(connection_base(1) > u64::from(u32::MAX));
        assert_ne!(connection_base(1), connection_base(2));
        let main = crate::voice::VoiceConfig::new("wss://voice.example.org", "key", "secret");
        let room = voice_for(&main, "sunday-ride");
        assert_eq!(room.instance, format!("{}-sunday-ride", main.instance));
        assert_ne!(room.session_room(), main.session_room());
    }
}
