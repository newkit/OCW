//! The OCW folder's moves (spec 3.2.4a *Tests*): the first start's move
//! of every old place with the S folders renamed, the setting's move, a
//! failure part way, the sidecars following the files. The menu's side is
//! in `crate::menu`'s tests.

use super::*;

fn scratch(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("ocw-home-app-{name}-"))
        .tempdir()
        .unwrap()
}

fn put(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A sidecar's string `key` (read as TOML: Windows paths are literal
/// strings there).
fn field(toml_text: &str, key: &str) -> String {
    let t: toml::Table = toml_text.parse().unwrap();
    t[key].as_str().unwrap().to_string()
}

/// A home folder with data in every old place (made-up rides and names).
pub(crate) fn old_home(h: &Path) {
    put(
        &h.join(".config/ocw/ocw.toml"),
        "[settings.audio]\nmaster = 40\n\n[[riders.rider]]\nname = \"Ada Rider\"\n",
    );
    put(&h.join(".config/ocw/secrets.toml"), "# made-up\n");
    put(&h.join(".config/ocw/studio/planner.json"), "{}");
    put(
        &h.join(".local/share/ocw/routes/bea-loop.ocwroute"),
        "route",
    );
    put(&h.join(".local/share/ocw/workouts/sweet-spot.zwo"), "<w/>");
    put(&h.join(".local/share/ocw/workshop.toml"), "[garage]\n");
    put(&h.join(".local/share/ocw/worlds/tenerife.ocwpkg"), "pkg");
    let s = h.join("Activities/OCW/2026-11-18 Puerto de la Cruz");
    put(
        &s.join("OCW 2026-11-18 10-05 Puerto de la Cruz.fit"),
        "FIT1",
    );
    put(
        &s.join("OCW 2026-11-18 10-05 Puerto de la Cruz photo 1.jpg"),
        "JPG1",
    );
    put(
        &s.join("OCW 2026-11-18 10-05 Puerto de la Cruz photo 2.jpg"),
        "JPG2",
    );
    let s2 = h.join("Activities/OCW/2026-11-18 Puerto de la Cruz 2");
    put(
        &s2.join("OCW 2026-11-18 14-40 Puerto de la Cruz.fit"),
        "FIT2",
    );
    put(
        &h.join("Activities/OCW/2026-11-19/OCW-2026-11-19_08-00-00.jpg"),
        "SHOT",
    );
    put(&h.join("Activities/OCW/notes.txt"), "mine");
    // The ride record's sidecar names the S folder's FIT and a photo.
    let fit = s.join("OCW 2026-11-18 10-05 Puerto de la Cruz.fit");
    let photo = s.join("OCW 2026-11-18 10-05 Puerto de la Cruz photo 1.jpg");
    put(
        &h.join(".local/share/ocw/rides/strava/2026-11-18_09-05-00.toml"),
        &format!(
            "folder = {}\n",
            toml::Value::String(fit.to_string_lossy().into_owned())
        ),
    );
    put(
        &h.join(".local/share/ocw/rides/ride-1/photos/photo-1.toml"),
        &format!(
            "path = {}\n",
            toml::Value::String(photo.to_string_lossy().into_owned())
        ),
    );
}

/// The first start's move of every old place: config, the data folder's
/// user files, the activities with the S folders under the new names and
/// the photos in `media/`; the sidecars follow; the world cache stays;
/// afterwards the app uses `~/OCW`.
#[test]
fn the_first_start_moves_every_old_place() {
    let t = scratch("migrate");
    let h = t.path();
    old_home(h);
    let home = Home::under(h);
    assert_eq!(home.dirs.source, Source::Legacy);
    assert!(home.dirs.move_pending(&home.sys));
    let plan = migration_plan(&home.sys, &home.dirs, &home.dirs.root);
    let said = run(&plan, &home.sys).unwrap();
    assert!(said.starts_with("Moved 14 files"), "{said}");
    let ocw = h.join("OCW");
    let a = ocw.join("Activities");
    let n1 = "2026-11-18_10-05_Puerto-de-la-Cruz";
    let n2 = "2026-11-18_14-40_Puerto-de-la-Cruz";
    assert_eq!(
        std::fs::read_to_string(a.join(n1).join(format!("{n1}.fit"))).unwrap(),
        "FIT1"
    );
    assert_eq!(
        std::fs::read_to_string(a.join(n1).join(format!("media/{n1}_photo-2.jpg"))).unwrap(),
        "JPG2"
    );
    assert!(a.join(n2).join(format!("{n2}.fit")).is_file());
    assert!(
        a.join("2026-11-19_00-00_photos/media/OCW-2026-11-19_08-00-00.jpg")
            .is_file()
    );
    assert!(a.join("notes.txt").is_file(), "other files keep their name");
    assert!(ocw.join("config/ocw.toml").is_file());
    assert!(ocw.join("config/secrets.toml").is_file());
    assert!(ocw.join("Studio/planner.json").is_file());
    assert!(ocw.join("Routes/bea-loop.ocwroute").is_file());
    assert!(ocw.join("Workouts/sweet-spot.zwo").is_file());
    assert!(ocw.join("Profiles/workshop.toml").is_file());
    // The old places are gone; the world cache stays.
    assert!(!h.join("Activities").exists());
    assert!(!h.join(".config/ocw/ocw.toml").exists());
    assert!(!h.join(".local/share/ocw/rides").exists());
    assert!(h.join(".local/share/ocw/worlds/tenerife.ocwpkg").is_file());
    // The sidecars name the new places.
    let side = std::fs::read_to_string(ocw.join("Profiles/rides/strava/2026-11-18_09-05-00.toml"))
        .unwrap();
    let fit = a.join(n1).join(format!("{n1}.fit"));
    assert_eq!(Path::new(&field(&side, "folder")), fit, "{side}");
    let side =
        std::fs::read_to_string(ocw.join("Profiles/rides/ride-1/photos/photo-1.toml")).unwrap();
    assert_eq!(
        Path::new(&field(&side, "path")),
        a.join(n1).join(format!("media/{n1}_photo-1.jpg")),
        "{side}"
    );
    // From now on: ~/OCW (no pointer: the default).
    let again = Home::under(h);
    assert_eq!(again.dirs.source, Source::Default);
    assert!(!again.dirs.move_pending(&again.sys));
    assert!(!h.join(".config/ocw/location").exists());
}

/// Each old place alone is found and moved.
#[test]
fn each_old_place_alone() {
    for (i, (old, new)) in [
        (".config/ocw/ocw.toml", "OCW/config/ocw.toml"),
        (
            ".local/share/ocw/ghosts/loop.ghost",
            "OCW/Profiles/ghosts/loop.ghost",
        ),
        (
            "Activities/OCW/2026-12-01 Kandel/OCW 2026-12-01 09-30 Kandel.fit",
            "OCW/Activities/2026-12-01_09-30_Kandel/2026-12-01_09-30_Kandel.fit",
        ),
    ]
    .iter()
    .enumerate()
    {
        let t = scratch(&format!("alone{i}"));
        put(&t.path().join(old), "x");
        let home = Home::under(t.path());
        assert_eq!(home.dirs.source, Source::Legacy, "{old}");
        let plan = migration_plan(&home.sys, &home.dirs, &home.dirs.root);
        run(&plan, &home.sys).unwrap();
        assert!(t.path().join(new).is_file(), "{old} -> {new}");
        assert!(!t.path().join(old).exists());
        assert_eq!(Home::under(t.path()).dirs.source, Source::Default);
    }
}

/// The setting's move: every folder to the new place, the pointer
/// written, the sidecars following; back to the default removes the
/// pointer.
#[test]
fn the_folder_setting_moves_the_data() {
    let t = scratch("relocate");
    let h = t.path();
    let home = Home::under(h);
    let d = &home.dirs;
    let ride = d.activities.join("2026-12-09_10-05_Loop");
    put(&ride.join("2026-12-09_10-05_Loop.fit"), "FIT");
    put(&ride.join("media/2026-12-09_10-05_Loop_photo-1.jpg"), "JPG");
    put(&d.config.join("ocw.toml"), "[start]\nchoice = \"local\"\n");
    put(
        &d.rides().join("strava/a.toml"),
        &format!(
            "folder = {}\n",
            toml::Value::String(
                ride.join("2026-12-09_10-05_Loop.fit")
                    .to_string_lossy()
                    .into_owned()
            )
        ),
    );
    let to = h.join("Data drive/My OCW");
    let plan = plan_to(&home.sys, d, &to);
    run(&plan, &home.sys).unwrap();
    assert!(to.join("Activities/2026-12-09_10-05_Loop/media").is_dir());
    assert!(to.join("config/ocw.toml").is_file());
    assert!(!h.join("OCW").exists(), "the old folder is gone");
    let moved = Home::under(h);
    assert_eq!(
        (moved.dirs.source, moved.dirs.root.clone()),
        (Source::Pointer, to.clone())
    );
    let side = std::fs::read_to_string(to.join("Profiles/rides/strava/a.toml")).unwrap();
    assert!(
        Path::new(&field(&side, "folder")).starts_with(to.join("Activities/2026-12-09_10-05_Loop")),
        "{side}"
    );
    // Back to the default.
    let back = plan_to(&moved.sys, &moved.dirs, &h.join("OCW"));
    run(&back, &moved.sys).unwrap();
    assert!(!h.join(".config/ocw/location").exists());
    assert_eq!(Home::under(h).dirs.source, Source::Default);
    assert!(h.join("OCW/config/ocw.toml").is_file());
}

/// A move that fails part way keeps both and says what is where; the app
/// stays in its folder (no pointer).
#[test]
fn a_failed_move_keeps_both_and_says_so() {
    let t = scratch("fail");
    let h = t.path();
    let home = Home::under(h);
    put(&home.dirs.config.join("ocw.toml"), "a");
    put(&home.dirs.routes.join("r.gpx"), "b");
    let to = h.join("Elsewhere");
    put(&to.join("config/ocw.toml"), "someone else's");
    let plan = plan_to(&home.sys, &home.dirs, &to);
    let e = run(&plan, &home.sys).unwrap_err();
    assert!(e.starts_with("Moving stopped:"), "{e}");
    assert!(e.contains("still in its old place"), "{e}");
    assert!(e.contains(&*to.to_string_lossy()), "{e}");
    assert_eq!(
        std::fs::read_to_string(home.dirs.config.join("ocw.toml")).unwrap(),
        "a"
    );
    assert!(home.dirs.routes.join("r.gpx").is_file());
    assert!(!h.join(".config/ocw/location").exists());
    assert_eq!(Home::under(h).dirs.root, h.join("OCW"));
}

/// Kiosks, scripts, captures and test folders never get the first-start
/// question by itself.
#[test]
fn the_question_is_not_asked_in_scripted_runs() {
    use clap::Parser;
    let a = |v: &[&str]| {
        crate::Args::parse_from(std::iter::once("ocw-desktop").chain(v.iter().copied()))
    };
    let none = |_: &str| false;
    assert!(may_ask(Some(&a(&[])), &none));
    assert!(may_ask(Some(&a(&["--world", "w.ocwpkg"])), &none));
    for v in [
        &["--screenshot", "s.jpg"][..],
        &["--capture", "frames"],
        &["--cmd", "hud on"],
        &["--no-hearts"],
        &["--settings-file", "x.toml"],
    ] {
        assert!(!may_ask(Some(&a(v)), &none), "{v:?}");
    }
    assert!(!may_ask(Some(&a(&[])), &|k| k == "OCW_HOME"));
    assert!(!may_ask(Some(&a(&[])), &|k| k == "OCW_DATA_DIR"));
    assert!(!may_ask(None, &none));
}
