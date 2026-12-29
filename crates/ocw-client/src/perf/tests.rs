//! The frame-time recorder on synthetic frame lists (spec 11.4.2 S5).

use super::*;

fn steady(rec: &mut Recorder, seconds: f64, ms: f32) {
    let n = (seconds * 1000.0 / f64::from(ms)).round() as usize;
    for _ in 0..n {
        rec.frame(FrameSample {
            dt_ms: ms,
            game_ms: ms,
            ..FrameSample::default()
        });
    }
}

fn one(rec: &mut Recorder, ms: f32) {
    rec.frame(FrameSample {
        dt_ms: ms,
        game_ms: ms,
        ..FrameSample::default()
    });
}

fn gpu60() -> SummaryOptions {
    SummaryOptions::for_app(PerfApp::Desktop, false)
}

#[test]
fn the_targets_follow_q1() {
    assert_eq!(PerfApp::Desktop.target_fps(), 60.0);
    assert_eq!(PerfApp::Kiosk.target_fps(), 60.0);
    assert_eq!(PerfApp::WebGpu.target_fps(), 60.0);
    assert_eq!(PerfApp::WebGl2.target_fps(), 30.0);
    assert_eq!(PerfApp::Phone.target_fps(), 30.0);
    assert_eq!(PerfApp::Vr(72).target_fps(), 72.0);
    assert_eq!(PerfApp::Vr(90).name(), "vr-90hz");
    assert_eq!(PerfApp::Desktop.budget_ms(), 4.0);
    assert_eq!(PerfApp::WebGl2.budget_ms(), 6.0);
}

#[test]
fn the_ring_keeps_its_size_and_never_grows() {
    let mut rec = Recorder::new(100, 50);
    let caps = rec.capacities();
    for i in 0..1000 {
        if i % 3 == 0 {
            rec.mark(MarkerKind::Snapshot, 0.0, 1.0, None);
        }
        one(&mut rec, 16.7);
    }
    assert_eq!(rec.frames().len(), 100);
    assert!(rec.markers().count() <= 50);
    assert_eq!(rec.dropped, 900);
    // No reallocation: recording a frame allocates nothing.
    assert_eq!(rec.capacities(), caps);
    // The oldest kept frame is 900, markers of dropped frames are gone.
    assert_eq!(rec.frames().next().map(|f| f.index), Some(900));
    assert!(rec.markers().all(|m| m.frame >= 900));
}

#[test]
fn stopped_records_nothing_and_start_begins_anew() {
    let mut rec = Recorder::default();
    steady(&mut rec, 1.0, 10.0);
    rec.stop();
    one(&mut rec, 10.0);
    rec.mark(MarkerKind::Tile, 1.0, 0.0, None);
    assert_eq!(rec.frames().len(), 100);
    assert_eq!(rec.markers().count(), 0);
    rec.start();
    assert_eq!(rec.frames().len(), 0);
    assert_eq!(rec.seconds(), 0.0);
    assert!(rec.is_on());
}

#[test]
fn percentiles_and_the_1_percent_low() {
    let t: Vec<f64> = (1..=200).map(f64::from).collect();
    assert_eq!(percentile(&t, 0.5), 100.0);
    assert_eq!(percentile(&t, 0.99), 198.0);
    assert_eq!(percentile(&t, 1.0), 200.0);
    assert_eq!(percentile(&[], 0.5), 0.0);
    // The slowest 1 % of 200 frames: 199 and 200 ms → 1000 / 199.5.
    assert!((low1_fps(&t) - 1000.0 / 199.5).abs() < 1e-9);
}

#[test]
fn a_steady_60_fps_ride_passes_every_rule() {
    let mut rec = Recorder::default();
    steady(&mut rec, 80.0, 16.6);
    let s = rec.summary(&gpu60());
    assert!((s.p50_ms - 16.6).abs() < 0.01, "{s:?}");
    assert_eq!(s.hitches, 0);
    assert!(s.jitter_ms < 1e-3);
    assert!((s.counted_s - 60.0).abs() < 0.1, "{}", s.counted_s);
    assert!((s.mean_fps - 1000.0 / 16.6).abs() < 0.1);
    let c = checks(&s, &gpu60());
    assert_eq!(verdict(&c), "PASS", "{c:#?}");
}

