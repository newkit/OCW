//! Shutters and front doors (spec 4.6 *Shutters and doors*, realism plan
//! TX29a): two sheets of pictures in the houses' texture array, drawn by our
//! own code (`bake`, with the `tools` feature), no photograph in them.
//!
//! A sheet has [`COLUMNS`] × [`ROWS`] cells, one piece to a cell: a shutter
//! leaf, a door leaf. A picture fills its cell but for a border
//! ([`GUTTER`]) that repeats its edge. Its coordinates are the piece's own,
//! 0 … 1 over the leaf from the hinge and from the top, so a slat or a panel
//! is never cut off, however large the leaf is drawn.
//!
//! **Neutral:** the picture holds how light or dark each place of the paint
//! is, [`NEUTRAL`] on average over the cell; the house's style gives the
//! colour. What is not painted – glass, a steel handle – has its own colour
//! in the picture and is told by its roughness, below [`BARE`]: no paint is
//! that smooth. The paint makes up for it ([`paint_tone`]), so a leaf has
//! the style's colour on average, as it had before there were pictures.

/// The sheets, in the order of the renderer's layers after the building
/// materials ([`crate::materials::BUILDING_IDS`]). New ones are appended.
pub const SHEET_IDS: [&str; 2] = ["shutters", "doors"];

pub const COLUMNS: usize = 4;
pub const ROWS: usize = 2;
pub const CELLS: usize = COLUMNS * ROWS;
/// The border round a cell's picture, in shares of the sheet (8 of 1024
/// texels).
pub const GUTTER: f32 = 1.0 / 128.0;
/// Mean of the paint's lightness over a cell (linear).
pub const NEUTRAL: f32 = 0.4;
/// Roughness of the roughest bare place and of the smoothest paint: between
/// them a texel is part of both (the smaller sizes, a leaf far away).
pub const BARE: [f32; 2] = [0.16, 0.54];

/// The shutters' cells ([`crate::joinery::SHEET_IDS`]'s first sheet), by the
/// names of `ocw_world`'s `ShutterKind`; further cells are empty.
pub const SHUTTERS: [&str; 4] = ["louvred", "panelled", "boarded", "heart"];
/// The doors' cells, by the names of `ocw_world`'s `DoorKind`.
pub const DOORS: [&str; 5] = ["panelled", "modern", "boarded", "heavy", "tall"];

/// What the bare places of each door add to its mean colour (linear grey).
/// The bake's tests check it.
pub const DOOR_BARE: [f32; CELLS] = [0.0090, 0.0102, 0.0, 0.0, 0.0004, 0.0, 0.0, 0.0];

/// The cells of a sheet that have a picture.
pub fn cells(sheet: &str) -> &'static [&'static str] {
    match sheet {
        "shutters" => &SHUTTERS,
        "doors" => &DOORS,
        _ => &[],
    }
}

/// The least of its colour a leaf's paint keeps, however much glass and steel
/// add (a very dark door).
pub const PAINT_LEAST: f32 = 0.25;

/// The colour (linear) the paint of a leaf is drawn in so that the leaf,
/// with the `bare` share of its picture, has the colour `tone` on average.
pub fn paint_tone(tone: [f32; 3], bare: f32) -> [f32; 3] {
    tone.map(|t| (t - bare).max(PAINT_LEAST * t))
}

/// The shader's twin (`joinery.wesl`): the colour of a texel (linear RGB
/// and roughness) on a leaf of colour `tone`.
pub fn colour_of(texel: [f32; 4], tone: [f32; 3], bare: f32) -> [f32; 3] {
    let painted = ((texel[3] - BARE[0]) / (BARE[1] - BARE[0])).clamp(0.0, 1.0);
    let paint = paint_tone(tone, bare);
    std::array::from_fn(|c| {
        // What the glass and steel of the texel bring to it; the rest is
        // paint. Linear, so that a mean of texels has the mean colour.
        let own = (texel[c] - painted * NEUTRAL).max(0.0) * (4.0 * (1.0 - painted)).min(1.0);
        ((texel[c] - own) / NEUTRAL * paint[c]).min(1.0) + own
    })
}

/// The part of a sheet a cell's picture fills: left, top, width, height in
/// shares of the sheet.
pub fn picture(cell: usize) -> [f32; 4] {
    let (w, h) = (1.0 / COLUMNS as f32, 1.0 / ROWS as f32);
    [
        (cell % COLUMNS) as f32 * w + GUTTER,
        (cell / COLUMNS) as f32 * h + GUTTER,
        w - 2.0 * GUTTER,
        h - 2.0 * GUTTER,
    ]
}

#[cfg(feature = "tools")]
pub mod bake;
