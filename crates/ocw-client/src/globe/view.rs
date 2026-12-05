//! What the globe shows of the area index at a zoom, and what a click
//! picks (spec 4.7.4 *Globe and dropdowns stay in sync*): an area is
//! **shown** at a zoom when it is big enough on the screen
//! ([`SHOW_FRACTION`] of the ground in view; countries always); a click
//! picks the **deepest area shown** under the pointer – zoomed out a
//! click on Germany picks Germany, zoomed in over the Black Forest a
//! Landkreis – and outside the built areas nothing ("Not built yet").

use ocw_world::area_index::{Area, AreaIndex, Polygon};

use super::camera::{GlobeCamera, Viewport};
use super::geo::distance_km;
use crate::region_selection::Selectable;

/// An area is shown (outlined, picked) when its size is at least this
/// share of the ground the view spans.
pub const SHOW_FRACTION: f64 = 0.06;

/// The size of an outline: its bounding box's diagonal (km).
pub fn span_km(outline: &[Polygon]) -> f64 {
    let mut it = outline.iter().flat_map(|p| p.outer.iter());
    let Some(first) = it.next() else {
        return 0.0;
    };
    let b = it.fold([first[0], first[1], first[0], first[1]], |b, q| {
        [
            b[0].min(q[0]),
            b[1].min(q[1]),
            b[2].max(q[0]),
            b[3].max(q[1]),
        ]
    });
    distance_km((b[0], b[1]), (b[2], b[3]))
}

/// Whether `area` is shown at this zoom.
pub fn is_shown(area: &Area, cam: &GlobeCamera, vp: Viewport) -> bool {
    area.is_country() || span_km(&area.outline) >= SHOW_FRACTION * cam.ground_span_km(vp)
}

/// What a click on the globe hits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pick<'a> {
    /// Space beside the Earth.
    Space,
    /// The Earth, outside every built area.
    NotBuilt { lat: f64, lon: f64 },
    /// The deepest built area shown there.
    Area(&'a Area),
}

/// The pick at pixel (px, py) of the globe's viewport.
pub fn pick<'a>(
    index: &'a AreaIndex,
    cam: &GlobeCamera,
    vp: Viewport,
    px: f64,
    py: f64,
) -> Pick<'a> {
    let Some((lat, lon)) = cam.pick(vp, px, py) else {
        return Pick::Space;
    };
    pick_at(index, cam, vp, lat, lon)
}

/// The pick at a point of the Earth.
pub fn pick_at<'a>(
    index: &'a AreaIndex,
    cam: &GlobeCamera,
    vp: Viewport,
    lat: f64,
    lon: f64,
) -> Pick<'a> {
    index
        .areas_at(lat, lon)
        .into_iter()
        .find(|a| is_shown(a, cam, vp))
        .map_or(Pick::NotBuilt { lat, lon }, Pick::Area)
}

/// The areas outlined for the dropdowns' state (4.7.4: "the areas of the
/// level the dropdowns show"): without a selection the countries; with
/// one its siblings (the dropdown it was chosen in) and its children (the
/// next dropdown). Built areas only; the selection itself is drawn apart.
pub fn outlined<'a>(index: &'a AreaIndex, current: Option<&str>) -> Vec<&'a Area> {
    let Some(area) = current.and_then(|id| index.area(id)) else {
        return index.countries();
    };
    let mut v = index.children(area.parent.as_deref());
    v.retain(|a| a.id != area.id);
    v.extend(index.children(Some(&area.id)));
    v
}

/// The camera that frames an area or ready-made region by id.
pub fn frame(index: &AreaIndex, id: &str, vp: Viewport) -> Option<GlobeCamera> {
    let s = Selectable::find(index, id)?;
    let pts: Vec<(f64, f64)> = s
        .outline()
        .iter()
        .flat_map(|p| p.outer.iter())
        .map(|q| (q[0], q[1]))
        .collect();
    GlobeCamera::frame(vp, &pts)
}

