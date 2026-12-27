use super::*;
use crate::ground::{TerrainMaterial, terrain_base, terrain_material};
use ocw_assets::materials::{GROUND_IDS, MaterialManifest, ROAD_IDS, SHIPPED};

/// Bevy 0.20's light on a surface from one sun (`pbr_lighting.wesl`:
/// `Fd_Burley`, `D_GGX`, `V_SmithGGXCorrelated`, `fresnel`,
/// `specular_multiscatter`), as the brightness of a white, evenly
/// scattering plate: (scattered, mirrored) light. `sun` and `view` are the
/// heights over flat ground (degrees), `towards`: the viewer looks into
/// the sun.
fn light(albedo: f32, (refl, rough): (f32, f32), sun: f32, view: f32, towards: bool) -> (f32, f32) {
    let (s, v) = (sun.to_radians(), view.to_radians());
    let l = Vec3::new(s.cos(), s.sin(), 0.0);
    let to_eye = if towards { -v.cos() } else { v.cos() };
    let e = Vec3::new(to_eye, v.sin(), 0.0);
    let h = (l + e).normalize();
    let (nl, nv, nh, lh) = (l.y, e.y, h.y, l.dot(h));
    let schlick = |f0: f32, f90: f32, u: f32| f0 + (f90 - f0) * (1.0 - u).powi(5);
    let a = rough.clamp(0.089, 1.0).powi(2);
    let f90 = 0.5 + 2.0 * a * lh * lh;
    let scattered = albedo * schlick(1.0, f90, nl) * schlick(1.0, f90, nv) * nl;
    let f0 = 0.16 * refl * refl;
    let k = a / ((1.0 - nh * nh) + (nh * a).powi(2));
    let d = k * k / std::f32::consts::PI;
    let a2 = a * a;
    let vis =
        0.5 / (nl * ((nv - a2 * nv) * nv + a2).sqrt() + nv * ((nl - a2 * nl) * nl + a2).sqrt());
    let f = schlick(f0, (f0 * 3.0 * 50.0 * 0.33).min(1.0), lh);
    // F_AB, the fit of the web and mobile builds.
    let r = Vec4::new(-1.0, -0.0275, -0.572, 0.022) * rough + Vec4::new(1.0, 0.0425, 1.04, -0.04);
    let a004 = (r.x * r.x).min((-9.28 * nv).exp2()) * r.x + r.y;
    let ab = Vec2::new(-1.04 * a004 + r.z, 1.04 * a004 + r.w).max(Vec2::splat(5e-5));
    let mirrored =
        d * vis * f * (1.0 + f0 * (1.0 / (ab.x + ab.y) - 1.0)) * std::f32::consts::PI * nl;
    (scattered, mirrored)
}

/// How much brighter the ground is seen into the sun than away from it, at
/// the worst of the views from 4° to 74° down.
fn into_the_sun(albedo: f32, shine: (f32, f32), sun: f32) -> f32 {
    (4..=74)
        .step_by(2)
        .map(|v| {
            let sum = |towards| {
                let (d, s) = light(albedo, shine, sun, v as f32, towards);
                d + s
            };
            sum(true) / sum(false)
        })
        .fold(0.0, f32::max)
}

/// The photographed ground: material, mean albedo (linear) and mean
/// roughness of its maps (measured from the pinned sources).
const PHOTOGRAPHED: [(&str, f32, f32); 15] = [
    ("meadow", 0.14, 0.26),
    ("farmland", 0.06, 0.98),
    ("forest_floor", 0.15, 0.76),
    ("pine_floor", 0.24, 0.54),
    ("rock", 0.26, 0.61),
    ("lava_rock", 0.08, 0.80),
    ("scree", 0.20, 0.81),
    ("gravel", 0.17, 0.49),
    ("volcanic_ash", 0.07, 0.47),
    ("sand", 0.18, 0.96),
    ("black_sand", 0.03, 0.79),
    ("snow", 0.38, 0.80),
    ("wetland", 0.29, 0.46),
    ("gravel_road", 0.20, 0.46),
    ("dirt_road", 0.21, 0.49),
];

