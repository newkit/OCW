use half::f16;

use super::*;
use crate::media::MediaTime;

fn about(hud: bool) -> About {
    About {
        meta: meta(),
        gpu: Some("Test GPU (Vulkan)".into()),
        hud,
    }
}

fn meta() -> ShotMeta {
    ShotMeta {
        time: MediaTime {
            unix_s: 1_797_937_200,
            offset_s: 3600,
        },
        software: "Open Cycling World 0.2.16-ab12cd3-dirty (debug)".into(),
    }
}

fn facts(w: u32, h: u32) -> ViewFacts {
    ViewFacts {
        size: UVec2::new(w, h),
        ev100: 9.7,
        exposure: Exposure { ev100: 9.7 }.exposure(),
        tonemapping: Tonemapping::TonyMcMapface,
        dither: true,
        grading: ColorGrading::default(),
        msaa: 4,
    }
}

fn pixels(values: &[[f32; 4]]) -> Vec<u8> {
    values
        .iter()
        .flatten()
        .flat_map(|v| f16::from_f32(*v).to_le_bytes())
        .collect()
}

/// Known radiance – dark, sunlit, far above 1 – comes back from the file as
/// the same half floats.
#[test]
fn a_capture_round_trips_within_f16_precision() {
    let values = [
        [0.18, 0.18, 0.18, 1.0],
        [0.000_123, 0.6, 7.25, 0.5],
        [1234.5, 60000.0, 0.0, 1.0],
        [1.0, 0.333_333, 2.6, 1.0],
        [0.01, 0.02, 0.03, 1.0],
        [5.9e-8, -0.25, 65504.0, 0.0],
    ];
    let data = pixels(&values);
    let bytes = encode(&header(&facts(3, 2), &about(false), "a.png"), &data).unwrap();
    let (h, back) = decode(&bytes).unwrap();
    assert_eq!((&h["width"], &h["height"]), (&json!(3), &json!(2)));
    assert_eq!(back, data);
    for (v, b) in values.iter().flatten().zip(back.chunks(2)) {
        let got = f16::from_le_bytes([b[0], b[1]]).to_f32();
        assert!((got - v).abs() <= v.abs() / 2048.0 + 6e-8, "{v} → {got}");
    }
    // The pixels are aligned, for readers that map the file.
    assert_eq!((bytes.len() - data.len()) % ALIGN, 0);
}

/// Regression (realism plan, 2026-12-24): the captures of two scenes had
/// NaN pixels and nothing said so.
#[test]
fn pixels_that_are_no_light_are_counted_with_their_place() {
    let ok = [0.2, 65504.0, -0.5, 1.0];
    let mut px = [ok; 12];
    // Alpha is no light.
    px[0][3] = f32::NAN;
    assert_eq!(not_finite(&pixels(&px), 4), None);
    px[5][1] = f32::NAN;
    px[7] = [f32::INFINITY, -f32::NAN, 0.0, 1.0];
    px[10][2] = f32::NEG_INFINITY;
    let bad = not_finite(&pixels(&px), 4).unwrap();
    assert_eq!((bad.nan, bad.infinite), (2, 1));
    assert_eq!((bad.min, bad.max), (UVec2::new(1, 1), UVec2::new(3, 2)));
    assert_eq!(
        bad.to_string(),
        // (`drive.sh` looks for these words, scripts/test_hdr_shot.py.)
        "3 pixels are not finite (2 NaN, 1 infinite), from 1,1 to 3,2: 1,1 3,1 2,2"
    );
    let many = not_finite(&pixels(&[[f32::NAN; 4]; 12]), 4).unwrap();
    assert_eq!((many.nan, many.first.len()), (12, PLACES));
    assert!(many.to_string().ends_with(" 3,1 …"), "{many}");
}

