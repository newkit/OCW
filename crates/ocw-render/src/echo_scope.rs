//! The echo test page's meters (spec 7.1.14): drawn into the menu panel,
//! between its text and its rows, as two strips side by side – the
//! microphone and the playback (or the echo the server's Echo bot sent
//! back) – each a label (up to two lines), a level meter and a scrolling
//! waveform:
//!
//! - **the meter:** −60 … 0 dBFS, the ranges drawn dim (grey under −30,
//!   green −30 … −6, red above), the RMS bar bright over them, a white
//!   peak-hold marker, a yellow line at the voice threshold (setting
//!   `voice.gate_db`) and the clip lamp at its right end;
//! - **the waveform:** the last seconds as columns of (min, max), drawn on
//!   a dB scale (so speech at −30 dBFS still fills half the height), the
//!   threshold as dashed yellow lines, the *speaking* lamp at its right
//!   end (the microphone's strip), the recording's progress under it.
//!
//! The app writes an [`EchoScope`] every frame (`ocw_ui::echo_test`); the
//! pictures are drawn by [`raster`] (pure, tested) into two images that
//! are reused, so a frame costs two small uploads, not new nodes.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

/// The meter's scale (dBFS) and its ranges.
pub const MIN_DB: f32 = -60.0;
pub const GREEN_LOW_DB: f32 = -30.0;
pub const GREEN_HIGH_DB: f32 = -6.0;

/// One strip's picture (px).
pub const STRIP_W: u32 = 1000;
pub const STRIP_H: u32 = 100;
/// The meter's height in it, the gap, the lamps' column (px).
const METER_H: u32 = 28;
const GAP: u32 = 6;
const LAMP_W: u32 = 34;

/// One strip's meter.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScopeMeter {
    /// The bar (dBFS).
    pub level_db: f32,
    /// The peak-hold marker (dBFS).
    pub hold_db: f32,
    /// The clip lamp.
    pub clip: bool,
}

/// One strip: its label, meter and waveform.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScopeStrip {
    /// "Microphone: USB Headset, 48 kHz - -23 dBFS (peak -12)".
    pub label: String,
    pub meter: ScopeMeter,
    /// Columns of (min, max), oldest first (−1 … 1).
    pub wave: Vec<(f32, f32)>,
    /// The *speaking* lamp (`None`: no lamp on this strip).
    pub speaking: Option<bool>,
    /// A recording's progress (0 … 1) under the waveform.
    pub progress: Option<f32>,
}

/// What the echo test page draws (both strips).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EchoScopeView {
    pub input: ScopeStrip,
    pub output: ScopeStrip,
    /// The voice threshold (dBFS).
    pub gate_db: f32,
}

/// Written by the app every frame while its page is open; `None` hides
/// the strips.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct EchoScope(pub Option<EchoScopeView>);

/// Where a level is on the meter (0 … 1).
pub fn fraction(db: f32) -> f32 {
    ((db - MIN_DB) / -MIN_DB).clamp(0.0, 1.0)
}

/// A sample on the waveform's dB scale (−1 … 1, the sign kept).
pub fn wave_scale(s: f32) -> f32 {
    let a = s.abs();
    let db = if a <= 1e-5 { -100.0 } else { 20.0 * a.log10() };
    fraction(db).copysign(s)
}

type Rgba = [u8; 4];

const BG: Rgba = [12, 14, 20, 235];
const LOW_DIM: Rgba = [52, 54, 64, 255];
const LOW: Rgba = [160, 162, 176, 255];
const GREEN_DIM: Rgba = [26, 78, 40, 255];
const GREEN: Rgba = [64, 214, 96, 255];
const HOT_DIM: Rgba = [96, 34, 28, 255];
const HOT: Rgba = [244, 82, 60, 255];
const HOLD: Rgba = [255, 255, 255, 255];
const GATE: Rgba = [250, 208, 64, 255];
const CLIP_ON: Rgba = [255, 44, 44, 255];
const CLIP_OFF: Rgba = [70, 22, 22, 255];
const TALK_ON: Rgba = [70, 236, 100, 255];
const TALK_OFF: Rgba = [24, 58, 34, 255];
const CENTRE: Rgba = [60, 64, 76, 255];
const PROGRESS: Rgba = [255, 255, 255, 220];
/// The waveforms: the microphone and the playback / echo.
pub const WAVE_IN: Rgba = [84, 200, 255, 255];
pub const WAVE_OUT: Rgba = [255, 172, 64, 255];

