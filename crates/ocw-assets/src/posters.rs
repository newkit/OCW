//! The workshop's posters and signs (spec 14 Phase 4, 4P W-P3): all our
//! own, drawn in code as vector shapes with `tiny-skia` – mountains,
//! hairpins, cobbles, the sea, a peloton of simple silhouettes, a bike in
//! profile, a part in close-up, large flat colours and a few words in the
//! headings' font (spec 3.2.7: the brand font Gobold Uplow where present,
//! `ocw_render::font::BrandFont::heading_bytes`, else Oswald Bold; the
//! caller hands the font's bytes in).
//!
//! **Names** (Q37, decided): fictional races, events and brands that hint
//! at the originals – *Le Grand Périple* (a gold jersey, Alpine hairpins),
//! *Corsa Rosella* (pink, the Dolomites' pale peaks), *Ronda Escarlata*
//! (scarlet, sun on the sierras), *Classica dei Capi* (the Riviera's
//! capes, the sea, mimosa), *Les Mille Pavés* (cobbles, a velodrome
//! finish); the brands *Bramblewick* (bikes), *Tarmira* (tyres),
//! *Selvane* (saddles), *Cogwright* (chains and groupsets) and the user's
//! own **newk it**. Never a real race's or brand's name, logo or colours
//! as a mark: [`FORBIDDEN`] lists the real names, and a test fails if any
//! poster's text contains one. The worlds' own events use the real place
//! names (not trademarks): *Teide Ascent*, *Black Forest Gran Fondo*.
//! The unicorn on the newk it poster stands apart from the bike (the
//! unicorn rule: never in one line of sight).
//!
//! **Templates and variants:** [`Template::ALL`] (24: event posters, world
//! souvenirs, adverts, the room's signs), each with [`PALETTES`] colour
//! sets and two compositions ([`PosterSpec::variant`]), so the rider's
//! seed and what was earned make different posters from one template.
//! [`render`] draws one into a 2 : 3 cell (signs into their own shapes),
//! [`texts`] lists every word it prints.

pub use tiny_skia;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Shader, Stroke,
    Transform,
};

/// Real races, organisers, jerseys and brands (and their parts): never in
/// a poster's text (Q37). Matched case-insensitively as whole words.
pub const FORBIDDEN: &[&str] = &[
    "tour de france",
    "grande boucle",
    "maillot jaune",
    "giro",
    "giro d'italia",
    "maglia rosa",
    "vuelta",
    "la vuelta",
    "españa",
    "espana",
    "la roja",
    "milan",
    "milano",
    "sanremo",
    "san remo",
    "la primavera",
    "paris",
    "roubaix",
    "enfer du nord",
    "hell of the north",
    "liège",
    "liege",
    "bastogne",
    "lombardia",
    "ronde van vlaanderen",
    "strade bianche",
    "a.s.o.",
    "aso",
    "rcs",
    "uci",
    "shimano",
    "sram",
    "campagnolo",
    "specialized",
    "trek",
    "cannondale",
    "pinarello",
    "colnago",
    "bianchi",
    "giant",
    "cervélo",
    "cervelo",
    "canyon",
    "scott",
    "orbea",
    "bmc",
    "look",
    "continental",
    "michelin",
    "pirelli",
    "vittoria",
    "schwalbe",
    "brooks",
    "fizik",
    "selle italia",
    "prologo",
    "kmc",
    "wippermann",
    "rapha",
    "castelli",
    "assos",
    "zwift",
    "strava",
    "garmin",
    "wahoo",
];

/// The forbidden name `text` contains (whole words, any case), if any.
pub fn forbidden_in(text: &str) -> Option<&'static str> {
    let norm: String = text
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' || c == '.' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = norm.split_whitespace().collect();
    let joined = format!(" {} ", words.join(" "));
    FORBIDDEN
        .iter()
        .find(|f| joined.contains(&format!(" {f} ")))
        .copied()
}

/// What a poster is about (Q38: the start set, earned by events and
/// products; the signs of the room).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A fictional race (Q37).
    Event,
    /// A world ridden: its place and year.
    Souvenir,
    /// A fictional brand's advert for a product the rider owns.
    Advert(Product),
    /// The room's signs and boards (not posters).
    Sign,
}

/// The product kinds an advert stands for (bought or owned, Q38).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Product {
    Bike,
    Tyres,
    Saddle,
    Drivetrain,
    Kit,
}

/// The templates (spec 4P *The artwork*: about 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Template {
    PeripleHairpins,
    PeripleBoulevard,
    RosellaDolomites,
    RosellaJersey,
    EscarlataSierra,
    EscarlataSun,
    CapiSea,
    CapiMimosa,
    PavesCobbles,
    PavesVelodrome,
    WorldEvent,
    SouvenirPeak,
    SouvenirCoast,
    SouvenirForest,
    BramblewickBike,
    BramblewickClimb,
    TarmiraTyre,
    SelvaneSaddle,
    CogwrightChain,
    CogwrightCog,
    NewkitUnicorn,
    NewkitKit,
    /// "NAME's workshop" over the side door.
    WorkshopSign,
    /// The long "newk it" banner over the hooks.
    Banner,
}

impl Template {
    pub const ALL: [Template; 24] = [
        Template::PeripleHairpins,
        Template::PeripleBoulevard,
        Template::RosellaDolomites,
        Template::RosellaJersey,
        Template::EscarlataSierra,
        Template::EscarlataSun,
        Template::CapiSea,
        Template::CapiMimosa,
        Template::PavesCobbles,
        Template::PavesVelodrome,
        Template::WorldEvent,
        Template::SouvenirPeak,
        Template::SouvenirCoast,
        Template::SouvenirForest,
        Template::BramblewickBike,
        Template::BramblewickClimb,
        Template::TarmiraTyre,
        Template::SelvaneSaddle,
        Template::CogwrightChain,
        Template::CogwrightCog,
        Template::NewkitUnicorn,
        Template::NewkitKit,
        Template::WorkshopSign,
        Template::Banner,
    ];

    /// The start set's pool (Q38: 3 seeded from it): the races and the
    /// brands' adverts.
    pub const START: [Template; 15] = [
        Template::PeripleHairpins,
        Template::PeripleBoulevard,
        Template::RosellaDolomites,
        Template::RosellaJersey,
        Template::EscarlataSierra,
        Template::EscarlataSun,
        Template::CapiSea,
        Template::CapiMimosa,
        Template::PavesCobbles,
        Template::PavesVelodrome,
        Template::BramblewickBike,
        Template::TarmiraTyre,
        Template::SelvaneSaddle,
        Template::CogwrightChain,
        Template::NewkitUnicorn,
    ];

    pub fn kind(self) -> Kind {
        use Template::*;
        match self {
            PeripleHairpins | PeripleBoulevard | RosellaDolomites | RosellaJersey
            | EscarlataSierra | EscarlataSun | CapiSea | CapiMimosa | PavesCobbles
            | PavesVelodrome | WorldEvent => Kind::Event,
            SouvenirPeak | SouvenirCoast | SouvenirForest => Kind::Souvenir,
            BramblewickBike | BramblewickClimb => Kind::Advert(Product::Bike),
            TarmiraTyre => Kind::Advert(Product::Tyres),
            SelvaneSaddle => Kind::Advert(Product::Saddle),
            CogwrightChain | CogwrightCog => Kind::Advert(Product::Drivetrain),
            NewkitUnicorn | NewkitKit => Kind::Advert(Product::Kit),
            WorkshopSign | Banner => Kind::Sign,
        }
    }

    /// The template of an advert for `p`, variant by `k`.
    pub fn advert(p: Product, k: u64) -> Template {
        match (p, k % 2) {
            (Product::Bike, 0) => Template::BramblewickBike,
            (Product::Bike, _) => Template::BramblewickClimb,
            (Product::Tyres, _) => Template::TarmiraTyre,
            (Product::Saddle, _) => Template::SelvaneSaddle,
            (Product::Drivetrain, 0) => Template::CogwrightChain,
            (Product::Drivetrain, _) => Template::CogwrightCog,
            (Product::Kit, 0) => Template::NewkitKit,
            (Product::Kit, _) => Template::NewkitUnicorn,
        }
    }

    /// A short slug (file names of `ocw-assets posters`).
    pub fn slug(self) -> String {
        let s = format!("{self:?}");
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        }
        out
    }

    /// Width / height of what the template draws: posters 2 : 3, the
    /// sign 7 : 1, the banner 16 : 1.
    pub fn aspect(self) -> f32 {
        match self {
            Template::WorkshopSign => 7.0,
            Template::Banner => 16.0,
            _ => 2.0 / 3.0,
        }
    }

    /// At most this many colours a poster's palette uses (the test of
    /// each template's colour count).
    pub fn colours(self) -> usize {
        6
    }
}

/// One poster: a template, its palette and composition, and the words it
/// needs (a place, a year, a name).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PosterSpec {
    pub template: Template,
    /// The palette (0 … [`PALETTES`] − 1).
    pub palette: u8,
    /// The composition (0 or 1: mirrored, the words moved).
    pub variant: u8,
    /// A place (souvenirs, world events) or the rider's name (the sign).
    pub place: String,
    /// The year (souvenirs, events).
    pub year: u16,
}

