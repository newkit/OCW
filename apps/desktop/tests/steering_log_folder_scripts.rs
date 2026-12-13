//! The steering debug log goes to `/var/tmp/ocw/logs` on the kiosk
//! machines (spec 5.2.1 *Steering debug log*): the kiosk script exports
//! `OCW_STEERING_LOG_DIR` for the app and the deploy makes the folder
//! sticky and world-writable without ever deleting its files.

use std::path::{Path, PathBuf};

fn read(rel: &str) -> String {
    let p: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn code(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .collect()
}

#[test]
fn the_kiosk_script_exports_the_steering_log_folder() {
    let s = read("scripts/ocw-kiosk.sh");
    let lines = code(&s);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("export OCW_STEERING_LOG_DIR=")),
        "ocw-kiosk.sh must export OCW_STEERING_LOG_DIR"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("OCW_KIOSK_STEERING_LOG_DIR-$dir/logs")),
        "default is OCW_KIOSK_DIR/logs, overridable by OCW_KIOSK_STEERING_LOG_DIR"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("mkdir -p \"$steering_log_dir\""))
    );
    // The override is documented with a commented example in kiosk.env.
    assert!(read("scripts/kiosk.env").contains("# OCW_KIOSK_STEERING_LOG_DIR="));
}

#[test]
fn deploy_test_makes_the_logs_folder_and_keeps_its_files() {
    let s = read("scripts/deploy-test.sh");
    let lines = code(&s);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("chmod 1777") && l.contains("/logs")),
        "deploy-test.sh must create $D/logs with mode 1777"
    );
    for l in &lines {
        if l.contains("logs") {
            assert!(
                !l.contains("rm ") && !l.contains("--delete"),
                "a deploy must never delete the logs folder: {l}"
            );
        }
        assert!(
            !(l.contains("rm -r") && l.contains("$D")),
            "a deploy must not remove the install folder: {l}"
        );
    }
}
