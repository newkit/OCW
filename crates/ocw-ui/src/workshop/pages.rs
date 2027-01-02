//! The open panel of the simple workshop (spec 14 Phase 4, 4T):
//! which tab and row are open, what is tried on, where the keys' marker is
//! and what a press does – the order itself is [`super::order`]. Every
//! change comes out as a console line.
//!
//! A press, a click and Enter are the same thing: a [`Target`]. The marker
//! moves over the page as it is shown ([`Workshop::panel_view`]), so keys
//! and pad reach whatever the pointer reaches.

use bevy::math::{Vec2, Vec3};
use ocw_assets::parts::{Part, Slot};
use ocw_assets::rider::HELMET_OFF;
use ocw_core::RiderLook;
use ocw_core::kit::MAX_RACE_NUMBER;
use ocw_render::thumbs::{PartThumb, RiderShot, RiderThumb, ThumbKey};
use ocw_render::workshop::NumberKey;
use ocw_render::workshop_page::{
    BlockView, BoxView, ButtonView, CardView, FieldView, ListRowView, Look, PageView, SquareView,
    Target, Tone as ViewTone, on_phone, per_sheet,
};

use super::camera::{MOVE_S, Shot, TURN_S, View};
use super::designer::{DesignPage, Field};
use super::input::{Act, ActiveInput};
use super::model::{Ctx, Out, Workshop};
use super::order::{
    self, Choice, Does, Fold, Group, GroupId, Here, How, Page, Press, RowId, Status, Tab, Tone,
    What,
};
use super::picker::{CharSlot, Free, MirrorSlot, Region};

/// A value stepped or typed is kept once it rests this long (s).
pub const REST_S: f32 = 0.6;
/// A digit typed on the keyboard waits this long for the next one (s).
pub const TYPED_REST_S: f32 = 3.0;

/// A question in the box.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub text: String,
    /// What the answer costs or takes away.
    detail: String,
    pub yes: String,
    line: String,
    sells: bool,
}

/// A value on its way: shown, not kept yet.
#[derive(Debug, Clone, PartialEq)]
struct Draft {
    group: usize,
    what: What,
    /// The line that keeps it (none: it is what is on).
    line: Option<String>,
    wait: f32,
    typed: bool,
}

/// The panel.
#[derive(Debug, Clone, PartialEq)]
pub struct Open {
    pub tab: Tab,
    /// The row whose page is open (`None`: only the list).
    pub row: Option<RowId>,
    /// What stands under *More* (or *New bike*) shows.
    pub more: bool,
    sheets: Vec<(usize, usize)>,
    pub mark: Target,
    /// Tried on: pressed, but not the rider's (yet).
    pub tried: Option<What>,
    /// Under the pointer or the marker.
    pub preview: Option<What>,
    /// The last thing pressed (what *Sell* is about).
    pub picked: Option<What>,
    pub full_build: bool,
    /// Of the colours that share a grid, whose squares show.
    field: Option<usize>,
    pub ask: Option<Ask>,
    draft: Option<Draft>,
    /// The race number's keys show.
    pub keys: bool,
    /// The race number is being changed: the rider shows their back, until
    /// the marker goes elsewhere.
    behind: bool,
    /// What just happened ("Not bought").
    pub said: Option<String>,
}

impl Open {
    pub fn new(tab: Tab) -> Self {
        Self {
            tab,
            row: None,
            more: false,
            sheets: Vec::new(),
            mark: Target::Row(0),
            tried: None,
            preview: None,
            picked: None,
            full_build: false,
            field: None,
            ask: None,
            draft: None,
            keys: false,
            behind: false,
            said: None,
        }
    }

    /// What the bike or the rider shows.
    pub fn shown(&self) -> Option<&What> {
        let draft = self.draft.as_ref().map(|d| &d.what);
        draft.or(self.preview.as_ref()).or(self.tried.as_ref())
    }

    /// The marker is on a value that ← / → change (held: they run).
    pub fn on_value(&self) -> bool {
        self.ask.is_none() && matches!(self.mark, Target::Value(_))
    }

    /// A new bike goes to its hook, not onto the stand: it is no longer
    /// tried on once it is taken.
    fn untry_bike(&mut self) {
        if matches!(self.tried, Some(What::NewBike(_) | What::SpareFrame(_))) {
            self.tried = None;
            self.preview = None;
        }
    }

    /// The marked value is on its way.
    fn changing(&self) -> bool {
        let group = self.draft.as_ref().map(|d| d.group);
        group.is_some_and(|g| self.mark == Target::Value(g))
    }

    fn sheet(&self, group: usize) -> Option<usize> {
        self.sheets.iter().find(|s| s.0 == group).map(|s| s.1)
    }

    fn set_sheet(&mut self, group: usize, at: usize) {
        self.sheets.retain(|s| s.0 != group);
        self.sheets.push((group, at));
    }
}

fn answers() -> order::Answers {
    order::Answers::default()
}

/// The group's place on its row (what [`Target`] names it by).
fn index(row: RowId, id: GroupId) -> usize {
    let all = row.groups(answers());
    all.iter().position(|(g, _)| *g == id).unwrap_or(0)
}

/// The row and group a part of the bike is on.
pub fn row_of_part(slot: Slot) -> (RowId, GroupId) {
    let group = match slot {
        Slot::Paint => GroupId::Paint,
        // They come with the gear set (4T Q49).
        Slot::Cassette | Slot::Chain => GroupId::Part(Slot::Groupset),
        Slot::Lens => GroupId::Colour(Field::Lens),
        s => GroupId::Part(s),
    };
    row_of(group)
}

fn row_of(group: GroupId) -> (RowId, GroupId) {
    Tab::ALL
        .iter()
        .flat_map(|t| t.rows(answers()))
        .find(|r| r.groups(answers()).iter().any(|(g, _)| *g == group))
        .map_or((RowId::MyBikes, GroupId::Bikes), |r| (*r, group))
}

/// The row and group of one of the old dressing room's pages.
pub fn row_of_slot(slot: MirrorSlot) -> (RowId, GroupId) {
    match slot {
        MirrorSlot::Char(CharSlot::Glasses) => row_of(GroupId::Part(Slot::Glasses)),
        MirrorSlot::Char(c) => row_of(GroupId::Char(c)),
        MirrorSlot::Kit(s) => row_of_part(s),
        MirrorSlot::Pattern | MirrorSlot::TryOn => row_of(GroupId::Design),
        MirrorSlot::Design(DesignPage::Jersey) => row_of(GroupId::Colour(Field::First)),
        MirrorSlot::Design(DesignPage::Kit) => row_of(GroupId::Colour(Field::Shorts)),
    }
}

fn tab_of(row: RowId) -> Tab {
    Tab::ALL
        .into_iter()
        .find(|t| t.rows(answers()).contains(&row))
        .unwrap_or(Tab::Bike)
}

/// The front wheel's middle: its dot sits on the rim, half way between
/// ahead and up; the rear hub is as high as the front one.
pub(super) fn front_hub(rim: Vec3, rear: Vec3) -> Vec3 {
    let up = rim.y - rear.y;
    let ahead = (rim - rear).with_y(0.0).normalize_or_zero();
    rim - Vec3::Y * up - ahead * up
}

/// What the small pictures of a group frame.
fn shot_of(id: GroupId) -> RiderShot {
    match id {
        GroupId::Part(Slot::Jersey) => RiderShot::Torso,
        GroupId::Design => RiderShot::Chest,
        GroupId::Part(s) => MirrorSlot::Kit(s).shot(),
        GroupId::Char(c) => MirrorSlot::Char(c).shot(),
        _ => RiderShot::Body,
    }
}