#[test]
fn hitches_are_counted_with_their_causes_and_the_unexplained_ones() {
    let mut rec = Recorder::default();
    steady(&mut rec, 25.0, 16.6);
    // A tile built in the frame before the hitch: explained.
    rec.mark_full(MarkerKind::Tile, 7.0, 0.0, false, None);
    one(&mut rec, 16.6);
    one(&mut rec, 40.0);
    steady(&mut rec, 5.0, 16.6);
    // A compile in the frame itself: explained.
    rec.mark(
        MarkerKind::Compile,
        30.0,
        0.0,
        Some("pbr_opaque_mesh_pipeline"),
    );
    one(&mut rec, 50.0);
    steady(&mut rec, 5.0, 16.6);
    // A snapshot is no cause: unexplained.
    rec.mark(MarkerKind::Snapshot, 0.0, 1.0, None);
    one(&mut rec, 45.0);
    steady(&mut rec, 5.0, 16.6);
    // A marker two frames before is too old.
    rec.mark(MarkerKind::Weather, 0.0, 0.0, None);
    one(&mut rec, 16.6);
    one(&mut rec, 16.6);
    one(&mut rec, 35.0);
    steady(&mut rec, 5.0, 16.6);
    let s = rec.summary(&gpu60());
    assert!((s.hitch_ms - 33.33).abs() < 0.01);
    assert_eq!(s.hitches, 4, "{s:#?}");
    assert_eq!(s.unexplained, 2);
    assert_eq!(s.causes.get("tile"), Some(&1));
    assert_eq!(s.causes.get("compile"), Some(&1));
    assert_eq!(s.causes.get("unexplained"), Some(&2));
    assert_eq!(s.compiles_after_warmup, 1);
    assert_eq!(s.worst[0].ms, 50.0);
    assert_eq!(s.worst[0].causes, vec!["compile".to_string()]);
    let c = checks(&s, &gpu60());
    let failed: Vec<&str> = c
        .iter()
        .filter(|c| !c.pass)
        .map(|c| c.name.as_str())
        .collect();
    // A compile after the warm-up fails; 2 unexplained in 0.3 min too.
    assert!(
        failed.contains(&"pipeline compiles after the warm-up"),
        "{failed:?}"
    );
    assert!(failed.contains(&"unexplained hitches"), "{failed:?}");
    assert_eq!(verdict(&c), "FAIL");
}

#[test]
fn the_warm_up_is_left_out() {
    let mut rec = Recorder::default();
    // Loading: long frames and compiles in the first seconds.
    for _ in 0..10 {
        rec.mark(MarkerKind::Compile, 80.0, 0.0, Some("x"));
        one(&mut rec, 250.0);
    }
    steady(&mut rec, 60.0, 16.6);
    let s = rec.summary(&gpu60());
    assert_eq!(s.compiles, 10);
    assert_eq!(s.compiles_after_warmup, 0);
    assert_eq!(s.hitches, 0);
    assert!(s.max_ms < 17.0);
    assert_eq!(verdict(&checks(&s, &gpu60())), "PASS");
}

#[test]
fn big_hitches_fail_except_at_a_jump() {
    let mut rec = Recorder::default();
    steady(&mut rec, 25.0, 16.6);
    rec.mark(MarkerKind::Teleport, 0.0, 0.0, None);
    one(&mut rec, 400.0);
    steady(&mut rec, 30.0, 16.6);
    let s = rec.summary(&gpu60());
    assert_eq!((s.big_hitches, s.big_hitches_excused), (0, 1));
    assert!(
        checks(&s, &gpu60())
            .iter()
            .find(|c| c.name.starts_with("big"))
            .unwrap()
            .pass
    );
    rec.mark(MarkerKind::Tile, 3.0, 0.0, None);
    one(&mut rec, 150.0);
    steady(&mut rec, 30.0, 16.6);
    let s = rec.summary(&gpu60());
    assert_eq!((s.big_hitches, s.big_hitches_excused), (1, 1));
    assert!(
        !checks(&s, &gpu60())
            .iter()
            .find(|c| c.name.starts_with("big"))
            .unwrap()
            .pass
    );
}

