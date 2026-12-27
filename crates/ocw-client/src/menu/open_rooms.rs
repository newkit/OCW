//! The start room's *Open rooms* (spec 3.2.8 stage 5): the rooms of the
//! public server that are open now, for the page, a room's card, the row of
//! the room's list and the board on the wall. Bevy-free, the same for both
//! apps; the fetches are `ocw_ui::rooms`'.
//!
//! What the server says of a room: its name, its place, its route's name,
//! its riders, whether it is full. It does not say how long a route is or
//! how many riders fit: the card says so instead of guessing.
//!
//! Names are a server's: [`ocw_render::font::readable`] leaves what the app
//! can show, and every line is cut to its place.

use std::cmp::Reverse;

use ocw_render::menu::RowIcon;
use ocw_render::room_board::{BOARD_NAME_CHARS, BOARD_ROOMS, Board, BoardRiders, BoardRow};

use super::model::Platform;
use super::pages::{Activate, Page, Row};
use super::rooms::join_there;
use crate::public::{JoinInfo, RoomInfo};

/// The console line that asks the server for its rooms now.
pub const ASK_COMMAND: &str = "room.ask";
/// The label of the row that runs it.
pub const TRY_AGAIN: &str = "Try again";
/// The label of the card's first row.
pub const JOIN: &str = "Join";
const WITH_A_LINK: &str = "Join with a link";
const HOST: &str = "Host a ride";
/// The longest name in a row of the list, and over a card (characters).
pub const NAME_CHARS: usize = 20;
const TITLE_CHARS: usize = 40;
/// A card's line: the fact's name, and what it says beside it (characters of
/// the monospaced font; the narrow panel has room for 31).
const FACT_CHARS: usize = 8;
const SAYS_CHARS: usize = 23;
/// The rooms that closed which are still known by name (an open card says
/// so).
const GONE_KEPT: usize = 32;

/// What is known of the server's rooms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Known {
    /// `net.public_server` is off: nobody is asked.
    Off,
    /// Asked, no answer yet.
    #[default]
    Asking,
    Here,
    /// The last try had no answer.
    Offline,
}

/// A room as the app shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub id: String,
    /// Which card is its ([`Page::OpenRoom`]).
    pub key: u32,
    pub name: String,
    pub place: String,
    /// The route everybody rides; empty: a free ride.
    pub route: String,
    /// `None`: the server does not say.
    pub riders: Option<usize>,
    pub full: bool,
}

/// The rooms, as last answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenRooms {
    pub known: Known,
    /// When the server answered last ("14:32"); empty: not yet.
    pub seen: String,
    /// *Try again* was chosen and is not answered yet.
    trying: bool,
    /// The open ones, in the page's order.
    rooms: Vec<Room>,
    /// Those that were open before.
    gone: Vec<Room>,
}

