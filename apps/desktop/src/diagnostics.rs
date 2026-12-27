//! Native recording taps (spec 11.4). Capture OCW's own screenshot target,
//! including when a virtual display hosts the window.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use bevy::diagnostic::{DiagnosticsStore, FrameCount};
use bevy::log::{BoxedLayer, tracing_subscriber::Layer};
use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::diagnostic::RenderDiagnosticsPlugin;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::view::screenshot::{
    Captured, CapturedScreenshots, Capturing, Screenshot, ScreenshotCaptured,
};
use bevy::window::PrimaryWindow;
use ocw_client::profile::{PARTS, XR_COPY};
use ocw_render::autoshot::ShotSource;
use ocw_render::frame_load::FrameLoad;
use ocw_render::light_grid::{GridLight, gpu::Uploads};
use ocw_render::quality::ShadowFilter;
use ocw_render::stream_budget::FrameBudget;
use ocw_ui::profile::FrameStages;
use serde_json::json;

use crate::connection::{ClientState, Link, ServerLink};

pub fn log_layer(app: &mut App) -> Option<BoxedLayer> {
    Some(with_recorder(crate::logfile::custom_layer(app)))
}

fn with_recorder(normal: Option<BoxedLayer>) -> BoxedLayer {
    Box::new(Layer::and_then(normal, ocw_diagnostics::LogLayer))
}

pub fn install(app: &mut App) -> impl FnOnce() + use<> {
    // The existing frame profiler may already have enabled timestamp queries.
    if !app.is_plugin_added::<RenderDiagnosticsPlugin>() {
        app.add_plugins(RenderDiagnosticsPlugin);
    }
    // App::run drops the main world while the render thread can still be
    // sending its last image. Keep the receiver until that readback finishes.
    let receiver = app
        .world()
        .get_resource::<CapturedScreenshots>()
        .map(|r| CapturedScreenshots(r.0.clone()));
    let last = LastReadback::default();
    app.init_resource::<FrameStages>();
    app.insert_resource(last.clone()).add_systems(
        Last,
        (sample, picture)
            .after(ocw_ui::perf::PerfSet)
            .after(ocw_render::capture::CaptureSet)
            .before(bevy::diagnostic::update_frame_count),
    );
    move || {
        let Some(receiver) = receiver else { return };
        let Some(request) = last.0.lock().unwrap().take() else {
            return;
        };
        if let Some(image) = final_image(&receiver, request.entity) {
            request.submit(image, Arc::new(()));
        }
    }
}

#[derive(Default)]
struct Sample {
    generation: u64,
    size_px: Option<[u32; 2]>,
    gpu_cursor: Option<Instant>,
    previous: Option<Instant>,
    network: Option<Instant>,
    compile_ms: Option<f64>,
}

type RenderWork<'w> = (
    Option<Res<'w, FrameLoad>>,
    Option<Res<'w, GridLight>>,
    Option<Res<'w, Uploads>>,
    Option<Res<'w, ShadowFilter>>,
    Option<Res<'w, ocw_render::quality::RenderQuality>>,
);