#[test]
fn a_damaged_file_is_refused() {
    let bytes = encode(
        &header(&facts(1, 1), &about(false), "a.png"),
        &pixels(&[[1.0; 4]]),
    )
    .unwrap();
    assert!(decode(&bytes[..bytes.len() - 1]).is_err());
    assert!(decode(&bytes[..9]).is_err());
    assert!(decode(b"\x89PNG\r\n\x1a\n").is_err());
    // Pixels that do not match the size are never written.
    assert!(encode(&header(&facts(2, 1), &about(false), "a"), &[0; 8]).is_err());
}

/// Everything the offline emulator needs (C2a), with the numbers as set.
#[test]
fn the_header_names_exposure_tonemapper_grade_and_commit() {
    let mut f = facts(2, 2);
    f.grading.global.hue = 0.1;
    f.grading.global.midtones_range = 0.25..0.8;
    f.grading.shadows.lift = -0.02;
    f.grading.highlights.saturation = 1.15;
    let h = header(&f, &about(true), "a.png");
    assert_eq!(h["exposure"]["ev100"], json!(9.7));
    let m = h["exposure"]["multiplier"].as_f64().unwrap();
    assert!((m - 1.0 / (1.2 * 9.7f64.exp2())).abs() < 1e-8, "{m}");
    assert_eq!(h["exposure"]["applied"], json!(true));
    assert_eq!(h["tonemapping"], json!("TonyMcMapface"));
    assert_eq!(h["deband_dither"], json!(true));
    let g = &h["color_grading"];
    assert_eq!(g["global"]["hue"], json!(0.1));
    assert_eq!(g["global"]["post_saturation"], json!(1.0));
    assert_eq!(g["global"]["midtones_range"], json!([0.25, 0.8]));
    assert_eq!(g["shadows"]["lift"], json!(-0.02));
    assert_eq!(g["midtones"]["gamma"], json!(1.0));
    assert_eq!(g["highlights"]["saturation"], json!(1.15));
    assert_eq!(h["commit"], json!("ab12cd3-dirty"));
    assert_eq!(h["gpu"], json!("Test GPU (Vulkan)"));
    assert_eq!(h["colour_space"]["transfer"], json!("linear"));
    assert_eq!(h["picture"], json!({"file": "a.png", "hud": true}));
    assert_eq!(commit_of("Open Cycling World"), None);
    assert_eq!(commit_of("Open Cycling World 0.2.16"), None);
}

#[test]
fn row_padding_is_removed() {
    let padded = [1, 2, 3, 0, 0, 4, 5, 6, 0, 0];
    assert_eq!(unpad(&padded, 3, 5), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn the_picture_goes_next_to_the_capture() {
    let two = |a: &str, b: &str| Ok((PathBuf::from(a), PathBuf::from(b)));
    assert_eq!(shot_paths("d/x"), two("d/x.ocwhdr", "d/x.png"));
    assert_eq!(shot_paths("d/x.ocwhdr"), two("d/x.ocwhdr", "d/x.png"));
    assert_eq!(shot_paths("x-9.7"), two("x-9.7.ocwhdr", "x-9.7.png"));
    assert!(shot_paths("x.exr").is_err());
    assert!(shot_paths("..").is_err());
}

/// An app with the console and the capture, without a renderer.
fn app(hdr: bool) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins((crate::console::ConsoleCorePlugin, HdrShotPlugin));
    let cam = app
        .world_mut()
        .spawn((Camera::default(), RenderTarget::default(), FollowCamera))
        .id();
    if hdr {
        app.world_mut().entity_mut(cam).insert(Hdr);
    }
    app
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ocw-hdr-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(app: &mut App, line: &str) -> String {
    app.world_mut()
        .resource_mut::<crate::console::ConsoleState>()
        .queue(line);
    app.update();
    let log = app.world().resource::<crate::console::ConsoleState>().log();
    log.last().cloned().unwrap_or_default()
}

fn shots(app: &mut App) -> Vec<Entity> {
    app.world_mut()
        .query_filtered::<Entity, With<HdrRequest>>()
        .iter(app.world())
        .collect()
}

/// A view that tonemaps in its shaders (WebGL 2, simple sky) has nothing to
/// capture: the command says so and asks for nothing.
#[test]
fn a_view_that_is_not_hdr_is_refused() {
    let d = dir("ldr");
    let mut app = app(false);
    let said = run(&mut app, &format!("shot.hdr {}", d.join("x").display()));
    assert!(said.contains("not HDR"), "{said}");
    assert!(shots(&mut app).is_empty());
    app.update();
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
}

/// The console command asks for both halves on one entity (what makes them
/// the same frame), and both files appear when both arrived – not before.
#[test]
fn both_files_are_written_once_both_halves_are_there() {
    let d = dir("pair");
    let mut app = app(true);
    let said = run(&mut app, &format!("shot.hdr {}", d.join("x").display()));
    assert!(
        said.contains("x.ocwhdr") && said.contains("x.png"),
        "{said}"
    );
    let [e] = shots(&mut app)[..] else {
        panic!("one request")
    };
    assert!(app.world().get::<Screenshot>(e).is_some());

    let (tx, rx) = channel();
    app.insert_resource(FromRender(Mutex::new(rx)));
    let data = pixels(&[[0.5, 2.0, 0.1, 1.0]; 2]);
    let frame = HdrFrame {
        facts: facts(2, 1),
        data: data.clone(),
    };
    tx.send((e, Ok(frame))).unwrap();
    app.update();
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "half a pair");

    app.world_mut().trigger(ScreenshotCaptured {
        entity: e,
        image: picture(2, 1),
    });
    app.update();
    let bytes = std::fs::read(d.join("x.ocwhdr")).unwrap();
    let (h, back) = decode(&bytes).unwrap();
    assert_eq!(back, data);
    assert_eq!(h["picture"]["file"], json!("x.png"));
    assert!(d.join("x.png").exists());
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "no leftovers");
    assert!(app.world().resource::<HdrShots>().pending.is_empty());
}

