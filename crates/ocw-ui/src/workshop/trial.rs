//! The trial pictures of the simple workshop (spec 14 Phase 4, 4T stage 1):
//! the Jersey and the Hair page drawn from [`super::order`], reachable only
//! by the developer command `workshop.trial`. It shows whether the pages
//! fit and read well; the pages that answer a press are stage 2.

use bevy::prelude::*;
use ocw_assets::parts::Slot;
use ocw_render::thumbs::{RiderShot, RiderThumb, ThumbKey, head_centre};
use ocw_render::workshop::{RiderShow, WorkshopView};
use ocw_render::workshop_page::{
    BlockView, BuyView, CardView, ListRowView, PageView, Tone as ViewTone, TrialPage, UPRIGHT_TOP,
    WIDE_RIGHT, per_sheet,
};

use super::designer::Field;
use super::model::{Ctx, Workshop};
use super::order::{self, Fold, GroupId, Here, RowId, Tab, Tone, What};
use super::picker;

/// What the command asked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trial {
    pub hair: bool,
    /// The item tried on (a part's id).
    pub try_on: Option<What>,
    /// The sheet of the pictures (from 1; none: the one with what is on).
    pub sheet: Option<usize>,
    pub more: bool,
    pub scroll: f32,
    /// The page comes this long after the app's start (s): a small picture
    /// taken while the app still compiles its shaders lacks the face.
    pub after: f32,
    /// The hearts the page reckons with (riding locally everything is free
    /// and no price would show).
    pub hearts: i64,
}

/// The kit's models without those of `slots`.
fn without(ctx: &Ctx, kit: &mut Vec<String>, slots: &[Slot]) {
    for s in slots {
        if let Some(p) = ctx.garage.kit_on(ctx.cat, *s) {
            kit.retain(|m| *m != p.model);
        }
    }
}

/// The rider with `what` on: the look and the kit's models.
fn dressed(
    ctx: &Ctx,
    (look, kit): &(ocw_core::RiderLook, Vec<String>),
    what: &What,
) -> (ocw_core::RiderLook, Vec<String>) {
    let mut kit = kit.clone();
    if let What::Part(id) = what
        && let Some(p) = ctx.cat.get(id)
    {
        without(ctx, &mut kit, &[p.slot]);
        if !p.is_base() {
            kit.push(p.model.clone());
        }
    }
    (order::look_with(*look, what).unwrap_or(*look), kit)
}