#[allow(clippy::too_many_arguments)] // Bevy system
fn sample(
    mut state: Local<Sample>,
    frame: Res<FrameCount>,
    time: Res<Time>,
    adapter: Option<Res<RenderAdapterInfo>>,
    diagnostics: Res<DiagnosticsStore>,
    perf: Res<ocw_ui::perf::Perf>,
    stages: Res<FrameStages>,
    (load, light, uploads, filter, quality): RenderWork,
    stream: Option<Res<FrameBudget>>,
    world: Option<Res<crate::world_stream::DesktopStream>>,
    client: Option<Res<ClientState>>,
    link: Option<Res<Link>>,
    pads: Query<&Gamepad>,
    window: Query<&Window, With<PrimaryWindow>>,
) {
    let Some(recording) = ocw_diagnostics::attached() else {
        return;
    };
    let now = Instant::now();
    if state.generation != recording.generation() {
        *state = Sample {
            generation: recording.generation(),
            gpu_cursor: Some(now),
            ..default()
        };
    }
    let size_px = window
        .single()
        .ok()
        .map(Window::physical_size)
        .map(|s| [s.x, s.y]);
    if state.previous.is_none() || state.size_px != size_px {
        state.size_px = size_px;
        recording.event(
            "renderer",
            json!({
                "build": crate::build_id(),
                "adapter": adapter.as_ref().map(|a| a.name.as_str()),
                "backend": adapter.as_ref().map(|a| format!("{:?}", a.backend)),
                "device": adapter.as_ref().map(|a| format!("{:?}", a.device_type)),
                "size_px": size_px,
            }),
        );
    }
    let previous = state.previous.replace(now);
    let total_ms = ocw_render::switches::compile_ms_total();
    let compile_ms = state.compile_ms.replace(total_ms).map(|ms| total_ms - ms);
    let (timings, cpu_only) = ocw_ui::profile::gpu_times(&diagnostics, &mut state.gpu_cursor);
    let mut passes = BTreeMap::<_, f64>::new();
    for (group, ms) in timings {
        *passes.entry(group).or_default() += ms;
    }
    let recent = perf
        .rec
        .is_on()
        .then(|| perf.rec.frames().next_back())
        .flatten();
    let render = recent.map(|f| f.s.render);
    // PerfSet is after FrameLoadSet even without --perf-log. Render thread
    // times describe its last completed frame, which can be one behind.
    let load = load.as_deref();
    let step = light.as_deref().and_then(GridLight::completed_step);
    // Sample the budget directly even when --perf-log is off. These jobs
    // run on the main thread. They exclude HTTP and background mesh builds.
    let budget = stream.as_ref().map(|b| b.current());
    let mut jobs = BTreeMap::<_, f32>::new();
    if let Some(b) = stream {
        let current = b.current().frame;
        for marker in b.markers().rev().take_while(|m| m.frame == current) {
            *jobs.entry(marker.kind.name()).or_default() += marker.ms;
        }
    }
    let previous_stages = stages.ms.map(|ms| {
        PARTS
            .into_iter()
            .zip(ms)
            .take(XR_COPY)
            .collect::<BTreeMap<_, _>>()
    });
    recording.event(
        "frame",
        json!({
            "frame": frame.0,
            "dt_ms": previous.map(|t| now.duration_since(t).as_secs_f64()*1000.),
            "game_ms": time.delta_secs_f64()*1000.,
            "riders": recent.map(|f| f.s.riders),
            "main_ms": load.map(|l| l.main_ms),
            "prepare_ms": load.map(|l| l.prepare_ms),
            "passes_ms": load.map(|l| l.passes_ms),
            "alloc_ms": load.map(|l| l.alloc_ms),
            "mesh_bytes": load.map(|l| l.mesh_bytes),
            "image_bytes": load.map(|l| l.image_bytes),
            "light_step_ms": step.map(|s| s.ms),
            "light_show_ms": step.map(|s| s.show_ms),
            "light_probes": step.map(|s| s.probes),
            "light_blended": step.map(|s| s.blend.probes),
            "light_directions": step.map(|s| s.blend.directions),
            "light_changed": step.map(|s| s.blend.changed),
            "light_patches": uploads.as_ref().map(|u| u.0.len()),
            "light_bytes": uploads.as_deref().map(Uploads::bytes),
            "shadow_filter": filter.as_deref(),
            "shadow_map_px": quality.as_ref().map(|q| q.0.shadow_map_px),
            "shadow_distance_m": quality.as_ref().map(|q| q.0.shadow_distance_m),
            "shadow_cascades": quality.as_ref().map(|q| q.0.shadow_cascades),
            "previous_stage_ms": previous_stages, "pipelined": stages.pipelined,
            "stream_ms": budget.map(|b| b.spent_ms).or_else(|| recent.map(|f| f.s.stream_ms)),
            "stream_jobs": budget.map(|b| b.jobs),
            "stream_over_budget": budget.map(|b| b.over_budget),
            "stream_job_ms": jobs,
            "pipeline_compile_ms": compile_ms,
            "pipelines_pending": ocw_render::switches::pipelines_pending(),
            "pipelines_compiled": ocw_render::switches::compiled_total(),
            "quality": recent.map(|f| f.s.quality),
            "draw_calls": render.and_then(|r| r.get("calls_total")),
            "triangles": render.filter(|r| r.counted).and_then(|r| r.get("tris_total")),
            "gpu_alloc_mib": render.map(|r| r.gpu_mb),
            "gpu_ms": (!passes.is_empty()).then(|| passes.values().sum::<f64>()),
            "gpu_pass_ms": passes, "cpu_only": cpu_only,
        }),
    );
    if let Some(client) = client {
        let c = &client.0;
        // Actions after OCW's bindings and dead zones, never text or raw keys.
        recording.event(
            "input",
            json!({
                "frame": frame.0, "braking": c.braking(), "autodrive": c.autodrive(),
                "lean_rad": c.lean(), "line_m": c.line_target(), "steering_held": c.steering_held(),
                "gamepads": pads.iter().count(), "virtual_trainer": c.virtual_power(),
                "key_power_w": c.key_power_w(),
            }),
        );
        if state
            .network
            .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1))
        {
            state.network = Some(now);
            if let Some(world) = world {
                recording.event("world_stream", world.diagnostic_sample());
            }
            let mut net = c.net_json(time.elapsed_secs_f64());
            net["snapshot_tick"] = json!(c.stats().last_snapshot_tick);
            net["malformed"] = json!(c.stats().malformed);
            net["samples_out"] = json!(c.stats().samples_out);
            if let Some(link) = link
                && let Ok(server) = link.server.try_lock()
            {
                net["link"] = match &*server {
                    ServerLink::Remote(client) => {
                        net["traffic"] = json!(client.traffic());
                        json!("remote")
                    }
                    ServerLink::Threaded(_) => json!("local"),
                    ServerLink::Stepped(_) => json!("stepped"),
                };
            }
            recording.event("network", net);
        }
    }
}