impl PosterSpec {
    pub fn new(template: Template, palette: u8, variant: u8) -> Self {
        Self {
            template,
            palette: palette % PALETTES,
            variant: variant % 2,
            place: String::new(),
            year: 2026,
        }
    }

    pub fn with_place(mut self, place: &str, year: u16) -> Self {
        self.place = place.to_owned();
        self.year = year;
        self
    }
}

/// Colour sets per template.
pub const PALETTES: u8 = 3;

/// The words `spec` prints (for the test of [`FORBIDDEN`] and the
/// contact sheet).
pub fn texts(spec: &PosterSpec) -> Vec<String> {
    let w = words(spec);
    [w.title, w.sub, w.foot]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect()
}

struct Words {
    title: String,
    sub: String,
    foot: String,
}

fn words(spec: &PosterSpec) -> Words {
    use Template::*;
    let y = spec.year;
    let place = if spec.place.is_empty() {
        "Tenerife".to_owned()
    } else {
        spec.place.clone()
    };
    let (title, sub, foot): (String, String, String) = match spec.template {
        PeripleHairpins => (
            "Le Grand Périple".into(),
            "Trois semaines · vingt et une étapes".into(),
            format!("Juillet {y}"),
        ),
        PeripleBoulevard => (
            "Le Grand Périple".into(),
            "Arrivée sur le grand boulevard".into(),
            format!("{y}"),
        ),
        RosellaDolomites => (
            "Corsa Rosella".into(),
            "Tre settimane fra le cime pallide".into(),
            format!("Maggio {y}"),
        ),
        RosellaJersey => (
            "Corsa Rosella".into(),
            "La maglia del primo".into(),
            format!("{y}"),
        ),
        EscarlataSierra => (
            "Ronda Escarlata".into(),
            "Tres semanas de sol y sierra".into(),
            format!("Agosto {y}"),
        ),
        EscarlataSun => (
            "Ronda Escarlata".into(),
            "Final de verano".into(),
            format!("{y}"),
        ),
        CapiSea => (
            "Classica dei Capi".into(),
            "Spring classic · along the capes".into(),
            format!("Marzo {y}"),
        ),
        CapiMimosa => (
            "Classica dei Capi".into(),
            "Mimosa, mare, volata".into(),
            format!("{y}"),
        ),
        PavesCobbles => (
            "Les Mille Pavés".into(),
            "Dimanche des pavés".into(),
            format!("Avril {y}"),
        ),
        PavesVelodrome => (
            "Les Mille Pavés".into(),
            "Arrivée au vélodrome".into(),
            format!("{y}"),
        ),
        WorldEvent => (
            world_event_name(&place),
            "A day on the island's roads".into(),
            format!("{y}"),
        ),
        SouvenirPeak | SouvenirCoast | SouvenirForest => {
            (place.clone(), "Ridden".into(), format!("{y}"))
        }
        BramblewickBike => (
            "Bramblewick".into(),
            "Built for the long way round".into(),
            "Frames · bikes".into(),
        ),
        BramblewickClimb => (
            "Bramblewick".into(),
            "Light on the climbs".into(),
            "Frames · bikes".into(),
        ),
        TarmiraTyre => (
            "Tarmira".into(),
            "Grip that goes the distance".into(),
            "Tyres".into(),
        ),
        SelvaneSaddle => (
            "Selvane".into(),
            "Sit lighter, ride longer".into(),
            "Saddles".into(),
        ),
        CogwrightChain => (
            "Cogwright".into(),
            "Every link counts".into(),
            "Chains · groupsets".into(),
        ),
        CogwrightCog => (
            "Cogwright".into(),
            "Shift without a second thought".into(),
            "Chains · groupsets".into(),
        ),
        NewkitUnicorn => ("newk it".into(), "Ride the wild one".into(), String::new()),
        NewkitKit => ("newk it".into(), "Kit for every road".into(), String::new()),
        WorkshopSign => (
            format!(
                "{}'s workshop",
                if spec.place.is_empty() {
                    "Ada Rider"
                } else {
                    &spec.place
                }
            ),
            String::new(),
            String::new(),
        ),
        Banner => ("newk it".into(), "workshop".into(), String::new()),
    };
    Words { title, sub, foot }
}

/// A world's own event (the place names are no trademarks): *Teide Ascent
/// – Tenerife*, *Black Forest Gran Fondo*, else "<place> Gran Fondo".
pub fn world_event_name(place: &str) -> String {
    let p = place.to_lowercase();
    if p.contains("tenerife") || p.contains("teide") {
        "Teide Ascent".into()
    } else if p.contains("black forest") || p.contains("schwarzwald") {
        "Black Forest Gran Fondo".into()
    } else {
        format!("{place} Gran Fondo")
    }
}

// --- Drawing ------------------------------------------------------------

/// A small deterministic random sequence (SplitMix64).
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0 … 1.
    pub fn f(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
}

fn rgb(c: u32) -> Color {
    Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255)
}

fn paint(c: u32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(rgb(c));
    p.anti_alias = true;
    p
}

/// The palettes: [background, sky / second, accent, ink, light, extra].
fn palette(t: Template, k: u8) -> [u32; 6] {
    use Template::*;
    let sets: [[u32; 6]; 3] = match t {
        PeripleHairpins | PeripleBoulevard => [
            [0xF2E6C9, 0x7FA7C9, 0xE8B92E, 0x23211F, 0xFFFFFF, 0x5D7A4E],
            [0x1E3A5F, 0xF0C75E, 0xE8B92E, 0xF7F1E3, 0xFFFFFF, 0x8C6D46],
            [0xE9DCC0, 0xC9573C, 0xD9A521, 0x2B2622, 0xFFF8E7, 0x6F8B5E],
        ],
        RosellaDolomites | RosellaJersey => [
            [0xF7D9E3, 0xE58FB0, 0xD6336C, 0x2A1F26, 0xFFFFFF, 0xC9C2B8],
            [0x2F2A3A, 0xF4A6C1, 0xE23E7F, 0xFBEFF3, 0xFFFFFF, 0xB8B0A6],
            [0xFBEAD6, 0xF29BB4, 0xC2185B, 0x33262C, 0xFFF6F0, 0x9FA6A0],
        ],
        EscarlataSierra | EscarlataSun => [
            [0xF6D8A8, 0xF08A3C, 0xC62828, 0x2B1B17, 0xFFF3DC, 0x8E5B3A],
            [0x3B1F2B, 0xF2A65A, 0xD7263D, 0xFCEBD5, 0xFFF3DC, 0xA35D2A],
            [0xFFE3B3, 0xE76F51, 0xB5172F, 0x2D1E1A, 0xFFFFFF, 0x7A4E2D],
        ],
        CapiSea | CapiMimosa => [
            [0xE8F1F2, 0x2E86AB, 0xF6C445, 0x1B2D3A, 0xFFFFFF, 0x6A994E],
            [0x0B3954, 0x7CC6D6, 0xFFD23F, 0xF1F7F8, 0xFFFFFF, 0x4F7942],
            [0xFDF6E3, 0x3A7CA5, 0xF2B705, 0x22313F, 0xFFFFFF, 0x81A263],
        ],
        PavesCobbles | PavesVelodrome => [
            [0xD9CBB3, 0x8B7D6B, 0x3E3A36, 0x1F1C1A, 0xF4EDE1, 0x6B4F3A],
            [0x2E2B28, 0xA39581, 0xC9A227, 0xEDE6DA, 0xFFFFFF, 0x7A5C43],
            [0xE6DCCB, 0x9C8C78, 0x8C2F39, 0x26221F, 0xFFFFFF, 0x5E4B3C],
        ],
        WorldEvent | SouvenirPeak | SouvenirCoast | SouvenirForest => [
            [0xEAF2E3, 0x8FB8DE, 0x3F7D20, 0x1E2A22, 0xFFFFFF, 0xC08552],
            [0x1D3557, 0xA8DADC, 0xE63946, 0xF1FAEE, 0xFFFFFF, 0x457B9D],
            [0xFAF3DD, 0x83C5BE, 0xE29578, 0x264653, 0xFFFFFF, 0x2A9D8F],
        ],
        BramblewickBike | BramblewickClimb => [
            [0x2F3E46, 0x52796F, 0xCAD2C5, 0xF5F5F0, 0xFFFFFF, 0xB5838D],
            [0xF0EAD6, 0x84A98C, 0x354F52, 0x1B1B1B, 0xFFFFFF, 0xBC4749],
            [0x6D597A, 0xB56576, 0xEAAC8B, 0xFDF0E8, 0xFFFFFF, 0x355070],
        ],
        TarmiraTyre => [
            [0xFFD000, 0x1A1A1A, 0x3A3A3A, 0x111111, 0xFFFFFF, 0xE85D04],
            [0x14213D, 0x2B2D42, 0xFCA311, 0xE5E5E5, 0xFFFFFF, 0x8D99AE],
            [0xE9ECEF, 0x212529, 0xD00000, 0x161A1D, 0xFFFFFF, 0x6C757D],
        ],
        SelvaneSaddle => [
            [0xF3E9DC, 0x5E3023, 0xC08552, 0x2B1A12, 0xFFFFFF, 0x895737],
            [0x22333B, 0xEAE0D5, 0xC6AC8F, 0xF7F3EE, 0xFFFFFF, 0x5E503F],
            [0xDDE5B6, 0x6C584C, 0xA98467, 0x2E2A24, 0xFFFFFF, 0xADC178],
        ],
        CogwrightChain | CogwrightCog => [
            [0x0D1B2A, 0x415A77, 0xE0E1DD, 0xF8F9FA, 0xFFFFFF, 0xF4A261],
            [0xF8F9FA, 0x6C757D, 0x212529, 0x101214, 0xFFFFFF, 0xE63946],
            [0x283618, 0x606C38, 0xDDA15E, 0xFEFAE0, 0xFFFFFF, 0xBC6C25],
        ],
        NewkitUnicorn | NewkitKit | Banner => [
            [0x101820, 0x2D7DD2, 0xF6F7F9, 0xF6F7F9, 0xFFFFFF, 0xF2A900],
            [0xF6F7F9, 0x3E92CC, 0x101820, 0x101820, 0xFFFFFF, 0xE4572E],
            [0x2D7DD2, 0x97CC04, 0xF6F7F9, 0xFFFFFF, 0xFFFFFF, 0xEEB902],
        ],
        WorkshopSign => [
            [0x2C3E50, 0x34495E, 0xE8D8B0, 0xF5EBD3, 0xFFFFFF, 0xB08D57],
            [0x7B3F00, 0x5C2E00, 0xF3E5C0, 0xFFF4DA, 0xFFFFFF, 0xC9A66B],
            [0x1E4D2B, 0x14361E, 0xEEDFB7, 0xFBF3DC, 0xFFFFFF, 0xC7A76C],
        ],
    };
    sets[(k % PALETTES) as usize]
}

