//! Sets `OCW_COMMIT` (short git commit, `-dirty` with uncommitted changes;
//! the apps' build script does the same: `apps/desktop/build.rs`, and the
//! same `OCW_BUILD_ID` from `scripts/build-id.sh` on remote builds) for the
//! server's page data (`Page::commit`).
//!
//! On Windows (MSVC): links the logo icon and the version info into
//! `ocw-server.exe` (`ocw-winres`, spec §11.3); nothing on other targets.

use std::process::Command;

#[path = "../../apps/desktop/src/build_id.rs"]
mod build_id;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    ocw_winres::embed("Open Cycling World server");
    println!("cargo:rerun-if-env-changed=OCW_BUILD_ID");
    let commit = match std::env::var("OCW_BUILD_ID") {
        Ok(id) => id.trim().to_string(),
        Err(_) => match git(&["rev-parse", "--short", "HEAD"]) {
            Some(sha) => {
                for path in ["HEAD", "index"] {
                    if let Some(p) =
                        git(&["rev-parse", "--path-format=absolute", "--git-path", path])
                    {
                        println!("cargo:rerun-if-changed={p}");
                    }
                }
                let dirty = git(&["status", "--porcelain", "--untracked-files=no"])
                    .is_some_and(|s| !s.is_empty());
                build_id::commit_id(&sha, dirty)
            }
            None => String::new(),
        },
    };
    println!("cargo:rustc-env=OCW_COMMIT={commit}");
}
