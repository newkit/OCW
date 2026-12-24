//! Test runs are local and self-contained: every run has its own empty
//! config, data and activities folder (spec 11.4; the frame-rate tests had
//! saved their ride photos into a build account's real `~/Activities/OCW`,
//! 2026-12-22, because nothing named the activities folder).
//!
//! `drive.sh` gives each run the folders its caller does not name
//! (`scripts/lib-test-folders.sh`). A script that starts the desktop app or
//! OCW Studio without `drive.sh` must do the same: this test reads
//! `scripts/`, the Makefile and `.claude/skills/` and fails for one that
//! does not.

mod scripts_common;

use scripts_common::{NOT_TEST_RUNS, code_lines, files, read, starts_app};

const FOLDERS: [&str; 3] = ["OCW_CONFIG_DIR", "OCW_DATA_DIR", "OCW_ACTIVITIES_DIR"];

/// Whether a script's code gives the app folders of its own: all three by
/// name, `OCW_HOME`, or the shared `own_test_folders`.
fn own_folders(text: &str) -> bool {
    let code: Vec<&str> = code_lines(text).collect();
    let has = |w: &str| code.iter().any(|l| l.contains(w));
    has("own_test_folders") || has("OCW_HOME=") || FOLDERS.iter().all(|f| has(f))
}

/// The first line that starts the app itself (`OCW_APP=…` names the binary
/// `drive.sh` runs, which gives it its folders).
fn own_start(text: &str) -> Option<&str> {
    let by_drive = text.contains("drive.sh");
    code_lines(text).find(|l| starts_app(l) && !(by_drive && l.contains("OCW_APP=")))
}

#[test]
fn scripts_start_the_apps_in_folders_of_their_own() {
    let mut bad = Vec::new();
    for (rel, text) in files() {
        if NOT_TEST_RUNS.iter().any(|(f, _)| *f == rel) {
            continue;
        }
        if let Some(line) = own_start(&text)
            && !own_folders(&text)
            && !BY_DRIVE.contains(&rel.as_str())
        {
            bad.push(format!("{rel}: {}", line.trim()));
        }
    }
    assert!(
        bad.is_empty(),
        "these scripts start the app without its own config, data and activities \
         folders (`own_test_folders` of scripts/lib-test-folders.sh, spec 11.4):\n{}",
        bad.join("\n")
    );
}

/// Scripts that keep the binary's path in a variable of their own and only
/// hand it to `drive.sh`, `measure-fps.sh` or `win-gui-run.ps1`, which give
/// it its folders.
const BY_DRIVE: &[&str] = &[
    "scripts/stream-memory.sh",
    "scripts/feature-fps-cost.sh",
    "scripts/vr-soak.ps1",
];

/// A script without the folders is found (the frame-rate tests' `run_app`
/// as it was), and one that takes them from the helper is not.
#[test]
fn a_script_without_its_activities_folder_is_found() {
    let was = "app = \"target/release/ocw-desktop\"\n\
               env = {\"OCW_CONFIG_DIR\": cfg, \"OCW_DATA_DIR\": data}\n";
    assert!(own_start(was).is_some() && !own_folders(was));
    let comment = format!("{was}# OCW_ACTIVITIES_DIR would be needed\n");
    assert!(!own_folders(&comment), "a comment sets nothing");
    let named = format!("{was}env[\"OCW_ACTIVITIES_DIR\"] = work\n");
    assert!(own_folders(&named));
    let helper = "target/debug/ocw-desktop --virtual\nown_test_folders \"$work\"\n";
    assert!(own_folders(helper));
}

#[test]
fn the_launchers_give_every_run_its_folders() {
    // drive.sh: every shot and video, X11 and Wayland, before the app starts.
    let drive = read(".claude/skills/run-ocw/drive.sh");
    assert!(drive.contains("own_test_folders \"$scratch\""));
    assert_eq!(drive.matches("\n    run_folders\n").count(), 4);
    // The frame-rate tests, the scenes, the runs on a Windows desktop.
    for f in [
        "scripts/test-perf.py",
        "scripts/render_scenes.py",
        "scripts/win-gui-run.ps1",
        "scripts/test-relaunch.ps1",
    ] {
        let text = read(f);
        for var in FOLDERS {
            assert!(
                code_lines(&text).any(|l| l.contains(var)),
                "{f} without {var}"
            );
        }
    }
    // One script opts out: its runs are about where the app finds its
    // folders, in a scratch HOME.
    let out: Vec<String> = files()
        .into_iter()
        .filter(|(rel, text)| {
            rel != "scripts/lib-test-folders.sh"
                && code_lines(text).any(|l| l.contains("OCW_TEST_FOLDERS=home"))
        })
        .map(|(rel, _)| rel)
        .collect();
    assert_eq!(out, ["scripts/ocw-home-shots.sh"]);
}

/// The helper itself: what is not named goes under the run's folder, what
/// the caller named stays, `OCW_HOME` is enough, and the opt-out needs a
/// scratch HOME.
#[cfg(unix)]
#[test]
fn the_helper_names_what_the_caller_does_not() {
    let dir = std::env::temp_dir().join(format!("ocw-own-folders-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |env: &[(&str, &str)]| {
        let mut c = std::process::Command::new("bash");
        c.current_dir(scripts_common::repo())
            .args([
                "-c",
                ". scripts/lib-test-folders.sh; own_test_folders \"$1\" || exit 2; \
                 echo \"${OCW_CONFIG_DIR:-}|${OCW_DATA_DIR:-}|${OCW_ACTIVITIES_DIR:-}\"",
                "bash",
            ])
            .arg(&dir);
        for v in FOLDERS.iter().chain(&["OCW_HOME", "OCW_TEST_FOLDERS"]) {
            c.env_remove(v);
        }
        c.envs(env.iter().copied());
        let out = c.output().expect("bash");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
    };
    let d = dir.display();
    assert_eq!(
        run(&[]),
        (true, format!("{d}/config|{d}/data|{d}/Activities/OCW"))
    );
    for f in ["config", "data", "Activities/OCW"] {
        assert_eq!(std::fs::read_dir(dir.join(f)).unwrap().count(), 0, "{f}");
    }
    let mine = dir.join("mine");
    let (ok, line) = run(&[("OCW_CONFIG_DIR", mine.to_str().unwrap())]);
    assert!(ok);
    assert_eq!(line, format!("{d}/mine|{d}/data|{d}/Activities/OCW"));
    assert_eq!(run(&[("OCW_HOME", "/nowhere")]), (true, "||".into()));
    let home = dir.to_str().unwrap();
    assert_eq!(
        run(&[("OCW_TEST_FOLDERS", "home"), ("HOME", home)]),
        (true, "||".into())
    );
    let _ = std::fs::remove_dir_all(&dir);
}