/// The colours of a level's range: (dim, bright).
pub fn zone_colours(db: f32) -> (Rgba, Rgba) {
    if db < GREEN_LOW_DB {
        (LOW_DIM, LOW)
    } else if db <= GREEN_HIGH_DB {
        (GREEN_DIM, GREEN)
    } else {
        (HOT_DIM, HOT)
    }
}

struct Canvas {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            px.extend_from_slice(&BG);
        }
        Self { w, h, px }
    }

    fn set(&mut self, x: u32, y: u32, c: Rgba) {
        if x < self.w && y < self.h {
            let i = ((y * self.w + x) * 4) as usize;
            self.px[i..i + 4].copy_from_slice(&c);
        }
    }

    fn rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, c: Rgba) {
        for y in y0..y1.min(self.h) {
            for x in x0..x1.min(self.w) {
                self.set(x, y, c);
            }
        }
    }
}

/// One strip's picture: straight RGBA, `w` × `h` (see the module docs).
pub fn raster(strip: &ScopeStrip, gate_db: f32, wave_colour: Rgba, w: u32, h: u32) -> Vec<u8> {
    let mut c = Canvas::new(w, h);
    let bw = w.saturating_sub(LAMP_W).max(1);
    let mh = METER_H.min(h);
    // The meter: the ranges dim, the bar bright over them.
    let level = fraction(strip.meter.level_db);
    for x in 0..bw {
        let f = (x as f32 + 0.5) / bw as f32;
        let db = MIN_DB + f * -MIN_DB;
        let (dim, bright) = zone_colours(db);
        let col = if f <= level && strip.meter.level_db > MIN_DB {
            bright
        } else {
            dim
        };
        c.rect(x, 0, x + 1, mh, col);
    }
    // Ticks every 10 dB at the bottom.
    for k in 1..6 {
        let x = (k as f32 / 6.0 * bw as f32) as u32;
        c.rect(x, mh.saturating_sub(7), x + 1, mh, BG);
    }
    // The threshold and the peak-hold marker.
    let gx = (fraction(gate_db) * bw as f32) as u32;
    c.rect(gx.saturating_sub(1), 0, gx + 1, mh, GATE);
    if strip.meter.hold_db > MIN_DB {
        let hx = (fraction(strip.meter.hold_db) * (bw - 1) as f32) as u32;
        c.rect(hx.saturating_sub(1), 0, hx + 2, mh, HOLD);
    }
    // The clip lamp.
    let lamp = |c: &mut Canvas, y0: u32, y1: u32, col: Rgba| {
        c.rect(bw + 6, y0, w.saturating_sub(2), y1, col);
    };
    lamp(
        &mut c,
        2,
        mh.saturating_sub(2),
        if strip.meter.clip { CLIP_ON } else { CLIP_OFF },
    );
    // The waveform.
    let top = mh + GAP;
    if h > top + 4 {
        let bottom = h - if strip.progress.is_some() { 6 } else { 0 };
        let cy = (top + bottom) / 2;
        let hh = (bottom - top) as f32 / 2.0 - 1.0;
        c.rect(0, cy, bw, cy + 1, CENTRE);
        let n = strip.wave.len();
        if n > 0 {
            for x in 0..bw {
                let (lo, hi) = strip.wave[(x as usize * n / bw as usize).min(n - 1)];
                let y_hi = (cy as f32 - wave_scale(hi).max(0.0) * hh).round() as u32;
                let y_lo = (cy as f32 - wave_scale(lo).min(0.0) * hh).round() as u32;
                if (lo, hi) != (0.0, 0.0) {
                    c.rect(x, y_hi.min(cy), x + 1, y_lo.max(cy + 1), wave_colour);
                }
            }
        }
        // The threshold, dashed, above and below the centre.
        let g = (fraction(gate_db) * hh) as u32;
        for x in (0..bw).step_by(12) {
            c.rect(
                x,
                cy.saturating_sub(g),
                x + 6,
                cy.saturating_sub(g) + 1,
                GATE,
            );
            c.rect(x, cy + g, x + 6, cy + g + 1, GATE);
        }
        if let Some(on) = strip.speaking {
            let y0 = cy.saturating_sub(13);
            lamp(&mut c, y0, y0 + 26, if on { TALK_ON } else { TALK_OFF });
        }
        if let Some(p) = strip.progress {
            let px = (p.clamp(0.0, 1.0) * bw as f32) as u32;
            c.rect(0, h - 4, px, h, PROGRESS);
        }
    }
    c.px
}