/// The card of a room by its id (FNV-1a): the page's name is a number.
pub fn key_of(id: &str) -> u32 {
    id.bytes().fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// "Sunday ride…": cut to `chars`.
pub(super) fn cut(s: &str, chars: usize) -> String {
    if s.chars().count() <= chars {
        return s.to_owned();
    }
    let head: String = s.chars().take(chars - 1).collect();
    format!("{}…", head.trim_end())
}

fn riders_text(n: usize) -> String {
    match n {
        1 => "1 rider".into(),
        1000.. => "999+ riders".into(),
        n => format!("{n} riders"),
    }
}

impl Room {
    fn of(r: &RoomInfo) -> Self {
        use ocw_render::font::readable;
        let name = match readable(&r.name()) {
            n if n.is_empty() => format!("Room {}", r.id),
            n => n,
        };
        let place = r.start.as_ref().and_then(|s| s.name.as_deref());
        // A route whose name cannot be shown is still a route.
        let route = r.route.as_deref().map(|r| match readable(r) {
            n if n.is_empty() => "a route".into(),
            n => n,
        });
        Self {
            key: key_of(&r.id),
            name,
            place: place.map(readable).unwrap_or_default(),
            route: route.unwrap_or_default(),
            riders: r.riders,
            full: r.full,
            id: r.id.clone(),
        }
    }

    /// The place in the list: those with riders first, the empty ones at
    /// the end, full ones after all.
    fn rank(&self) -> (bool, Reverse<usize>, u8) {
        let known = match self.riders {
            Some(0) => 2,
            None => 1,
            Some(_) => 0,
        };
        (self.full, Reverse(self.riders.unwrap_or(0)), known)
    }

    /// The second line of its row: "3 riders, Vaduz".
    fn second(&self) -> String {
        let who = match (self.full, self.riders) {
            (true, Some(n)) if n > 0 => format!("full, {}", riders_text(n)),
            (true, _) => "full".into(),
            (_, None) => "– riders".into(),
            (_, Some(0)) => "be the first".into(),
            (_, Some(n)) => riders_text(n),
        };
        let max = ocw_render::menu::LIST_SECOND_CHARS;
        let left = max.saturating_sub(who.chars().count() + 2);
        if self.place.is_empty() || left < 5 {
            return who;
        }
        format!("{who}, {}", cut(&self.place, left))
    }

    fn on_the_board(&self) -> BoardRow {
        BoardRow {
            name: cut(&self.name, BOARD_NAME_CHARS),
            riders: match (self.full, self.riders) {
                (true, _) => BoardRiders::Full,
                (_, None) => BoardRiders::Unknown,
                (_, Some(0)) => BoardRiders::First,
                (_, Some(n)) => BoardRiders::Count(n),
            },
        }
    }
}

/// "Where   Vaduz", a longer text going on under itself (three lines at
/// most).
pub(super) fn fact(name: &str, says: &str) -> String {
    let mut lines = vec![String::new()];
    for word in says.split_whitespace() {
        let word = cut(word, SAYS_CHARS);
        let last = lines.last_mut().expect("one");
        let used = last.chars().count();
        if used == 0 {
            *last = word;
        } else if used + 1 + word.chars().count() <= SAYS_CHARS {
            last.push(' ');
            last.push_str(&word);
        } else {
            lines.push(word);
        }
    }
    if lines.len() > 3 {
        lines.truncate(3);
        let last = lines.last_mut().expect("three");
        *last = format!("{}…", cut(last, SAYS_CHARS - 1).trim_end_matches('…'));
    }
    let under = " ".repeat(FACT_CHARS);
    format!("{name:<FACT_CHARS$}{}", lines.join(&format!("\n{under}")))
}

/// How a row of the pages is drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RowLook {
    pub icon: Option<RowIcon>,
    pub second: String,
    /// Gold: what the card is for.
    pub mark: bool,
    /// Grey, though it opens: a full room, one of a server that does not
    /// answer.
    pub grey: bool,
}

impl OpenRooms {
    /// The server's answer, at `seen` ("14:32").
    pub fn update(&mut self, info: &JoinInfo, seen: String) {
        let mut rooms: Vec<Room> = Vec::new();
        for r in info.open_rooms().iter().filter(|r| r.state == "open") {
            let room = Room::of(r);
            if !rooms.iter().any(|o| o.key == room.key) {
                rooms.push(room);
            }
        }
        rooms.sort_by_key(Room::rank);
        let old = std::mem::take(&mut self.rooms);
        self.gone.extend(old);
        self.gone.retain(|g| !rooms.iter().any(|r| r.key == g.key));
        let more = self.gone.len().saturating_sub(GONE_KEPT);
        self.gone.drain(..more);
        self.rooms = rooms;
        self.seen = seen;
        self.trying = false;
        self.known = Known::Here;
    }

    /// The server did not answer: what was known stays, greyed.
    pub fn no_answer(&mut self) {
        self.trying = false;
        if self.known != Known::Off {
            self.known = Known::Offline;
        }
    }

    /// The rooms were not looked at for long (a ride, the bikes): until the
    /// server answers they are not shown as if they were today's.
    pub fn outdated(&mut self) {
        if self.known == Known::Here {
            self.known = Known::Asking;
        }
    }

    /// Whether the card `key` has *Join*.
    pub fn can_join(&self, key: u32) -> bool {
        self.joinable(key).is_some()
    }

    /// The rider asks again ([`ASK_COMMAND`]).
    pub fn try_again(&mut self) {
        self.trying = self.known == Known::Offline;
    }

