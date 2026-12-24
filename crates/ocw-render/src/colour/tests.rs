//! The look commands on the cameras, headless: Bevy's own tonemapper
//! tables are there, no renderer (the pixels: `tests/colour_look_gpu.rs`).

use bevy::core_pipeline::tonemapping::TonemappingPlugin;

use super::table::tests::{file, ktx2, warm};
use super::*;
use crate::console::ConsoleCorePlugin;

struct Cams {
    ride: Entity,
    workshop: Entity,
}

/// A ride camera and one as the workshop, portrait and thumbnail cameras
/// are (no [`FollowCamera`]).
fn app() -> (App, Cams) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        ConsoleCorePlugin,
        ColourPlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<bevy::shader::Shader>()
    .add_plugins(TonemappingPlugin);
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
    let camera = (
        Camera3d::default(),
        Hdr,
        Tonemapping::default(),
        ColorGrading::default(),
    );
    let ride = app.world_mut().spawn((camera.clone(), FollowCamera)).id();
    let workshop = app.world_mut().spawn(camera).id();
    app.update();
    (app, Cams { ride, workshop })
}

/// Runs a console line; its answer.
fn run(app: &mut App, line: &str) -> String {
    let before = app.world().resource::<ConsoleState>().log().len();
    app.world_mut().resource_mut::<ConsoleState>().queue(line);
    app.update();
    app.world().resource::<ConsoleState>().log()[before + 1..].join("\n")
}

fn tonemapping(app: &App, e: Entity) -> Tonemapping {
    *app.world().get::<Tonemapping>(e).unwrap()
}

fn grading(app: &App, e: Entity) -> ColorGrading {
    app.world().get::<ColorGrading>(e).unwrap().clone()
}

/// The values of a tonemapper table as the renderer would get them.
fn slot(app: &App, of: fn(&TonemappingLuts) -> &Handle<Image>) -> Vec<u8> {
    let id = of(app.world().resource::<TonemappingLuts>()).id();
    let images = app.world().resource::<Assets<Image>>();
    images.get(id).unwrap().data.clone().unwrap()
}

/// A file of this test in the temp folder, removed at the end.
struct File(std::path::PathBuf);