/// Puts the trial page into the frame's view: the page, the rider in the
/// free area, nothing of today's workshop over it.
pub fn show(
    t: &Trial,
    scene: &Workshop,
    ctx: &Ctx,
    size: Vec2,
    name: &str,
    view: &mut WorkshopView,
    page_out: &mut TrialPage,
) {
    let upright = size.y > size.x;
    let row = if t.hair { RowId::Hair } else { RowId::Jersey };
    let tab = if t.hair { Tab::Rider } else { Tab::Clothes };
    let here = Here {
        cat: ctx.cat,
        garage: ctx.garage,
        bike: ctx.garage.active_bike(),
        look: ocw_core::RiderLook {
            character: ctx.character,
            ..ctx.look
        },
        balance: t.hearts,
        access: order::Access::Open,
        undo: false,
        hang_frames: true,
        tried: t.try_on.as_ref(),
        full_build: false,
        answers: order::Answers::default(),
    };
    let (character, mut kit) = scene.rider_look(ctx);
    let mut look = here.look;
    look.character = character;
    if t.hair {
        // Helmet and glasses come off for the head's pages.
        without(ctx, &mut kit, &[Slot::Glasses, Slot::Lens]);
        look.character.glasses = 0;
        kit.push(ocw_assets::rider::HELMET_OFF.to_string());
    }
    let base = (look, kit);
    let shot = if t.hair {
        RiderShot::Face
    } else {
        RiderShot::Torso
    };
    let page = order::page(&here, row);
    let per = per_sheet(upright, t.hair);
    let mut blocks: Vec<BlockView> = Vec::new();
    for g in &page.groups {
        if g.fold == Fold::More && !t.more {
            continue;
        }
        let on = g.on().map(|i| &g.choices[i]);
        match g.id.how() {
            order::How::Pictures => {
                let per = if g.id == GroupId::Part(Slot::Jersey) {
                    4
                } else {
                    per
                };
                let of = order::sheets(g.choices.len(), per);
                let main = t.hair || g.id == GroupId::Design;
                let at = t
                    .sheet
                    .filter(|_| main)
                    .map_or(order::first_sheet(&here, g, per), |s| s.max(1) - 1)
                    .min(of - 1);
                let cards = g.choices.iter().skip(at * per).take(per).map(|c| {
                    let (look, kit) = dressed(ctx, &base, &c.what);
                    let (word, tone) = order::word(&here, c);
                    // (A free choice shows by its frame that it is on.)
                    let quiet = !matches!(c.what, What::Part(_));
                    CardView {
                        thumb: ThumbKey::Rider(RiderThumb { look, kit, shot }),
                        name: c.name.clone(),
                        word: if quiet { String::new() } else { word },
                        tone: match tone {
                            Tone::On => ViewTone::On,
                            Tone::Trying => ViewTone::Trying,
                            Tone::Plain => ViewTone::Plain,
                            Tone::Price => ViewTone::Price,
                            Tone::Short => ViewTone::Short,
                        },
                    }
                });
                blocks.push(BlockView::Pictures {
                    title: g.title.clone(),
                    cards: cards.collect(),
                    sheet: (at + 1, of),
                });
            }
            order::How::Colours => {
                let now = on.map_or(String::new(), |c| c.name.clone());
                let colour = on.and_then(|c| c.swatch).unwrap_or(ocw_core::Rgb(0));
                // The jersey's second colour shares the first one's grid.
                if g.id == GroupId::Colour(Field::Second)
                    && let Some(BlockView::Colours { fields, title, .. }) = blocks.last_mut()
                {
                    *title = "Colours".into();
                    fields[0].0 = format!("First: {}", fields[0].0);
                    fields.push((format!("Second: {now}"), colour, false));
                    continue;
                }
                blocks.push(BlockView::Colours {
                    title: g.title.clone(),
                    fields: vec![(now, colour, true)],
                    squares: g
                        .choices
                        .iter()
                        .enumerate()
                        .filter_map(|(i, c)| Some((c.swatch?, g.on() == Some(i), c.is_automatic())))
                        .collect(),
                });
            }
            order::How::Value | order::How::Slider => blocks.push(BlockView::Value {
                title: g.title.clone(),
                value: on.map_or(String::new(), |c| c.name.clone()),
            }),
        }
    }
    let tried = t.try_on.as_ref().and_then(|w| {
        let c = page
            .groups
            .iter()
            .flat_map(|g| &g.choices)
            .find(|c| c.what == *w)?;
        let b = order::button(&here, c)?;
        let cmp = order::compare(&here, c);
        let name = match w {
            What::Part(id) => ctx.cat.get(id).map_or(&c.name, |p| &p.name),
            _ => &c.name,
        };
        Some(BuyView {
            name: name.clone(),
            place: order::place(&here, c),
            compare: cmp.text,
            note: cmp.speed.then(|| order::NO_EFFECT.to_string()),
            enabled: b.does != order::Does::Nothing,
            button: b.label,
        })
    });
    let new = TrialPage(Some(PageView {
        tabs: (
            Tab::ALL.map(|t| t.name().to_string()).into(),
            Tab::ALL.iter().position(|x| *x == tab).unwrap_or(0),
        ),
        list: order::rows(&here, tab)
            .into_iter()
            .map(|r| ListRowView {
                name: r.id.name().into(),
                now: r.now,
                swatch: r.swatch,
                open: r.id == row,
            })
            .collect(),
        title: row.name().into(),
        hearts: ocw_core::hearts::format(t.hearts),
        blocks,
        more: page.more_label().filter(|_| !t.more),
        buy: tried,
        scroll: t.scroll,
    }));
    if *page_out != new {
        *page_out = new;
    }

    // The rider, turned to the camera, in the area the panel leaves free.
    let (look, kit) = t
        .try_on
        .as_ref()
        .map_or(base.clone(), |w| dressed(ctx, &base, w));
    let c = look.character;
    let scale = ocw_render::workshop::body_scale(&c);
    let (feet, _) = ctx.layout.mirror_rider();
    let head = head_centre(scale, c.validated().age.idle_hunch()).y;
    // What is framed: its middle's height and half its height (m).
    let (y, half) = if t.hair {
        (head - 0.03, 0.24)
    } else {
        (head - 0.33 * scale, 0.52 * scale)
    };
    // From the room's front, the wall of bikes behind the rider.
    let far = if t.hair { 1.5 } else { 2.6 };
    let eye = feet + Vec3::new(-0.42, 0.0, 0.91) * far + Vec3::Y * (y + 0.08);
    let subject = feet + Vec3::Y * y;
    // The free area (window shares) and its middle in the camera's picture.
    let (free, mid) = if upright {
        (UPRIGHT_TOP, Vec2::new(0.0, 1.0 - UPRIGHT_TOP))
    } else {
        let right = WIDE_RIGHT / 720.0 * size.y / size.x;
        (1.0, Vec2::new(right, 0.0))
    };
    let tan = half / free / eye.distance(subject);
    view.eye = eye;
    view.target = aimed(eye, subject, mid, tan, size.x / size.y);
    view.fov_y = 2.0 * tan.atan();
    view.rider = Some(RiderShow {
        look,
        kit,
        name: name.to_string(),
        on_stand: false,
        // (Hair more from the side: a ponytail hides behind the head.)
        yaw: yaw_to(eye - feet) + if t.hair { 0.7 } else { 0.2 },
        lens_cycle: false,
    });
    quiet(view);
}