    /// Another server, or none (`net.public_server`): nothing is known.
    pub fn reset(&mut self, on: bool) {
        *self = Self {
            known: if on { Known::Asking } else { Known::Off },
            ..Self::default()
        };
    }

    pub fn rooms(&self) -> &[Room] {
        &self.rooms
    }

    /// The room `id`, open or closed since.
    pub fn name(&self, id: &str) -> Option<&str> {
        let key = key_of(id);
        self.find(key).map(|(r, _)| r.name.as_str())
    }

    /// The room of a card, and whether it is still open.
    fn find(&self, key: u32) -> Option<(&Room, bool)> {
        let of = |v: &'_ [Room]| v.iter().position(|r| r.key == key);
        of(&self.rooms)
            .map(|i| (&self.rooms[i], true))
            .or_else(|| of(&self.gone).map(|i| (&self.gone[i], false)))
    }

    fn joinable(&self, key: u32) -> Option<&Room> {
        self.find(key)
            .filter(|(r, open)| *open && !r.full && self.known == Known::Here)
            .map(|(r, _)| r)
    }

    fn last_seen(&self) -> String {
        if self.trying {
            "Asking the server …".into()
        } else if self.seen.is_empty() {
            "Cannot reach the server.".into()
        } else {
            format!("Cannot reach the server. Last seen {}.", self.seen)
        }
    }

    /// The rows of the list ([`Page::OpenRooms`]) and of a card.
    pub fn rows(&self, page: Page, platform: Platform) -> Vec<Row> {
        let mut out = Vec::new();
        let open = |label: &str, p: Page| super::pages::open_row(label, None, p);
        match page {
            Page::OpenRooms => {
                if self.known == Known::Offline {
                    out.push(Row::action(TRY_AGAIN, ASK_COMMAND));
                }
                for r in &self.rooms {
                    out.push(open(&cut(&r.name, NAME_CHARS), Page::OpenRoom(r.key)));
                }
                out.push(open(WITH_A_LINK, Page::Join));
                if platform == Platform::Desktop {
                    out.push(open(HOST, Page::HostWorld));
                }
            }
            Page::OpenRoom(key) => {
                if let Some(r) = self.joinable(key) {
                    let mut row = Row::action(JOIN, "");
                    row.confirm = Some(Activate::Run(join_there(&r.id)));
                    out.push(row);
                } else if self.known == Known::Offline {
                    out.push(Row::action(TRY_AGAIN, ASK_COMMAND));
                }
            }
            _ => {}
        }
        out
    }

    /// How `row` of the two pages is drawn.
    pub fn look(&self, row: &Row) -> RowLook {
        let (icon, second) = match &row.confirm {
            Some(Activate::Open(Page::OpenRoom(key))) => {
                let Some((r, _)) = self.find(*key) else {
                    return RowLook::default();
                };
                return RowLook {
                    icon: Some(RowIcon::Door),
                    second: r.second(),
                    grey: r.full || self.known != Known::Here,
                    mark: false,
                };
            }
            Some(Activate::Open(Page::Join)) => (RowIcon::Link, "or one of the last servers"),
            Some(Activate::Open(Page::HostWorld)) => (RowIcon::Host, "others join you"),
            Some(Activate::Run(_)) => {
                return RowLook {
                    icon: Some(RowIcon::Door),
                    second: "ride with the others".into(),
                    mark: true,
                    grey: false,
                };
            }
            Some(Activate::Command(_)) => (RowIcon::Again, "ask the server now"),
            _ => return RowLook::default(),
        };
        RowLook {
            icon: Some(icon),
            second: second.into(),
            ..RowLook::default()
        }
    }

    /// The line under the list's title.
    pub fn status(&self) -> String {
        match self.known {
            Known::Off => "The public server is switched off in the settings.".into(),
            Known::Asking => "Asking the server …".into(),
            Known::Offline => self.last_seen(),
            Known::Here if self.rooms.is_empty() => {
                format!("No room is open now. Updated {}.", self.seen)
            }
            Known::Here => format!("Updated {}, every 30 s", self.seen),
        }
    }

    /// The title of a room's card.
    pub fn card_title(&self, key: u32) -> String {
        self.find(key)
            .map_or_else(|| "Room".into(), |(r, _)| cut(&r.name, TITLE_CHARS))
    }