impl File {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let p = std::env::temp_dir().join(format!("ocw-look-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        Self(p)
    }

    fn path(&self) -> String {
        self.0.display().to_string()
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Without a command nothing touches a camera or a table.
#[test]
fn without_a_command_nothing_changes() {
    let (mut app, cams) = app();
    let slots = |app: &App| {
        (
            slot(app, |l| &l.blender_filmic),
            slot(app, |l| &l.tony_mc_mapface),
        )
    };
    let before = slots(&app);
    let tick = app.world().read_change_tick();
    for _ in 0..3 {
        app.update();
    }
    for e in [cams.ride, cams.workshop] {
        assert_eq!(tonemapping(&app, e), Tonemapping::TonyMcMapface);
        assert_eq!(grading(&app, e), ColorGrading::default());
        let t = app.world().entity(e).get_ref::<Tonemapping>().unwrap();
        assert!(
            !t.last_changed()
                .is_newer_than(tick, app.world().read_change_tick())
        );
    }
    assert!(before == slots(&app));
    assert_eq!(run(&mut app, "look.table"), "tonemapper tony, no table");
}

#[test]
fn a_tonemapper_goes_on_the_ride_camera_alone() {
    let (mut app, cams) = app();
    for (name, t) in TONEMAPPERS {
        assert!(run(&mut app, &format!("look.tonemapper {name}")).contains(name));
        assert_eq!(tonemapping(&app, cams.ride), t);
        assert_eq!(tonemapping(&app, cams.workshop), Tonemapping::TonyMcMapface);
    }
    run(&mut app, "look.tonemapper sepia");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::KhronosPbrNeutral);
}

/// The table is what the ride camera's tonemapper reads, and not what the
/// workshop's does; a new camera of the ride gets it too.
#[test]
fn a_table_is_bound_for_the_ride_camera_and_not_for_the_workshop() {
    let (mut app, cams) = app();
    let tony = slot(&app, |l| &l.tony_mc_mapface);
    let look = File::new("warm.ktx2", &file(&warm()));
    let said = run(&mut app, &format!("look.table {}", look.path()));
    assert!(
        said.contains("at 100 %") && !said.contains("not HDR"),
        "{said}"
    );
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    assert_eq!(tonemapping(&app, cams.workshop), Tonemapping::TonyMcMapface);
    // The file's own values, to the bit.
    assert!(slot(&app, |l| &l.blender_filmic) == warm().image().data.unwrap());
    assert!(slot(&app, |l| &l.tony_mc_mapface) == tony);

    let second = app
        .world_mut()
        .spawn((
            Camera3d::default(),
            Tonemapping::default(),
            ColorGrading::default(),
            FollowCamera,
        ))
        .id();
    app.update();
    assert_eq!(tonemapping(&app, second), Tonemapping::BlenderFilmic);
    // That one is not HDR (WebGL 2): the command says what it leaves out.
    assert!(run(&mut app, "look.table").contains("the sky, clouds, rain and spray stay"));

    assert_eq!(run(&mut app, "look.tonemapper agx").lines().count(), 1);
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::AgX);
    assert!(run(&mut app, "look.strength 50").contains("no table"));
}

/// Strength 0 is not a table that looks like today's: it is today's
/// camera, so today's picture to the bit.
#[test]
fn strength_zero_is_todays_camera() {
    let (mut app, cams) = app();
    let look = File::new("zero.ktx2", &file(&warm()));
    let filmic = slot(&app, |l| &l.blender_filmic);
    let said = run(&mut app, &format!("look.table {} 0", look.path()));
    assert!(said.contains("at 0 %"), "{said}");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    assert!(slot(&app, |l| &l.blender_filmic) == filmic);

    // Half way: a table between the two, and back.
    run(&mut app, "look.strength 50");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    let half = slot(&app, |l| &l.blender_filmic);
    let tony = Table::of_tony(&super::table::tests::tony()).unwrap();
    // As the file has it: in 16-bit floats.
    let graded = Table::from_ktx2(&file(&warm())).unwrap();
    assert!(half == Blend::new(&tony, &graded).at(0.5).image().data.unwrap());
    run(&mut app, "look.strength 100");
    assert!(slot(&app, |l| &l.blender_filmic) == warm().image().data.unwrap());
    run(&mut app, "look.strength 0");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    assert_eq!(grading(&app, cams.ride), ColorGrading::default());
    for wrong in ["-1", "101", "half", "nan"] {
        run(&mut app, &format!("look.strength -- {wrong}"));
        assert_eq!(
            app.world().resource::<ColourLook>().strength(),
            0.0,
            "{wrong}"
        );
    }
    run(&mut app, "look.table off");
    assert_eq!(run(&mut app, "look.table"), "tonemapper tony, no table");
}

/// A wrong file gives its reason and leaves the look that was there.
#[test]
fn a_wrong_file_leaves_the_picture_alone() {
    let (mut app, cams) = app();
    let good = File::new("good.ktx2", &file(&warm()));
    run(&mut app, &format!("look.table {} 70", good.path()));
    let was = slot(&app, |l| &l.blender_filmic);
    let small = File::new("small.ktx2", &ktx2([16, 16, 16], &[0; 16 * 16 * 16 * 8]));
    let text = File::new("text.ktx2", b"a look, but as text");
    for (path, why) in [
        (small.path(), "16 × 16 × 16"),
        (text.path(), "not a KTX2 file"),
        ("/nowhere/look.ktx2".into(), "/nowhere/look.ktx2"),
    ] {
        let said = run(&mut app, &format!("look.table {path}"));
        assert!(said.contains(why), "{said}");
        assert!(said.contains("The picture stays as it was"), "{said}");
        assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
        assert!(slot(&app, |l| &l.blender_filmic) == was);
        assert!((app.world().resource::<ColourLook>().strength() - 0.7).abs() < 1e-6);
    }
}

/// The browser fetches: the answer of the last file asked for counts.
#[test]
fn a_fetched_table_arrives_later() {
    let (mut app, cams) = app();
    app.insert_resource(FetchTable(|_, _| {}));
    assert_eq!(
        run(&mut app, "look.table looks/a.ktx2"),
        "loading looks/a.ktx2"
    );
    run(&mut app, "look.table looks/b.ktx2 40");
    let inbox = app.world().resource::<TableInbox>().clone();
    inbox.put("looks/a.ktx2".into(), Ok(file(&warm())));
    app.update();
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    inbox.put("looks/b.ktx2".into(), Ok(file(&warm())));
    app.update();
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    assert!((app.world().resource::<ColourLook>().strength() - 0.4).abs() < 1e-6);
    run(&mut app, "look.table looks/c.ktx2");
    inbox.put("looks/c.ktx2".into(), Err("HTTP 404".into()));
    app.update();
    let log = app.world().resource::<ConsoleState>().log().join("\n");
    assert!(log.contains("looks/c.ktx2: HTTP 404"), "{log}");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
}

#[test]
fn a_grade_goes_on_the_ride_camera_alone() {
    let (mut app, cams) = app();
    let said = run(
        &mut app,
        "look.grade exposure=-0.5 shadows.lift=0.02 post_saturation=1.2 midtones_end=0.9",
    );
    assert!(
        said.contains("exposure=-0.5") && said.contains("shadows.lift=0.02"),
        "{said}"
    );
    let g = grading(&app, cams.ride);
    assert_eq!((g.global.exposure, g.shadows.lift), (-0.5, 0.02));
    assert_eq!(g.global.midtones_range, 0.2..0.9);
    assert_eq!(grading(&app, cams.workshop), ColorGrading::default());
    // One wrong word: none of them.
    for wrong in [
        "look.grade exposure=1 glow=2",
        "look.grade exposure=1 shadows.shine=2",
        "look.grade exposure=much",
        "look.grade exposure",
        "look.grade exposure=1 midtones_start=1.5",
    ] {
        assert!(run(&mut app, wrong).contains("error"), "{wrong}");
        assert_eq!(grading(&app, cams.ride), g, "{wrong}");
    }
    run(&mut app, "look.grade off");
    assert_eq!(grading(&app, cams.ride), ColorGrading::default());
}

/// Developer commands: not on a remote server that does not allow them.
#[test]
fn the_commands_are_for_developers() {
    let (mut app, cams) = app();
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::User;
    for line in [
        "look.tonemapper agx",
        "look.table x",
        "look.strength 5",
        "look.grade hue=1",
    ] {
        run(&mut app, line);
    }
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    assert_eq!(grading(&app, cams.ride), ColorGrading::default());
}