// ------------------------------------------------------------ the nodes

/// The strips' container in the menu panel (hidden without a scope).
#[derive(Component)]
pub struct EchoScopeNode;
/// A strip's label (0: the microphone, 1: the playback).
#[derive(Component)]
pub struct EchoScopeLabel(pub usize);
/// A strip's picture.
#[derive(Component)]
pub struct EchoScopeImage(pub usize);

/// A strip's picture height (vh) and its label's (vh).
pub const STRIP_VH: f32 = 8.0;
pub const LABEL_VH: f32 = 2.4;

/// A label's lines (it wraps; the place is kept for two).
pub const LABEL_LINES: f32 = 2.0;

/// The strips' height on the page (vh): a label of two lines over each
/// picture, the two side by side.
pub fn scope_height_vh() -> f32 {
    LABEL_LINES * LABEL_VH * crate::menu::LINE_HEIGHT + STRIP_VH + 0.4
}

fn strip_image() -> Image {
    Image::new(
        Extent3d {
            width: STRIP_W,
            height: STRIP_H,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        vec![0; (STRIP_W * STRIP_H * 4) as usize],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

/// Spawns the (hidden) strips into the menu panel.
pub(crate) fn spawn(panel: &mut ChildSpawnerCommands, images: &mut Assets<Image>) {
    panel
        .spawn((
            Node {
                display: Display::None,
                flex_direction: FlexDirection::Row,
                column_gap: vh(2.0),
                width: Val::Percent(100.0),
                ..default()
            },
            EchoScopeNode,
        ))
        .with_children(|row| {
            for i in 0..2 {
                row.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: vh(0.4),
                    flex_basis: Val::Percent(50.0),
                    flex_grow: 1.0,
                    flex_shrink: 1.0,
                    min_width: Val::ZERO,
                    ..default()
                })
                .with_children(|c| {
                    c.spawn((
                        Node {
                            height: vh(LABEL_LINES * LABEL_VH * crate::menu::LINE_HEIGHT),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        Text::new(""),
                        crate::menu::font(LABEL_VH),
                        TextColor(crate::menu::DIM),
                        EchoScopeLabel(i),
                    ));
                    c.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: vh(STRIP_VH),
                            ..default()
                        },
                        ImageNode::new(images.add(strip_image())),
                        EchoScopeImage(i),
                    ));
                });
            }
        });
}