fn manifest() -> MaterialManifest {
    MaterialManifest::parse(SHIPPED).unwrap()
}

/// Every material the ground and the roads are drawn with, in every
/// region, has its own entry.
#[test]
fn every_ground_and_road_material_is_in_the_table() {
    let m = manifest();
    let mut ids: Vec<String> = GROUND_IDS
        .iter()
        .chain(&ROAD_IDS)
        .map(|s| (*s).into())
        .collect();
    for r in &m.regions {
        ids.extend(GROUND_IDS.iter().map(|s| r.layer(s)));
    }
    for id in ids {
        assert_eq!(TABLE.iter().filter(|(k, _)| *k == id).count(), 1, "{id}");
    }
    // One of a user's own library counts as soil, not as plastic.
    assert_eq!(of("lawn"), of("farmland"));
}

/// Dry: loose, grown and littered ground fully matt, rock and damp moss
/// nearly, snow and paved roads a little; wet: more than dry, each class.
#[test]
fn dry_ground_is_matt_and_wet_ground_shines_more() {
    for (id, s) in TABLE {
        let (r, p) = (s.reflectance, s.roughness);
        match id {
            "rock" | "lava_rock" | "wetland" => assert!(r <= 0.15 && p >= 0.9, "{id}"),
            "snow" | "asphalt" | "asphalt_worn" | "paving" | "sidewalk" | "kerb" => {
                assert!((0.2..=0.25).contains(&r) && p >= 0.8, "{id}");
            }
            _ => assert!(r <= 0.15 && p >= 0.95, "{id}"),
        }
        // The mirror of the sun (31° high) on it, wet against dry.
        let mirror = |wet| light(0.1, s.at(0.5, wet), 31.0, 20.0, true).1;
        assert!(mirror(1.0) > 2.0 * mirror(0.0), "{id}");
        assert!(
            mirror(0.5) > mirror(0.0) && mirror(0.5) < mirror(1.0),
            "{id}"
        );
    }
    // Soaked bare ground keeps 0.50 – 0.65 of its brightness, grass more.
    for id in [
        "farmland",
        "volcanic_ash",
        "sand",
        "black_sand",
        "dirt_road",
    ] {
        assert!((0.5..=0.65).contains(&of(id).wet_colour), "{id}");
    }
    assert!((0.65..=0.8).contains(&of("meadow").wet_colour));
    // Worn asphalt is polished, paint and bitumen gleam more.
    assert!(of("asphalt_worn").reflectance > of("asphalt").reflectance);
    assert!(PAINT.roughness < of("asphalt_worn").roughness);
    const { assert!(BITUMEN.roughness < PAINT.roughness) };
    // A wet track is no wet road; a wet road stays the mirror it was.
    assert!(of("gravel_road").wet_roughness > 0.6);
    let (r, p) = of("asphalt").at(0.53, 1.0);
    assert!((r - WET_FILM.0).abs() < 1e-6 && (p - WET_FILM.1).abs() < 1e-6);
}

/// The terrain material as a tile gets it (`package::spawn_tile`), with the
/// layers of ground set `ids`.
fn tile_material(ids: &[String]) -> TerrainMaterial {
    let mut m = terrain_material(terrain_base(None), &default());
    m.extension.look = crate::materials::ground_look(ids);
    m
}