impl Workshop {
    /// What the pages are made from, with what is tried on.
    fn here<'a>(
        &self,
        ctx: &'a Ctx,
        tried: Option<&'a What>,
        full_build: bool,
    ) -> Option<Here<'a>> {
        Some(Here {
            cat: ctx.cat,
            garage: ctx.garage,
            bike: self.stand_bike(ctx.garage)?,
            look: RiderLook {
                character: ctx.character,
                ..ctx.look
            },
            weight_kg: ctx.weight_kg,
            balance: ctx.balance,
            access: ctx.access,
            undo: ctx.undo,
            // (An account cannot undo and cannot hang a frame, for the same
            // reason: there is no request for it.)
            hang_frames: ctx.undo,
            swap_frames: ctx.undo,
            waiting: ctx.waiting,
            tried,
            full_build,
            answers: answers(),
        })
    }

    /// Whether the panel shows (not while the rider sits on the bike).
    pub fn panel_shows(&self) -> bool {
        self.page.is_some() && !self.trying_on()
    }

    /// Opens `tab`'s list.
    pub fn open_tab(&mut self, tab: Tab) {
        self.leave_page();
        self.unturn();
        self.caption = None;
        let said = self.page.take().and_then(|o| o.said);
        self.tab = tab;
        self.page = Some(Open {
            said,
            ..Open::new(tab)
        });
    }

    /// Opens a row's page, at `group` if it is there. A row with nothing to
    /// choose is not there: then its tab's list says so.
    pub fn open_row(&mut self, row: RowId, group: Option<GroupId>, ctx: &Ctx) {
        self.open_tab(tab_of(row));
        let Some(here) = self.here(ctx, None, false) else {
            return;
        };
        let page = order::page(&here, row);
        let Some(o) = &mut self.page else { return };
        if page.groups.is_empty() {
            o.said = Some(format!("{}: nothing to choose yet", row.name()));
            return;
        }
        o.row = Some(row);
        let g = group
            .and_then(|id| page.groups.iter().find(|g| g.id == id))
            .unwrap_or(&page.groups[0]);
        o.more = g.fold != Fold::Open;
        let gi = index(row, g.id);
        if g.id == GroupId::Colour(Field::Second) {
            o.field = Some(gi);
        }
        o.mark = match g.id.how() {
            How::Pictures | How::Colours => Target::Choice {
                group: gi,
                at: g.on().unwrap_or(0),
            },
            _ => Target::Value(gi),
        };
    }

    /// The panel closes, what was only tried on goes.
    pub fn close_page(&mut self) {
        self.leave_page();
        if let Some(said) = self.page.take().and_then(|o| o.said) {
            self.caption = Some(said);
        }
    }

    /// The open page is left: a value on its way is kept, something tried
    /// on is not.
    fn leave_page(&mut self) {
        self.keep_draft();
        let waiting = self.waiting;
        let Some(o) = &mut self.page else { return };
        // (With a purchase on its way nobody knows yet: [`news`] says so.)
        o.said = o.tried.as_ref().filter(|_| !waiting).map(|w| {
            let look = order::look_with(RiderLook::default(), w).is_some();
            let said = if look || matches!(w, What::Paint(_)) {
                order::NOT_KEPT
            } else {
                order::NOT_BOUGHT
            };
            said.to_string()
        });
        o.tried = None;
        o.preview = None;
        o.picked = None;
        o.ask = None;
        o.keys = false;
        o.behind = false;
    }

    /// A purchase left in the moment it was sent said *Not bought*: not
    /// while it is on its way.
    pub(super) fn follow_payment(&mut self, ctx: &Ctx) {
        self.waiting = ctx.waiting;
        if !ctx.waiting {
            return;
        }
        let wrong = |said: &mut String| said.as_str() == order::NOT_BOUGHT;
        self.caption.take_if(wrong);
        if let Some(o) = &mut self.page {
            o.said.take_if(wrong);
        }
    }

    /// The value on its way becomes the rider's.
    fn keep_draft(&mut self) {
        let Some(d) = self.page.as_mut().and_then(|o| o.draft.take()) else {
            return;
        };
        if let Some(l) = d.line {
            self.changed = true;
            self.later.push(Out::Line(l));
        }
    }

    /// The value rests: it is kept.
    pub(super) fn tick_page(&mut self, dt: f32) {
        let rested = self.page.as_mut().is_some_and(|o| {
            o.draft.as_mut().is_some_and(|d| {
                d.wait -= dt;
                d.wait <= 0.0
            })
        });
        if rested {
            self.keep_draft();
        }
    }

    /// After every frame's input: what was tried on and is the rider's now
    /// is no longer tried, a row that has gone closes, and the camera looks
    /// at what the page is about.
    pub(super) fn follow_page(&mut self, ctx: &Ctx) {
        let Some(o) = &self.page else { return };
        let (tried, row) = (o.tried.clone(), o.row);
        if let Some(row) = row
            && let Some(here) = self.here(ctx, None, o.full_build)
        {
            let page = order::page(&here, row);
            let on = |w: &What| {
                let c = page.groups.iter().flat_map(|g| &g.choices);
                c.clone()
                    .find(|c| c.what == *w)
                    .is_none_or(|c| c.status == Status::OnNow)
            };
            let done = tried.as_ref().is_some_and(on);
            let gone = page.groups.is_empty();
            if let Some(o) = &mut self.page {
                if done {
                    o.tried = None;
                    o.ask = None;
                }
                if gone {
                    o.row = None;
                    o.mark = Target::Row(0);
                }
            }
        }
        let number = index(RowId::Jersey, GroupId::Number);
        if let Some(o) = &mut self.page {
            o.behind &= o.keys || o.mark == Target::Value(number);
        }
        if self.swap.is_none() && !self.trying_on() {
            let shot = self.shot(ctx);
            let page = self.page.as_ref().is_some_and(|o| o.row.is_some());
            // (On a phone a page takes the list's place: nothing moves.)
            let want = if page || on_phone(ctx.size) {
                View::Page(shot)
            } else {
                View::List(shot)
            };
            if want != self.view() {
                let dur = if self.view().at_wall() {
                    TURN_S
                } else {
                    MOVE_S
                };
                self.go_for(want, ctx.layout, dur);
            }
        }
    }

    /// What the camera shows beside the panel.
    pub(super) fn shot(&self, ctx: &Ctx) -> Shot {
        use RowId as R;
        let Some(o) = &self.page else {
            return Shot::Bike;
        };
        match (o.tab, o.row) {
            (Tab::Bike, None | Some(R::MyBikes | R::Frame)) => Shot::Bike,
            (Tab::Bike, Some(row)) => {
                // (The whole wheel for its tyre; the gears between the
                // sprockets and the crank.)
                let at = |s: Slot| ctx.anchors.iter().find(|a| a.0 == s).map(|a| a.1);
                let seen = |s: Slot| match s {
                    Slot::Wheels | Slot::Tyres => match (at(Slot::Wheels), at(Slot::Cassette)) {
                        (Some(rim), Some(rear)) => Some(front_hub(rim, rear)),
                        _ => at(s),
                    },
                    Slot::Groupset => match (at(Slot::Cassette), at(Slot::Crankset)) {
                        (Some(a), Some(b)) => Some((a + b) * 0.5),
                        _ => at(s),
                    },
                    s => at(s),
                };
                // The part pressed last, else the page's first.
                let pressed = match o.tried.as_ref().or(o.picked.as_ref()) {
                    Some(What::Part(id)) => ctx.cat.get(id).map(|p| p.slot),
                    Some(What::GearSetsCrank) => Some(Slot::Crankset),
                    _ => None,
                };
                let first = row.groups(answers()).into_iter().filter_map(|g| match g.0 {
                    GroupId::Part(s) => Some(s),
                    _ => None,
                });
                pressed
                    .into_iter()
                    .chain(first)
                    .find_map(seen)
                    .map_or(Shot::Bike, Shot::Part)
            }
            (Tab::Clothes, None) => Shot::Body,
            (Tab::Clothes, Some(row)) => match row {
                R::Helmet | R::Glasses | R::Head => Shot::Head,
                R::Gloves => Shot::Hands,
                R::Shorts | R::Below => Shot::Legs,
                R::Socks | R::Shoes => Shot::Feet,
                R::Jersey if o.behind => Shot::Back,
                _ => Shot::Torso,
            },
            (Tab::Rider, None | Some(R::Profile | R::Body)) => Shot::Body,
            (Tab::Rider, Some(R::Hair)) => Shot::Hair,
            (Tab::Rider, Some(_)) => Shot::Head,
        }
    }

    /// Uncover the face when choosing skin, even in the full-body
    /// view. These changes apply only to the mirror.
    pub fn bare_head(&self) -> (bool, bool) {
        let row = self.page.as_ref().and_then(|o| o.row);
        let face = matches!(
            row,
            Some(RowId::Body | RowId::Face | RowId::Eyes | RowId::Hair | RowId::Beard)
        );
        (face || row == Some(RowId::Glasses), face)
    }

    /// The rider's look and kit with `what` on them.
    pub fn dressed(&self, ctx: &Ctx, what: Option<&What>) -> (RiderLook, Vec<String>) {
        let mut look = RiderLook {
            character: ctx.character,
            ..ctx.look
        };
        let mut kit: Vec<(Slot, String)> = Slot::KIT
            .into_iter()
            .filter_map(|s| {
                let p = ctx.garage.kit_on(ctx.cat, s)?;
                (!p.is_base()).then(|| (s, p.model.clone()))
            })
            .collect();
        let (helmet_off, glasses_off) = self.bare_head();
        if let Some(w) = what {
            look = order::look_with(look, w).unwrap_or(look);
            match w {
                // The free glasses instead of a pair, a fixed lens instead
                // of the self-tinting one.
                What::Free(Free::Glasses(_)) => kit.retain(|(s, _)| *s != Slot::Glasses),
                What::Colour(Field::Lens, _) => kit.retain(|(s, _)| *s != Slot::Lens),
                What::Part(id) => {
                    if let Some(p) = ctx.cat.get(id).filter(|p| p.slot.is_kit()) {
                        kit.retain(|(s, _)| *s != p.slot);
                        if !p.is_base() {
                            kit.push((p.slot, p.model.clone()));
                        }
                    }
                }
                _ => {}
            }
            // A lens is shown in glasses: the sport wrap for a rider without
            // any.
            let lens = matches!(w, What::Colour(Field::Lens, _))
                || matches!(w, What::Part(id) if ctx.cat.get(id).is_some_and(|p| p.slot == Slot::Lens));
            if lens && look.character.glasses == 0 && !kit.iter().any(|k| k.0 == Slot::Glasses) {
                look.character.glasses = 1;
            }
        }
        if glasses_off {
            kit.retain(|(s, _)| !matches!(s, Slot::Glasses | Slot::Lens));
            look.character.glasses = 0;
        }
        let mut kit: Vec<String> = kit.into_iter().map(|(_, m)| m).collect();
        if helmet_off {
            kit.push(HELMET_OFF.to_string());
        }
        (look, kit)
    }

    // --- What shows ------------------------------------------------------

    /// Resolve both the preview and the press against the open page.
    /// The order can depend on the kit being tried on.
    fn card_at(page: &Page, group: usize, at: usize) -> Option<&Choice> {
        let id = page.row.groups(answers()).get(group)?.0;
        page.groups.iter().find(|g| g.id == id)?.choices.get(at)
    }

    /// Say what a press would do, including in an offline workshop
    /// where the highlighted part can only be tried.
    fn preview_label(o: &Open, here: &Here, page: &Page, input: ActiveInput) -> Option<String> {
        let preview = o.preview.as_ref()?;
        if o.ask.is_some() || o.draft.is_some() || o.tried.as_ref() == Some(preview) {
            return None;
        }
        let Target::Choice { group, at } = o.mark else {
            return None;
        };
        let c = Self::card_at(page, group, at).filter(|c| &c.what == preview)?;
        let verb = match order::press(here, c) {
            Press::Nothing | Press::Page => return None,
            Press::PutOn(_) => "select",
            Press::Try => "try on",
        };
        let key = match input {
            ActiveInput::Keyboard => "Enter",
            ActiveInput::Gamepad => "A",
            ActiveInput::Mouse => "Click",
            ActiveInput::Touch => "Tap",
        };
        Some(format!("{}  ·  {key} to {verb}", c.name))
    }

    /// The panel as it shows, all but the balance.
    pub fn panel_view(&self, ctx: &Ctx) -> Option<PageView> {
        self.panel_with_preview(ctx, None).map(|(panel, _)| panel)
    }

    /// Use the same choices as the cards. Keep the label separate so
    /// hovering does not rebuild or move the grid.
    pub(super) fn panel_with_preview(
        &self,
        ctx: &Ctx,
        input: Option<ActiveInput>,
    ) -> Option<(PageView, Option<String>)> {
        let o = self.page.as_ref().filter(|_| !self.trying_on())?;
        let here = self.here(ctx, o.tried.as_ref(), o.full_build)?;
        let rows = order::rows(&here, o.tab);
        let page = o.row.map(|r| order::page(&here, r));
        let upright = on_phone(ctx.size);
        let bare = |t: Target, label: &str, look| ButtonView {
            target: t,
            label: label.into(),
            look,
        };
        let preview = input.and_then(|by| Self::preview_label(o, &here, page.as_ref()?, by));
        let panel = PageView {
            tabs: (
                Tab::ALL.map(|t| t.name().to_string()).into(),
                Tab::ALL.iter().position(|t| *t == o.tab).unwrap_or(0),
            ),
            list: rows
                .into_iter()
                .map(|r| ListRowView {
                    name: r.id.name().into(),
                    now: r.now,
                    swatch: r.swatch,
                    open: o.row == Some(r.id),
                    damaged: r.damaged,
                })
                .collect(),
            above: (page.is_none())
                .then(|| news(ctx, o))
                .flatten()
                .into_iter()
                .collect(),
            above_plain: ctx.waiting || ctx.offer.is_some(),
            extra: (o.tab == Tab::Clothes)
                .then(|| bare(Target::OnBike, "On the bike", Look::Plain)),
            back: !self.page_back || self.room || o.row.is_some(),
            go_ride: !self.page_back,
            title: o.row.map(|r| r.name().to_string()),
            hearts: String::new(),
            blocks: page
                .as_ref()
                .map_or_else(Vec::new, |p| self.blocks(ctx, &here, o, p, upright)),
            buy: page.as_ref().and_then(|p| the_box(ctx, &here, o, p)),
        };
        Some((panel, preview))
    }

    fn blocks(&self, ctx: &Ctx, here: &Here, o: &Open, p: &Page, upright: bool) -> Vec<BlockView> {
        let mut out = Vec::new();
        for g in p.under(Fold::Open) {
            self.block(ctx, here, o, p, g, upright, &mut out);
            if g.id == GroupId::Bikes {
                // The bike on the stand in numbers, and whose hearts are
                // counted here.
                let lines = [
                    Some(order::numbers(here)),
                    ctx.wallet.map(|w| format!("Hearts: {w}")),
                ];
                out.push(BlockView::Lines(lines.into_iter().flatten().collect()));
            }
        }
        let folded = |f: Fold| p.under(f).next().is_some();
        for (f, label) in [
            (Fold::More, p.more_label()),
            (Fold::NewBike, Some("New bike".to_string())),
        ] {
            if let Some(label) = label.filter(|_| folded(f)) {
                out.push(BlockView::Fold {
                    label,
                    open: o.more,
                });
                if o.more {
                    for g in p.under(f) {
                        self.block(ctx, here, o, p, g, upright, &mut out);
                    }
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)] // one group into the page's blocks
    fn block(
        &self,
        ctx: &Ctx,
        here: &Here,
        o: &Open,
        p: &Page,
        g: &Group,
        upright: bool,
        out: &mut Vec<BlockView>,
    ) {
        let group = index(p.row, g.id);
        let on = g.on();
        // (What is about to be sold is not being tried on.)
        let sells = o.ask.as_ref().is_some_and(|a| a.sells);
        let worded = Here {
            tried: here.tried.filter(|_| !sells),
            ..*here
        };
        let card = |(at, c): (usize, &Choice)| {
            let (word, tone) = order::word(&worded, c);
            Some(CardView {
                at,
                thumb: self.thumb(ctx, here, g.id, &c.what)?,
                name: c.name.clone(),
                // (A free choice shows by its frame that it is on.)
                word: if matches!(c.what, What::Free(_) | What::Pattern(_)) && tone == Tone::On {
                    String::new()
                } else {
                    word
                },
                tone: match tone {
                    Tone::On => ViewTone::On,
                    Tone::Trying => ViewTone::Trying,
                    Tone::Plain => ViewTone::Plain,
                    Tone::Price => ViewTone::Price,
                    Tone::Short => ViewTone::Short,
                },
            })
        };
        match g.id.how() {
            How::Pictures => {
                let per = per_of(g, p.row, upright);
                let of = order::sheets(g.choices.len(), per);
                let at = sheet_now(here, o, g, group, per);
                out.push(BlockView::Pictures {
                    group,
                    title: g.title.clone(),
                    cards: (g.choices.iter().enumerate())
                        .skip(at * per)
                        .take(per)
                        .filter_map(card)
                        .collect(),
                    sheet: (at + 1, of),
                });
            }
            How::Colours => {
                let look = |g: &Group| {
                    let c = g.on().map(|i| &g.choices[i]);
                    (
                        c.map_or(String::new(), |c| c.name.clone()),
                        c.and_then(|c| c.swatch).unwrap_or(ocw_core::Rgb(0)),
                    )
                };
                // The jersey's two colours share a grid.
                let pair = |f| p.groups.iter().find(|g| g.id == GroupId::Colour(f));
                let (first, second) = (pair(Field::First), pair(Field::Second));
                let mut fields = Vec::new();
                let mut shown = g;
                if let (Some(a), Some(b)) = (first, second)
                    && (g.id == a.id || g.id == b.id)
                {
                    if g.id == b.id {
                        return;
                    }
                    let (ga, gb) = (index(p.row, a.id), index(p.row, b.id));
                    let active = o.field.unwrap_or(ga);
                    for (g, gi, word) in [(a, ga, "First"), (b, gb, "Second")] {
                        let (name, colour) = look(g);
                        fields.push(FieldView {
                            group: gi,
                            name: format!("{word}: {name}"),
                            colour,
                            on: gi == active,
                        });
                    }
                    shown = if active == gb { b } else { a };
                } else {
                    let (name, colour) = look(g);
                    fields.push(FieldView {
                        group,
                        name,
                        colour,
                        on: true,
                    });
                }
                let chosen = shown.on();
                out.push(BlockView::Colours {
                    group: index(p.row, shown.id),
                    title: if fields.len() > 1 {
                        "Colours".into()
                    } else {
                        g.title.clone()
                    },
                    fields,
                    squares: (shown.choices.iter().enumerate())
                        .filter_map(|(at, c)| {
                            Some(SquareView {
                                at,
                                colour: c.swatch?,
                                on: chosen == Some(at),
                                dash: c.is_automatic(),
                            })
                        })
                        .collect(),
                    items: (shown.choices.iter().enumerate())
                        .filter(|(_, c)| c.swatch.is_none())
                        .filter_map(card)
                        .collect(),
                });
            }
            how @ (How::Value | How::Slider) => {
                let at = value_now(o, group, g).or(on);
                let last = g.choices.len().saturating_sub(1).max(1);
                out.push(BlockView::Value {
                    group,
                    title: g.title.clone(),
                    value: at.map_or(String::new(), |i| g.choices[i].name.clone()),
                    part: (how == How::Slider).then(|| at.map_or(0.0, |i| i as f32 / last as f32)),
                    opens: g.id == GroupId::Number,
                });
            }
        }
        let repairs = order::repairs(here, g.id);
        if !repairs.is_empty() {
            out.push(BlockView::Buttons(
                repairs
                    .into_iter()
                    .map(|(at, b)| button_view(Target::Repair { group, at }, &b, Look::Plain))
                    .collect(),
            ));
        }
    }

    /// The crank that belongs to the bike's gear set.
    pub(super) fn gear_sets_crank<'a>(&self, ctx: &Ctx<'a>) -> Option<&'a Part> {
        let bike = self.stand_bike(ctx.garage)?;
        let set = ctx.garage.equipped(&bike.id, Slot::Groupset);
        set.and_then(|set| {
            ctx.garage
                .with_groupset(set.id)
                .filter_map(|i| ctx.cat.get(&i.part))
                .find(|p| p.slot == Slot::Crankset)
        })
        .or_else(|| ctx.cat.base(Slot::Crankset, bike.profile().bike()))
    }

    /// The small picture of a choice.
    fn thumb(&self, ctx: &Ctx, here: &Here, id: GroupId, what: &What) -> Option<ThumbKey> {
        let paint = here.bike.paint().unwrap_or(here.look.frame);
        let part = |p: &Part, profile, paint| {
            Some(ThumbKey::Part(PartThumb {
                profile,
                slot: p.slot.id().into(),
                model: p.model.clone(),
                paint,
            }))
        };
        let mine = here.bike.profile();
        match what {
            What::Part(i) if !matches!(id, GroupId::Colour(_)) => {
                let p = ctx.cat.get(i)?;
                if !p.slot.is_kit() {
                    return part(p, mine, paint);
                }
            }
            What::GearSetsCrank => return part(self.gear_sets_crank(ctx)?, mine, paint),
            What::Item(i) => {
                // (As it looks on the bike it is on, a spare one on this.)
                let p = ctx.cat.get(&ctx.garage.item(*i)?.part)?;
                let (profile, paint) = ctx.garage.bike_of(*i).map_or((mine, paint), |b| {
                    (b.profile(), b.paint().unwrap_or(here.look.frame))
                });
                return part(p, p.profile.unwrap_or(profile), paint);
            }
            What::Bike(b) => {
                let b = ctx.garage.bike(b)?;
                let f = ctx.garage.part_on(ctx.cat, b, Slot::Frame)?;
                return part(f, b.profile(), b.paint().unwrap_or(here.look.frame));
            }
            What::NewBike(f) => {
                let f = ctx.cat.get(f)?;
                let own = ocw_assets::livery::default_paint(&f.model);
                return part(f, f.profile?, own.unwrap_or(here.look.frame));
            }
            What::SpareFrame(i) => {
                let f = ctx.cat.get(&ctx.garage.item(*i)?.part)?;
                return Some(ThumbKey::Part(PartThumb {
                    profile: f.profile?,
                    slot: ocw_render::thumb_shots::FRAMESET.into(),
                    model: f.model.clone(),
                    paint: here.look.frame,
                }));
            }
            _ => {}
        }
        let (look, kit) = self.dressed(ctx, Some(what));
        let shot = match what {
            _ if matches!(id, GroupId::Colour(_)) => RiderShot::Glasses,
            What::Free(super::picker::Free::Hair(i)) => RiderShot::of_hair(*i),
            _ => shot_of(id),
        };
        Some(ThumbKey::Rider(RiderThumb { look, kit, shot }))
    }

    /// What of the open page or list goes by `name` (scripts): a part's id,
    /// a choice's or a row's name – also on another sheet –, or a button.
    pub(super) fn target_named(&self, ctx: &Ctx, name: &str) -> Option<Target> {
        let v = self.panel_view(ctx)?;
        let o = self.page.as_ref()?;
        let button = match name {
            "yes" => Some(Target::Yes),
            "no" => Some(Target::No),
            "undo" => Some(Target::Undo),
            "sell" => Some(Target::Sell),
            "buy" => Some(Target::Buy),
            "more" => Some(Target::More),
            "list" => Some(Target::Back),
            "value" => {
                let mut l = page_lines(&v).into_iter().flatten();
                l.find(|t| matches!(t, Target::Value(_)))
            }
            _ => None,
        };
        if button.is_some() {
            return button;
        }
        let same = |s: &str| s.to_lowercase() == name;
        let Some(row) = o.row else {
            return v.list.iter().position(|r| same(&r.name)).map(Target::Row);
        };
        let here = self.here(ctx, None, o.full_build)?;
        order::page(&here, row).groups.iter().find_map(|g| {
            let at = g.choices.iter().position(|c| {
                // (By its number where the shop has the same.)
                let item = |i: &u32| {
                    name == format!("item:{i}")
                        || ctx.garage.item(*i).is_some_and(|i| i.part == name)
                };
                same(&c.name)
                    || match &c.what {
                        What::Part(id) | What::NewBike(id) | What::Bike(id) => id == name,
                        What::Item(i) | What::SpareFrame(i) => item(i),
                        _ => false,
                    }
            })?;
            Some(Target::Choice {
                group: index(row, g.id),
                at,
            })
        })
    }

    /// Presses what goes by `name` ([`Self::target_named`]), if it is there.
    pub(super) fn press_named(&mut self, name: &str, ctx: &Ctx) {
        if let Some(t) = self.target_named(ctx, name) {
            self.press(t, ctx);
        }
    }

    // --- What a press does ----------------------------------------------

    /// The panel's share of an input: `false`, it is the scene's.
    pub(super) fn page_act(&mut self, a: Act, ctx: &Ctx) -> bool {
        if !self.panel_shows() {
            return false;
        }
        if !matches!(
            a,
            Act::Hover(_) | Act::Orbit(..) | Act::Zoom(_) | Act::Point(_)
        ) && let Some(o) = &mut self.page
        {
            o.said = None;
        }
        let asking = self.page.as_ref().is_some_and(|o| o.ask.is_some());
        match a {
            Act::Press(t) => self.press(t, ctx),
            Act::Hover(t) => self.hover(t, ctx),
            Act::Left | Act::Right | Act::Up | Act::Down => self.step_mark(a, ctx),
            Act::Hold(h) => {
                if let Some(Open {
                    mark: Target::Value(group),
                    ..
                }) = self.page
                {
                    self.step_value(group, h.dir, h.tens, ctx);
                }
            }
            // Enter keeps a value on its way (typed, stepped).
            Act::Confirm if self.page.as_ref().is_some_and(Open::changing) => {
                self.page_act(Act::NumberOk, ctx);
            }
            Act::Confirm => {
                if let Some(t) = self.page.as_ref().map(|o| o.mark) {
                    self.press(t, ctx);
                }
            }
            // The box's button; never the answer to its question, and never
            // Undo, so that pressing twice does nothing twice.
            Act::Action if !asking => self.press(Target::Buy, ctx),
            Act::SlotPrev | Act::SlotNext if !asking => {
                let n = Tab::ALL.len();
                let d = if a == Act::SlotNext { 1 } else { n - 1 };
                if let Some(o) = &self.page {
                    let at = Tab::ALL.iter().position(|t| *t == o.tab).unwrap_or(0);
                    self.press(Target::Tab((at + d) % n), ctx);
                }
            }
            Act::PressNth(n) => {
                // The n-th choice of the page (or row of the list).
                let t = self.panel_view(ctx).and_then(|v| nth(&v, n));
                if let Some(t) = t {
                    if let Some(o) = &mut self.page {
                        o.mark = t;
                    }
                    self.press(t, ctx);
                }
            }
            Act::Digit(d) => self.type_number(ctx, |n, typed| {
                let n = if typed { n } else { 0 };
                let next = n * 10 + u16::from(d);
                if next > MAX_RACE_NUMBER { n } else { next }
            }),
            Act::NoNumber => self.type_number(ctx, |_, _| 0),
            Act::NumberOk => {
                self.keep_draft();
                if let Some(o) = &mut self.page {
                    o.keys = false;
                }
            }
            Act::Erase
                if self
                    .page
                    .as_ref()
                    .is_some_and(|o| o.keys || o.draft.is_some()) =>
            {
                self.type_number(ctx, |n, _| n / 10);
            }
            Act::Back | Act::BackButton | Act::Erase => self.back(ctx),
            Act::Orbit(d, dt) => {
                if self.dressing() {
                    self.yaw += d.x;
                } else {
                    self.orbit.turn(d, dt);
                }
            }
            // A press on the bike or the rider itself opens its row; the
            // mouse there marks it in the list.
            Act::Activate(at) if !asking => return self.press_scene(at, ctx),
            Act::Point(at) if !asking => self.point_scene(at, ctx),
            Act::GoRide
            | Act::Room
            | Act::PhotoWall
            | Act::Catalogue
            | Act::OpenRow(..)
            | Act::OpenTab(_)
            | Act::Zoom(_) => return false,
            _ => {}
        }
        true
    }

    /// The row and group of what of the bike or the rider is at `at`.
    fn row_at(&self, at: Vec2, ctx: &Ctx) -> Option<(RowId, GroupId)> {
        if self.dressing() {
            let i = self.rider_hit(ctx, at)?;
            Some(row_of_slot(Region::ALL[i].slot()))
        } else {
            let i = self.bike_hit(ctx, at)?;
            Some(row_of_part(ctx.anchors[i].0))
        }
    }

    /// The part of the bike or the rider at `at`: its page.
    fn press_scene(&mut self, at: Vec2, ctx: &Ctx) -> bool {
        let Some((row, group)) = self.row_at(at, ctx) else {
            return false;
        };
        self.open_row(row, Some(group), ctx);
        true
    }

    /// The mouse over the bike or the rider beside the list: the marker is
    /// on the row a press there opens.
    fn point_scene(&mut self, at: Vec2, ctx: &Ctx) {
        let Some(tab) = (self.page.as_ref())
            .filter(|o| o.row.is_none())
            .map(|o| o.tab)
        else {
            return;
        };
        let row = self.row_at(at, ctx).and_then(|(row, _)| {
            let here = self.here(ctx, None, false)?;
            order::rows(&here, tab).iter().position(|r| r.id == row)
        });
        if let (Some(o), Some(i)) = (&mut self.page, row) {
            o.mark = Target::Row(i);
        }
    }

    /// One step back: the question, the keys, the page, and out.
    fn back(&mut self, ctx: &Ctx) {
        let Some(o) = &mut self.page else { return };
        if o.ask.take().is_some() {
            o.mark = Target::Buy;
            return;
        }
        // A number half typed is not kept.
        if o.keys || o.draft.as_ref().is_some_and(|d| d.typed) {
            o.keys = false;
            o.draft = None;
            // (Nor shown any longer where it could only be looked at.)
            if matches!(o.tried, Some(What::Number(_))) {
                o.tried = None;
            }
            return;
        }
        if let Some(row) = o.row {
            self.leave_page();
            self.unturn();
            let at = self.here(ctx, None, false).and_then(|h| {
                let tab = tab_of(row);
                order::rows(&h, tab).iter().position(|r| r.id == row)
            });
            if let Some(o) = &mut self.page {
                o.row = None;
                o.more = false;
                o.mark = Target::Row(at.unwrap_or(0));
            }
            return;
        }
        // Out: to the start room's list, or of the workshop. (Opened from
        // the account page there is no ride behind it: the page's own Back.)
        if self.room {
            self.leave_page();
            self.later.push(Out::ToList);
        } else if !self.page_back {
            self.leave_page();
            let out = self.leave(None);
            self.later.extend(out);
        }
    }

    /// The pointer is on `t` (none: on nothing any more).
    fn hover(&mut self, t: Option<Target>, ctx: &Ctx) {
        let preview = self.what_at(t, ctx);
        let Some(o) = self.page.as_mut().filter(|o| o.ask.is_none()) else {
            return;
        };
        if let Some(t) = t {
            o.mark = t;
        }
        o.preview = preview;
    }

    /// The choice `t` stands for on the open page.
    fn what_at(&self, t: Option<Target>, ctx: &Ctx) -> Option<What> {
        let Some(Target::Choice { group, at }) = t else {
            return None;
        };
        let o = self.page.as_ref()?;
        let here = self.here(ctx, None, o.full_build)?;
        let id = o.row?.groups(answers()).get(group)?.0;
        Some(order::choices(&here, id).get(at)?.what.clone())
    }

    fn press(&mut self, t: Target, ctx: &Ctx) {
        let Some(o) = &mut self.page else { return };
        // While a question is open only its answers count.
        if o.ask.is_some() && !matches!(t, Target::Yes | Target::No | Target::Back) {
            return;
        }
        // (*Back* says itself what it keeps.)
        if !matches!(
            t,
            Target::Step { .. } | Target::Value(_) | Target::Key(_) | Target::Back
        ) {
            self.keep_draft();
        }
        let Some(o) = &mut self.page else { return };
        // The marker stays where the press was; the buttons of the box come
        // and go.
        if !matches!(
            t,
            Target::Buy | Target::Undo | Target::Yes | Target::No | Target::Back | Target::Key(_)
        ) {
            o.mark = match t {
                Target::Step { group, .. } => Target::Value(group),
                t => t,
            };
        }
        let (tab, row, full) = (o.tab, o.row, o.full_build);
        let tried = o.tried.clone();
        match t {
            Target::Back => self.back(ctx),
            Target::Tab(i) => {
                if let Some(tab) = Tab::ALL.get(i) {
                    self.open_tab(*tab);
                }
            }
            Target::Row(i) => {
                let id = (self.here(ctx, None, false))
                    .and_then(|h| order::rows(&h, tab).get(i).map(|r| r.id));
                let Some(id) = id else { return };
                if let Some(line) = id.opens() {
                    self.leave_page();
                    if let Some(o) = &mut self.page {
                        o.row = None;
                    }
                    self.later.push(Out::Line(line.into()));
                } else {
                    self.open_row(id, None, ctx);
                }
            }
            Target::Room => self.go_room(ctx.layout),
            Target::OnBike => {
                self.leave_page();
                self.go(View::TryOn, ctx.layout);
            }
            Target::GoRide => {
                if let Some(o) = (!self.page_back).then(|| self.go_ride()).flatten() {
                    self.later.push(o);
                }
            }
            Target::Sheet { group, by } => self.turn_sheet(group, by, ctx),
            Target::Field(g) => o.field = Some(g),
            Target::Step { group, by } => self.step_value(group, by, false, ctx),
            Target::Value(group) => {
                let number = row.map(|r| r.groups(answers())[group].0) == Some(GroupId::Number);
                if number {
                    o.behind = true;
                    o.keys = !o.keys;
                    if !o.keys {
                        self.keep_draft();
                    }
                } else {
                    self.step_value(group, 1, false, ctx);
                }
            }
            Target::Key(k) => {
                let a = match k {
                    NumberKey::Digit(d) => Act::Digit(d),
                    NumberKey::None => Act::NoNumber,
                    NumberKey::Erase => Act::Erase,
                    NumberKey::Ok => Act::NumberOk,
                };
                self.page_act(a, ctx);
            }
            Target::More => o.more = !o.more,
            Target::Undo => {
                // (What is given back is not on the stand any longer.)
                o.tried = None;
                o.preview = None;
                self.changed = true;
                self.later.push(Out::Line("workshop.undo".into()));
            }
            Target::No => {
                o.ask = None;
                o.mark = o.picked.as_ref().map_or(Target::Back, |_| o.mark);
            }
            Target::Yes => {
                if let Some(a) = o.ask.take() {
                    o.mark = Target::Buy;
                    o.picked = None;
                    o.untry_bike();
                    self.changed = true;
                    self.later.push(Out::Line(a.line));
                }
            }
            Target::Choice { .. } | Target::Buy | Target::Sell | Target::Repair { .. } => {
                let Some(row) = row else { return };
                let Some(here) = self.here(ctx, tried.as_ref(), full) else {
                    return;
                };
                self.press_choice(t, row, &here, ctx);
            }
        }
    }

    fn press_choice(&mut self, t: Target, row: RowId, here: &Here, ctx: &Ctx) {
        let page = order::page(here, row);
        let find = |w: &What| {
            let mut all = page.groups.iter().flat_map(|g| &g.choices);
            all.find(|c| c.what == *w).cloned()
        };
        let Some(o) = &mut self.page else { return };
        let does = match t {
            Target::Choice { group, at } => {
                let Some(c) = Self::card_at(&page, group, at).cloned() else {
                    return;
                };
                o.picked = Some(c.what.clone());
                match order::press(here, &c) {
                    // What is on takes off what was tried in its place.
                    Press::Nothing => {
                        o.tried = None;
                        o.preview = None;
                        return;
                    }
                    Press::Try => {
                        o.tried = Some(c.what.clone());
                        o.preview = None;
                        return;
                    }
                    Press::Page => return,
                    Press::PutOn(line) => {
                        o.tried = None;
                        // (On until the account has answered.)
                        o.preview = Some(c.what.clone());
                        if let What::Bike(id) = &c.what {
                            let to = self.bikes.iter().position(|b| b == id);
                            if let Some(to) = to {
                                self.start_swap(to, ctx.layout);
                            }
                            return;
                        }
                        Does::Run(line)
                    }
                }
            }
            Target::Repair { group, at } => {
                let id = row.groups(answers()).get(group).map(|g| g.0);
                let fix = id.and_then(|id| {
                    let mut all = order::repairs(here, id).into_iter();
                    all.find(|(i, _)| *i == at)
                });
                match fix {
                    Some((_, b)) => b.does,
                    None => return,
                }
            }
            Target::Sell => {
                let Some((c, b)) = (o.picked.as_ref().and_then(find))
                    .and_then(|c| order::sell(here, &c).map(|b| (c, b)))
                else {
                    return;
                };
                if let Does::Ask(line) = b.does {
                    o.ask = Some(Ask {
                        text: format!("{} {}?", here.sell_word(), name_of(here, &c)),
                        detail: order::lost(here, &c).join("\n"),
                        yes: b.label,
                        line,
                        sells: true,
                    });
                    o.mark = Target::No;
                }
                return;
            }
            _ => {
                let Some(c) = here.tried.and_then(find) else {
                    return;
                };
                let Some(b) = order::button(here, &c) else {
                    return;
                };
                if let Does::Ask(line) = b.does {
                    o.ask = Some(Ask {
                        text: format!("Buy {}?", name_of(here, &c)),
                        detail: order::costs(here, &c),
                        // (Half as wide as the button that asked.)
                        yes: match b.label.split_once(" · ") {
                            Some((_, price)) => format!("Buy · {price}"),
                            None => b.label,
                        },
                        line,
                        sells: false,
                    });
                    o.mark = Target::Yes;
                    return;
                }
                // (Bought or moved: nothing pressed is left to sell.)
                if matches!(b.does, Does::Run(_)) {
                    o.picked = None;
                    // A second press right after it has nothing to buy; it
                    // shows until the answer is there.
                    o.preview = o.tried.take();
                    if !matches!(o.preview, Some(What::Part(_) | What::Item(_))) {
                        o.preview = None;
                    }
                }
                b.does
            }
        };
        match does {
            Does::Run(line) => {
                self.changed = true;
                self.later.push(Out::Line(line));
            }
            Does::SignIn => self.later.push(Out::Line("account signin".into())),
            Does::Ask(_) | Does::Nothing => {}
        }
    }

    fn turn_sheet(&mut self, group: usize, by: i32, ctx: &Ctx) {
        let Some((_, g, per)) = self.group(group, ctx) else {
            return;
        };
        let Some(o) = &self.page else { return };
        let Some(here) = self.here(ctx, o.tried.as_ref(), o.full_build) else {
            return;
        };
        let of = order::sheets(g.choices.len(), per) as i32;
        let at = sheet_now(&here, o, &g, group, per) as i32;
        let next = (at + by).rem_euclid(of) as usize;
        if let Some(o) = &mut self.page {
            o.set_sheet(group, next);
        }
    }

    /// Group `group` of the open page, and the pictures on its sheet.
    fn group(&self, group: usize, ctx: &Ctx) -> Option<(RowId, Group, usize)> {
        let o = self.page.as_ref()?;
        let row = o.row?;
        let here = self.here(ctx, None, o.full_build)?;
        let id = row.groups(answers()).get(group)?.0;
        let g = order::page(&here, row)
            .groups
            .into_iter()
            .find(|g| g.id == id)?;
        let per = per_of(&g, row, on_phone(ctx.size));
        Some((row, g, per))
    }

    /// − and +, ← and → on a value.
    fn step_value(&mut self, group: usize, by: i32, tens: bool, ctx: &Ctx) {
        let Some((_, g, _)) = self.group(group, ctx) else {
            return;
        };
        let Some(o) = &mut self.page else { return };
        if o.ask.is_some() {
            return;
        }
        let n = g.choices.len() as i32;
        let at = value_now(o, group, &g).or(g.on()).unwrap_or(0) as i32;
        let next = if tens && g.id == GroupId::Number {
            // From ten to ten.
            let t = if by > 0 {
                at / 10 + 1
            } else {
                (at + 9) / 10 - 1
            };
            (t * 10).clamp(0, n - 1)
        } else if n <= 3 {
            (at + by).rem_euclid(n)
        } else {
            (at + by).clamp(0, n - 1)
        };
        if let What::With(full) = g.choices[next as usize].what {
            o.full_build = full;
            return;
        }
        self.draft_to(group, &g, next as usize, REST_S, false, ctx);
    }

    /// The value of `group` goes to its choice `at`, kept after `wait`.
    fn draft_to(&mut self, group: usize, g: &Group, at: usize, wait: f32, typed: bool, ctx: &Ctx) {
        let (Some(c), Some(here)) = (g.choices.get(at), self.here(ctx, None, false)) else {
            return;
        };
        let press = order::press(&here, c);
        let Some(o) = &mut self.page else { return };
        o.preview = None;
        o.behind = g.id == GroupId::Number;
        let there = |w: &What| g.choices.iter().any(|c| c.what == *w);
        if press == Press::Try {
            // Looking only: it stays shown, the draft below keeps nothing –
            // it only waits for the number's next digit.
            o.picked = Some(c.what.clone());
            o.tried = o.picked.clone();
        } else if o.tried.as_ref().is_some_and(there) {
            o.tried = None;
        }
        o.draft = Some(Draft {
            group,
            what: c.what.clone(),
            line: match press {
                Press::PutOn(l) => Some(l),
                _ => None,
            },
            wait,
            typed,
        });
    }

    /// The race number typed: `f` of what is there and whether it was typed.
    fn type_number(&mut self, ctx: &Ctx, f: impl Fn(u16, bool) -> u16) {
        let group = index(RowId::Jersey, GroupId::Number);
        let Some(o) = &self.page else { return };
        if o.row != Some(RowId::Jersey) || o.ask.is_some() {
            return;
        }
        let (now, typed) = match &o.draft {
            Some(Draft {
                what: What::Number(n),
                typed,
                ..
            }) => (*n, *typed),
            _ => (number_shown(o, ctx), false),
        };
        // Time for the next digit; with the keys open until OK.
        let wait = if o.keys { f32::INFINITY } else { TYPED_REST_S };
        let Some((_, g, _)) = self.group(group, ctx) else {
            return;
        };
        if let Some(o) = &mut self.page {
            o.mark = Target::Value(group);
        }
        self.draft_to(group, &g, f(now, typed).into(), wait, true, ctx);
    }

    // --- The keys' marker ------------------------------------------------

    /// The arrows: over the page as it is shown, a line at a time.
    fn step_mark(&mut self, a: Act, ctx: &Ctx) {
        let Some(v) = self.panel_view(ctx) else {
            return;
        };
        let Some(o) = &self.page else { return };
        let upright = on_phone(ctx.size);
        let mark = o.mark;
        let list = list_lines(&v);
        let mut page = page_lines(&v);
        // (On a phone it is over the scene, above the page.)
        if let Some(b) = &v.extra
            && upright
            && o.ask.is_none()
            && !o.keys
        {
            page.insert(0, vec![b.target]);
        }
        let in_list =
            v.title.is_none() || (!upright && o.ask.is_none() && place(&list, mark).is_some());
        let lines = if in_list { &list } else { &page };
        let Some((l, c)) = place(lines, mark) else {
            // What it was on is gone: the first thing there is.
            let first = lines.first().and_then(|l| l.first()).copied();
            return self.mark(first, ctx);
        };
        let side = if a == Act::Right { 1 } else { -1 };
        let next = match a {
            Act::Up | Act::Down => {
                let to = if a == Act::Up {
                    l.checked_sub(1)
                } else {
                    Some(l + 1)
                };
                to.and_then(|i| lines.get(i)).map(|to| {
                    // (To the open tab, not to another one.)
                    let open = Target::Tab(v.tabs.1);
                    if to.contains(&open) {
                        return open;
                    }
                    // The nearest one across.
                    let x = (c as f32 + 0.5) / lines[l].len() as f32;
                    to[((x * to.len() as f32) as usize).min(to.len() - 1)]
                })
            }
            _ if o.on_value() && !in_list => {
                if let Target::Value(g) = mark {
                    self.step_value(g, side, false, ctx);
                }
                return;
            }
            _ => match (c as i32 + side)
                .try_into()
                .ok()
                .and_then(|c: usize| lines[l].get(c))
            {
                Some(t) => Some(*t),
                // Past the edge: the next line's picture, the next sheet, or
                // between list and page.
                None => {
                    if let Target::Choice { group, at } = mark
                        && side > 0
                        && let Some(t) = lines.get(l + 1).and_then(|l| l.first())
                        && *t == (Target::Choice { group, at: at + 1 })
                    {
                        return self.mark(Some(*t), ctx);
                    }
                    if let Target::Choice { group, .. } = mark
                        && !in_list && let Some(BlockView::Pictures {
                        cards,
                        sheet,
                        ..
                    }) = v
                        .blocks
                        .iter()
                        .find(|b| matches!(b, BlockView::Pictures { group: g, .. } if *g == group))
                        && (if side > 0 {
                            sheet.0 < sheet.1
                        } else {
                            sheet.0 > 1
                        })
                    {
                        let (first, n) = (cards[0].at, cards.len());
                        self.turn_sheet(group, side, ctx);
                        let at = if side > 0 { first + n } else { first - 1 };
                        Some(Target::Choice { group, at })
                    } else if in_list && side > 0 && v.title.is_some() {
                        page.first().and_then(|l| l.first()).copied()
                    } else if in_list && side > 0 && matches!(mark, Target::Row(_)) {
                        // (Not *Room* or *Go Ride!*: an arrow never leaves.)
                        return self.press(mark, ctx);
                    } else if !in_list && side < 0 && !upright {
                        v.list.iter().position(|r| r.open).map(Target::Row)
                    } else {
                        None
                    }
                }
            },
        };
        if next.is_some() {
            self.mark(next, ctx);
        }
    }

    /// The marker goes to `t`; a choice there shows on the bike or rider.
    fn mark(&mut self, t: Option<Target>, ctx: &Ctx) {
        let preview = self.what_at(t, ctx);
        if let (Some(o), Some(t)) = (&mut self.page, t) {
            o.mark = t;
            if o.ask.is_none() {
                o.preview = preview;
            }
        }
    }
}

