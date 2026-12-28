//! The graded tonemapper table (spec 11.4.5 *Looks in the app*): reading a
//! table file, and blending it with today's picture for a strength between
//! 0 and 100 %. Pure: no GPU, no files; the same maths as
//! `scripts/colour_fit.py` (`bake`, `shown_at`).
//!
//! A table is the finished picture (linear light 0 – 1) for the scene's
//! light at 64 × 64 × 64 places, spaced evenly in stops from 2^-11 to 2^12
//! around mid-grey: the encoding of Bevy's `Tonemapping::BlenderFilmic`,
//! whose slot it takes.

use bevy::asset::RenderAssetUsages;
use bevy::image::{
    CompressedImageFormats, Image, ImageAddressMode, ImageFilterMode, ImageSampler,
    ImageSamplerDescriptor, ImageType,
};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use half::f16;

/// Texels along an edge (fixed in Bevy's shader).
pub const SIZE: usize = 64;
/// Texels of a table.
pub const TEXELS: usize = SIZE * SIZE * SIZE;
/// The stops around mid-grey (0.18) a table spans.
const EV: (f32, f32) = (-11.0, 12.0);
/// The brightest value a finished picture may have (rounding allowed).
const WHITE: f32 = 1.001;

/// Linear red, green and blue.
pub type Rgb = [f32; 3];

/// A table: 64³ colours, red fastest, then green, then blue.
#[derive(Debug, Clone, PartialEq)]
pub struct Table(pub(super) Vec<Rgb>);

impl Table {
    /// Reads a table file (KTX2, 64 × 64 × 64, 16-bit floats or RGB9E5,
    /// plain or packed with zstd); the error says what is wrong with it.
    pub fn from_ktx2(bytes: &[u8]) -> Result<Self, String> {
        if !bytes.starts_with(b"\xabKTX 20\xbb\r\n\x1a\n") {
            return Err(
                "not a KTX2 file (`colour_fit.py bake LOOK.json OUT.ktx2` makes one)".into(),
            );
        }
        // Width, height, depth: checked before anything is unpacked.
        let side = |i: usize| {
            bytes
                .get(20 + 4 * i..24 + 4 * i)
                .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let (w, h, d) = (side(0), side(1), side(2));
        if [w, h, d] != [SIZE as u32; 3] {
            return Err(format!(
                "a {w} × {h} × {d} texture, not a {SIZE} × {SIZE} × {SIZE} colour table"
            ));
        }
        let image = Image::from_buffer(
            bytes,
            ImageType::Extension("ktx2"),
            CompressedImageFormats::NONE,
            false,
            ImageSampler::Default,
            RenderAssetUsages::default(),
        )
        .map_err(|e| format!("the file does not read: {e}"))?;
        Self::new(texels(&image)?)
    }

    /// A table of these colours (red fastest), checked.
    pub fn new(texels: Vec<Rgb>) -> Result<Self, String> {
        if texels.len() != TEXELS {
            return Err(format!("{} texels instead of {TEXELS}", texels.len()));
        }
        if texels.iter().flatten().any(|v| !v.is_finite()) {
            return Err("the table has values that are no numbers".into());
        }
        let (lo, hi) = range(&texels);
        if lo < 0.0 || hi > WHITE {
            return Err(format!(
                "values from {lo:.3} to {hi:.3}: a table holds the finished picture, 0 to 1"
            ));
        }
        if hi < 0.1 {
            return Err(format!("a black table (brightest value {hi:.3})"));
        }
        Ok(Self(texels))
    }

    /// The colour of a texel (red, green, blue index).
    pub fn at(&self, r: usize, g: usize, b: usize) -> Rgb {
        self.0[r + SIZE * (g + SIZE * b)]
    }

    /// Today's picture as a table: TonyMcMapface (its own table, as Bevy
    /// ships it) at this slot's places.
    pub fn of_tony(tony: &Image) -> Result<Self, String> {
        Self::of_tony_at(tony, 0.0)
    }

    /// The same with the light `exposure` stops brighter.
    pub(super) fn of_tony_at(tony: &Image, exposure: f32) -> Result<Self, String> {
        let size = tony.texture_descriptor.size;
        let n = size.width as usize;
        let lut = texels(tony)?;
        if n < 2 || lut.len() != n * n * n {
            return Err(format!("TonyMcMapface's table has {} texels", lut.len()));
        }
        // Where each place of an axis lies in TonyMcMapface's table.
        let places: Vec<(usize, f32)> = (0..SIZE)
            .map(|i| {
                let v = light(i) * exposure.exp2();
                let p = v / (v + 1.0) * (n - 1) as f32;
                let lo = (p as usize).min(n - 2);
                (lo, p - lo as f32)
            })
            .collect();
        let mix = |a: Rgb, b: Rgb, t: f32| [0, 1, 2].map(|i| a[i] * (1.0 - t) + b[i] * t);
        let mut out = Vec::with_capacity(TEXELS);
        for &(b, tb) in &places {
            for &(g, tg) in &places {
                for &(r, tr) in &places {
                    let row = |g: usize, b: usize| {
                        let at = r + n * (g + n * b);
                        mix(lut[at], lut[at + 1], tr)
                    };
                    out.push(mix(
                        mix(row(g, b), row(g + 1, b), tg),
                        mix(row(g, b + 1), row(g + 1, b + 1), tg),
                        tb,
                    ));
                }
            }
        }
        Ok(Self(out))
    }

    /// The texture for the `BlenderFilmic` slot. Every table has the same
    /// descriptor, so the next one is written into the same texture.
    pub fn image(&self) -> Image {
        let mut data = Vec::with_capacity(TEXELS * 8);
        self.0.iter().for_each(|c| put(&mut data, *c));
        texture(data)
    }
}

/// A texel as the texture has it: four 16-bit floats.
fn put(data: &mut Vec<u8>, c: Rgb) {
    for v in [c[0], c[1], c[2], 1.0] {
        data.extend_from_slice(&f16::from_f32(v).to_le_bytes());
    }
}

const LABEL: &str = "OCW colour table";

/// Whether a texture is one of [`texture`]'s.
pub(super) fn is_ours(image: &Image) -> bool {
    matches!(&image.sampler, ImageSampler::Descriptor(d) if d.label.as_deref() == Some(LABEL))
}

/// The slot's texture of these bytes ([`Table::image`]).
pub(super) fn texture(data: Vec<u8>) -> Image {
    let mut image = Image::new(
        Extent3d {
            width: SIZE as u32,
            height: SIZE as u32,
            depth_or_array_layers: SIZE as u32,
        },
        TextureDimension::D3,
        data,
        TextureFormat::Rgba16Float,
        // Kept in the main world: a lost GPU device gets it again.
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        label: Some(LABEL.into()),
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        address_mode_w: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..Default::default()
    });
    image
}

