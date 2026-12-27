//! Exercise the live worker and its on-disk contract, without a display or network.

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use ocw_diagnostics::{LogLayer, Role, arm, attached};
use serde_json::{Value, json};
use tracing_subscriber::prelude::*;

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the worker"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn events(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn late_attach_expiry_reconnect_and_exit() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("diagnostics");
    let _trace = tracing_subscriber::registry().with(LogLayer).set_default();
    assert!(arm(None, Role::Desktop).is_none());
    assert!(!root.exists());
    let guard = arm(Some(&root), Role::Desktop).unwrap();
    assert!(attached().is_none());
    let info = fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
    let app: Value = serde_json::from_slice(&fs::read(&info).unwrap()).unwrap();
    assert_eq!(app["max_video_fps"], 30);
    let lease = info.with_extension("attach");
    let request = |session: &str, logs: bool, frame_ms: u32, fps: u32| {
        let path = root.join(session);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        }
        #[cfg(not(unix))]
        fs::create_dir(&path).unwrap();
        fs::write(
            &lease,
            json!({
                "started_us": app["started_us"], "session": session, "logs": logs,
                "frame_ms": frame_ms, "limit_mib": 1,
                "video_fps": fps, "video_size": 640,
            })
            .to_string(),
        )
        .unwrap();
        until(|| attached().is_some());
        path.join("desktop")
    };
    tracing::info!("before attach");
    let first = request("aabbcc112233aabbcc112233", true, 250, 0);
    let r = attached().unwrap();
    assert_eq!(r.frame_ms(), 250);
    assert_eq!(r.video(), None);
    r.event("control", json!({"brake":true}));
    tracing::warn!("example log");
    tracing::warn!(password = "sample-value", "credentials");
    r.picture(42, "window")
        .submit(|| Ok(vec![0xff, 0xd8, 0xff, 0xd9]));
    let stale = r.picture(43, "window");
    // Simulate an interrupted collector without sleeping out the lease.
    fs::File::options()
        .write(true)
        .open(&lease)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(10))
        .unwrap();
    until(|| attached().is_none());
    let second = request("000011112222333344445555", false, 0, 0);
    let new = attached().unwrap();
    assert_ne!(new.generation(), r.generation());
    assert_eq!(new.frame_ms(), 0);
    stale.submit(|| panic!("must not encode an old request"));
    r.event("stale", json!({}));
    new.event("second", json!({}));
    tracing::info!("opted out");
    fs::remove_file(&lease).unwrap();
    until(|| attached().is_none());
    let video = request("eeee11112222333344445555", false, 0, 20);
    let live = attached().unwrap();
    assert_eq!(live.video(), Some((20, 640)));
    for frame in 1..=4 {
        live.picture(frame, "left_eye")
            .submit(|| Ok(vec![0xff, 0xd8, 0xff, 0xd9]));
    }
    drop(guard);

    assert!(!info.exists());
    let one = events(&first);
    assert_eq!(one[0]["kind"], "start");
    assert!(one.iter().any(|e| e["kind"] == "process"));
    assert!(one.iter().any(|e| e["kind"] == "control"));
    let image = one.iter().find(|e| e["kind"] == "image").unwrap();
    assert_eq!(image["data"]["frame"], 42);
    assert_eq!(image["data"]["source"], "window");
    assert!(
        first
            .join(image["data"]["file"].as_str().unwrap())
            .is_file()
    );
    assert_eq!(one.last().unwrap()["data"]["reason"], "expired");
    let log = fs::read_to_string(first.join("app.log")).unwrap();
    assert!(log.contains("before attach") && log.contains("example log"));
    assert!(!log.contains("sample-value"));
    assert!(!second.join("app.log").exists());
    assert!(!second.join("frames").exists());
    let two = events(&second);
    assert!(!two.iter().any(|e| e["kind"] == "stale"));
    assert!(two.iter().any(|e| e["kind"] == "second"));
    assert_eq!(two.last().unwrap()["data"]["reason"], "detached");
    let stream = events(&video);
    assert_eq!(stream.iter().filter(|e| e["kind"] == "image").count(), 4);
    assert_eq!(stream.last().unwrap()["data"]["reason"], "exit");
}