/// The lines of the list, top to bottom; *Room* over the scene is right of
/// the tabs.
fn list_lines(v: &PageView) -> Vec<Vec<Target>> {
    let tabs = (0..v.tabs.0.len()).map(Target::Tab);
    let mut out: Vec<Vec<Target>> = vec![tabs.chain([Target::Room]).collect()];
    out.extend((0..v.list.len()).map(|i| vec![Target::Row(i)]));
    let ride = v.go_ride.then_some(Target::GoRide);
    out.push(v.extra.iter().map(|b| b.target).chain(ride).collect());
    out.retain(|l| !l.is_empty());
    out
}

/// The lines of the page and its box; a question or the number's keys have
/// the marker to themselves.
fn page_lines(v: &PageView) -> Vec<Vec<Target>> {
    let mut out: Vec<Vec<Target>> = Vec::new();
    let buttons = v.buy.iter().flat_map(|b| &b.buttons).map(|b| b.target);
    let buttons: Vec<Target> = buttons.collect();
    if v.buy.as_ref().is_some_and(|b| b.keys) {
        return NumberKey::ROWS
            .iter()
            .map(|l| l.iter().map(|k| Target::Key(*k)).collect())
            .collect();
    }
    if buttons.contains(&Target::Yes) {
        return vec![buttons];
    }
    for b in &v.blocks {
        let mut cards = |group: usize, all: &[CardView]| {
            for l in all.chunks(4) {
                out.push(
                    l.iter()
                        .map(|c| Target::Choice { group, at: c.at })
                        .collect(),
                );
            }
        };
        match b {
            BlockView::Pictures {
                group, cards: all, ..
            } => cards(*group, all),
            BlockView::Colours {
                group,
                fields,
                squares,
                items,
                ..
            } => {
                if fields.len() > 1 {
                    out.push(fields.iter().map(|f| Target::Field(f.group)).collect());
                }
                for l in squares.chunks(7) {
                    out.push(
                        l.iter()
                            .map(|s| Target::Choice {
                                group: *group,
                                at: s.at,
                            })
                            .collect(),
                    );
                }
                for l in items.chunks(4) {
                    out.push(
                        l.iter()
                            .map(|c| Target::Choice {
                                group: *group,
                                at: c.at,
                            })
                            .collect(),
                    );
                }
            }
            BlockView::Value { group, .. } => out.push(vec![Target::Value(*group)]),
            BlockView::Buttons(l) => out.extend(l.iter().map(|b| vec![b.target])),
            BlockView::Fold { .. } => out.push(vec![Target::More]),
            BlockView::Lines(_) => {}
        }
    }
    if !buttons.is_empty() {
        out.push(buttons);
    }
    out
}

