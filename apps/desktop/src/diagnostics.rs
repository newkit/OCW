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
use ocw_render::autoshot::ShotSource;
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
    gpu_cursor: Option<Instant>,
    previous: Option<Instant>,
    network: Option<Instant>,
    compile_ms: Option<f64>,
}

#[allow(clippy::too_many_arguments)] // Bevy system
fn sample(
    mut state: Local<Sample>,
    frame: Res<FrameCount>,
    time: Res<Time>,
    adapter: Option<Res<RenderAdapterInfo>>,
    diagnostics: Res<DiagnosticsStore>,
    perf: Res<ocw_ui::perf::Perf>,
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
        recording.event(
            "renderer",
            json!({
                "build": crate::build_id(),
                "adapter": adapter.as_ref().map(|a| a.name.as_str()),
                "backend": adapter.as_ref().map(|a| format!("{:?}", a.backend)),
                "device": adapter.as_ref().map(|a| format!("{:?}", a.device_type)),
                "size_px": window.single().ok().map(Window::physical_size).map(|s| [s.x, s.y]),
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
    recording.event(
        "frame",
        json!({
            "frame": frame.0,
            "dt_ms": previous.map(|t| now.duration_since(t).as_secs_f64()*1000.),
            "game_ms": time.delta_secs_f64()*1000.,
            "riders": recent.map(|f| f.s.riders),
            "stream_ms": recent.map(|f| f.s.stream_ms),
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
    last: Option<(u64, Instant)>,
    // The observer and the worker own this marker until the request is
    // finished, skipped or dropped. Never queue a second full-size image.
    pending: Weak<()>,
}

type Pending = (Without<Capturing>, Without<Captured>);

struct Readback {
    entity: Entity,
    picture: ocw_diagnostics::Picture,
    meta: ocw_render::stamp::ShotMeta,
}

impl Readback {
    fn submit(&self, image: Image, pending: Arc<()>) {
        let meta = self.meta.clone();
        self.picture.submit(move || {
            let _pending = pending;
            let rgb = image
                .try_into_dynamic()
                .map_err(|e| e.to_string())?
                .into_rgb8();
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
    let ms = recording.frame_ms();
    if ms == 0
        || !run.exit.is_empty()
        || state.last.is_some_and(|(g, t)| {
            g == recording.generation() && t.elapsed() < Duration::from_millis(u64::from(ms))
        })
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
    if !draining && state.pending.upgrade().is_some() {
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
    let prior = std::mem::replace(&mut state.pending, Arc::downgrade(&marker));
    let mut pending = Some(marker);
    state.last = Some((recording.generation(), Instant::now()));
    let request = Arc::new(Readback {
        entity,
        picture: recording.picture(frame.0, origin),
        meta: source.meta(),
    });
    *run.last.0.lock().unwrap() = Some(request.clone());
    commands.entity(entity).observe(
        move |event: On<ScreenshotCaptured>, last: Res<LastReadback>| {
            let Some(pending) = pending.take() else {
                return;
            };
            let _ = last.0.lock().unwrap().take_if(|r| r.entity == entity);
            if prior.upgrade().is_some() {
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