/// The light at place `i` of an axis; the first one takes everything
/// darker, so it is black.
fn light(i: usize) -> f32 {
    if i == 0 {
        return 0.0;
    }
    0.18 * (EV.0 + (EV.1 - EV.0) * i as f32 / (SIZE - 1) as f32).exp2()
}

fn range(texels: &[Rgb]) -> (f32, f32) {
    texels
        .iter()
        .flatten()
        .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)))
}

/// The colours of a 3D float texture.
fn texels(image: &Image) -> Result<Vec<Rgb>, String> {
    let d = &image.texture_descriptor;
    if d.dimension != TextureDimension::D3 {
        return Err("not a 3D texture".into());
    }
    let data = image.data.as_deref().ok_or("the table's values are gone")?;
    match d.format {
        TextureFormat::Rgba16Float => Ok(data
            .as_chunks::<8>()
            .0
            .iter()
            .map(|p| [0, 2, 4].map(|i| f16::from_le_bytes([p[i], p[i + 1]]).to_f32()))
            .collect()),
        TextureFormat::Rgb9e5Ufloat => Ok(data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                let v = u32::from_le_bytes(*p);
                let scale = ((v >> 27) as f32 - 24.0).exp2();
                [0, 9, 18].map(|s| ((v >> s) & 0x1FF) as f32 * scale)
            })
            .collect()),
        f => Err(format!(
            "its format is {f:?}; a table has 16-bit floats (RGBA) or RGB9E5"
        )),
    }
}

/// How much of the grade shows (0 – 1): the brightness (blacks, mid-tones)
/// and the colour (chroma, hue) go their own ways at night.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Weights {
    pub light: f32,
    pub colour: f32,
}

impl Weights {
    /// The whole grade at this strength.
    pub fn even(strength: f32) -> Self {
        let s = strength.clamp(0.0, 1.0);
        Self {
            light: s,
            colour: s,
        }
    }
}