/// Draws the strips while the menu shows a page with a scope.
pub(crate) fn draw(
    view: Res<crate::menu::MenuView>,
    scope: Option<Res<EchoScope>>,
    mut node: Query<&mut Node, With<EchoScopeNode>>,
    mut labels: Query<(&EchoScopeLabel, &mut Text)>,
    pictures: Query<(&EchoScopeImage, &ImageNode)>,
    mut images: ResMut<Assets<Image>>,
    mut last: Local<Option<EchoScopeView>>,
) {
    let Ok(mut n) = node.single_mut() else {
        return;
    };
    let shown = scope
        .as_ref()
        .and_then(|s| s.0.clone())
        .filter(|_| view.open && view.scope);
    let display = if shown.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    if n.display != display {
        n.display = display;
    }
    let Some(s) = shown else {
        *last = None;
        return;
    };
    if last.as_ref() == Some(&s) {
        return;
    }
    for (l, mut t) in &mut labels {
        let want = if l.0 == 0 {
            &s.input.label
        } else {
            &s.output.label
        };
        if t.0 != *want {
            t.0.clone_from(want);
        }
    }
    for (p, img) in &pictures {
        let (strip, colour) = if p.0 == 0 {
            (&s.input, WAVE_IN)
        } else {
            (&s.output, WAVE_OUT)
        };
        if let Some(mut image) = images.get_mut(&img.image) {
            image.data = Some(raster(strip, s.gate_db, colour, STRIP_W, STRIP_H));
        }
    }
    *last = Some(s);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &[u8], w: u32, x: u32, y: u32) -> Rgba {
        let i = ((y * w + x) * 4) as usize;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    }

    fn strip(level_db: f32, hold_db: f32, clip: bool) -> ScopeStrip {
        ScopeStrip {
            label: "Microphone".into(),
            meter: ScopeMeter {
                level_db,
                hold_db,
                clip,
            },
            wave: Vec::new(),
            speaking: Some(false),
            progress: None,
        }
    }

    #[test]
    fn scales() {
        assert_eq!(fraction(-60.0), 0.0);
        assert_eq!(fraction(0.0), 1.0);
        assert_eq!(fraction(-30.0), 0.5);
        assert_eq!(wave_scale(0.0), 0.0);
        assert!((wave_scale(1.0) - 1.0).abs() < 1e-6);
        assert!(
            (wave_scale(-0.031_622_8) + 0.5).abs() < 1e-3,
            "-30 dBFS: half"
        );
        assert_eq!(zone_colours(-40.0).1, LOW);
        assert_eq!(zone_colours(-20.0).1, GREEN);
        assert_eq!(zone_colours(-2.0).1, HOT);
    }

    /// The meter's bar fills to the level in the colour of its range; the
    /// peak marker and the threshold line sit at their levels; the clip
    /// lamp lights.
    #[test]
    fn the_meter_picture() {
        let (w, h) = (STRIP_W, STRIP_H);
        let bw = w - LAMP_W;
        let at = |db: f32| (fraction(db) * bw as f32) as u32;
        let img = raster(&strip(-20.0, -8.0, false), -45.0, WAVE_IN, w, h);
        assert_eq!(img.len(), (w * h * 4) as usize);
        let y = 8;
        assert_eq!(px(&img, w, at(-50.0), y), LOW, "under green: bright grey");
        assert_eq!(px(&img, w, at(-25.0), y), GREEN, "lit up to the level");
        assert_eq!(px(&img, w, at(-15.0), y), GREEN_DIM, "above it: dim");
        assert_eq!(px(&img, w, at(-3.0), y), HOT_DIM);
        assert_eq!(px(&img, w, at(-8.0), y), HOLD, "the peak marker");
        assert_eq!(px(&img, w, at(-45.0), y), GATE, "the threshold line");
        assert_eq!(px(&img, w, bw + 15, 12), CLIP_OFF);
        let clipped = raster(&strip(-1.0, -0.5, true), -45.0, WAVE_IN, w, h);
        assert_eq!(px(&clipped, w, bw + 15, 12), CLIP_ON);
        assert_eq!(px(&clipped, w, at(-2.0), y), HOT, "the hot range lit");
        // Silence: nothing lit, no marker.
        let quiet = raster(&strip(-100.0, -100.0, false), -45.0, WAVE_IN, w, h);
        assert_eq!(px(&quiet, w, 2, y), LOW_DIM);
    }

    /// The waveform: loud columns reach far from the centre, silent ones
    /// stay on it; the speaking lamp and the progress bar show.
    #[test]
    fn the_waveform_picture() {
        let (w, h) = (STRIP_W, STRIP_H);
        let bw = w - LAMP_W;
        let mut s = strip(-20.0, -10.0, false);
        // Left half silent, right half a loud tone.
        s.wave = (0..240)
            .map(|i| if i < 120 { (0.0, 0.0) } else { (-0.5, 0.5) })
            .collect();
        s.speaking = Some(true);
        s.progress = Some(0.5);
        let img = raster(&s, -45.0, WAVE_IN, w, h);
        let top = METER_H + GAP;
        let bottom = h - 6;
        let cy = (top + bottom) / 2;
        let lit = |x: u32| {
            (top..bottom)
                .filter(|&y| px(&img, w, x, y) == WAVE_IN)
                .count()
        };
        assert_eq!(lit(bw / 4), 0, "silence: nothing drawn");
        let loud = lit(bw * 3 / 4);
        // −6 dBFS on the dB scale: 90 % of each half.
        let half = (bottom - top) as f32 / 2.0;
        assert!(
            (loud as f32 - 2.0 * 0.9 * half).abs() < 6.0,
            "{loud} of {}",
            bottom - top
        );
        assert_eq!(px(&img, w, bw * 3 / 4, cy), WAVE_IN);
        assert_eq!(px(&img, w, bw + 15, cy), TALK_ON, "speaking");
        assert_eq!(px(&img, w, 10, h - 2), PROGRESS);
        assert_eq!(px(&img, w, bw - 10, h - 2), BG, "half done");
        s.speaking = Some(false);
        assert_eq!(
            px(&raster(&s, -45.0, WAVE_IN, w, h), w, bw + 15, cy),
            TALK_OFF
        );
        // The playback strip has no lamp.
        s.speaking = None;
        assert_eq!(px(&raster(&s, -45.0, WAVE_OUT, w, h), w, bw + 15, cy), BG);
    }
}