#[derive(Default)]
struct Capture {
    next: Option<(u64, Instant)>,
    // Both the observer and the worker keep their slot until completion.
    pending: Vec<Weak<()>>,
}

// On the pipelined renderer a readback can take three frames to reach
// the observer. Allow one more frame for the worker to encode it, then
// skip captures until a slot is free. Stills have a single slot.
const VIDEO_SLOTS: usize = 4;

impl Capture {
    fn schedule(&mut self, generation: u64, now: Instant, period: Duration, video: bool) {
        // Keep the cadence across small display jitter. After a stall skip
        // missed frames rather than submitting a burst of old requests.
        let next = match self.next {
            Some((g, due)) if video && g == generation && due + period > now => due + period,
            _ => now + period,
        };
        self.next = Some((generation, next));
    }
}

type Pending = (Without<Capturing>, Without<Captured>);

struct Readback {
    entity: Entity,
    picture: ocw_diagnostics::Picture,
    meta: ocw_render::stamp::ShotMeta,
    video_size: Option<u32>,
}

// Downscale and encode on the existing diagnostics worker. Stills keep the
// normal screenshot format. The video stream needs neither EXIF nor a codec
// installed on the user's machine.
fn video_jpeg(image: image::DynamicImage, size: u32) -> Result<Vec<u8>, String> {
    let rgb = if image.width().max(image.height()) > size {
        image.thumbnail(size, size).into_rgb8()
    } else {
        image.into_rgb8()
    };
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 75)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

impl Readback {
    fn submit(&self, image: Image, pending: Arc<()>) {
        let meta = self.meta.clone();
        let video_size = self.video_size;
        self.picture.submit(move || {
            let _pending = pending;
            let image = image.try_into_dynamic().map_err(|e| e.to_string())?;
            if let Some(size) = video_size {
                return video_jpeg(image, size);
            }
            let rgb = image.into_rgb8();
            ocw_render::stamp::encode_shot(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                Path::new("frame.jpg"),
                &meta,
            )
        });
    }
}

// Only metadata crosses App::run. Normal observers clear the slot on delivery.
#[derive(Resource, Clone, Default)]
struct LastReadback(Arc<Mutex<Option<Arc<Readback>>>>);

fn final_image(receiver: &CapturedScreenshots, wanted: Entity) -> Option<Image> {
    let deadline = Instant::now() + Duration::from_millis(100);
    let queue = receiver.try_lock().ok()?;
    while let Ok((entity, image)) =
        queue.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        if entity == wanted {
            return Some(image);
        }
    }
    None
}

#[derive(bevy::ecs::system::SystemParam)]
struct CaptureState<'w> {
    exit: Res<'w, Messages<AppExit>>,
    last: Res<'w, LastReadback>,
    time: Res<'w, Time<Real>>,
    shot: Option<Res<'w, ocw_render::autoshot::AutoScreenshot>>,
    video: Option<Res<'w, ocw_render::capture::CaptureRun>>,
}