    /// Why a card has no *Join*; empty: it has one.
    pub fn card_status(&self, key: u32) -> String {
        match (self.known, self.find(key)) {
            (Known::Off, _) => self.status(),
            (Known::Offline, _) => self.last_seen(),
            (Known::Asking, _) => self.status(),
            (Known::Here, None | Some((_, false))) => "This room has closed.".into(),
            (Known::Here, Some((r, true))) if r.full => "This room is full.".into(),
            _ => String::new(),
        }
    }

    /// What is known of the room.
    pub fn card(&self, key: u32) -> Vec<String> {
        let Some((r, open)) = self.find(key) else {
            return Vec::new();
        };
        let unsaid = "the server does not say";
        let mut out = vec![fact(
            "Where",
            if r.place.is_empty() { unsaid } else { &r.place },
        )];
        if r.route.is_empty() {
            out.push(fact("Ride", "a free ride, any road"));
        } else {
            out.push(fact("Route", &r.route));
            out.push(fact("Length", unsaid));
        }
        if open {
            out.push(fact(
                "Riders",
                &match (r.full, r.riders) {
                    (_, None) => "– (not known)".into(),
                    (true, Some(n)) => format!("{n}, no place is free"),
                    (_, Some(0)) => "be the first".into(),
                    (_, Some(n)) => riders_text(n),
                },
            ));
        }
        out
    }

    /// The second line of *Open rooms* in the room's list; `None`: there is
    /// no public server.
    pub fn summary(&self) -> Option<String> {
        Some(match self.known {
            Known::Off => return None,
            Known::Asking => "asking the server …".into(),
            Known::Offline => "server not reached".into(),
            Known::Here => {
                let n = self.rooms.len();
                let riders: Option<usize> = self
                    .rooms
                    .iter()
                    .map(|r| r.riders)
                    .try_fold(0usize, |a, r| Some(a.saturating_add(r?)));
                let rooms = if n == 1 {
                    "1 room".to_owned()
                } else {
                    format!("{n} rooms")
                };
                match riders {
                    None => format!("{rooms} open"),
                    Some(0) if n == 0 => "no room is open now".into(),
                    Some(0) => format!("{rooms}, be the first"),
                    Some(r) => format!("{rooms}, {}", riders_text(r)),
                }
            }
        })
    }

    /// The board on the wall.
    pub fn board(&self) -> Board {
        let mut out = Board {
            title: "Open rooms".into(),
            ..Board::default()
        };
        let lines = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect();
        match self.known {
            Known::Off => out.message = lines(&["Server is off", "join with a link"]),
            Known::Asking => out.message = lines(&["Asking", "the server …"]),
            Known::Offline => {
                out.message = lines(&["No answer"]);
                if !self.seen.is_empty() {
                    out.message.push(format!("last seen {}", self.seen));
                }
            }
            Known::Here if self.rooms.is_empty() => {
                out.message = lines(&["No room is open", "host a ride"]);
            }
            Known::Here => {
                out.rows = self
                    .rooms
                    .iter()
                    .take(BOARD_ROOMS)
                    .map(Room::on_the_board)
                    .collect();
                let more = self.rooms.len() - out.rows.len();
                if more > 0 {
                    out.more = format!("+{more} more");
                }
            }
        }
        out
    }
}

/// How often the server is asked while the page is open, and while only the
/// board is seen (s).
pub const PAGE_EVERY_S: f64 = 30.0;
pub const WALL_EVERY_S: f64 = 60.0;
/// The longest wait after answers that did not come (s).
const LONGEST_S: f64 = 300.0;