#[test]
fn a_slow_machine_fails_the_absolute_rules_but_not_the_relative_ones() {
    let mut rec = Recorder::default();
    // Software Vulkan: 4 fps, evenly.
    steady(&mut rec, 120.0, 250.0);
    let s = rec.summary(&gpu60());
    let c = checks(&s, &gpu60());
    assert!(
        !c.iter()
            .find(|c| c.name == "median frame time")
            .unwrap()
            .pass
    );
    let rel = SummaryOptions::for_app(PerfApp::Desktop, true);
    let s = rec.summary(&rel);
    // A hitch is twice the median there: none.
    assert_eq!(s.hitch_ms, 500.0);
    assert_eq!(s.hitches, 0);
    let c = checks(&s, &rel);
    assert!(c.iter().all(|c| c.name != "median frame time"));
    assert_eq!(verdict(&c), "PASS", "{c:#?}");
}

#[test]
fn the_pacing_jitter_sees_uneven_frames_at_a_good_mean() {
    let mut even = Recorder::default();
    let mut uneven = Recorder::default();
    for i in 0..6000 {
        one(&mut even, 16.6);
        one(&mut uneven, if i % 2 == 0 { 10.0 } else { 23.2 });
    }
    let (a, b) = (even.summary(&gpu60()), uneven.summary(&gpu60()));
    assert!((a.mean_fps - b.mean_fps).abs() < 0.5);
    assert!(a.jitter_ms < 0.01);
    assert!((b.jitter_ms - 13.2).abs() < 0.01, "{}", b.jitter_ms);
}

#[test]
fn streaming_over_the_budget_alone_is_allowed_with_two_jobs_not() {
    let mut rec = Recorder::default();
    steady(&mut rec, 21.0, 16.6);
    let frame = |rec: &mut Recorder, ms: f32, jobs: u16, urgent: bool| {
        rec.frame(FrameSample {
            dt_ms: 16.6,
            game_ms: 16.6,
            stream_ms: ms,
            stream_jobs: jobs,
            stream_urgent: urgent,
            ..FrameSample::default()
        })
    };
    frame(&mut rec, 6.5, 1, false);
    frame(&mut rec, 3.5, 2, false);
    frame(&mut rec, 12.0, 9, true);
    let s = rec.summary(&gpu60());
    assert_eq!((s.stream_over_alone, s.stream_over_budget), (1, 0));
    assert_eq!(s.stream_max_ms, 6.5);
    frame(&mut rec, 5.0, 2, false);
    let s = rec.summary(&gpu60());
    assert_eq!(s.stream_over_budget, 1);
    assert_eq!(verdict(&checks(&s, &gpu60())), "FAIL");
}

#[test]
fn a_soak_finds_drift_and_growing_memory() {
    let mut rec = Recorder::default();
    // 30 minutes at 60 fps, the last ten slower and slower.
    for minute in 0..30 {
        let ms = if minute < 20 {
            16.0
        } else {
            16.0 + (minute - 19) as f32 * 0.4
        };
        steady(&mut rec, 60.0, ms);
        rec.memory(Some(900.0 + f64::from(minute) * 10.0), Some(700.0));
    }
    // The last minute ends.
    while rec.seconds() < 1800.1 {
        one(&mut rec, 16.0);
    }
    // The ring holds five minutes, the drift still sees minutes 1 – 5.
    assert_eq!(rec.frames().len(), RING_FRAMES);
    let s = rec.summary(&gpu60());
    let d = s.drift.expect("a 30 min ride has a drift");
    // The last five minutes: 16 + 0.4 · (6..=10) = 19.2 ms on average.
    assert!((d - 19.2 / 16.0).abs() < 0.01, "{d}");
    assert_eq!(s.ram_max_mb, Some(1190.0));
    // 15 minutes · 10 MB (a sample more at the window's edge).
    let g = s.ram_growth_mb.unwrap();
    assert!((150.0..=160.0).contains(&g), "{s:?}");
    assert_eq!(s.vram_growth_mb, Some(0.0));
    let c = checks(&s, &gpu60());
    let failed: Vec<&str> = c
        .iter()
        .filter(|c| !c.pass)
        .map(|c| c.name.as_str())
        .collect();
    assert!(
        failed.iter().any(|n| n.starts_with("soak drift")),
        "{failed:?}"
    );
    assert!(
        failed.iter().any(|n| n.starts_with("RAM growth")),
        "{failed:?}"
    );
    assert!(!failed.iter().any(|n| n.starts_with("VRAM")), "{failed:?}");
    // A short run has no drift.
    let mut short = Recorder::default();
    steady(&mut short, 120.0, 16.0);
    assert_eq!(short.summary(&gpu60()).drift, None);
}