fn picture(
    mut commands: Commands,
    mut state: Local<Capture>,
    frame: Res<FrameCount>,
    shots: Query<(Entity, &Screenshot), Pending>,
    source: ShotSource,
    run: CaptureState,
) {
    let Some(recording) = ocw_diagnostics::attached() else {
        return;
    };
    let video = recording.video();
    let period = match video {
        Some((fps, _)) => Duration::from_secs_f64(1.0 / f64::from(fps)),
        None => Duration::from_millis(u64::from(recording.frame_ms())),
    };
    let now = Instant::now();
    if period.is_zero()
        || !run.exit.is_empty()
        || state
            .next
            .is_some_and(|(g, due)| g == recording.generation() && now < due)
    {
        return;
    }
    // At startup the previous request can still be waiting for a GPU pipeline
    // when the app asks for its final screenshot. Subscribe to that existing
    // readback, then check the queue again when the pixels actually arrive.
    let draining = run
        .shot
        .as_ref()
        .is_some_and(|s| run.time.elapsed_secs_f64() >= s.delay_s);
    state.pending.retain(|p| p.strong_count() > 0);
    let slots = if video.is_some() { VIDEO_SLOTS } else { 1 };
    if !draining && state.pending.len() >= slots {
        return;
    }
    let shot = source.screenshot();
    let window = source.window();
    let Some(target) = shot.0.normalize(window) else {
        return;
    };
    let origin = if shot.0.as_image().is_some() {
        "left_eye"
    } else {
        "window"
    };
    // Share a screenshot already requested by video, photo or a test.
    // Bevy can only satisfy one readback per target in a frame.
    let existing = shots
        .iter()
        .find(|(_, s)| s.0.normalize(window).as_ref() == Some(&target));
    // The automatic screenshot exits a few frames after its readback.
    // During that drain (and video capture), only use an existing request.
    let entity = match existing {
        Some((e, _)) => e,
        None if draining || run.video.is_some() => return,
        None => commands.spawn(shot).id(),
    };
    let marker = Arc::new(());
    let prior = (state.pending.len() >= slots).then(|| state.pending[0].clone());
    state.pending.push(Arc::downgrade(&marker));
    let mut pending = Some(marker);
    state.schedule(recording.generation(), now, period, video.is_some());
    let request = Arc::new(Readback {
        entity,
        picture: recording.picture(frame.0, origin),
        meta: source.meta(),
        video_size: video.map(|(_, size)| size),
    });
    *run.last.0.lock().unwrap() = Some(request.clone());
    commands.entity(entity).observe(
        move |event: On<ScreenshotCaptured>, last: Res<LastReadback>| {
            let Some(pending) = pending.take() else {
                return;
            };
            let _ = last.0.lock().unwrap().take_if(|r| r.entity == entity);
            if prior.as_ref().is_some_and(|p| p.strong_count() > 0) {
                return;
            }
            request.submit(event.image.clone(), pending);
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn video_preserves_the_aspect_ratio_without_upscaling() {
        for (w, h, expected) in [
            (640, 360, (320, 180)),
            (352, 704, (160, 320)),
            (256, 256, (256, 256)),
        ] {
            let bytes = video_jpeg(image::DynamicImage::new_rgba8(w, h), 320).unwrap();
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), expected);
        }
    }

    #[test]
    fn capture_rate_survives_jitter_stalls_and_new_leases() {
        let mut state = Capture::default();
        let t = Instant::now();
        let dt = Duration::from_millis(50);
        state.schedule(1, t, dt, true);
        state.schedule(1, t + dt + Duration::from_millis(7), dt, true);
        assert_eq!(state.next, Some((1, t + dt * 2)));
        state.schedule(1, t + dt * 30, dt, true);
        assert_eq!(state.next, Some((1, t + dt * 31)));
        state.schedule(2, t + dt * 31, dt, false);
        assert_eq!(state.next, Some((2, t + dt * 32)));
    }

    #[test]
    fn the_recorder_keeps_the_log_panel() {
        use bevy::log::{tracing, tracing_subscriber::prelude::*};
        let panel = ocw_ui::log_ring::layer(&mut App::new());
        let subscriber = bevy::log::tracing_subscriber::registry().with(with_recorder(panel));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("diagnostic panel test message");
        });
        let tail = ocw_ui::log_ring::tail(ocw_ui::log_ring::KEPT, 0);
        assert_eq!(
            tail.lines
                .iter()
                .filter(|s| s.contains("diagnostic panel test message"))
                .count(),
            1
        );
    }

    #[test]
    fn the_renderer_can_deliver_during_desktop_shutdown() {
        let (sender, receiver) = mpsc::channel();
        let mut app = App::new();
        app.insert_resource(CapturedScreenshots(Arc::new(Mutex::new(receiver))));
        let finish = install(&mut app);
        drop(app);
        assert!(sender.send((Entity::PLACEHOLDER, Image::default())).is_ok());
        finish();
        assert!(
            sender
                .send((Entity::PLACEHOLDER, Image::default()))
                .is_err()
        );
    }

    #[test]
    fn the_last_image_must_belong_to_the_requested_screenshot() {
        let (sender, receiver) = mpsc::channel();
        let receiver = CapturedScreenshots(Arc::new(Mutex::new(receiver)));
        let target = Entity::from_raw_u32(7).unwrap();
        sender
            .send((Entity::PLACEHOLDER, Image::default()))
            .unwrap();
        let mut wanted = Image::default();
        wanted.texture_descriptor.size.width = 3;
        sender.send((target, wanted)).unwrap();
        drop(sender);
        assert_eq!(final_image(&receiver, target).unwrap().width(), 3);
        assert!(final_image(&receiver, target).is_none());
    }
}
