use super::*;

fn tick() -> Tick {
    Tick {
        wall_ms: 1_765_500_000_123,
        t: 12.3456,
        game: Some(10.02),
        src: SteerSource::Sterzo,
        link: "live",
        raw: Some(12.5),
        centre: 0.5,
        calibrated: true,
        filt: Some(12.25),
        wheel: 10.125,
        n: 2,
        max_dt: 0.031,
        hz: 32.9,
        lean: Some(0.1234),
        target: None,
        intent: Some(IntentLine {
            lean_steering: true,
            lean_mrad: 123,
            target_cm: 0,
            wild: false,
            seq: 7,
            age_s: 0.04,
        }),
        pred: RiderLine {
            lat: 1.25,
            head: 0.01,
            v: 8.5,
            d: 345.67,
            curv: 0.0123,
        },
        srv: Some((
            RiderLine {
                lat: 1.2,
                head: 0.0,
                v: 8.4,
                d: 344.9,
                curv: 0.012,
            },
            501,
        )),
        err: -0.02,
        edge: Some((42, true)),
        wild: false,
        auto: false,
        held: false,
        free: true,
        route: false,
        off_route: None,
        limit: 2.75,
        calibrating: false,
    }
}

#[test]
fn a_tick_line_is_one_json_object_with_every_field() {
    let line = tick().to_json();
    assert!(!line.contains('\n'));
    let v: serde_json::Value = serde_json::from_str(&line).expect("valid JSON");
    assert_eq!(v["k"], "tick");
    assert_eq!(v["wall"], 1_765_500_000_123_i64);
    assert_eq!(v["src"], "sterzo");
    assert_eq!(v["link"], "live");
    assert_eq!(v["raw"], 12.5);
    // bar = raw − centre.
    assert_eq!(v["bar"], 12.0);
    assert_eq!(v["centre"], 0.5);
    assert_eq!(v["cal"], true);
    assert_eq!(v["filt"], 12.25);
    assert_eq!(v["wheel"], 10.125);
    assert_eq!(v["n"], 2);
    assert_eq!(v["hz"], 32.9);
    assert_eq!(v["lean"], 0.1234);
    assert!(v["target"].is_null());
    assert_eq!(v["intent"]["lean"], true);
    assert_eq!(v["intent"]["mrad"], 123);
    assert_eq!(v["intent"]["seq"], 7);
    assert_eq!(v["pred"]["lat"], 1.25);
    assert_eq!(v["pred"]["d"], 345.67);
    assert_eq!(v["srv"]["lat"], 1.2);
    assert_eq!(v["srv"]["tick"], 501);
    assert_eq!(v["edge"], 42);
    assert_eq!(v["fwd"], true);
    assert_eq!(v["free"], true);
    assert!(v["off_route"].is_null());
    assert_eq!(v["limit"], 2.75);
    assert_eq!(v["calib"], false);
    for key in [
        "t", "game", "max_dt", "err", "wild", "auto", "held", "route",
    ] {
        assert!(v.get(key).is_some(), "{key} missing: {line}");
    }
}

#[test]
fn unknowns_and_non_finite_numbers_are_null() {
    let mut t = tick();
    t.raw = None;
    t.filt = None;
    t.game = None;
    t.srv = None;
    t.intent = None;
    t.edge = None;
    t.wheel = f64::NAN;
    t.lean = Some(f64::INFINITY);
    t.off_route = Some(true);
    let v: serde_json::Value = serde_json::from_str(&t.to_json()).expect("valid JSON");
    for key in [
        "raw", "bar", "filt", "game", "srv", "intent", "edge", "fwd", "wheel", "lean",
    ] {
        assert!(v[key].is_null(), "{key}: {}", v[key]);
    }
    assert_eq!(v["off_route"], true);
}

#[test]
fn the_buffer_is_reused_without_growing() {
    let t = tick();
    let mut buf = String::with_capacity(1024);
    t.write_json(&mut buf);
    let cap = buf.capacity();
    for _ in 0..100 {
        buf.clear();
        t.write_json(&mut buf);
    }
    assert_eq!(buf.capacity(), cap);
}

#[test]
fn header_and_event_lines() {
    let h = Header {
        wall_ms: 5,
        app: "ocw-desktop 0.2.10".into(),
        device: Some("STERZO 1234".into()),
        serial: Some("SIM-0001".into()),
        sensitivity_pct: 120.0,
        dead_zone_deg: 2.5,
        calibrations: "SIM-0001=0.5/-32.8/34.2".into(),
        course: "Tenerife".into(),
        free_ride: true,
        ..Default::default()
    };
    let v: serde_json::Value = serde_json::from_str(&header_line(&h)).unwrap();
    assert_eq!(v["k"], "start");
    assert_eq!(v["app"], "ocw-desktop 0.2.10");
    assert_eq!(v["device"], "STERZO 1234");
    assert_eq!(v["settings"]["sensitivity"], 120.0);
    assert_eq!(v["settings"]["calibrations"], "SIM-0001=0.5/-32.8/34.2");
    assert_eq!(v["course"], "Tenerife");
    assert_eq!(v["chain"]["tick_hz"], TICK_HZ);

    let e = Event {
        what: "device",
        text: "STERZO \"1\": connected".into(),
        rssi: Some(-63),
        value: None,
    };
    let v: serde_json::Value = serde_json::from_str(&event_line(7, 1.23456, &e)).unwrap();
    assert_eq!(v["k"], "event");
    assert_eq!(v["what"], "device");
    assert_eq!(v["text"], "STERZO \"1\": connected");
    assert_eq!(v["rssi"], -63);
    assert_eq!(v["t"], 1.235);
    assert!(v.get("value").is_none());
}