fn picture(w: u32, h: u32) -> Image {
    Image::new_fill(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        bevy::render::render_resource::TextureDimension::D2,
        &[10, 20, 30, 255],
        TextureFormat::Rgba8UnormSrgb,
        bevy::asset::RenderAssetUsages::MAIN_WORLD,
    )
}

#[derive(Resource, Default)]
struct Ended(Vec<Result<(), String>>);

/// Never half a pair, never a wrong file: a dropped screenshot, a view that
/// turned out not HDR and two sizes each end with a reason and no file.
#[test]
fn a_capture_that_fails_writes_nothing() {
    let d = dir("fail");
    let mut app = app(true);
    app.init_resource::<Ended>()
        .add_observer(|done: On<HdrShotDone>, mut ended: ResMut<Ended>| {
            ended.0.push(done.result.clone())
        });
    let (tx, rx) = channel();
    app.insert_resource(FromRender(Mutex::new(rx)));
    let (hdr, png) = shot_paths(&d.join("x").to_string_lossy()).unwrap();
    let frame = HdrFrame {
        facts: facts(2, 1),
        data: pixels(&[[1.0; 4]; 2]),
    };

    // Bevy drops the second screenshot of a window and frame.
    let e = request(app.world_mut(), &hdr, &png).unwrap();
    app.world_mut().despawn(e);
    tx.send((e, Ok(frame.clone()))).unwrap();
    app.update();
    // The render side refused.
    let e = request(app.world_mut(), &hdr, &png).unwrap();
    tx.send((e, Err("the view is not HDR".into()))).unwrap();
    app.update();
    // The window was resized between the two.
    let e = request(app.world_mut(), &hdr, &png).unwrap();
    tx.send((e, Ok(frame))).unwrap();
    app.world_mut().trigger(ScreenshotCaptured {
        entity: e,
        image: picture(4, 4),
    });
    app.update();

    let ended = &app.world().resource::<Ended>().0;
    let why: Vec<&str> = ended
        .iter()
        .map(|r| r.as_ref().unwrap_err().as_str())
        .collect();
    assert_eq!(why.len(), 3, "{why:?}");
    assert!(why[0].contains("another screenshot"), "{why:?}");
    assert!(why[1].contains("not HDR"), "{why:?}");
    assert!(why[2].contains("the screenshot is"), "{why:?}");
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
}