fn place(lines: &[Vec<Target>], t: Target) -> Option<(usize, usize)> {
    lines
        .iter()
        .enumerate()
        .find_map(|(l, all)| Some((l, all.iter().position(|x| *x == t)?)))
}

/// `workshop press N`: the n-th choice of the page, or row of the list.
fn nth(v: &PageView, n: usize) -> Option<Target> {
    if v.title.is_none() {
        return (n < v.list.len()).then_some(Target::Row(n));
    }
    page_lines(v)
        .into_iter()
        .flatten()
        .filter(|t| matches!(t, Target::Choice { .. } | Target::Value(_)))
        .nth(n)
}

/// The pictures of `g` on one sheet; the jersey's types share the page with
/// five more groups.
fn per_of(g: &Group, row: RowId, upright: bool) -> usize {
    if g.id == GroupId::Part(Slot::Jersey) {
        4
    } else {
        per_sheet(upright, row == RowId::Hair)
    }
}

fn sheet_now(here: &Here, o: &Open, g: &Group, group: usize, per: usize) -> usize {
    o.sheet(group)
        .unwrap_or_else(|| order::first_sheet(here, g, per))
        .min(order::sheets(g.choices.len(), per) - 1)
}

/// Where a value of `g` on its way is, or one that is only looked at.
fn value_now(o: &Open, group: usize, g: &Group) -> Option<usize> {
    let draft = o.draft.as_ref().filter(|d| d.group == group);
    let what = draft.map(|d| &d.what).or(o.tried.as_ref())?;
    g.choices.iter().position(|c| c.what == *what)
}