/// Where a camera at `eye` looks so that `subject` is at `at` of its picture
/// (−1 … 1, up and right positive); `tan`: of half its field of view.
fn aimed(eye: Vec3, subject: Vec3, at: Vec2, tan: f32, aspect: f32) -> Vec3 {
    let mut target = subject;
    for _ in 0..12 {
        let ahead = (target - eye).normalize();
        let side = ahead.cross(Vec3::Y).normalize();
        let up = side.cross(ahead);
        let v = subject - eye;
        let d = v.dot(ahead);
        let seen = Vec2::new(v.dot(side) / (d * tan * aspect), v.dot(up) / (d * tan));
        let off = (seen - at) * tan * d;
        target = eye + ahead * d + side * (off.x * aspect) + up * off.y;
    }
    target
}

/// The rider at the mirror faces +X; turned to `to`.
fn yaw_to(to: Vec3) -> f32 {
    (-to.z).atan2(to.x)
}

/// Nothing of today's panels, signs, hints and lines.
fn quiet(v: &mut WorkshopView) {
    v.picker = None;
    v.hotspots.clear();
    v.tabs = None;
    v.condition.clear();
    v.focus = None;
    v.plus_focused = false;
    v.station_focus = None;
    v.arrival = None;
    v.status.clear();
    v.hearts.clear();
    v.hint.clear();
    v.caption = None;
    v.ride_window = false;
    v.own_back = false;
    v.back_by_mouse = false;
    v.to_workshop = None;
    v.to_dressing = None;
    v.go_ride = None;
    v.go_ride_at = None;
    v.helmet_on_hook = None;
}

/// `--try` names a part of the page, or a hair style.
pub fn parse_try(hair: bool, id: &str) -> Result<What, String> {
    if hair {
        return picker::CharSlot::Hair
            .choices()
            .into_iter()
            .find(|f| f.name().to_lowercase().ends_with(&id.to_lowercase()))
            .map(What::Free)
            .ok_or(format!("no hair style {id}"));
    }
    let p = ocw_assets::shipped::catalogue()
        .get(id)
        .filter(|p| p.slot == Slot::Jersey)
        .ok_or(format!("no jersey {id}"))?;
    Ok(What::Part(p.id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rider_stands_in_the_middle_of_the_free_area() {
        let (eye, subject) = (Vec3::new(-1.0, 1.4, 3.0), Vec3::new(0.2, 1.3, 0.9));
        for (at, aspect) in [(Vec2::new(0.5, 0.0), 1.78), (Vec2::new(0.0, 0.6), 0.46)] {
            let t = aimed(eye, subject, at, 0.5, aspect);
            use bevy::camera::CameraProjection;
            let lens = PerspectiveProjection {
                fov: 2.0 * 0.5f32.atan(),
                aspect_ratio: aspect,
                ..default()
            };
            let camera = Transform::from_translation(eye).looking_at(t, Vec3::Y);
            let clip = lens.get_clip_from_view() * camera.to_matrix().inverse();
            let p = clip.project_point3(subject);
            assert!((p.truncate() - at).length() < 1e-2, "{p}");
        }
    }
}