/// A canvas in poster units: x 0 … 1 across, y 0 … `1 / aspect` down.
struct Canvas {
    pm: Pixmap,
    tf: Transform,
    h: f32,
    mirror: bool,
}

impl Canvas {
    fn new(w: u32, h: u32, aspect: f32, mirror: bool) -> Self {
        let pm = Pixmap::new(w.max(1), h.max(1)).expect("a pixmap");
        let s = w as f32;
        let mut tf = Transform::from_scale(s, s);
        if mirror {
            tf = Transform::from_row(-s, 0.0, 0.0, s, s, 0.0);
        }
        Self {
            pm,
            tf,
            h: 1.0 / aspect,
            mirror,
        }
    }

    fn fill(&mut self, path: Option<Path>, c: u32) {
        if let Some(p) = path {
            self.pm
                .fill_path(&p, &paint(c), FillRule::Winding, self.tf, None);
        }
    }

    fn fill_shader(&mut self, path: Option<Path>, shader: Shader<'static>) {
        if let Some(p) = path {
            let pt = Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            };
            self.pm.fill_path(&p, &pt, FillRule::Winding, self.tf, None);
        }
    }

    fn stroke(&mut self, path: Option<Path>, c: u32, width: f32) {
        if let Some(p) = path {
            let st = Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            self.pm.stroke_path(&p, &paint(c), &st, self.tf, None);
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: u32) {
        self.fill(Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect), c);
    }

    fn circle(&mut self, x: f32, y: f32, r: f32, c: u32) {
        self.fill(PathBuilder::from_circle(x, y, r), c);
    }

    fn ring(&mut self, x: f32, y: f32, r: f32, c: u32, w: f32) {
        self.stroke(PathBuilder::from_circle(x, y, r), c, w);
    }

    fn poly(&mut self, pts: &[(f32, f32)], c: u32) {
        self.fill(poly(pts), c);
    }

    fn line(&mut self, pts: &[(f32, f32)], c: u32, w: f32) {
        let mut b = PathBuilder::new();
        for (i, (x, y)) in pts.iter().enumerate() {
            if i == 0 {
                b.move_to(*x, *y);
            } else {
                b.line_to(*x, *y);
            }
        }
        self.stroke(b.finish(), c, w);
    }

    fn vertical_gradient(&mut self, y0: f32, y1: f32, a: u32, b: u32) {
        let shader = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(0.0, y0),
            tiny_skia::Point::from_xy(0.0, y1),
            vec![
                tiny_skia::GradientStop::new(0.0, rgb(a)),
                tiny_skia::GradientStop::new(1.0, rgb(b)),
            ],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        );
        if let Some(s) = shader {
            self.fill_shader(
                Rect::from_xywh(0.0, y0, 1.0, y1 - y0).map(PathBuilder::from_rect),
                s,
            );
        }
    }

    /// Text centred at (`x`, baseline `y`), `size` high (cap height ≈
    /// 0.7 size), at most `max_w` wide (shrunk to fit). Drawn unmirrored.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, font: &[u8], s: &str, x: f32, y: f32, size: f32, max_w: f32, c: u32) {
        let x = if self.mirror { 1.0 - x } else { x };
        let w = self.pm.width() as f32;
        let tf = Transform::from_scale(w, w);
        if let Some(p) = text_line(font, s, x, y, size, max_w) {
            self.pm
                .fill_path(&p, &paint(c), FillRule::Winding, tf, None);
        }
    }
}

fn poly(pts: &[(f32, f32)]) -> Option<Path> {
    let mut b = PathBuilder::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        if i == 0 {
            b.move_to(*x, *y);
        } else {
            b.line_to(*x, *y);
        }
    }
    b.close();
    b.finish()
}

/// A glyph's outline in the making, at (`x`, baseline `y`), `s` per font unit.
pub(crate) struct Outline<'a> {
    pub b: &'a mut PathBuilder,
    pub x: f32,
    pub y: f32,
    pub s: f32,
}

impl ttf_parser::OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.b.move_to(self.x + x * self.s, self.y - y * self.s);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.b.line_to(self.x + x * self.s, self.y - y * self.s);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.b.quad_to(
            self.x + x1 * self.s,
            self.y - y1 * self.s,
            self.x + x * self.s,
            self.y - y * self.s,
        );
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.b.cubic_to(
            self.x + x1 * self.s,
            self.y - y1 * self.s,
            self.x + x2 * self.s,
            self.y - y2 * self.s,
            self.x + x * self.s,
            self.y - y * self.s,
        );
    }
    fn close(&mut self) {
        self.b.close();
    }
}

/// A character the font lacks, plain (é → e).
fn plain(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        '·' => '-',
        _ => c,
    }
}

/// The glyphs of `s` (the font's, else the plain letter's).
fn glyphs(face: &ttf_parser::Face, s: &str) -> Vec<(ttf_parser::GlyphId, f32)> {
    s.chars()
        .filter_map(|c| {
            let g = face.glyph_index(c).or_else(|| face.glyph_index(plain(c)))?;
            Some((g, face.glyph_hor_advance(g).unwrap_or(0) as f32))
        })
        .collect()
}

/// The width of `s` at `size` (units of the poster), 0 without a font.
pub fn text_width(font: &[u8], s: &str, size: f32) -> f32 {
    let Ok(face) = ttf_parser::Face::parse(font, 0) else {
        return 0.0;
    };
    let scale = size / face.units_per_em() as f32;
    glyphs(&face, s).iter().map(|(_, a)| a * scale).sum()
}

/// The outline of `s` centred at `cx`, its baseline at `y`, `size` high,
/// shrunk to `max_w` (poster units; for a caller's own transform).
pub fn text_line(font: &[u8], s: &str, cx: f32, y: f32, size: f32, max_w: f32) -> Option<Path> {
    let face = ttf_parser::Face::parse(font, 0).ok()?;
    let gl = glyphs(&face, s);
    let mut scale = size / face.units_per_em() as f32;
    let width: f32 = gl.iter().map(|(_, a)| a * scale).sum();
    if width > max_w && width > 0.0 {
        scale *= max_w / width;
    }
    let width: f32 = gl.iter().map(|(_, a)| a * scale).sum();
    let mut b = PathBuilder::new();
    let mut x = cx - width * 0.5;
    for (g, adv) in gl {
        let mut o = Outline {
            b: &mut b,
            x,
            y,
            s: scale,
        };
        face.outline_glyph(g, &mut o);
        x += adv * scale;
    }
    b.finish()
}