/// The point a name is written at: of a 9 × 9 grid over the largest
/// ring's bounding box, the inside point farthest from its border (the
/// middle of a thin or bent area is often outside it); the ring's middle
/// vertex if no grid point is inside.
pub fn anchor(outline: &[Polygon]) -> Option<(f64, f64)> {
    let p = outline.iter().max_by_key(|p| p.outer.len())?;
    let (mut s, mut w, mut n, mut e) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for q in &p.outer {
        s = s.min(q[0]);
        w = w.min(q[1]);
        n = n.max(q[0]);
        e = e.max(q[1]);
    }
    let k = ((s + n) / 2.0).to_radians().cos().max(0.1);
    // At most about 200 vertices for the distance (labels follow the
    // camera every frame).
    let step = (p.outer.len() / 200).max(1);
    let border: Vec<[f64; 2]> = p.outer.iter().step_by(step).copied().collect();
    let mut best: Option<(f64, [f64; 2])> = None;
    for i in 1..10 {
        for j in 1..10 {
            let c = [
                s + (n - s) * f64::from(i) / 10.0,
                w + (e - w) * f64::from(j) / 10.0,
            ];
            if !p.contains(c) {
                continue;
            }
            let d = border
                .iter()
                .map(|q| (q[0] - c[0]).powi(2) + ((q[1] - c[1]) * k).powi(2))
                .fold(f64::MAX, f64::min);
            if best.is_none_or(|(bd, _)| d > bd) {
                best = Some((d, c));
            }
        }
    }
    match best {
        Some((_, c)) => Some((c[0], c[1])),
        None => p.outer.get(p.outer.len() / 2).map(|q| (q[0], q[1])),
    }
}

/// An area's name on the globe: with its built share when it is only
/// partly built (4.7.4 Q9 (a): "Landkreis Lörrach – 39 % built").
pub fn label_text(a: &Area) -> String {
    if a.fully_built() {
        a.display_name()
    } else {
        format!(
            "{} – {} % built",
            a.display_name(),
            ocw_world::area_index::share_percent(a.built_share())
        )
    }
}

/// A name on the globe.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub id: String,
    pub text: String,
    /// The text's centre (pixels).
    pub at: [f64; 2],
}