/// How long after the last question the next one is due, `every` apart while
/// the server answers and twice as long after each of the `failed` tries
/// since.
pub fn ask_after(every: f64, failed: u32) -> f64 {
    (every * f64::from(1u32 << failed.min(8))).min(LONGEST_S.max(every))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn info(main: Value, rooms: Value) -> JoinInfo {
        let mut v = json!({
            "webtransport": "https://203.0.113.7:47801",
            "cert_hashes": ["ab".repeat(32)],
            "rooms": rooms,
        });
        for (k, x) in main.as_object().unwrap() {
            v[k] = x.clone();
        }
        JoinInfo::parse(&v.to_string()).unwrap()
    }

    fn room(id: &str, title: &str, riders: usize) -> Value {
        json!({"id": id, "title": title, "state": "open", "riders": riders, "any_start": true,
            "start": {"lat": 47.14, "lon": 9.52, "name": "Vaduz"}})
    }

    fn here(main: Value, rooms: Value) -> OpenRooms {
        let mut o = OpenRooms::default();
        o.update(&info(main, rooms), "14:32".into());
        o
    }

    /// The board's lines, one text each.
    fn wall(o: &OpenRooms) -> Vec<String> {
        o.board().lines()
    }

    fn labels(o: &OpenRooms, page: Page) -> Vec<String> {
        o.rows(page, Platform::Desktop)
            .into_iter()
            .map(|r| r.label)
            .collect()
    }

    /// A recorded answer of a server (names and numbers made up): its own
    /// room rides a route, two rooms beside it, one still loading.
    #[test]
    fn the_rooms_of_a_recorded_answer() {
        let mut o = OpenRooms::default();
        let text = include_str!("../../testdata/join-rooms.json");
        o.update(&JoinInfo::parse(text).unwrap(), "09:05".into());
        assert_eq!(
            wall(&o),
            [
                "Open rooms",
                "Tuesday ride 3",
                "Public ride –",
                "Morning spin be the first"
            ]
        );
        let tuesday = key_of("tuesday");
        assert_eq!(
            o.card(tuesday),
            [
                "Where   Vaduz",
                "Ride    a free ride, any road",
                "Riders  3 riders"
            ]
        );
        let main = key_of("main");
        assert_eq!(o.card_title(main), "Public ride");
        assert_eq!(
            o.card(main),
            [
                "Where   Vaduz",
                "Route   Vaduz - Malbun",
                "Length  the server does not say",
                "Riders  – (not known)"
            ]
        );
    }

    /// Most riders first, the unknown before the empty, full ones last and
    /// without *Join*; the number is never a wrong 0.
    #[test]
    fn the_order_and_what_each_says() {
        let mut full = room("f", "Full house", 40);
        full["full"] = true.into();
        let mut old = room("o", "Old server", 0);
        old.as_object_mut().unwrap().remove("riders");
        old["any_start"] = false.into();
        let o = here(
            json!({"any_start": true}),
            json!([full, room("one", "Solo", 1), old, room("three", "Trio", 3)]),
        );
        let rows = o.rows(Page::OpenRooms, Platform::Desktop);
        let shown: Vec<(String, String, bool)> = rows
            .iter()
            .map(|r| {
                let l = o.look(r);
                (r.label.clone(), l.second, l.grey)
            })
            .collect();
        let row = |a: &str, b: &str, g| (a.to_owned(), b.to_owned(), g);
        assert_eq!(
            shown,
            [
                row("Trio", "3 riders, Vaduz", false),
                row("Solo", "1 rider, Vaduz", false),
                row("Old server", "– riders, Vaduz", false),
                row("Public ride", "be the first", false),
                row("Full house", "full, 40 riders, Vaduz", true),
                row("Join with a link", "or one of the last servers", false),
                row("Host a ride", "others join you", false),
            ]
        );
        assert_eq!(labels(&o, Page::OpenRoom(key_of("three"))), [JOIN]);
        assert!(labels(&o, Page::OpenRoom(key_of("f"))).is_empty());
        assert_eq!(o.card_status(key_of("f")), "This room is full.");
        assert_eq!(o.summary().unwrap(), "5 rooms open");
        // Five rooms: four on the board, the rest counted.
        assert_eq!(wall(&o)[5], "+1 more");
        // The browser hosts nothing.
        let web = o.rows(Page::OpenRooms, Platform::Browser);
        assert!(web.iter().all(|r| r.label != HOST));
    }

    /// A number that cannot be read is not known, never 0; so is one that a
    /// room of the list leaves out. Only the server's own room is empty
    /// without one.
    #[test]
    fn a_number_that_cannot_be_read_is_not_nobody() {
        for bad in [json!("3"), json!(-1), json!(2.5), json!(null), json!([3])] {
            let mut r = room("tuesday", "Tuesday ride", 0);
            r["riders"] = bad.clone();
            let o = here(json!({"any_start": true, "riders": bad}), json!([r]));
            assert_eq!(wall(&o)[1..], ["Public ride –", "Tuesday ride –"], "{bad}");
            assert_eq!(o.summary().unwrap(), "2 rooms open");
        }
        let mut r = room("tuesday", "Tuesday ride", 0);
        r.as_object_mut().unwrap().remove("riders");
        let o = here(json!({"any_start": true}), json!([r]));
        assert_eq!(
            wall(&o)[1..],
            ["Tuesday ride –", "Public ride be the first"]
        );
    }

    /// The line *Join* runs, which asks for the trainer like every other
    /// start.
    #[test]
    fn join_runs_a_line_that_starts_a_ride() {
        let o = here(json!({}), json!([room("tuesday", "Tuesday ride", 3)]));
        let r = &o.rows(Page::OpenRoom(key_of("tuesday")), Platform::Desktop)[0];
        assert_eq!(r.confirm, Some(Activate::Run("room.join tuesday".into())));
        assert!(super::super::room::starts_ride("room.join tuesday"));
        assert!(!super::super::room::starts_ride(ASK_COMMAND));
        assert!(o.look(r).mark);
    }

    /// Not asked yet, no answer (with and without one before), switched off,
    /// nothing open: each says so, nobody can join, *Try again* where it
    /// helps.
    #[test]
    fn every_state_says_what_it_is() {
        let tuesday = Page::OpenRoom(key_of("tuesday"));
        let mut o = OpenRooms::default();
        assert_eq!(wall(&o), ["Open rooms", "Asking", "the server …"]);
        assert_eq!(labels(&o, Page::OpenRooms), [WITH_A_LINK, HOST]);
        assert_eq!(o.summary().unwrap(), "asking the server …");
        o.no_answer();
        assert_eq!(o.status(), "Cannot reach the server.");
        assert_eq!(wall(&o), ["Open rooms", "No answer"]);
        o.update(
            &info(
                json!({"any_start": true}),
                json!([room("tuesday", "Tuesday ride", 3)]),
            ),
            "14:32".into(),
        );
        assert_eq!(o.status(), "Updated 14:32, every 30 s");
        assert_eq!(o.summary().unwrap(), "2 rooms, 3 riders");
        assert_eq!(labels(&o, tuesday), [JOIN]);
        o.no_answer();
        assert_eq!(o.status(), "Cannot reach the server. Last seen 14:32.");
        assert_eq!(
            labels(&o, Page::OpenRooms),
            [TRY_AGAIN, "Tuesday ride", "Public ride", WITH_A_LINK, HOST]
        );
        assert_eq!(labels(&o, tuesday), [TRY_AGAIN]);
        assert!(o.look(&o.rows(Page::OpenRooms, Platform::Desktop)[1]).grey);
        assert_eq!(wall(&o), ["Open rooms", "No answer", "last seen 14:32"]);
        // *Try again* says that it asks, and keeps its row until it knows.
        o.try_again();
        assert_eq!(o.status(), "Asking the server …");
        assert_eq!(labels(&o, tuesday), [TRY_AGAIN]);
        o.no_answer();
        assert_eq!(o.card_status(key_of("tuesday")), o.status());
        assert!(o.status().ends_with("14:32."));
        o.reset(false);
        assert_eq!((o.summary(), o.rooms().len()), (None, 0));
        assert_eq!(labels(&o, Page::OpenRooms), [WITH_A_LINK, HOST]);
        assert!(labels(&o, tuesday).is_empty());
        assert_eq!(
            wall(&o),
            ["Open rooms", "Server is off", "join with a link"]
        );
        // A late answer of the last try changes nothing there.
        o.no_answer();
        assert_eq!(o.known, Known::Off);
        // A server whose own room has not opened yet, and no other.
        let o = OpenRooms {
            known: Known::Here,
            seen: "14:32".into(),
            ..OpenRooms::default()
        };
        assert_eq!(wall(&o), ["Open rooms", "No room is open", "host a ride"]);
        assert_eq!(o.status(), "No room is open now. Updated 14:32.");
    }

    /// The room of an open card closes: the card keeps its name and says it.
    #[test]
    fn a_card_says_that_its_room_has_closed() {
        let mut o = here(json!({}), json!([room("tuesday", "Tuesday ride", 3)]));
        o.update(&info(json!({}), json!([])), "14:33".into());
        let key = key_of("tuesday");
        assert_eq!(o.card_title(key), "Tuesday ride");
        assert_eq!(o.card_status(key), "This room has closed.");
        assert!(o.rows(Page::OpenRoom(key), Platform::Desktop).is_empty());
        assert_eq!(o.card(key).len(), 2, "no riders any more");
        // It opens again.
        let again = info(json!({}), json!([room("tuesday", "Tuesday ride", 1)]));
        o.update(&again, "14:34".into());
        assert_eq!(o.card_status(key), "");
        assert!(o.gone.is_empty());
    }

    /// Names of any length, in any script, with control characters: every
    /// text the app shows stays in its place and in letters its font has.
    #[test]
    fn a_servers_names_break_nothing() {
        let names = [
            "W".repeat(5000),
            "a ".repeat(80),
            "東京サイクリング 🚴🏻".into(),
            "\u{202e}\u{0}\n\t\u{7f}".into(),
            "Ride\nBack\tHost a ride".into(),
            "Z\u{335}\u{321}a\u{300}\u{301}lgo".into(),
            "<b>{0}</b> %s \\ \"' ; rm".into(),
            "Grüße aus Łódź – Süd".into(),
        ];
        let rooms: Vec<Value> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let mut r = room(&format!("r{i}"), n, usize::MAX);
                r["route"] = n.as_str().into();
                r["start"]["name"] = n.as_str().into();
                r
            })
            .collect();
        let o = here(json!({"route": "x\u{202e}y"}), rooms.into());
        assert_eq!(o.rooms().len(), names.len() + 1);
        let shown = |s: &str, max: usize| {
            for l in s.split('\n') {
                assert!(l.chars().count() <= max, "{l:?}");
                assert!(ocw_render::font::covers(l), "{l:?}");
            }
            assert!(!s.chars().any(|c| c.is_control() && c != '\n'), "{s:?}");
        };
        for r in o.rows(Page::OpenRooms, Platform::Desktop) {
            assert!(!r.label.is_empty() && !r.label.contains('\n'));
            shown(&r.label, NAME_CHARS);
            shown(&o.look(&r).second, ocw_render::menu::LIST_SECOND_CHARS);
        }
        for r in o.rooms() {
            shown(&o.card_title(r.key), TITLE_CHARS);
            for l in o.card(r.key) {
                shown(&l, FACT_CHARS + SAYS_CHARS);
            }
        }
        for l in wall(&o) {
            shown(&l, 27);
        }
        assert_eq!(o.name("r2"), Some("Room r2"));
        assert!(o.summary().unwrap().chars().count() <= 26);
        // The same room twice is one.
        let twice = json!([room("a", "One", 1), room("a", "Two", 2)]);
        assert_eq!(here(json!({}), twice).rooms().len(), 2);
    }

    /// Ten-foot rule for the board: at most six lines, a room's of about 18
    /// characters.
    #[test]
    fn the_board_is_short_enough_for_a_glance() {
        let rooms: Vec<Value> = (0..12)
            .map(|i| room(&format!("r{i}"), "The long Sunday morning ride", 10 * i))
            .collect();
        let o = here(json!({"any_start": true}), rooms.into());
        let l = wall(&o);
        assert_eq!(l.len(), 6, "{l:?}");
        assert_eq!(l[5], "+9 more");
        for line in &l[1..5] {
            assert!(line.chars().count() <= 18, "{line:?}");
        }
    }

    /// Every 30 s on the page, 60 s on the wall; twice as long after each
    /// try without an answer, five minutes at most.
    #[test]
    fn a_server_that_does_not_answer_is_asked_less_often() {
        let of = |every| [0, 1, 2, 3, 4, 40].map(|n| ask_after(every, n));
        assert_eq!(of(PAGE_EVERY_S), [30.0, 60.0, 120.0, 240.0, 300.0, 300.0]);
        assert_eq!(of(WALL_EVERY_S), [60.0, 120.0, 240.0, 300.0, 300.0, 300.0]);
    }
}