/// The race number on the rider: typed, looked at or worn.
fn number_shown(o: &Open, ctx: &Ctx) -> u16 {
    let draft = o.draft.as_ref().map(|d| &d.what);
    match draft.or(o.tried.as_ref()) {
        Some(What::Number(n)) => *n,
        _ => ctx.look.design.number,
    }
}

fn button_view(target: Target, b: &order::Button, look: Look) -> ButtonView {
    ButtonView {
        target,
        label: b.label.clone(),
        look: if b.does == Does::Nothing {
            Look::Off
        } else {
            look
        },
    }
}

/// A choice's whole name.
fn name_of(here: &Here, c: &Choice) -> String {
    match &c.what {
        What::Part(id) | What::NewBike(id) => here.cat.get(id).map_or(&c.name, |p| &p.name).clone(),
        What::Item(i) => (here.garage.item(*i))
            .and_then(|i| here.cat.get(&i.part))
            .map_or(&c.name, |p| &p.name)
            .clone(),
        What::GearSetsCrank => "The gear set's crank".into(),
        _ => c.name.clone(),
    }
}

/// What stands above the list: what becomes of the last purchase, sale or
/// repair where its page was left before the account had answered, else what
/// leaving the page did.
fn news(ctx: &Ctx, o: &Open) -> Option<String> {
    if ctx.waiting {
        return Some(order::WAITING.into());
    }
    let answer = ctx.offer.map(|(said, _)| said).or(ctx.refused);
    answer.or(o.said.as_deref()).map(str::to_string)
}