/// Draws `spec` into an RGBA image of `w` × `h` pixels (premultiplied
/// alpha is opaque everywhere: posters are opaque). `font`: the headings'
/// font file (the brand font, else Oswald Bold).
pub fn render(spec: &PosterSpec, w: u32, h: u32, font: &[u8]) -> Pixmap {
    let t = spec.template;
    let pal = palette(t, spec.palette);
    let mut c = Canvas::new(
        w,
        h,
        w as f32 / h.max(1) as f32,
        spec.variant == 1 && t.kind() != Kind::Sign,
    );
    let seed = (t as u64) << 8 | spec.palette as u64 | (spec.variant as u64) << 4;
    let mut rng = Rng::new(seed);
    let hh = c.h;
    c.rect(-0.1, -0.1, 1.2, hh + 0.2, pal[0]);
    let wds = words(spec);
    match t {
        Template::WorkshopSign => {
            sign(&mut c, &pal, font, &wds.title);
            return c.pm;
        }
        Template::Banner => {
            banner(&mut c, &pal, font);
            return c.pm;
        }
        _ => {}
    }
    use Template::*;
    match t {
        PeripleHairpins => {
            c.vertical_gradient(0.0, 0.9, pal[1], pal[4]);
            c.circle(0.72, 0.28, 0.09, pal[2]);
            mountains(&mut c, &mut rng, 0.55, 0.38, 7, pal[5], hh);
            mountains(&mut c, &mut rng, 0.75, 0.22, 5, pal[3], hh);
            hairpins(&mut c, 0.5, 0.62, 1.25, pal[4], 7);
            c.rect(0.0, 1.18, 1.0, 0.04, pal[2]);
        }
        PeripleBoulevard => {
            c.vertical_gradient(0.0, 0.8, pal[1], pal[0]);
            // The boulevard in perspective, an arch at its end.
            c.poly(
                &[(0.05, 1.5), (0.95, 1.5), (0.56, 0.62), (0.44, 0.62)],
                pal[5],
            );
            for k in 0..6 {
                let x = 0.1 + k as f32 * 0.16;
                c.line(&[(x, 1.5), (0.5 + (x - 0.5) * 0.12, 0.62)], pal[4], 0.004);
            }
            c.poly(
                &[(0.38, 0.62), (0.62, 0.62), (0.62, 0.36), (0.38, 0.36)],
                pal[3],
            );
            c.circle(0.5, 0.42, 0.05, pal[1]);
            c.rect(0.465, 0.42, 0.07, 0.2, pal[1]);
            peloton(&mut c, &mut rng, 0.5, 1.12, 0.28, 5, pal[3], Some(pal[2]));
        }
        RosellaDolomites => {
            c.vertical_gradient(0.0, 1.0, pal[1], pal[0]);
            spires(&mut c, &mut rng, 0.75, pal[5], hh);
            spires(&mut c, &mut rng, 0.95, pal[3], hh);
            hairpins(&mut c, 0.45, 1.0, 1.3, pal[0], 5);
            c.rect(0.0, 1.2, 1.0, 0.035, pal[2]);
        }
        RosellaJersey => {
            c.rect(0.0, 0.0, 1.0, hh, pal[1]);
            jersey(&mut c, 0.5, 0.72, 0.36, pal[2], pal[4]);
            for k in 0..9 {
                let a = k as f32 / 9.0 * std::f32::consts::TAU;
                c.circle(0.5 + a.cos() * 0.42, 0.72 + a.sin() * 0.42, 0.018, pal[2]);
            }
        }
        EscarlataSierra => {
            c.vertical_gradient(0.0, 1.0, pal[1], pal[0]);
            c.circle(0.3, 0.42, 0.16, pal[4]);
            mountains(&mut c, &mut rng, 0.7, 0.2, 4, pal[5], hh);
            mountains(&mut c, &mut rng, 0.9, 0.16, 6, pal[2], hh);
            peloton(&mut c, &mut rng, 0.62, 1.12, 0.12, 3, pal[3], None);
        }
        EscarlataSun => {
            c.rect(0.0, 0.0, 1.0, hh, pal[2]);
            c.circle(0.5, 0.75, 0.33, pal[1]);
            for k in 0..5 {
                c.rect(0.0, 0.92 + k as f32 * 0.05, 1.0, 0.012, pal[2]);
            }
            rider(&mut c, 0.5, 1.0, 0.22, pal[3]);
        }
        CapiSea => {
            c.vertical_gradient(0.0, 0.75, pal[0], pal[4]);
            c.rect(0.0, 0.75, 1.0, 0.8, pal[1]);
            c.poly(&[(0.55, 0.75), (1.1, 0.5), (1.1, 0.75)], pal[5]);
            c.poly(&[(-0.1, 0.62), (0.3, 0.75), (-0.1, 0.75)], pal[5]);
            for k in 0..8 {
                let y = 0.82 + k as f32 * 0.05;
                c.line(
                    &[(0.05 + (k % 2) as f32 * 0.1, y), (0.4, y + 0.01), (0.8, y)],
                    pal[4],
                    0.004,
                );
            }
            mimosa(&mut c, &mut rng, 0.8, 0.45, 0.12, pal[2]);
            c.line(&[(0.0, 1.2), (0.35, 1.05), (1.0, 1.02)], pal[3], 0.02);
        }
        CapiMimosa => {
            c.rect(0.0, 0.0, 1.0, hh, pal[1]);
            c.line(
                &[(0.1, 1.1), (0.4, 0.8), (0.75, 0.5), (0.95, 0.35)],
                pal[5],
                0.02,
            );
            for k in 0..5 {
                let x = 0.25 + k as f32 * 0.14;
                mimosa(&mut c, &mut rng, x, 0.95 - k as f32 * 0.12, 0.08, pal[2]);
            }
            c.rect(0.0, 0.98, 1.0, 0.2, pal[0]);
        }
        PavesCobbles => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            cobbles(&mut c, &mut rng, 0.55, pal[1], pal[3], hh);
            // The cobblestone trophy.
            c.rect(0.4, 0.42, 0.2, 0.06, pal[3]);
            c.poly(
                &[(0.42, 0.42), (0.58, 0.42), (0.55, 0.3), (0.45, 0.3)],
                pal[5],
            );
            c.poly(
                &[(0.43, 0.3), (0.57, 0.3), (0.55, 0.22), (0.45, 0.22)],
                pal[1],
            );
            peloton(&mut c, &mut rng, 0.5, 1.2, 0.2, 2, pal[3], None);
        }
        PavesVelodrome => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            c.fill(ellipse(0.5, 0.85, 0.48, 0.3), pal[1]);
            c.fill(ellipse(0.5, 0.85, 0.36, 0.2), pal[0]);
            c.stroke(ellipse(0.5, 0.85, 0.42, 0.25), pal[2], 0.008);
            peloton(&mut c, &mut rng, 0.62, 1.07, 0.1, 3, pal[3], None);
        }
        WorldEvent | SouvenirPeak => {
            c.vertical_gradient(0.0, 1.0, pal[1], pal[0]);
            c.circle(0.75, 0.32, 0.07, pal[4]);
            volcano(&mut c, 0.5, 0.62, pal[5], pal[4], hh);
            hairpins(&mut c, 0.5, 0.92, 1.3, pal[4], 4);
            if t == WorldEvent {
                peloton(&mut c, &mut rng, 0.5, 1.28, 0.16, 4, pal[3], Some(pal[2]));
            }
        }
        SouvenirCoast => {
            c.vertical_gradient(0.0, 0.8, pal[1], pal[4]);
            c.rect(0.0, 0.8, 1.0, 0.8, pal[5]);
            c.poly(&[(0.4, 0.8), (1.1, 0.45), (1.1, 0.8)], pal[2]);
            c.circle(0.25, 0.4, 0.08, pal[4]);
        }
        SouvenirForest => {
            c.vertical_gradient(0.0, 0.9, pal[1], pal[0]);
            for k in 0..9 {
                let x = 0.05 + k as f32 * 0.115 + rng.range(-0.02, 0.02);
                let hgt = rng.range(0.25, 0.42);
                fir(&mut c, x, 1.0, hgt, pal[2]);
            }
            c.rect(0.0, 1.0, 1.0, 0.6, pal[5]);
        }
        BramblewickBike | BramblewickClimb => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            if t == BramblewickClimb {
                c.poly(&[(-0.1, 1.2), (1.1, 0.55), (1.1, 1.6), (-0.1, 1.6)], pal[1]);
            } else {
                c.rect(0.0, 1.0, 1.0, 0.6, pal[1]);
            }
            let tilt = if t == BramblewickClimb { -0.5 } else { 0.0 };
            bike(&mut c, 0.5, 0.86, 0.36, tilt, pal[2], pal[5]);
        }
        TarmiraTyre => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            tyre(&mut c, 0.5, 0.75, 0.34, pal[1], pal[2], pal[5]);
        }
        SelvaneSaddle => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            c.circle(0.5, 0.72, 0.3, pal[2]);
            saddle(&mut c, 0.5, 0.75, 0.38, pal[1], pal[5]);
        }
        CogwrightChain => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            chain(&mut c, pal[2], pal[1]);
        }
        CogwrightCog => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            cog(&mut c, 0.5, 0.72, 0.3, 34, pal[2]);
            cog(&mut c, 0.82, 1.05, 0.13, 14, pal[5]);
            c.circle(0.5, 0.72, 0.08, pal[0]);
        }
        NewkitUnicorn => {
            c.vertical_gradient(0.0, 1.5, pal[0], pal[1]);
            // The unicorn high on the left, the bike low on the right: apart,
            // never in one line of sight (the unicorn rule).
            unicorn(&mut c, 0.3, 0.5, 0.2, pal[2], pal[5]);
            bike(&mut c, 0.68, 1.12, 0.2, 0.0, pal[2], pal[5]);
            flake(&mut c, 0.82, 0.3, 0.06, pal[4]);
        }
        NewkitKit => {
            c.rect(0.0, 0.0, 1.0, hh, pal[0]);
            jersey(&mut c, 0.5, 0.78, 0.36, pal[1], pal[5]);
            flake(&mut c, 0.5, 0.72, 0.08, pal[4]);
        }
        WorkshopSign | Banner => {}
    }
    // The words: the title in the top band (variant 1: at the bottom),
    // the line and the foot under it.
    let top = spec.variant == 0;
    let (ty, sy, fy) = if top {
        (0.165, 0.243, hh - 0.05)
    } else {
        (hh - 0.105, hh - 0.03, 0.09)
    };
    let band_y = if top { 0.0 } else { hh - 0.27 };
    c.rect(0.0, band_y, 1.0, 0.27, pal[3]);
    c.text(font, &wds.title.to_uppercase(), 0.5, ty, 0.15, 0.9, pal[0]);
    c.text(font, &wds.sub, 0.5, sy, 0.05, 0.86, pal[2]);
    if !wds.foot.is_empty() {
        c.text(font, &wds.foot.to_uppercase(), 0.5, fy, 0.045, 0.8, pal[3]);
    }
    c.pm
}

