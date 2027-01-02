use super::*;
use crate::RideView;
use crate::frame_load::{FrameLoad, FrameLoadPlugin};
use crate::weather::tests::view_of;

/// The field names of the struct `name` in `src`, in order.
fn fields(src: &str, name: &str) -> Vec<String> {
    let from = src.find(&format!("struct {name} {{")).unwrap();
    let body = &src[from..from + src[from..].find("\n}").unwrap()];
    body.lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.starts_with("//"))
        .filter_map(|l| l.split_once(':'))
        .map(|(n, _)| n.trim_start_matches("pub ").to_owned())
        .collect()
}

/// The buffer is read by the shaders at the offsets it is written with:
/// the same fields in the same order, all of them vectors of 16 bytes.
#[test]
fn the_shader_has_the_same_fields() {
    let rust = include_str!("../world_globals.rs");
    let shader = include_str!("../world_globals.wesl");
    let f = fields(rust, "WorldGlobals");
    assert_eq!(f, fields(shader, "World"));
    assert!(f.contains(&"focus".to_owned()) && f.len() >= 7, "{f:?}");
    assert_eq!(
        fields(include_str!("../terrain_shadow.rs"), "TerrainShadowUniform"),
        fields(shader, "TerrainShadow")
    );
    // Shadow, scene, light, season, grid and eight packed flight vectors.
    let g = WorldGlobals {
        weather: Vec4::new(0.25, 0.0, 0.0, 0.0),
        flight: Vec4::new(1_900.0, 1.0, 800.0, 70.0),
        season: std::array::from_fn(|i| Vec4::splat(i as f32)),
        flight_grid: Vec4::new(0.0, 0.0, 0.001, 2.17),
        flight_tiles: [UVec4::splat(0xa0562fff); 8],
        flight_bands: Vec4::new(1615.0, 1900.0, 1083.0, 1653.0),
        ..default()
    };
    let b = g.bytes();
    assert_eq!(b.len(), 36 * 16);
    assert_eq!(b.len() as u64, WorldGlobals::min_size().get());
    let at = |i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
    assert_eq!(at(4 * 4), 0.25, "the weather after the shadow");
    assert_eq!(at(12 * 4), 1_900.0, "the flight range");
    assert_eq!(at(25 * 4), 9.0, "the last season vector");
    assert_eq!(at(26 * 4 + 2), 0.001);
    assert_eq!(at(26 * 4 + 3), 2.17);
    assert_eq!(at(34 * 4 + 3).to_bits(), 0xa0562fff);
    assert_eq!(at(35 * 4), 1615.0);
}

/// Every shader that reads the globals reads them through the module, and
/// none declares a second uniform on the binding.
#[test]
fn one_declaration_of_the_binding() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut declared, mut readers) = (0, 0);
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.extension().is_none_or(|e| e != "wesl") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        declared += text.matches("@binding(120)").count();
        if text.contains("import ocw_render::world_globals") {
            readers += 1;
        } else if !path.ends_with("world_globals.wesl") {
            assert!(!text.contains("world.weather"), "{}", path.display());
        }
    }
    assert_eq!(declared, 1);
    // Terrain shadow, ground, road, building, water, trees (two).
    assert!(readers >= 7, "{readers}");
}

/// Every shader of this crate parses, without a GPU. A reserved word (`from`
/// as a variable, TX2b) otherwise shows only as an error in the app's log
/// and as houses and bridges that are not drawn.
#[test]
fn every_shader_parses() {
    let mut open = vec![std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src"
    ))];
    let mut parsed = 0;
    while let Some(dir) = open.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else if path.extension().is_some_and(|x| x == "wesl") {
                let text = std::fs::read_to_string(&path).unwrap();
                if let Err(e) = text.parse::<wgsl_parse::syntax::TranslationUnit>() {
                    panic!("{}: {e}", path.display());
                }
                parsed += 1;
            }
        }
    }
    assert!(parsed >= 15, "{parsed}");
}