#[test]
fn the_minutes_p50_agree_with_the_frames() {
    let mut rec = Recorder::default();
    for minute in 0..4 {
        steady(&mut rec, 60.0, 10.0 + minute as f32);
    }
    one(&mut rec, 10.0);
    let frames: Vec<Frame> = rec.frames().copied().collect();
    assert_eq!(minute_p50s(&frames), rec.minutes);
    assert_eq!(rec.minutes, vec![10.0, 11.0, 12.0, 13.0]);
}

#[test]
fn vr_missed_frames_follow_the_tighter_rules() {
    let mut rec = Recorder::default();
    steady(&mut rec, 30.0, 1000.0 / 72.0);
    let opts = SummaryOptions::for_app(PerfApp::Vr(72), false);
    rec.vr = Some(VrStats {
        frames: 72 * 600,
        missed: 30,
        period_ms: 1000.0 / 72.0,
        max_ms: 20.0,
    });
    let s = rec.summary(&opts);
    let c = checks(&s, &opts);
    let vr = c
        .iter()
        .find(|c| c.name == "VR missed headset frames")
        .unwrap();
    // 30 of 43200: 0.069 % ≤ 0.1 %.
    assert!(vr.pass && (vr.value - 0.0694).abs() < 0.001, "{vr:?}");
    rec.vr = Some(VrStats {
        frames: 72 * 600,
        missed: 60,
        period_ms: 1000.0 / 72.0,
        max_ms: 30.0,
    });
    let c = checks(&rec.summary(&opts), &opts);
    assert!(
        !c.iter()
            .find(|c| c.name == "VR missed headset frames")
            .unwrap()
            .pass
    );
    assert!(
        !c.iter()
            .find(|c| c.name == "VR slowest frame")
            .unwrap()
            .pass
    );
}

#[test]
fn the_files_round_trip_and_summarise_the_same() {
    let mut rec = Recorder::default();
    steady(&mut rec, 22.0, 16.6);
    rec.mark(MarkerKind::Compile, 33.0, 0.0, Some("road"));
    one(&mut rec, 70.0);
    rec.mark_full(MarkerKind::Tile, 5.5, 0.0, true, None);
    one(&mut rec, 16.6);
    rec.memory(Some(812.0), None);
    let meta = PerfMeta {
        app: "desktop".into(),
        target_fps: 60.0,
        gpu: "real".into(),
        ..PerfMeta::default()
    };
    let p = perf_json(&meta, &gpu60(), &rec.summary(&gpu60()));
    assert_eq!(p["verdict"], "FAIL");
    assert_eq!(p["summary"]["hitches"], 1);
    assert_eq!(p["summary"]["worst"][0]["causes"][0], "compile");
    assert_eq!(p["meta"]["app"], "desktop");
    let f = frames_json(&rec);
    let text = serde_json::to_string(&f).unwrap();
    let back: serde_json::Value = serde_json::from_str(&text).unwrap();
    let (frames, markers, memory) = read_frames_json(&back).unwrap();
    assert_eq!(frames.len(), rec.frames().len());
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0].label.as_deref(), Some("road"));
    assert!(markers[1].urgent);
    assert_eq!(memory[0].ram_mb, Some(812.0));
    let again = summarize(frames, &markers, memory, None, None, &gpu60());
    let s = rec.summary(&gpu60());
    assert_eq!(again.hitches, s.hitches);
    assert_eq!(again.compiles_after_warmup, s.compiles_after_warmup);
    assert!((again.p99_ms - s.p99_ms).abs() < 0.01);
}