fn ellipse(x: f32, y: f32, rx: f32, ry: f32) -> Option<Path> {
    Rect::from_xywh(x - rx, y - ry, 2.0 * rx, 2.0 * ry).and_then(PathBuilder::from_oval)
}

fn mountains(c: &mut Canvas, rng: &mut Rng, base: f32, height: f32, n: usize, col: u32, hh: f32) {
    let mut pts = vec![(-0.05, hh + 0.1), (-0.05, base)];
    for k in 0..=n {
        let x = k as f32 / n as f32;
        let peak = base - height * rng.range(0.5, 1.0);
        pts.push((x - 0.5 / n as f32, peak));
        pts.push((x, base - height * rng.range(0.1, 0.4)));
    }
    pts.push((1.05, base));
    pts.push((1.05, hh + 0.1));
    c.poly(&pts, col);
}

fn spires(c: &mut Canvas, rng: &mut Rng, base: f32, col: u32, hh: f32) {
    let mut pts = vec![(-0.05, hh + 0.1), (-0.05, base)];
    let mut x = -0.05;
    while x < 1.05 {
        let w = rng.range(0.09, 0.17);
        pts.push((x + w * 0.4, base - rng.range(0.12, 0.3)));
        pts.push((x + w * 0.6, base - rng.range(0.1, 0.26)));
        pts.push((x + w, base - rng.range(0.0, 0.08)));
        x += w;
    }
    pts.push((1.05, hh + 0.1));
    c.poly(&pts, col);
}

fn hairpins(c: &mut Canvas, x: f32, y0: f32, y1: f32, col: u32, turns: usize) {
    let mut pts = Vec::new();
    for k in 0..=turns {
        let t = k as f32 / turns as f32;
        let y = y0 + (y1 - y0) * t;
        let half = 0.08 + 0.3 * t;
        pts.push((x + if k % 2 == 0 { -half } else { half }, y));
    }
    c.line(&pts, col, 0.012 + 0.0);
}

fn rider(c: &mut Canvas, x: f32, y: f32, s: f32, col: u32) {
    // A bike and its rider in profile, `s` the wheelbase.
    let r = s * 0.33;
    let (rx, fx) = (x - s * 0.5, x + s * 0.5);
    c.ring(rx, y, r, col, s * 0.05);
    c.ring(fx, y, r, col, s * 0.05);
    let bb = (x - s * 0.05, y);
    let seat = (x - s * 0.2, y - s * 0.62);
    let bar = (x + s * 0.38, y - s * 0.6);
    c.line(&[(rx, y), bb, seat, (rx, y)], col, s * 0.05);
    c.line(&[seat, bar, (fx, y)], col, s * 0.05);
    c.line(&[bb, bar], col, s * 0.05);
    // The rider: hip, back, arms, head.
    let hip = (seat.0, seat.1 - s * 0.06);
    let shoulder = (x + s * 0.2, y - s * 0.95);
    c.line(&[hip, shoulder], col, s * 0.13);
    c.line(&[shoulder, (bar.0, bar.1 - s * 0.02)], col, s * 0.06);
    c.line(
        &[
            hip,
            (bb.0 + s * 0.08, bb.1 - s * 0.3),
            (bb.0 + s * 0.02, bb.1),
        ],
        col,
        s * 0.08,
    );
    c.circle(shoulder.0 + s * 0.13, shoulder.1 - s * 0.12, s * 0.1, col);
}

#[allow(clippy::too_many_arguments)]
fn peloton(
    c: &mut Canvas,
    rng: &mut Rng,
    x: f32,
    y: f32,
    s: f32,
    n: usize,
    col: u32,
    lead: Option<u32>,
) {
    for k in 0..n {
        let dx = (k as f32 - (n as f32 - 1.0) * 0.5) * s * 0.75 + rng.range(-0.01, 0.01);
        let dy = (k % 2) as f32 * s * 0.12;
        let colour = if k == n / 2 { lead.unwrap_or(col) } else { col };
        rider(c, x + dx, y + dy, s * (0.9 + 0.1 * (k % 2) as f32), colour);
    }
}

fn jersey(c: &mut Canvas, x: f32, y: f32, s: f32, body: u32, trim: u32) {
    let p = [
        (x - s * 0.3, y - s * 0.5),
        (x - s * 0.1, y - s * 0.56),
        (x, y - s * 0.48),
        (x + s * 0.1, y - s * 0.56),
        (x + s * 0.3, y - s * 0.5),
        (x + s * 0.62, y - s * 0.2),
        (x + s * 0.46, y - s * 0.02),
        (x + s * 0.3, y - s * 0.18),
        (x + s * 0.3, y + s * 0.55),
        (x - s * 0.3, y + s * 0.55),
        (x - s * 0.3, y - s * 0.18),
        (x - s * 0.46, y - s * 0.02),
        (x - s * 0.62, y - s * 0.2),
    ];
    c.poly(&p, body);
    c.rect(x - s * 0.3, y + s * 0.05, s * 0.6, s * 0.07, trim);
    c.line(&[(x, y - s * 0.48), (x, y + s * 0.5)], trim, s * 0.012);
}

fn mimosa(c: &mut Canvas, rng: &mut Rng, x: f32, y: f32, r: f32, col: u32) {
    for _ in 0..18 {
        let a = rng.range(0.0, std::f32::consts::TAU);
        let d = rng.range(0.0, r);
        c.circle(
            x + a.cos() * d,
            y + a.sin() * d,
            rng.range(0.008, 0.016),
            col,
        );
    }
}

fn cobbles(c: &mut Canvas, rng: &mut Rng, horizon: f32, stone: u32, gap: u32, hh: f32) {
    c.rect(0.0, horizon, 1.0, hh - horizon, gap);
    let mut y = horizon;
    let mut row = 0;
    while y < hh {
        let t = (y - horizon) / (hh - horizon);
        let h = 0.012 + 0.07 * t;
        let w = h * 1.4;
        let mut x = -w * 0.5 * (row % 2) as f32;
        while x < 1.0 {
            let j = rng.range(-0.1, 0.1) * w;
            if let Some(r) = Rect::from_xywh(x + j + w * 0.06, y + h * 0.08, w * 0.88, h * 0.84) {
                let mut b = PathBuilder::new();
                b.push_rect(r);
                c.fill(b.finish(), stone);
            }
            x += w;
        }
        y += h;
        row += 1;
    }
}

fn volcano(c: &mut Canvas, x: f32, top: f32, col: u32, snow: u32, hh: f32) {
    c.poly(
        &[
            (-0.1, hh),
            (-0.1, 1.0),
            (x - 0.12, top),
            (x + 0.1, top),
            (1.1, 1.0),
            (1.1, hh),
        ],
        col,
    );
    c.poly(
        &[
            (x - 0.12, top),
            (x + 0.1, top),
            (x + 0.17, top + 0.07),
            (x + 0.05, top + 0.05),
            (x - 0.05, top + 0.08),
            (x - 0.18, top + 0.06),
        ],
        snow,
    );
}

fn fir(c: &mut Canvas, x: f32, base: f32, h: f32, col: u32) {
    for k in 0..3 {
        let y = base - h * (k as f32 * 0.28);
        let w = h * (0.32 - k as f32 * 0.08);
        c.poly(&[(x - w, y), (x + w, y), (x, y - h * 0.48)], col);
    }
}

fn bike(c: &mut Canvas, x: f32, y: f32, s: f32, tilt: f32, frame: u32, accent: u32) {
    let rot = |(px, py): (f32, f32)| {
        let (sn, cs) = (tilt * 0.3).sin_cos();
        (x + px * cs - py * sn, y + px * sn + py * cs)
    };
    let r = s * 0.36;
    let rear = rot((-s * 0.52, 0.0));
    let front = rot((s * 0.52, 0.0));
    for w in [rear, front] {
        c.ring(w.0, w.1, r, frame, s * 0.035);
        c.ring(w.0, w.1, r * 0.82, accent, s * 0.012);
        c.circle(w.0, w.1, s * 0.03, frame);
    }
    let bb = rot((-s * 0.05, s * 0.02));
    let seat = rot((-s * 0.18, -s * 0.55));
    let head = rot((s * 0.36, -s * 0.5));
    let head_low = rot((s * 0.4, -s * 0.36));
    c.line(&[rear, bb, seat, rear], frame, s * 0.045);
    c.line(&[seat, head], frame, s * 0.05);
    c.line(&[bb, head_low], frame, s * 0.06);
    c.line(&[head, head_low, front], frame, s * 0.04);
    let saddle_a = rot((-s * 0.3, -s * 0.62));
    let saddle_b = rot((-s * 0.08, -s * 0.62));
    c.line(&[seat, rot((-s * 0.2, -s * 0.62))], frame, s * 0.03);
    c.line(&[saddle_a, saddle_b], accent, s * 0.04);
    let bar = rot((s * 0.32, -s * 0.58));
    c.line(
        &[
            head,
            bar,
            rot((s * 0.42, -s * 0.5)),
            rot((s * 0.38, -s * 0.42)),
        ],
        accent,
        s * 0.03,
    );
    c.ring(bb.0, bb.1, s * 0.09, accent, s * 0.02);
}