/// Steps of a stored Oklab value.
const FINE: f32 = 32_000.0;

/// Today's table and the way from it to the graded one, in Oklab and packed
/// (3 MB together), kept so that another strength costs only the mix.
#[derive(Debug, Clone)]
pub struct Blend {
    today: Vec<[i16; 3]>,
    change: Vec<[i16; 3]>,
}

impl Blend {
    pub(super) fn empty() -> Self {
        Self {
            today: Vec::new(),
            change: Vec::new(),
        }
    }

    pub fn new(today: &Table, graded: &Table) -> Self {
        let pack = |c: Rgb| c.map(|v| (v * FINE).round() as i16);
        let (today, change) = today
            .0
            .iter()
            .zip(&graded.0)
            .map(|(a, b)| {
                let (a, b) = (to_oklab(*a), to_oklab(*b));
                (pack(a), pack([0, 1, 2].map(|i| b[i] - a[i])))
            })
            .unzip();
        Self { today, change }
    }

    fn mixed(&self, texels: std::ops::Range<usize>, w: Weights) -> impl Iterator<Item = Rgb> + '_ {
        let k = [w.light, w.colour, w.colour].map(|k| k.clamp(0.0, 1.0) / FINE);
        self.today[texels.clone()]
            .iter()
            .zip(&self.change[texels])
            .map(move |(a, d)| {
                from_oklab([0, 1, 2].map(|i| f32::from(a[i]) / FINE + k[i] * f32::from(d[i])))
                    .map(|v| v.clamp(0.0, 1.0))
            })
    }

    /// The table with this much of the grade: each texel on the straight
    /// line between its two colours in Oklab.
    pub fn at(&self, w: Weights) -> Table {
        Table(self.mixed(0..TEXELS, w).collect())
    }

    /// One layer (a step of blue) of [`Self::at`], as the texture has it.
    pub(super) fn put_layer(&self, layer: usize, w: Weights, data: &mut Vec<u8>) {
        let n = SIZE * SIZE;
        self.mixed(layer * n..(layer + 1) * n, w)
            .for_each(|c| put(data, c));
    }
}

