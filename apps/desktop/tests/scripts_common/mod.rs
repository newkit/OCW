//! What the tests over the repository's scripts share: the files to read
//! and which lines start the desktop app or OCW Studio.
#![allow(dead_code)] // not every test uses all of it

use std::path::{Path, PathBuf};

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn read(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The files to check: scripts/ (recursively), the Makefile, the skills.
pub fn files() -> Vec<(String, String)> {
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
pub fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| {
        let t = l.trim_start();
        !(t.starts_with('#') || t.starts_with("//") || t.starts_with("<#") || t.is_empty())
    })
}

/// A line that starts the desktop app or OCW Studio from a build.
pub fn starts_app(line: &str) -> bool {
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
pub const NOT_TEST_RUNS: &[(&str, &str)] = &[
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