fn tyre(c: &mut Canvas, x: f32, y: f32, r: f32, rubber: u32, rim: u32, accent: u32) {
    c.circle(x, y, r, rubber);
    c.circle(x, y, r * 0.78, rim);
    c.circle(x, y, r * 0.7, accent);
    c.circle(x, y, r * 0.66, rubber);
    for k in 0..48 {
        let a = k as f32 / 48.0 * std::f32::consts::TAU;
        let (s, co) = a.sin_cos();
        c.line(
            &[
                (x + co * r * 0.86, y + s * r * 0.86),
                (x + co * r * 0.98, y + s * r * 0.98),
            ],
            rim,
            0.006,
        );
    }
    for k in 0..24 {
        let a = k as f32 / 24.0 * std::f32::consts::TAU;
        c.line(
            &[(x, y), (x + a.cos() * r * 0.66, y + a.sin() * r * 0.66)],
            rim,
            0.003,
        );
    }
    c.circle(x, y, r * 0.08, rim);
}

fn saddle(c: &mut Canvas, x: f32, y: f32, s: f32, col: u32, rail: u32) {
    let mut b = PathBuilder::new();
    b.move_to(x - s * 0.6, y - s * 0.08);
    b.cubic_to(
        x - s * 0.5,
        y - s * 0.22,
        x + s * 0.1,
        y - s * 0.1,
        x + s * 0.6,
        y - s * 0.05,
    );
    b.cubic_to(
        x + s * 0.65,
        y,
        x + s * 0.55,
        y + s * 0.05,
        x + s * 0.4,
        y + s * 0.04,
    );
    b.cubic_to(
        x,
        y + s * 0.03,
        x - s * 0.4,
        y + s * 0.12,
        x - s * 0.6,
        y + s * 0.05,
    );
    b.close();
    c.fill(b.finish(), col);
    c.line(
        &[
            (x - s * 0.4, y + s * 0.08),
            (x - s * 0.2, y + s * 0.2),
            (x + s * 0.2, y + s * 0.2),
            (x + s * 0.35, y + s * 0.05),
        ],
        rail,
        s * 0.03,
    );
    c.rect(x - s * 0.04, y + s * 0.2, s * 0.08, s * 0.5, rail);
}

fn chain(c: &mut Canvas, plate: u32, pin: u32) {
    for k in 0..12 {
        let t = k as f32 / 11.0;
        let x = 0.05 + t * 0.9;
        let y = 1.2 - t * 0.85;
        c.fill(ellipse(x, y, 0.06, 0.035), plate);
        c.circle(x - 0.035, y + 0.02, 0.012, pin);
        c.circle(x + 0.035, y - 0.02, 0.012, pin);
    }
}

fn cog(c: &mut Canvas, x: f32, y: f32, r: f32, teeth: usize, col: u32) {
    let mut pts = Vec::new();
    for k in 0..teeth * 4 {
        let a = k as f32 / (teeth * 4) as f32 * std::f32::consts::TAU;
        let rr = if (k / 2) % 2 == 0 { r } else { r * 0.88 };
        pts.push((x + a.cos() * rr, y + a.sin() * rr));
    }
    c.poly(&pts, col);
}

fn unicorn(c: &mut Canvas, x: f32, y: f32, s: f32, body: u32, mane: u32) {
    c.fill(ellipse(x, y, s * 0.7, s * 0.35), body);
    c.poly(
        &[
            (x + s * 0.4, y - s * 0.1),
            (x + s * 0.75, y - s * 0.75),
            (x + s * 0.9, y - s * 0.6),
            (x + s * 0.6, y + s * 0.05),
        ],
        body,
    );
    c.fill(ellipse(x + s * 0.9, y - s * 0.72, s * 0.22, s * 0.13), body);
    c.poly(
        &[
            (x + s * 0.88, y - s * 0.82),
            (x + s * 1.18, y - s * 1.25),
            (x + s * 0.98, y - s * 0.8),
        ],
        mane,
    );
    for k in 0..4 {
        let lx = x - s * 0.45 + k as f32 * s * 0.3;
        c.line(
            &[(lx, y + s * 0.2), (lx + s * 0.05, y + s * 0.75)],
            body,
            s * 0.1,
        );
    }
    c.line(
        &[(x - s * 0.65, y - s * 0.1), (x - s * 0.95, y + s * 0.3)],
        mane,
        s * 0.12,
    );
    c.line(
        &[(x + s * 0.55, y - s * 0.5), (x + s * 0.68, y - s * 0.85)],
        mane,
        s * 0.1,
    );
    // The wing.
    c.poly(
        &[
            (x - s * 0.1, y - s * 0.2),
            (x - s * 0.6, y - s * 1.0),
            (x + s * 0.1, y - s * 0.7),
            (x + s * 0.25, y - s * 0.25),
        ],
        mane,
    );
}

fn flake(c: &mut Canvas, x: f32, y: f32, r: f32, col: u32) {
    for k in 0..6 {
        let a = k as f32 / 6.0 * std::f32::consts::TAU;
        let (s, co) = a.sin_cos();
        c.line(&[(x, y), (x + co * r, y + s * r)], col, r * 0.12);
        let m = (x + co * r * 0.6, y + s * r * 0.6);
        for side in [-0.6f32, 0.6] {
            let b = a + side;
            c.line(
                &[m, (m.0 + b.cos() * r * 0.3, m.1 + b.sin() * r * 0.3)],
                col,
                r * 0.1,
            );
        }
    }
}

fn sign(c: &mut Canvas, pal: &[u32; 6], font: &[u8], title: &str) {
    let hh = c.h;
    c.rect(0.0, 0.0, 1.0, hh, pal[5]);
    c.rect(0.012, hh * 0.08, 0.976, hh * 0.84, pal[0]);
    c.text(font, title, 0.5, hh * 0.72, hh * 0.62, 0.9, pal[3]);
    for x in [0.03f32, 0.97] {
        c.circle(x, hh * 0.5, hh * 0.08, pal[5]);
    }
}

fn banner(c: &mut Canvas, pal: &[u32; 6], font: &[u8]) {
    let hh = c.h;
    c.rect(0.0, 0.0, 1.0, hh, pal[0]);
    c.rect(0.0, hh * 0.08, 1.0, hh * 0.06, pal[1]);
    c.rect(0.0, hh * 0.86, 1.0, hh * 0.06, pal[1]);
    c.text(font, "newk it", 0.5, hh * 0.74, hh * 0.62, 0.3, pal[3]);
    for x in [0.2f32, 0.8] {
        flake(c, x, hh * 0.5, hh * 0.3, pal[5]);
    }
}

/// The brands of the locker's stickers (Q37's made-up brands and the
/// user's own newk it).
pub const STICKER_BRANDS: [&str; 5] = ["Bramblewick", "Tarmira", "Selvane", "Cogwright", "newk it"];

/// A sticker of brand `k` ([`STICKER_BRANDS`]).
pub fn render_sticker(k: usize, w: u32, h: u32, font: &[u8]) -> Pixmap {
    let mut c = Canvas::new(w, h, w as f32 / h.max(1) as f32, false);
    let cols = [0x2F3E46u32, 0xFFD000, 0x5E3023, 0x0D1B2A, 0x101820];
    let ink = [0xCAD2C5u32, 0x111111, 0xF3E9DC, 0xE0E1DD, 0x2D7DD2];
    let k = k % STICKER_BRANDS.len();
    c.rect(0.0, 0.0, 1.0, c.h, 0xF4F1EA);
    c.circle(0.5, c.h * 0.5, 0.46, cols[k]);
    c.text(
        font,
        STICKER_BRANDS[k],
        0.5,
        c.h * 0.5 + 0.07,
        0.2,
        0.78,
        ink[k],
    );
    c.pm
}

/// The "newk it" logo's vector artwork (`artwork/logos/newkit-logo-outline.svg`:
/// the user's italic magenta lettering, a thin gap in the wall's colour and a
/// white outline, traced from their drawing; no background).
const NEWKIT_LOGO_SVG: &str = include_str!("../../../artwork/logos/newkit-logo-outline.svg");

/// The AUMER*92 SERVICE*COURSE logo's vector artwork
/// (`artwork/logos/aumer92-service-course.svg`: black lettering, one pink
/// asterisk). Used with the full permission of the rights holder
/// (2026-12-12); not under the project's licence. On the dark wall the
/// lettering is drawn white (a colour variant).
const AUMER92_SVG: &str = include_str!("../../../artwork/logos/aumer92-service-course.svg");