/// The names of `areas` that fit where they are (their outline at least
/// as wide on the screen as the text, `char_px` a character), face the
/// camera and do not cover a name before them (the first areas win).
pub fn labels(areas: &[&Area], cam: &GlobeCamera, vp: Viewport, char_px: f64) -> Vec<Label> {
    let mut out = Vec::new();
    for a in areas {
        let Some((lat, lon)) = anchor(&a.outline) else {
            continue;
        };
        let Some(at) = cam.project(vp, lat, lon) else {
            continue;
        };
        if at[0] < 0.0 || at[1] < 0.0 || at[0] > vp.width || at[1] > vp.height {
            continue;
        }
        let text = label_text(a);
        let width_px = span_km(&a.outline) / cam.km_per_px(vp) * 0.7;
        if width_px < text.chars().count() as f64 * char_px {
            continue;
        }
        let half = text.chars().count() as f64 * char_px / 2.0 + 4.0;
        let tall = char_px * 2.6;
        if out.iter().any(|l: &Label| {
            let other = l.text.chars().count() as f64 * char_px / 2.0 + 4.0;
            (l.at[0] - at[0]).abs() < half + other && (l.at[1] - at[1]).abs() < tall
        }) {
            continue;
        }
        out.push(Label {
            id: a.id.clone(),
            text,
            at,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region_selection::bundled_index;

    const VP: Viewport = Viewport {
        width: 853.0,
        height: 720.0,
    };

    #[test]
    fn a_click_picks_the_deepest_area_shown_at_its_zoom() {
        let index = bundled_index().unwrap();
        // Zoomed out over Europe: a click in the Black Forest is Germany.
        let far = GlobeCamera::new(48.0, 8.0, 12_000.0);
        let px = far.project(VP, 48.45, 8.2).unwrap();
        match pick(&index, &far, VP, px[0], px[1]) {
            Pick::Area(a) => assert_eq!(a.id, "DE"),
            p => panic!("{p:?}"),
        }
        // Zoomed in over Rastatt: the Landkreis.
        let near = GlobeCamera::new(48.8, 8.25, 120.0);
        let px = near.project(VP, 48.85, 8.25).unwrap();
        match pick(&index, &near, VP, px[0], px[1]) {
            Pick::Area(a) => assert_eq!(a.name, "Landkreis Rastatt"),
            p => panic!("{p:?}"),
        }
        // In between, the Regierungsbezirk.
        let mid = GlobeCamera::new(48.5, 8.2, 2500.0);
        match pick_at(&index, &mid, VP, 48.85, 8.25) {
            Pick::Area(a) => assert_eq!(a.name, "Regierungsbezirk Karlsruhe"),
            p => panic!("{p:?}"),
        }
        // Paris is not built; space is space.
        assert!(matches!(
            pick_at(&index, &far, VP, 48.86, 2.35),
            Pick::NotBuilt { .. }
        ));
        let whole = GlobeCamera::new(0.0, 0.0, 30_000.0);
        assert_eq!(pick(&index, &whole, VP, 2.0, 2.0), Pick::Space);
    }

    #[test]
    fn outlines_follow_the_dropdowns() {
        let index = bundled_index().unwrap();
        let ids = |v: Vec<&Area>| v.into_iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        let top = ids(outlined(&index, None));
        assert!(top.contains(&"DE".to_string()) && top.contains(&"LI".to_string()));
        let rb = index
            .areas
            .iter()
            .find(|a| a.name == "Regierungsbezirk Karlsruhe")
            .unwrap();
        let shown = ids(outlined(&index, Some(&rb.id)));
        // Its sibling Freiburg and its Kreise, not itself.
        assert!(!shown.contains(&rb.id));
        assert!(
            shown
                .iter()
                .any(|i| index.area(i).unwrap().name == "Regierungsbezirk Freiburg")
        );
        assert!(
            shown
                .iter()
                .any(|i| index.area(i).unwrap().name == "Landkreis Rastatt")
        );
    }

    #[test]
    fn framing_an_area_holds_its_outline() {
        let index = bundled_index().unwrap();
        for a in &index.areas {
            let cam = frame(&index, &a.id, VP).unwrap();
            for q in a.outline.iter().flat_map(|p| p.outer.iter()) {
                let p = cam
                    .project(VP, q[0], q[1])
                    .unwrap_or_else(|| panic!("{} hidden", a.id));
                assert!(
                    p[0] >= 0.0 && p[0] <= VP.width && p[1] >= 0.0 && p[1] <= VP.height,
                    "{} outside the view",
                    a.id
                );
            }
        }
        // A district fills the view close up; a ready-made region too.
        let calw = index
            .areas
            .iter()
            .find(|a| a.name == "Landkreis Calw")
            .unwrap();
        assert!(frame(&index, &calw.id, VP).unwrap().altitude_km < 200.0);
        assert!(frame(&index, "tenerife", VP).is_some());
        assert!(frame(&index, "atlantis", VP).is_none());
    }

    #[test]
    fn labels_fit_or_are_left_out() {
        let index = bundled_index().unwrap();
        let kreise = index.children(
            index
                .areas
                .iter()
                .find(|a| a.name == "Regierungsbezirk Freiburg")
                .map(|a| a.id.as_str()),
        );
        let near = GlobeCamera::new(48.0, 8.0, 180.0);
        let l = labels(&kreise, &near, VP, 7.0);
        assert!(l.len() >= 2, "{l:?}");
        assert!(l.iter().all(|x| x.at[0] >= 0.0 && x.at[0] <= VP.width));
        let far = GlobeCamera::new(48.0, 8.0, 12_000.0);
        assert!(labels(&kreise, &far, VP, 7.0).is_empty());
        let rastatt = index
            .areas
            .iter()
            .find(|a| a.name == "Landkreis Rastatt")
            .unwrap();
        assert_eq!(label_text(rastatt), "Landkreis Rastatt – 64 % built");
        assert_eq!(label_text(index.area("LI").unwrap()), "Liechtenstein");
        // Names never cover each other.
        for (i, a) in l.iter().enumerate() {
            for b in &l[i + 1..] {
                let w = (a.text.chars().count() + b.text.chars().count()) as f64 * 7.0 / 2.0;
                assert!((a.at[0] - b.at[0]).abs() >= w || (a.at[1] - b.at[1]).abs() >= 18.0);
            }
        }
        let anchor_li = anchor(&index.area("LI").unwrap().outline).unwrap();
        assert!(index.area("LI").unwrap().contains(anchor_li.0, anchor_li.1));
    }
}