#[test]
fn the_texts_name_the_numbers() {
    let mut rec = Recorder::default();
    steady(&mut rec, 30.0, 16.6);
    let s = rec.summary(&gpu60());
    let meta = PerfMeta {
        app: "desktop".into(),
        gpu: "real".into(),
        ..PerfMeta::default()
    };
    let t = summary_text(&meta, &gpu60(), &s);
    assert!(t.contains("p50 16.6"), "{t}");
    assert!(t.ends_with("verdict: PASS"), "{t}");
    assert!(graph_text(&s).starts_with("p50 16.6 ms"));
}

#[test]
fn software_adapters_are_known() {
    assert!(is_software_adapter(
        "llvmpipe (LLVM 19.1.7, 256 bits)",
        false
    ));
    assert!(is_software_adapter("Lavapipe", false));
    assert!(is_software_adapter("Google SwiftShader", false));
    assert!(is_software_adapter("anything", true));
    assert!(!is_software_adapter(
        "AMD Radeon RX 6600 (RADV NAVI23)",
        false
    ));
    assert!(!is_software_adapter("Apple M1", false));
}

#[test]
fn stream_kinds_map_to_markers() {
    use ocw_render::stream_budget::StreamKind;
    for k in StreamKind::ALL {
        let m = MarkerKind::from_stream(k);
        assert!(m.is_cause());
        assert_eq!(m.name().replace('-', " "), k.name());
    }
}

#[test]
fn utc_stamps_name_the_day_and_time() {
    assert_eq!(utc_stamp(0), "19700101-000000");
    // 2026-12-03 00:17:05 UTC.
    assert_eq!(utc_stamp(1_796_257_025), "20261203-001705");
    assert_eq!(utc_stamp(951_782_400), "20000229-000000");
}

/// A frame with render counters (spec 11.4.2 *Render counters*).
fn drawn(rec: &mut Recorder, ms: f32, counted: bool, tris: u32, draws: u32, plants: u32) {
    rec.frame(FrameSample {
        dt_ms: ms,
        game_ms: ms,
        render: RenderSample {
            counted,
            tris_main: tris,
            tris_shadow: tris / 2,
            meshes_main: draws,
            meshes_shadow: draws * 2,
            calls_main: draws / 10,
            calls_shadow: draws / 20,
            calls_other: 3,
            draws_main: draws,
            draws_shadow: draws / 2,
            draws_other: 3,
            plants_near: plants,
            plants_far: plants * 10,
            plants_close: 0,
            gpu_mb: 1500.0,
        },
        ..FrameSample::default()
    });
}

#[test]
fn the_render_counters_are_summed_over_the_counted_frames() {
    let mut rec = Recorder::new(10_000, 100);
    // The warm-up's frames do not count (huge numbers there).
    for _ in 0..(WARMUP_S as usize * 60) {
        drawn(&mut rec, 1000.0 / 60.0, true, 9_000_000, 9_000, 9_000);
    }
    // 100 frames: triangles 1 M … 1.99 M, draws 500 … 599.
    for i in 0..100u32 {
        drawn(
            &mut rec,
            1000.0 / 60.0,
            true,
            1_000_000 + i * 10_000,
            500 + i,
            1_000,
        );
    }
    // Frames without the entity sums (counters off) still have draws.
    for _ in 0..20 {
        drawn(&mut rec, 1000.0 / 60.0, false, 0, 700, 0);
    }
    let s = rec.summary(&gpu60());
    let t = s.render["tris_main"];
    assert_eq!(t.frames, 100, "only the frames that took them");
    assert_eq!(t.p50, 1_490_000.0);
    assert_eq!(t.max, 1_990_000.0);
    assert_eq!(s.render["tris_total"].max, 1_990_000.0 + 995_000.0);
    // The draws over every counted frame (120): the median of 500…599 and
    // twenty 700s.
    let d = s.render["draws_main"];
    assert_eq!(d.frames, 120);
    assert_eq!(d.max, 700.0);
    assert_eq!(d.p50, 559.0);
    assert_eq!(s.render["draws_total"].max, 700.0 + 350.0 + 3.0);
    assert_eq!(s.render["plants_far"].p50, 10_000.0);
    assert_eq!(s.render["plants_close"].max, 0.0);
    assert_eq!(s.render["gpu_mb"].p50, 1500.0);
    // A recording without counters has none (older apps, no render world).
    let mut plain = Recorder::new(10_000, 100);
    steady(&mut plain, 30.0, 16.7);
    assert!(plain.summary(&gpu60()).render.is_empty());
}