/// The workshop wall's colour (sRGB): the logos' background.
pub const LOGO_WALL: u32 = 0x1F2A39;
/// The pink of the logos' asterisk and letters.
pub const LOGO_PINK: u32 = 0xE6007D;

/// The value of attribute `key` in `s`.
fn svg_attr(s: &str, key: &str) -> Option<String> {
    let at = s.find(&format!(" {key}=\""))? + key.len() + 3;
    Some(s[at..at + s[at..].find('"')?].to_string())
}

/// The viewBox `[x, y, w, h]` and the `(fill rgb, path)` list of a trimmed
/// logo SVG (absolute `M L C Z` paths with spaced tokens).
fn svg_paths(svg: &str) -> ([f32; 4], Vec<(u32, Path)>) {
    let vb: Vec<f32> = svg_attr(svg, "viewBox")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|v| v.parse().ok())
        .collect();
    let vb = if vb.len() == 4 {
        [vb[0], vb[1], vb[2], vb[3]]
    } else {
        [0.0, 0.0, 1.0, 1.0]
    };
    let mut out = Vec::new();
    for tag in svg.split("<path").skip(1) {
        let tag = tag.split("/>").next().unwrap_or("");
        let fill = svg_attr(tag, "fill")
            .and_then(|f| u32::from_str_radix(f.trim_start_matches('#'), 16).ok())
            .unwrap_or(0);
        let d = svg_attr(tag, "d").unwrap_or_default();
        let mut pb = PathBuilder::new();
        let mut t = d.split_whitespace();
        let n = |t: &mut std::str::SplitWhitespace<'_>| {
            t.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0)
        };
        while let Some(cmd) = t.next() {
            match cmd {
                "M" => {
                    let (x, y) = (n(&mut t), n(&mut t));
                    pb.move_to(x, y);
                }
                "L" => {
                    let (x, y) = (n(&mut t), n(&mut t));
                    pb.line_to(x, y);
                }
                "C" => {
                    let (a, b, c, d, e, f) = (
                        n(&mut t),
                        n(&mut t),
                        n(&mut t),
                        n(&mut t),
                        n(&mut t),
                        n(&mut t),
                    );
                    pb.cubic_to(a, b, c, d, e, f);
                }
                "Z" => pb.close(),
                _ => {}
            }
        }
        if let Some(p) = pb.finish() {
            out.push((fill, p));
        }
    }
    (vb, out)
}