pub(super) fn to_oklab([r, g, b]: Rgb) -> Rgb {
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub(super) fn from_oklab([l, a, b]: Rgb) -> Rgb {
    let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z,
        -1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z,
        -0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z,
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A made-up look: a soft curve with a warm tint.
    pub(crate) fn warm() -> Table {
        let mut v = Vec::with_capacity(TEXELS);
        for b in 0..SIZE {
            for g in 0..SIZE {
                for r in 0..SIZE {
                    let f = |i: usize, k: f32| {
                        let x = light(i) * k;
                        x / (x + 0.6)
                    };
                    v.push([f(r, 1.3), f(g, 1.0), f(b, 0.7)]);
                }
            }
        }
        Table(v)
    }

    /// The table as `colour_fit.py bake` writes it.
    pub(crate) fn file(t: &Table) -> Vec<u8> {
        ktx2([SIZE as u32; 3], &t.image().data.unwrap())
    }

    /// A KTX2 file of 16-bit RGBA floats (`hdr_shot.write_lut`).
    pub(crate) fn ktx2(size: [u32; 3], data: &[u8]) -> Vec<u8> {
        let mut f = b"\xabKTX 20\xbb\r\n\x1a\n".to_vec();
        let mut put = |v: &[u32]| v.iter().for_each(|x| f.extend(x.to_le_bytes()));
        put(&[97, 2, size[0], size[1], size[2], 0, 1, 1, 0]);
        // One data format descriptor of four 16-bit float samples.
        put(&[104, 92, 0, 0, 0, 0, 0, 0]);
        put(&[208, 0, data.len() as u32, 0, data.len() as u32, 0]);
        put(&[92, 0, 2 | (88 << 16), 1 | (1 << 8) | (1 << 16), 0, 8, 0]);
        for (i, channel) in [0u32, 1, 2, 15].into_iter().enumerate() {
            let bits = (16 * i as u32) | (15 << 16) | ((channel | 0xC0) << 24);
            put(&[bits, 0, 0xBF80_0000, 0x3F80_0000]);
        }
        f.resize(208, 0);
        f.extend(data);
        f
    }

    /// Bevy's own TonyMcMapface table.
    pub(crate) fn tony() -> Image {
        use bevy::core_pipeline::tonemapping::{TonemappingLuts, TonemappingPlugin};
        use bevy::prelude::*;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<bevy::shader::Shader>()
            .add_plugins(TonemappingPlugin);
        let id = app
            .world()
            .resource::<TonemappingLuts>()
            .tony_mc_mapface
            .id();
        app.world()
            .resource::<Assets<Image>>()
            .get(id)
            .unwrap()
            .clone()
    }

    fn apart(a: &Table, b: &Table) -> f32 {
        a.0.iter()
            .flatten()
            .zip(b.0.iter().flatten())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_table_file_reads_back() {
        let t = warm();
        let back = Table::from_ktx2(&file(&t)).unwrap();
        assert!(apart(&t, &back) < 1.0 / 2048.0);
        assert_eq!(back.image().data, t.image().data, "the file's own values");
        let d = back.image().texture_descriptor;
        assert_eq!(
            (d.dimension, d.size.depth_or_array_layers),
            (TextureDimension::D3, 64)
        );
    }

    /// Whatever is not such a table is refused with the reason.
    #[test]
    fn a_wrong_file_says_what_is_wrong() {
        let good = file(&warm());
        let says = |bytes: &[u8], words: &str| {
            let e = Table::from_ktx2(bytes).unwrap_err();
            assert!(e.contains(words), "{e:?} without {words:?}");
        };
        says(b"", "not a KTX2 file");
        says(b"\x89PNG\r\n\x1a\nxxxxxxxxxxxxxxxx", "not a KTX2 file");
        says(&good[..12], "0 × 0 × 0");
        says(&good[..good.len() / 2], "does not read");
        says(&good[..150], "does not read");
        says(&ktx2([32, 32, 32], &[0; 32 * 32 * 32 * 8]), "32 × 32 × 32");
        let same = |v: f32| {
            let px = [v, v, v, 1.0]
                .map(|v| f16::from_f32(v).to_le_bytes())
                .concat();
            ktx2([64; 3], &px.repeat(TEXELS))
        };
        says(&same(f32::NAN), "no numbers");
        says(&same(4.0), "0 to 1");
        says(&same(-0.1), "0 to 1");
        says(&same(0.0), "black");
    }

    /// Strength 0 is today's table, 1 the graded one, and in between every
    /// colour moves evenly.
    #[test]
    fn the_strength_goes_evenly_from_today_to_the_look() {
        let today = Table::of_tony(&tony()).unwrap();
        let graded = warm();
        let blend = Blend::new(&today, &graded);
        let at = |s: f32| blend.at(Weights::even(s));
        assert!(
            apart(&at(0.0), &today) < 4e-4,
            "{}",
            apart(&at(0.0), &today)
        );
        assert!(apart(&at(1.0), &graded) < 4e-4);
        assert_eq!(at(7.0), at(1.0));
        let l = |s: f32| to_oklab(at(s).at(30, 34, 28));
        let (a, b, half) = (l(0.0), l(1.0), l(0.5));
        for i in 0..3 {
            assert!((half[i] - (a[i] + b[i]) / 2.0).abs() < 1e-3);
        }
    }

    /// Today's table is TonyMcMapface: black stays black, greys rise and
    /// stay nearly grey, the brightest light is white.
    #[test]
    fn todays_table_is_tony() {
        let t = Table::of_tony(&tony()).unwrap();
        assert!(
            t.at(0, 0, 0).iter().all(|v| *v < 1e-3),
            "{:?}",
            t.at(0, 0, 0)
        );
        assert!(t.at(63, 63, 63).iter().all(|v| *v > 0.95));
        for i in 1..SIZE {
            assert!(t.at(i, i, i)[1] >= t.at(i - 1, i - 1, i - 1)[1]);
        }
        // Values of the emulator (scripts/hdr_shot.py) at this place.
        for (got, want) in t.at(40, 32, 24).iter().zip([0.896_92, 0.234_45, 0.085_78]) {
            assert!((got - want).abs() < 2e-4, "{got} instead of {want}");
        }
    }

    #[test]
    fn oklab_there_and_back() {
        for c in [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.8, 0.1, 0.02],
            [0.01, 0.3, 0.9],
        ] {
            let back = from_oklab(to_oklab(c));
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-5, "{c:?} → {back:?}");
            }
        }
        let white = to_oklab([1.0; 3]);
        assert!((white[0] - 1.0).abs() < 1e-5 && white[1].abs() < 1e-5);
    }
}