/// What the rider reported (26 December, the sun 31° high over Tenerife):
/// dry slopes burnt out to white towards the sun. Every dry ground of every
/// region, with its photographed roughness and through the tile's own
/// material, is hardly brighter into the sun than away from it – at noon,
/// and in the low evening sun no more than the smoothest natural ground
/// ever measured.
#[test]
fn dry_ground_seen_into_the_sun_does_not_glare() {
    let m = manifest();
    let mut sets = vec![GROUND_IDS.map(String::from).to_vec()];
    for r in &m.regions {
        sets.push(GROUND_IDS.iter().map(|s| r.layer(s)).collect());
    }
    let photo = |id: &str| {
        PHOTOGRAPHED
            .iter()
            .find(|p| p.0 == id)
            .unwrap_or_else(|| panic!("{id} measured"))
    };
    for ids in &sets {
        let material = tile_material(ids);
        for (i, id) in ids.iter().enumerate() {
            let &(_, albedo, rough) = photo(id);
            // As `ground.wesl` reads the uniform.
            let s = material.extension.look.sheen[i];
            let dry = (s.x, rough.max(s.y));
            let noon = into_the_sun(albedo, dry, 31.0);
            assert!(noon <= 1.05, "{id}: {noon:.2} x at 31 degrees");
            let evening = into_the_sun(albedo, dry, 10.0);
            assert!(evening <= 1.75, "{id}: {evening:.2} x at 10 degrees");
            // Away from the sun it is not darker than it was.
            let away = |shine| light(albedo, shine, 31.0, 20.0, false).0;
            assert!(
                away(dry) >= away((0.5, rough.clamp(0.3, 1.0))) * 0.98,
                "{id}"
            );
        }
    }
    // The same with the settings of the report: a mirror.
    for id in ["meadow", "volcanic_ash", "gravel", "wetland"] {
        let &(_, albedo, rough) = photo(id);
        let was = into_the_sun(albedo, (0.5, rough.clamp(0.3, 1.0)), 31.0);
        assert!(was > 5.0, "{id}: {was:.1}");
    }
}

/// The tracks beside the ground, and the paved roads: a trace at noon.
#[test]
fn dry_roads_do_not_glow_white() {
    let look = crate::road_material::RoadLook::default();
    for (i, id) in ROAD_IDS.iter().enumerate() {
        let s = look.sheen[i];
        let was = PHOTOGRAPHED.iter().find(|p| p.0 == *id);
        let (albedo, rough) = was.map_or((0.18, 0.53), |p| (p.1, p.2));
        let dry = (s.x, rough.max(s.y));
        let noon = into_the_sun(albedo, dry, 31.0);
        let most = if was.is_some() { 1.05 } else { 1.4 };
        assert!(noon <= most, "{id}: {noon:.2}");
        let (d, m) = light(albedo, dry, 31.0, 15.0, true);
        assert!(m < 0.8 * d, "{id}");
    }
    assert_eq!(look.sheen[ROAD_IDS.len()], of("snow").uniform());
    assert_eq!(look.sheen[ROAD_SHEENS - 1], BITUMEN.uniform());
}