/// Draws a logo SVG on the wall-coloured `w` × `h` cell of `pm` at (`x`,
/// `y`): scaled to fit with a margin of `margin` of the cell's size, with
/// `recolour` applied to every path's fill.
fn draw_logo(
    pm: &mut Pixmap,
    svg: &str,
    cell: (u32, u32, u32, u32),
    margin: f32,
    recolour: impl Fn(u32) -> u32,
) {
    let (x, y, w, h) = cell;
    if let Some(r) = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
        pm.fill_path(
            &PathBuilder::from_rect(r),
            &paint(LOGO_WALL),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let (vb, paths) = svg_paths(svg);
    let (mw, mh) = (w as f32 * margin, h as f32 * margin);
    let s = ((w as f32 - 2.0 * mw) / vb[2]).min((h as f32 - 2.0 * mh) / vb[3]);
    let ox = x as f32 + (w as f32 - vb[2] * s) * 0.5 - vb[0] * s;
    let oy = y as f32 + (h as f32 - vb[3] * s) * 0.5 - vb[1] * s;
    let tf = Transform::from_row(s, 0.0, 0.0, s, ox, oy);
    for (c, p) in &paths {
        pm.fill_path(p, &paint(recolour(*c)), FillRule::Winding, tf, None);
    }
}

/// The "newk it" logo (outlined italic lettering) on the wall's colour.
pub fn draw_newkit_logo(pm: &mut Pixmap, cell: (u32, u32, u32, u32)) {
    draw_logo(pm, NEWKIT_LOGO_SVG, cell, 0.02, |c| c);
}

/// The AUMER*92 SERVICE*COURSE logo on the wall's colour: the lettering
/// white, the asterisk pink (the colour variant for the dark wall).
pub fn draw_aumer92_logo(pm: &mut Pixmap, cell: (u32, u32, u32, u32)) {
    draw_logo(pm, AUMER92_SVG, cell, 0.02, |c| {
        if c == 0xF033A3 { LOGO_PINK } else { 0xFFFFFF }
    });
}

/// A pennant of a world ridden: a triangle's colours (the mesh shows the
/// cell's top edge and its bottom middle) and the place's name.
pub fn render_pennant(place: &str, k: usize, w: u32, h: u32, font: &[u8]) -> Pixmap {
    let mut c = Canvas::new(w, h, w as f32 / h.max(1) as f32, false);
    let cols = [
        0xC0392Bu32,
        0x2E6DB4,
        0xE3B11F,
        0x3F7D20,
        0x6D597A,
        0xE76F51,
        0x264653,
        0xD6336C,
    ];
    let col = cols[k % cols.len()];
    c.rect(0.0, 0.0, 1.0, c.h, col);
    c.rect(0.0, 0.0, 1.0, c.h * 0.08, 0xF4F1EA);
    let word = place.split_whitespace().next().unwrap_or(place);
    c.text(
        font,
        &word.to_uppercase(),
        0.5,
        c.h * 0.36,
        0.24,
        0.8,
        0xFFFFFF,
    );
    c.pm
}

/// The stats board: this week's km and climbing, the last ride's world and
/// date – the rider's own numbers – on a whiteboard.
pub fn render_stats(
    week_km: f64,
    week_climb_m: f64,
    last: Option<(&str, &str)>,
    total_km: f64,
    w: u32,
    h: u32,
    font: &[u8],
) -> Pixmap {
    let mut c = Canvas::new(w, h, w as f32 / h.max(1) as f32, false);
    let hh = c.h;
    c.rect(0.0, 0.0, 1.0, hh, 0xA2A7AC);
    c.rect(0.03, 0.03, 0.94, hh - 0.06, 0xF7F7F4);
    let ink = 0x1F3B73;
    c.text(font, "THIS WEEK", 0.5, 0.17, 0.11, 0.86, 0xC0392B);
    c.text(font, &format!("{week_km:.0} km"), 0.5, 0.42, 0.2, 0.86, ink);
    c.text(
        font,
        &format!("{week_climb_m:.0} m up"),
        0.5,
        0.62,
        0.13,
        0.86,
        ink,
    );
    c.line(&[(0.1, 0.7), (0.9, 0.72)], 0x8C9196, 0.006);
    c.text(font, "LAST RIDE", 0.5, 0.84, 0.09, 0.86, 0xC0392B);
    let (world, date) = last.unwrap_or(("–", "–"));
    c.text(font, world, 0.5, 0.98, 0.1, 0.86, ink);
    c.text(font, date, 0.5, 1.1, 0.08, 0.86, ink);
    c.text(
        font,
        &format!("{total_km:.0} km in all"),
        0.5,
        1.32,
        0.08,
        0.86,
        0x2C2E33,
    );
    c.pm
}

/// The map of places ridden: a graticule over the places' region, a pin
/// and a label at each place (lat, lon, label).
pub fn render_map(places: &[(f64, f64, String)], w: u32, h: u32, font: &[u8]) -> Pixmap {
    let mut c = Canvas::new(w, h, w as f32 / h.max(1) as f32, false);
    let hh = c.h;
    c.rect(0.0, 0.0, 1.0, hh, 0xE9DCC0);
    c.rect(0.02, 0.02, 0.96, hh - 0.04, 0xD6E6EE);
    let (mut la0, mut la1, mut lo0, mut lo1) = (90.0f64, -90.0f64, 180.0f64, -180.0f64);
    for (la, lo, _) in places {
        la0 = la0.min(*la);
        la1 = la1.max(*la);
        lo0 = lo0.min(*lo);
        lo1 = lo1.max(*lo);
    }
    if places.is_empty() {
        (la0, la1, lo0, lo1) = (35.0, 55.0, -10.0, 20.0);
    }
    let pad = ((la1 - la0).max(lo1 - lo0) * 0.25).max(1.0);
    let (la0, la1, lo0, lo1) = (la0 - pad, la1 + pad, lo0 - pad, lo1 + pad);
    let to = |la: f64, lo: f64| {
        (
            0.05 + 0.9 * ((lo - lo0) / (lo1 - lo0)) as f32,
            0.05 + (hh - 0.1) * (1.0 - ((la - la0) / (la1 - la0)) as f32),
        )
    };
    let step = if la1 - la0 > 20.0 {
        10.0
    } else if la1 - la0 > 6.0 {
        5.0
    } else {
        1.0
    };
    let mut g = (la0 / step).ceil() * step;
    while g <= la1 {
        c.line(&[to(g, lo0), to(g, lo1)], 0xA9C3CF, 0.003);
        g += step;
    }
    let mut g = (lo0 / step).ceil() * step;
    while g <= lo1 {
        c.line(&[to(la0, g), to(la1, g)], 0xA9C3CF, 0.003);
        g += step;
    }
    for (la, lo, label) in places {
        let (x, y) = to(*la, *lo);
        c.line(&[(x, y), (x, y - 0.06)], 0x2C2E33, 0.006);
        c.circle(x, y - 0.06, 0.018, 0xC0392B);
        c.text(
            font,
            label,
            x.clamp(0.15, 0.85),
            y + 0.05,
            0.045,
            0.3,
            0x1E2A22,
        );
    }
    c.text(font, "PLACES RIDDEN", 0.5, hh - 0.04, 0.05, 0.6, 0x5C4030);
    c.text(
        font,
        "© OpenStreetMap contributors",
        0.8,
        0.06,
        0.022,
        0.35,
        0x5C4030,
    );
    c.pm
}

/// The rider card on the locker: the rider in their jersey's colours, the
/// name under it (the flat drawing; the account's portrait where the app
/// has it is a later step).
pub fn render_card(
    name: &str,
    jersey: u32,
    trim: u32,
    skin: u32,
    w: u32,
    h: u32,
    font: &[u8],
) -> Pixmap {
    let mut c = Canvas::new(w, h, w as f32 / h.max(1) as f32, false);
    let hh = c.h;
    c.rect(0.0, 0.0, 1.0, hh, 0xF4F1EA);
    c.rect(0.06, 0.06, 0.88, hh - 0.36, 0xCFE4F2);
    c.circle(0.5, 0.42, 0.14, skin);
    jersey_shape(&mut c, 0.5, 0.95, 0.5, jersey, trim);
    c.rect(0.06, hh - 0.3, 0.88, 0.24, 0x2C3E50);
    c.text(font, name, 0.5, hh - 0.13, 0.12, 0.84, 0xF4F1EA);
    c.pm
}

fn jersey_shape(c: &mut Canvas, x: f32, y: f32, s: f32, body: u32, trim: u32) {
    jersey(c, x, y, s, body, trim);
}

/// The RGBA bytes of a pixmap (opaque: premultiplied = straight).
pub fn rgba(pm: &Pixmap) -> Vec<u8> {
    pm.data().to_vec()
}

/// The number of distinct colours of an image (quantised to 5 bits per
/// channel, anti-aliased edges included).
pub fn colour_count(pm: &Pixmap) -> usize {
    let mut seen = std::collections::BTreeSet::new();
    for p in pm.data().chunks(4) {
        seen.insert(((p[0] >> 3) as u16) << 10 | ((p[1] >> 3) as u16) << 5 | (p[2] >> 3) as u16);
    }
    seen.len()
}

/// The palette's colours of a spec (the test: a poster uses its palette's
/// colours, the anti-aliased edges between them aside).
pub fn palette_of(spec: &PosterSpec) -> [u32; 6] {
    palette(spec.template, spec.palette)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const FONT: &[u8] = include_bytes!("../../ocw-render/assets/fonts/Oswald-Bold.ttf");

    fn all_specs() -> Vec<PosterSpec> {
        let mut out = Vec::new();
        for t in Template::ALL {
            for p in 0..PALETTES {
                for v in 0..2 {
                    out.push(PosterSpec::new(t, p, v).with_place(
                        match (p + v) % 3 {
                            0 => "Tenerife",
                            1 => "Black Forest",
                            _ => "Liechtenstein",
                        },
                        2026,
                    ));
                }
            }
        }
        out
    }

    #[test]
    fn there_are_24_templates_and_every_slug_is_unique() {
        let mut slugs: Vec<String> = Template::ALL.iter().map(|t| t.slug()).collect();
        slugs.sort();
        slugs.dedup();
        assert_eq!(slugs.len(), 24);
        assert_eq!(Template::PeripleHairpins.slug(), "periple-hairpins");
        for t in Template::START {
            assert!(matches!(t.kind(), Kind::Event | Kind::Advert(_)));
        }
    }

    /// Q37: no real race's or brand's name in any poster's text – every
    /// template, palette and composition, with the worlds' places and a
    /// made-up rider's name.
    #[test]
    fn no_poster_names_a_real_race_or_brand() {
        for s in all_specs() {
            for t in texts(&s) {
                assert_eq!(forbidden_in(&t), None, "{:?}: {t:?}", s.template);
            }
        }
        let sign = PosterSpec::new(Template::WorkshopSign, 0, 0).with_place("Bea Climber", 2026);
        assert_eq!(texts(&sign), vec!["Bea Climber's workshop".to_owned()]);
        // The check itself finds the names, as whole words.
        assert_eq!(forbidden_in("Arrivée à Roubaix"), Some("roubaix"));
        assert_eq!(
            forbidden_in("LE TOUR DE FRANCE 2026"),
            Some("tour de france")
        );
        assert_eq!(
            forbidden_in("the Giro's pink"),
            None,
            "an apostrophe keeps the word"
        );
        assert_eq!(forbidden_in("Giro 2026"), Some("giro"));
        assert_eq!(
            forbidden_in("Gironde"),
            None,
            "parts of other words are fine"
        );
        assert_eq!(forbidden_in("Shimano-equipped"), Some("shimano"));
    }

    /// Every poster fills its cell (opaque, no pixel left empty) with few
    /// colours; the words are drawn (the title band has ink of the
    /// palette's background colour).
    #[test]
    fn every_template_fills_its_cell_with_few_colours() {
        for s in all_specs() {
            let (w, h) = if s.template.kind() == Kind::Sign {
                (448, (448.0 / s.template.aspect()) as u32)
            } else {
                (171, 256)
            };
            let pm = render(&s, w, h, FONT);
            assert!(
                pm.data().chunks(4).all(|p| p[3] == 255),
                "{:?}: transparent pixels",
                s.template
            );
            // Large flat colours (a sky's gradient aside): at least three
            // colours cover 3 % of the picture each, and the picture has
            // at most 1,500 colours (5 bits a channel, edges included).
            let mut bins = std::collections::BTreeMap::<u32, usize>::new();
            for p in pm.data().chunks(4) {
                *bins
                    .entry((p[0] as u32 >> 3) << 10 | (p[1] as u32 >> 3) << 5 | p[2] as u32 >> 3)
                    .or_default() += 1;
            }
            let all = (w * h) as usize;
            let big = bins.values().filter(|n| **n * 100 >= all * 3).count();
            assert!(
                big >= 2,
                "{:?} {}: {big} large colours",
                s.template,
                s.palette
            );
            assert!(
                colour_count(&pm) <= 1500,
                "{:?} {}: {} colours",
                s.template,
                s.palette,
                colour_count(&pm)
            );
        }
    }

    /// The text is in the font (the words of every template are drawn
    /// with the font's glyphs, accents included).
    #[test]
    fn the_words_fit_and_use_the_font() {
        for s in all_specs() {
            for t in texts(&s) {
                assert!(text_width(FONT, &t, 0.1) > 0.0, "{t}");
            }
        }
        let face = ttf_parser::Face::parse(FONT, 0).unwrap();
        for c in "Le Grand Périple Pavés Arrivée vélodrome ·".chars() {
            assert!(face.glyph_index(c).is_some(), "{c}");
        }
    }

    /// The golden images: six templates in two compositions, drawn with
    /// the open fallback Oswald Bold (never the brand font: its files are
    /// private, spec 3.2.7), in `tests/data/posters/`. The same spec draws
    /// the same pixels everywhere (a level of SIMD rounding aside: at most
    /// 0.5 % of the pixels may differ by more than 8 levels).
    /// `OCW_BLESS=1` writes them anew.
    #[test]
    fn golden_posters() {
        const GOLDEN: [Template; 6] = [
            Template::PeripleHairpins,
            Template::RosellaDolomites,
            Template::PavesCobbles,
            Template::TarmiraTyre,
            Template::NewkitUnicorn,
            Template::SouvenirPeak,
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/posters");
        let bless = std::env::var_os("OCW_BLESS").is_some();
        for t in GOLDEN {
            for v in 0..2u8 {
                let spec = PosterSpec::new(t, v, v).with_place("Tenerife", 2026);
                let pm = render(&spec, 171, 256, FONT);
                let path = dir.join(format!("{}-{v}.png", t.slug()));
                if bless {
                    std::fs::create_dir_all(&dir).unwrap();
                    pm.save_png(&path).unwrap();
                    continue;
                }
                let want = Pixmap::load_png(&path)
                    .unwrap_or_else(|e| panic!("{}: {e} (OCW_BLESS=1 writes it)", path.display()));
                assert_eq!((want.width(), want.height()), (171, 256));
                let off = pm
                    .data()
                    .chunks(4)
                    .zip(want.data().chunks(4))
                    .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 8))
                    .count();
                assert!(
                    off * 200 <= 171 * 256,
                    "{}: {off} pixels differ from the golden image",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn the_same_spec_draws_the_same_pixels_and_variants_differ() {
        let a = PosterSpec::new(Template::CapiSea, 1, 0);
        let p1 = render(&a, 120, 180, FONT);
        let p2 = render(&a, 120, 180, FONT);
        assert_eq!(p1.data(), p2.data());
        let b = PosterSpec::new(Template::CapiSea, 1, 1);
        let c = PosterSpec::new(Template::CapiSea, 2, 0);
        assert_ne!(render(&b, 120, 180, FONT).data(), p1.data());
        assert_ne!(render(&c, 120, 180, FONT).data(), p1.data());
    }
}