/// The box under the page.
fn the_box(ctx: &Ctx, here: &Here, o: &Open, p: &Page) -> Option<BoxView> {
    let simple = |target, label: &str, look| ButtonView {
        target,
        label: label.into(),
        look,
    };
    if let Some(a) = &o.ask {
        let (yes, no) = if a.sells {
            (Look::Plain, Look::Gold)
        } else {
            (Look::Gold, Look::Plain)
        };
        return Some(BoxView {
            name: a.text.clone(),
            place: Some(a.detail.clone()).filter(|d| !d.is_empty()),
            buttons: vec![
                simple(Target::Yes, &a.yes, yes),
                simple(Target::No, if a.sells { "Keep it" } else { "Cancel" }, no),
            ],
            ..Default::default()
        });
    }
    if o.keys {
        let n = number_shown(o, ctx);
        return Some(BoxView {
            name: if n == 0 {
                "No race number".into()
            } else {
                format!("Race number {n}")
            },
            keys: true,
            ..Default::default()
        });
    }
    let find = |w: &What| {
        let mut all = p.groups.iter().flat_map(|g| &g.choices);
        all.find(|c| c.what == *w)
    };
    if let Some(c) = o.tried.as_ref().and_then(find)
        && let Some(b) = order::button(here, c)
    {
        let cmp = order::compare(here, c);
        // (What is the rider's already can also be given back.)
        let sell = order::sell(here, c).map(|b| button_view(Target::Sell, &b, Look::Plain));
        return Some(BoxView {
            name: name_of(here, c),
            place: order::place(here, c),
            compare: cmp.text,
            refused: ctx.refused.map(str::to_string),
            note: cmp.speed.then(|| order::NO_EFFECT.to_string()),
            buttons: std::iter::once(button_view(Target::Buy, &b, Look::Gold))
                .chain(sell)
                .collect(),
            keys: false,
        });
    }
    // (A bike bought is no longer tried on: the answer is still to come.)
    if ctx.waiting {
        return Some(BoxView {
            name: order::WAITING.into(),
            ..Default::default()
        });
    }
    let sells = o
        .picked
        .as_ref()
        .and_then(find)
        .and_then(|c| Some((name_of(here, c), order::sell(here, c)?)));
    if let Some((said, undo)) = ctx.offer {
        let mut buttons = Vec::new();
        if undo {
            buttons.push(simple(Target::Undo, "Undo", Look::Plain));
        }
        if let Some((_, b)) = &sells {
            buttons.push(button_view(Target::Sell, b, Look::Plain));
        }
        return Some(BoxView {
            name: said.to_string(),
            note: sells.map(|(name, _)| name),
            buttons,
            ..Default::default()
        });
    }
    // (A short heading and the reason under it: a repair, a bike put on the
    // stand – nothing is tried on that could be the heading.)
    if let Some(why) = ctx.refused {
        let (name, why) = match why.strip_prefix("Not done: ") {
            Some(reason) => ("Not done", reason),
            None => ("No answer", why),
        };
        return Some(BoxView {
            name: name.into(),
            refused: Some(why.into()),
            ..Default::default()
        });
    }
    if let Some(said) = o.said.as_deref() {
        return Some(BoxView {
            name: said.to_string(),
            ..Default::default()
        });
    }
    let (name, b) = sells?;
    Some(BoxView {
        name,
        buttons: vec![button_view(Target::Sell, &b, Look::Plain)],
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