/// What the review saw: soaked ground as pale as dry ground, since the
/// glint that told it apart is gone. Every material, through the tile's and
/// the road's uniform, is darker wet than dry – seen across a field away
/// from the sun clearly, and into the sun outside the glint too.
#[test]
fn wet_ground_looks_darker_than_dry_ground() {
    let m = manifest();
    let mut sets = vec![GROUND_IDS.map(String::from).to_vec()];
    for r in &m.regions {
        sets.push(GROUND_IDS.iter().map(|s| r.layer(s)).collect());
    }
    let darker = |id: &str, s: Vec4, colour: f32, most: f32| {
        let &(_, albedo, rough) = PHOTOGRAPHED.iter().find(|p| p.0 == id).unwrap();
        let sum = |a, shine, towards| {
            let (d, s) = light(a, shine, 31.0, 60.0, towards);
            d + s
        };
        for towards in [false, true] {
            let dry = sum(albedo, (s.x, rough.max(s.y)), towards);
            let wet = sum(albedo * colour, (s.z, s.w), towards);
            // Into the sun the wet shine gives a part of it back.
            let most = if towards { 1.0 } else { most };
            assert!(wet < most * dry, "{id} {towards}: {:.2}", wet / dry);
        }
    };
    for ids in &sets {
        let look = tile_material(ids).extension.look;
        for (i, id) in ids.iter().enumerate() {
            let most = if id == "snow" { 0.95 } else { 0.87 };
            darker(id, look.sheen[i], look.wet_colour[i / 4][i % 4], most);
        }
    }
    let road = crate::road_material::RoadLook::default();
    for id in ["gravel_road", "dirt_road"] {
        let i = ROAD_IDS.iter().position(|r| *r == id).unwrap();
        darker(id, road.sheen[i], road.wet_colour[i / 4][i % 4], 0.87);
    }
    // The light that comes back from wet ground is the drawn ground's.
    use ocw_world::light::weather::{WET_GROUND, WET_ROAD};
    assert_eq!(WET_GROUND, of("meadow").wet_colour);
    assert_eq!(WET_ROAD, of("asphalt").wet_colour);
    // The wet asphalt is as dark as it was, dry it is a road in use; the
    // worn one, the paint and concrete roads keep the film's 0.55.
    let i = ROAD_IDS.iter().position(|r| *r == "asphalt").unwrap();
    let asphalt = m.get("asphalt").unwrap().colour.unwrap()[1];
    let soaked = asphalt * road.wet_colour[i / 4][i % 4];
    assert!((soaked / 0.0222 - 1.0).abs() < 0.03, "{soaked}");
    assert_eq!(ROAD_IDS[1], "asphalt_worn");
    assert_eq!(road.wet_colour[0][1], 0.55);
    assert!(include_str!("../road.wesl").contains("look.wet_colour[0].y, hard"));
    // The colour map (all there is without textures) darkens as well.
    let look = crate::ground::TerrainLook::default();
    assert_eq!(
        look.wet_colour[GROUND_LAYERS / 4][GROUND_LAYERS % 4],
        COLOUR_MAP.wet_colour
    );
}

/// Near and far ground meet without a border: the colour map the near
/// textures fade to is lit like the far terrain.
#[test]
fn the_near_ground_ends_as_the_far_ground_begins() {
    let near = terrain_base(None);
    let far = crate::far_terrain::far_material().base;
    assert_eq!(near.reflectance, far.reflectance);
    assert_eq!(near.perceptual_roughness, far.perceptual_roughness);
    let look = crate::ground::TerrainLook::default();
    assert_eq!(look.sheen[GROUND_LAYERS], COLOUR_MAP.uniform());
}

/// The shaders read the table: their arrays have its length, the texture's
/// roughness has the table's floor, and nothing sets a reflectance or a
/// roughness past it.
#[test]
fn the_shaders_take_their_sheen_from_the_table() {
    let ground = include_str!("../ground.wesl");
    assert!(ground.contains(&format!("sheen: array<vec4<f32>, {GROUND_SHEENS}>")));
    assert!(ground.contains("rough = rough + wi * max(s.albedo.a, sh.y);"));
    assert!(ground.contains("pbr_input.material.reflectance = vec3<f32>(reflectance);"));
    assert!(ground.contains(&format!("const SHEEN_MAP: u32 = {GROUND_LAYERS}u;")));
    assert!(ground.contains(&format!("const SNOW: u32 = {}u;", crate::ground::SNOW)));
    assert!(ground.contains("c = c * mix(1.0, wet_colour, soak);"));
    assert!(ground.contains("soaked = soaked + wi * look.wet_colour[i / 4u][i % 4u];"));
    let road = include_str!("../road.wesl");
    assert!(road.contains(&format!("sheen: array<vec4<f32>, {ROAD_SHEENS}>")));
    assert!(road.contains("rough = mix(max(a.a, sheen.y), rough, t);"));
    assert!(road.contains("let soaks = mix(look.wet_colour[lay / 4u][lay % 4u],"));
    assert!(road.contains("let soaked = mix(1.0, soaks, wet);"));
    assert!(road.contains("pbr_input.material.reflectance = vec3<f32>(refl);"));
    let first = ROAD_IDS.len();
    for (i, name) in ["SNOW", "PAINT", "BITUMEN"].iter().enumerate() {
        assert!(road.contains(&format!("const SHEEN_{name}: u32 = {}u;", first + i)));
    }
    for (name, src) in [("ground", ground), ("road", road)] {
        assert!(
            !src.contains("clamp(a.a, 0.3") && !src.contains("clamp(rough, 0.3"),
            "{name}"
        );
    }
}

