//! Test runs are local and self-contained: no sound on a real speaker, no
//! real microphone (spec 11.4; user, 2026-12-05: a test's sound reached an
//! AirPlay speaker on the LAN through a build account's PipeWire).
//!
//! Every script that starts the desktop app, OCW Studio or a browser must
//! switch the sound off: `OCW_AUDIO=off` / `--no-audio` for the apps
//! (`ocw_core::audio_env`), `--mute-audio` (`MUTE_FLAGS`) for Chromium,
//! `mute_browser` for Playwright. This test reads `scripts/`, the Makefile
//! and `.claude/skills/` and fails for a launch without it.

use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The files to check: scripts/ (recursively), the Makefile, the skills.
fn files() -> Vec<(String, String)> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if name != "__pycache__" {
                    walk(&p, base, out);
                }
                continue;
            }
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            if [
                "md", "json", "toml", "args", "env", "txt", "png", "jpg", "svg",
            ]
            .contains(&ext)
            {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&p) {
                let rel = p.strip_prefix(base).unwrap_or(&p);
                out.push((rel.to_string_lossy().replace('\\', "/"), text));
            }
        }
    }
    let base = repo();
    let mut out = Vec::new();
    walk(&base.join("scripts"), &base, &mut out);
    walk(&base.join(".claude/skills"), &base, &mut out);
    out.push(("Makefile".into(), read("Makefile")));
    assert!(out.len() > 50, "found only {} files", out.len());
    out
}

/// The lines that are code, not comments.
fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| {
        let t = l.trim_start();
        !(t.starts_with('#') || t.starts_with("//") || t.starts_with("<#") || t.is_empty())
    })
}

/// A line that starts the desktop app or OCW Studio from a build.
fn starts_app(line: &str) -> bool {
    let l = line.replace('\\', "/");
    let built = ["debug", "release"].iter().any(|p| {
        ["ocw-desktop", "ocw-studio"]
            .iter()
            .any(|b| l.contains(&format!("target/{p}/{b}")))
    });
    // `cargo run … -p ocw-desktop` within one command (not a `cargo build
    // -p ocw-desktop; cargo run -p ocw-assets` line).
    let run = l.split([';', '|', '&']).any(|cmd| {
        cmd.contains("cargo run")
            && (cmd.contains("-p ocw-desktop") || cmd.contains("-p ocw-studio"))
    });
    built || run
}

/// Files that name a build of the app without running it as a test, and
/// why they are allowed to.
const NOT_TEST_RUNS: &[(&str, &str)] = &[
    (
        "scripts/build-appimage.sh",
        "packages the release: its launcher is the rider's app",
    ),
    (
        "scripts/deploy-test.sh",
        "installs a build for the real kiosk (the kiosk keeps its sound)",
    ),
    (
        "scripts/vr-wivrn.sh",
        "`run` is the rider's own VR ride through WiVRn (its sound goes to the headset); its test, `check`, starts no app",
    ),
    (
        "Makefile",
        "`make run` is the rider's own start of the app; every test target goes through the scripts",
    ),
];

#[test]
fn scripts_start_the_apps_without_sound() {
    let mut bad = Vec::new();
    for (rel, text) in files() {
        if NOT_TEST_RUNS.iter().any(|(f, _)| *f == rel) {
            continue;
        }
        let silent = text.contains("OCW_AUDIO") || text.contains("--no-audio");
        // OCW_APP=… names the binary drive.sh runs: drive.sh mutes it.
        let launches: Vec<&str> = code_lines(&text)
            .filter(|l| starts_app(l))
            .filter(|l| !(l.contains("OCW_APP=") && text.contains("drive.sh")))
            .collect();
        if !launches.is_empty() && !silent {
            bad.push(format!("{rel}: {}", launches[0].trim()));
        }
    }
    assert!(
        bad.is_empty(),
        "these scripts start the app without OCW_AUDIO=off / --no-audio (spec 11.4):\n{}",
        bad.join("\n")
    );
}

/// A line that starts Chromium (directly or with Playwright).
fn starts_chromium(line: &str) -> bool {
    line.contains("chromium.launch(")
        || line.contains("Popen([a.chromium")
        || line.contains("Popen([chromium")
        || line.contains("[exe, \"--headless")
        || line.trim_start().starts_with("chromium --headless")
        || line.trim_start().starts_with("google-chrome --headless")
}

#[test]
fn browsers_in_test_scripts_are_muted() {
    let mut bad = Vec::new();
    for (rel, text) in files() {
        for line in code_lines(&text) {
            let pw = line.contains("chromium.launch(")
                || line.contains("webkit.launch(")
                || line.contains("firefox.launch(");
            if pw && !line.contains("mute_browser(") {
                bad.push(format!(
                    "{rel}: Playwright without mute_browser: {}",
                    line.trim()
                ));
            }
            if starts_chromium(line)
                && !(text.contains("--mute-audio") || text.contains("MUTE_FLAGS"))
            {
                bad.push(format!(
                    "{rel}: Chromium without --mute-audio: {}",
                    line.trim()
                ));
            }
        }
    }
    assert!(bad.is_empty(), "spec 11.4:\n{}", bad.join("\n"));
}

#[test]
fn the_launchers_switch_the_sound_off() {
    // remote.sh: every run, Linux / macOS and Windows.
    let remote = read("scripts/remote.sh");
    assert!(remote.contains("export OCW_AUDIO=off PULSE_SERVER="));
    assert!(remote.contains("\\$env:OCW_AUDIO='off'"));
    assert!(
        remote.contains("${shim_sh}${audio_sh}export"),
        "the Linux / macOS run"
    );
    assert!(
        remote.contains("${sccache_ps}${audio_ps}"),
        "the Windows run"
    );
    // drive.sh, the desktop session's runs on Windows, the browser helpers.
    assert!(read(".claude/skills/run-ocw/drive.sh").contains("export OCW_AUDIO=off"));
    assert!(read("scripts/win-gui-run.ps1").contains("OCW_AUDIO=$audio"));
    let tw = read("scripts/test-web.py");
    assert!(tw.contains("\"--mute-audio\", \"--use-fake-device-for-media-stream\""));
    let wb = read("scripts/web_browser.py");
    assert!(wb.contains("MUTE_FLAGS = [\"--mute-audio\"]") && wb.contains("def mute_browser("));
    assert!(read("scripts/test-web-safari.py").contains("noaudio=1"));
    // The multiplayer test's kiosk runs in the desktop session.
    assert!(read("scripts/test-multiplayer.sh").contains("echo \"--no-audio\""));
}