#[test]
fn the_tap_keeps_events_only_while_on_and_caps_them() {
    let mut tap = Tap::default();
    tap.event("junction", "ignored");
    assert!(tap.take().0.is_empty());
    tap.set_on(true);
    for i in 0..MAX_EVENTS + 3 {
        tap.event("junction", format!("{i}"));
    }
    let (events, dropped) = tap.take();
    assert_eq!((events.len(), dropped), (MAX_EVENTS, 3));
    assert!(tap.take().0.is_empty());
    tap.event("gap", "x");
    tap.set_on(false);
    assert!(tap.take().0.is_empty());
}

#[test]
fn the_rate_meter_counts_a_whole_second() {
    let mut m = RateMeter::default();
    let mut hz = 0.0;
    for i in 0..=66 {
        // 33 readings a second, one per 30.3 ms.
        hz = m.feed(1, f64::from(i) / 33.0);
    }
    assert!((hz - 33.0).abs() < 1.5, "{hz}");
}

#[test]
fn stamps_and_names() {
    // 2026-12-12 10:20:30 UTC.
    assert_eq!(stamp(1_797_070_830), "20261212-102030");
    assert_eq!(stamp(0), "19700101-000000");
    assert_eq!(
        file_name("20261212-102030", 1),
        "steering-20261212-102030.jsonl"
    );
    assert_eq!(
        file_name("20261212-102030", 3),
        "steering-20261212-102030-3.jsonl"
    );
    assert_eq!(
        order_of("steering-20261212-102030-3.jsonl"),
        Some(("20261212-102030".into(), 3))
    );
    assert_eq!(
        order_of("steering-20261212-102030.jsonl"),
        Some(("20261212-102030".into(), 1))
    );
    for other in [
        "steering-x.jsonl",
        "perf.json",
        "steering-20261212-102030.json",
        "steering-2026121a-102030.jsonl",
    ] {
        assert_eq!(order_of(other), None, "{other}");
    }
}

#[test]
fn prune_keeps_the_newest_and_never_other_files() {
    let names: Vec<String> = [
        "steering-20261212-102030-2.jsonl",
        "steering-20261212-102030.jsonl",
        "notes.txt",
        "steering-20261211-090000.jsonl",
        "steering-20261212-110000.jsonl",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        prune(&names, 2),
        [
            "steering-20261211-090000.jsonl",
            "steering-20261212-102030.jsonl"
        ]
    );
    assert!(prune(&names, 5).is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
mod files {
    use super::super::writer::{FileLog, Rotation, Rotator};
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("ocw-steering-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn logs(d: &std::path::Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| order_of(n).is_some())
            .collect();
        v.sort_by_key(|n| order_of(n));
        v
    }

    #[test]
    fn files_are_capped_rotated_and_only_the_newest_kept() {
        let d = dir("rotate");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("other.txt"), "kept").unwrap();
        let rot = Rotation {
            dir: d.clone(),
            max_bytes: 2_000,
            keep: 3,
        };
        let header = r#"{"k":"start"}"#.to_owned();
        let mut r = Rotator::open(rot, header.clone()).unwrap();
        let line = tick().to_json();
        for _ in 0..60 {
            r.write_line(&line).unwrap();
        }
        r.flush().unwrap();
        let files = logs(&d);
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(d.join("other.txt").exists());
        assert_eq!(r.path(), d.join(files.last().unwrap()));
        for f in &files {
            let text = std::fs::read_to_string(d.join(f)).unwrap();
            // Every file within the cap, and starting with the header.
            assert!(text.len() as u64 <= 2_000, "{f}: {}", text.len());
            assert_eq!(text.lines().next(), Some(header.as_str()));
            assert!(text.lines().skip(1).all(|l| l == line));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_writer_thread_writes_and_flushes_on_its_own() {
        let d = dir("thread");
        let mut log = FileLog::open(Rotation::new(&d), r#"{"k":"start"}"#.into()).unwrap();
        let path = log.path();
        assert!(path.starts_with(&d));
        for i in 0..10 {
            let mut b = log.buffer();
            b.push_str(&format!("{{\"k\":\"tick\",\"i\":{i}}}"));
            log.send(b);
        }
        // Flushed within FLUSH_S without closing (tail -F sees it).
        let start = std::time::Instant::now();
        loop {
            let n = std::fs::read_to_string(&path).unwrap().lines().count();
            if n == 11 {
                break;
            }
            assert!(start.elapsed().as_secs_f64() < 3.0, "only {n} lines");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(log.lines(), 10);
        assert!(log.error().is_none());
        log.close();
        let _ = std::fs::remove_dir_all(&d);
    }
}