#[test]
fn the_render_counters_reach_perf_json_frames_json_and_the_graph() {
    let mut rec = Recorder::new(10_000, 100);
    for _ in 0..(25 * 60) {
        drawn(&mut rec, 1000.0 / 60.0, true, 2_400_000, 800, 3_000);
    }
    let opts = gpu60();
    let s = rec.summary(&opts);
    let v = perf_json(&PerfMeta::default(), &opts, &s);
    assert_eq!(v["summary"]["render"]["tris_main"]["p50"], 2_400_000.0);
    assert_eq!(v["summary"]["render"]["draws_shadow"]["p50"], 400.0);
    assert_eq!(v["summary"]["render"]["calls_main"]["max"], 80.0);
    // perf.json read back (perf_baseline.py's and the dashboard's input).
    let back: Summary = serde_json::from_value(v["summary"].clone()).unwrap();
    assert_eq!(back.render, s.render);
    // A perf.json of an older app (no render key) still reads.
    let mut old = v["summary"].clone();
    old.as_object_mut().unwrap().remove("render");
    assert!(
        serde_json::from_value::<Summary>(old)
            .unwrap()
            .render
            .is_empty()
    );
    // frames.json: the columns named once, every frame's counters back.
    let f = frames_json(&rec);
    let cols: Vec<&str> = f["frame_columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(cols, FRAME_COLUMNS);
    assert_eq!(
        f["frames"][0].as_array().unwrap().len(),
        FRAME_COLUMNS.len()
    );
    let back: serde_json::Value = serde_json::from_str(&f.to_string()).unwrap();
    let (frames, _, _) = read_frames_json(&back).unwrap();
    assert_eq!(frames[5].s.render, rec.frames().nth(5).unwrap().s.render);
    // An older frames.json (ten columns) reads with no counters.
    let mut short = back.clone();
    for fr in short["frames"].as_array_mut().unwrap() {
        fr.as_array_mut().unwrap().truncate(10);
    }
    let (frames, _, _) = read_frames_json(&short).unwrap();
    assert_eq!(frames[5].s.render, RenderSample::default());
    // The summary's text and the graph's lines.
    let text = summary_text(&PerfMeta::default(), &opts, &s);
    assert!(
        text.contains("render (p50): tris 2.40 M / 1.20 M sh"),
        "{text}"
    );
    assert!(
        text.contains("draws 800 / 400 sh (80 / 40 calls)"),
        "{text}"
    );
    let g = graph_text(&s);
    let lines: Vec<&str> = g.lines().collect();
    assert_eq!(lines.len(), 5, "{g}");
    assert!(lines[1].starts_with("hitches "), "{g}");
    assert_eq!(
        lines[2..],
        [
            "tris 2.40 M / 1.20 M sh",
            "draws 800 / 400 sh  GPU 1500 MB",
            "plants 3000 near 30.0 k far 0 close"
        ],
        "{g}"
    );
    // Without counters: the times and the hitches.
    let mut plain = Recorder::new(10_000, 100);
    steady(&mut plain, 30.0, 16.7);
    assert_eq!(graph_text(&plain.summary(&opts)).lines().count(), 2);
}

#[test]
fn counts_are_written_short() {
    assert_eq!(short_count(789.0), "789");
    assert_eq!(short_count(45_600.0), "45.6 k");
    assert_eq!(short_count(1_234_567.0), "1.23 M");
}

/// A ring grown as it fills (the browser's) never has room for more than it
/// keeps (spec 10G *Where a phone's memory goes*).
#[test]
fn a_ring_grows_in_steps_up_to_what_it_keeps() {
    let mut ring = std::collections::VecDeque::<u64>::new();
    let mut grown = 0;
    for i in 0..5000 {
        if ring.len() == 1000 {
            ring.pop_front();
        }
        let before = ring.capacity();
        room_for_next(&mut ring, 1000);
        grown += usize::from(ring.capacity() != before);
        ring.push_back(i);
        assert!(ring.capacity() <= 1000 && ring.capacity() < ring.len() + 126);
    }
    assert_eq!((ring.len(), ring.front(), grown), (1000, Some(&4000), 8));
}
