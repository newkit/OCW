//! Test runs are local and self-contained: no sound on a real speaker, no
//! real microphone (spec 11.4; user, 2026-12-05: a test's sound reached an
//! AirPlay speaker on the LAN through a build account's PipeWire).
//!
//! Every script that starts the desktop app, OCW Studio or a browser must
//! switch the sound off: `OCW_AUDIO=off` / `--no-audio` for the apps
//! (`ocw_core::audio_env`), `--mute-audio` (`MUTE_FLAGS`) for Chromium,
//! `mute_browser` for Playwright. This test reads `scripts/`, the Makefile
//! and `.claude/skills/` and fails for a launch without it.

mod scripts_common;

use scripts_common::{NOT_TEST_RUNS, code_lines, files, read, starts_app};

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

/// macOS runs the web build with bash 3.2 (`make web`, `make workshop-web`).
#[test]
fn the_web_build_script_works_with_bash_3() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/build-web.sh");
    let s = std::fs::read_to_string(p).unwrap();
    for bash4 in ["declare -A", "mapfile", "readarray"] {
        let used = s
            .lines()
            .any(|l| !l.trim_start().starts_with('#') && l.contains(bash4));
        assert!(!used, "scripts/build-web.sh uses {bash4}");
    }
}