/// Regression (realism plan O5): while the camera moved every tree
/// material was changed in every frame, and in a weather change every road,
/// terrain, house and tree material: cloned, uploaded and bound again, and
/// their entities specialised again. Now the values reach the globals and
/// no world material changes – through the ride's own systems, with the
/// camera, the weather, the wind, the rider's altitude (the season's ramps
/// are made again every 25 m) and the terrain shadow's transform moving.
#[test]
fn camera_and_weather_change_no_material() {
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.weather = Some(view_of("clear"));
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), FrameLoadPlugin))
        .init_asset::<crate::ground::TerrainMaterial>()
        .init_asset::<crate::far_terrain::FarMaterial>()
        .init_asset::<crate::road_material::RoadMaterial>()
        .init_asset::<crate::building_material::BuildingMaterial>()
        .init_asset::<crate::see_through::SeeThroughMaterial>()
        .init_asset::<crate::water::WaterMaterial>()
        .init_resource::<WorldGlobals>()
        .init_resource::<crate::camera::CameraFocus>()
        .init_resource::<crate::close_plants::ClosePlants>()
        .init_resource::<crate::terrain_shadow::TerrainShadowMap>()
        .insert_resource(crate::season::SeasonCache::new())
        .insert_resource(view)
        .add_systems(
            Update,
            (
                crate::building_material::sync_house_material,
                crate::weather::sync_surfaces,
                crate::season::sync_season,
                crate::water::follow_wind,
            ),
        )
        .add_systems(
            PostUpdate,
            (
                crate::see_through::update_focus,
                crate::close_plants::close_view,
                crate::terrain_shadow::share_uniform,
            ),
        );
    let camera = app
        .world_mut()
        .spawn((crate::camera::FollowCamera, Transform::default()))
        .id();
    let base = StandardMaterial::default;
    let w = app.world_mut();
    let _tree = w
        .resource_mut::<Assets<crate::see_through::SeeThroughMaterial>>()
        .add(crate::see_through::see_through(base()));
    let _road = w
        .resource_mut::<Assets<crate::road_material::RoadMaterial>>()
        .add(crate::road_material::RoadMaterial {
            base: base(),
            extension: crate::road_material::RoadExtension::new(None, &default()).into(),
        });
    let _ground = w
        .resource_mut::<Assets<crate::ground::TerrainMaterial>>()
        .add(crate::ground::terrain_material(base(), &default()));
    let _water = w
        .resource_mut::<Assets<crate::water::WaterMaterial>>()
        .add(crate::water::water_material());
    let _far = w
        .resource_mut::<Assets<crate::far_terrain::FarMaterial>>()
        .add(crate::far_terrain::far_material());
    app.update();
    app.update();
    let mut last = *app.world().resource::<WorldGlobals>();
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        let at = Vec3::new(3.0 * i as f32, 1.6, 0.0);
        let w = app.world_mut();
        w.resource_mut::<crate::camera::CameraFocus>().0 = Some(at);
        w.get_mut::<Transform>(camera).unwrap().translation = at + Vec3::Z * 5.0;
        w.resource_mut::<crate::terrain_shadow::TerrainShadowMap>()
            .uniform
            .scale = Vec4::splat(t);
        let mut v = w.resource_mut::<RideView>();
        let mut wx = view_of("heavy-rain");
        wx.wind_mps = 4.0 + 20.0 * t;
        v.weather = Some(wx);
        app.update();
        let now = *app.world().resource::<WorldGlobals>();
        assert_ne!(now.focus, last.focus);
        assert_ne!(now.close, last.close);
        assert_ne!(now.wind, last.wind);
        assert_ne!(now.water, last.water);
        assert_ne!(now.shadow, last.shadow);
        assert_eq!(now.weather.x, 1.0, "wet");
        assert_eq!(
            app.world().resource::<FrameLoad>().materials,
            0,
            "frame {i}: a world material changed"
        );
        last = now;
    }
    // The counter sees a change (a material touched on purpose).
    let id = _tree.id();
    app.world_mut()
        .resource_mut::<Assets<crate::see_through::SeeThroughMaterial>>()
        .get_mut(id)
        .unwrap()
        .extension
        .sway
        .y = 1.0;
    app.update();
    assert_eq!(app.world().resource::<FrameLoad>().materials, 1);
}