/// The materials the app makes at the start: crowns, walls and the ground
/// detail are matt; rain makes the detail shine and drying takes it back.
#[test]
fn plants_walls_and_ground_detail_are_matt() {
    use crate::ground_detail::{GroundDetailMaterials, GroundDetailWet, wet_ground_detail};
    use crate::see_through::SeeThroughMaterial;
    let mut dry_view = crate::status_line::tests::full_view();
    dry_view.weather = None;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<StandardMaterial>()
        .init_asset::<SeeThroughMaterial>()
        .init_asset::<crate::water::WaterMaterial>()
        .init_resource::<GroundDetailWet>()
        .init_resource::<crate::tree_path::TreeMaterials>()
        .insert_resource(dry_view)
        .add_systems(
            Startup,
            (
                crate::package::setup_materials,
                crate::ground_detail::setup_materials,
            ),
        )
        .add_systems(Update, wet_ground_detail);
    app.update();
    let shine = |app: &App| {
        let std = app.world().resource::<Assets<StandardMaterial>>();
        let plants = app.world().resource::<Assets<SeeThroughMaterial>>();
        let package = app.world().resource::<crate::package::PackageMaterials>();
        let detail = app.world().resource::<GroundDetailMaterials>();
        [
            &plants.get(&package.trees).unwrap().base,
            std.get(&package.vertex_coloured).unwrap(),
            &plants.get(&detail.solid).unwrap().base,
            std.get(&detail.patches).unwrap(),
        ]
        .map(|m| (m.reflectance, m.perceptual_roughness))
    };
    let dry = shine(&app);
    for (r, p) in dry {
        assert!(r <= 0.2 && p >= 0.95, "{r} {p}");
        assert!(into_the_sun(0.08, (r, p), 31.0) <= 1.05);
    }
    // Rain: the ground's bits shine, dried they are matt again.
    let wet = crate::weather::tests::view_of("rain");
    assert!(wet.ground.wetness() > 0.5);
    app.world_mut().resource_mut::<crate::RideView>().weather = Some(wet);
    app.update();
    let rain = shine(&app);
    assert!(
        rain[3].0 > dry[3].0 && rain[3].1 < dry[3].1,
        "{:?}",
        rain[3]
    );
    // The solid bits and the real plants shine in their shaders.
    let detail = app.world().resource::<GroundDetailMaterials>();
    let plants = app.world().resource::<Assets<SeeThroughMaterial>>();
    let sway = plants.get(&detail.solid).unwrap().extension.sway;
    let table = GROUND_DETAIL;
    assert_eq!(
        (sway.z, sway.w),
        (1.0 - table.wet_colour, table.wet_roughness)
    );
    let bits = include_str!("../see_through.wesl");
    let wet = format!(
        "const WET_BITS_REFLECTANCE: f32 = {};",
        table.wet_reflectance
    );
    assert!(bits.contains(&wet) && bits.contains("vec3<f32>(WET_BITS_REFLECTANCE), wet);"));
    assert!(include_str!("../ground_plants.wesl").contains("vec3<f32>(plants.wet.z), wet);"));
    app.world_mut().resource_mut::<crate::RideView>().weather = None;
    app.update();
    assert_eq!(shine(&app), dry);
}
