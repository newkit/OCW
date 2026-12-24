use crate::{
    extract_resource::ExtractResource,
    render_resource::{ShaderType, UniformBuffer},
    renderer::{RenderDevice, RenderQueue},
    Extract, ExtractSchedule, GpuResourceAppExt, Render, RenderApp, RenderSystems,
};
use bevy_app::{App, Plugin};
use bevy_diagnostic::FrameCount;
use bevy_ecs::prelude::*;
use bevy_math::Vec4;
use bevy_reflect::prelude::*;
use bevy_shader::load_shader_library;
use bevy_time::Time;

pub struct GlobalsPlugin;

impl Plugin for GlobalsPlugin {
    fn build(&self, app: &mut App) {
        load_shader_library!(app, "globals.wesl");
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .init_gpu_resource::<GlobalsBuffer>()
                .init_resource::<Time>()
                .init_resource::<SceneGlobals>()
                .add_systems(
                    ExtractSchedule,
                    (extract_frame_count, extract_time, extract_scene_globals),
                )
                .add_systems(
                    Render,
                    prepare_globals_buffer.in_set(RenderSystems::PrepareResources),
                );
        }
    }
}

fn extract_frame_count(mut commands: Commands, frame_count: Extract<Res<FrameCount>>) {
    commands.insert_resource(**frame_count);
}

fn extract_time(mut commands: Commands, time: Extract<Res<Time>>) {
    commands.insert_resource(**time);
}

/// OCW: values of the app's own for the shaders of every view, beside the time
/// (`globals.scene`). An app that sets none gets zeros.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct SceneGlobals(pub [Vec4; SCENE_GLOBALS]);

impl Default for SceneGlobals {
    fn default() -> Self {
        Self([Vec4::ZERO; SCENE_GLOBALS])
    }
}

/// OCW: how many vectors [`SceneGlobals`] has (`globals.wesl`).
pub const SCENE_GLOBALS: usize = 64;

fn extract_scene_globals(
    mut scene: ResMut<SceneGlobals>,
    now: Extract<Option<Res<SceneGlobals>>>,
) {
    if let Some(now) = now.as_deref() {
        *scene = *now;
    }
}

/// Contains global values useful when writing shaders.
/// Contains values related to time, and the app's own.
#[derive(Clone, Resource, ExtractResource, Reflect, ShaderType)]
#[reflect(Resource, Default, Clone)]
#[extract_app(RenderApp)]
pub struct GlobalsUniform {
    /// The time since startup in seconds.
    /// Wraps to 0 after 1 hour.
    time: f32,
    /// The delta time since the previous frame in seconds
    delta_time: f32,
    /// Frame count since the start of the app.
    /// It wraps to zero when it reaches `u32::MAX`.
    frame_count: u32,
    /// WebGL2 structs must be 16 byte aligned.
    #[cfg(all(feature = "webgl", target_arch = "wasm32", not(feature = "webgpu")))]
    _webgl2_padding: f32,
    /// OCW: [`SceneGlobals`].
    scene: [Vec4; SCENE_GLOBALS],
}

impl Default for GlobalsUniform {
    fn default() -> Self {
        Self {
            time: 0.0,
            delta_time: 0.0,
            frame_count: 0,
            #[cfg(all(feature = "webgl", target_arch = "wasm32", not(feature = "webgpu")))]
            _webgl2_padding: 0.0,
            scene: SceneGlobals::default().0,
        }
    }
}

/// The buffer containing the [`GlobalsUniform`]
#[derive(Resource, Default)]
pub struct GlobalsBuffer {
    pub buffer: UniformBuffer<GlobalsUniform>,
}

fn prepare_globals_buffer(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut globals_buffer: ResMut<GlobalsBuffer>,
    time: Res<Time>,
    frame_count: Res<FrameCount>,
    scene: Res<SceneGlobals>,
) {
    let buffer = globals_buffer.buffer.get_mut();
    buffer.time = time.elapsed_secs_wrapped();
    buffer.delta_time = time.delta_secs();
    buffer.frame_count = frame_count.0;
    buffer.scene = scene.0;

    globals_buffer
        .buffer
        .write_buffer(&render_device, &render_queue);
}
