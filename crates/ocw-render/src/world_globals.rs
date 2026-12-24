//! The world globals (spec 11.4.2 *World globals*, realism plan O5): the values
//! every world material shares – the camera's focus and the close plants'
//! radii, the weather, the wind, the season, the terrain shadow's transform
//! – in **one uniform buffer** that all of them bind (binding
//! [`BINDING`]), so a new value costs one small buffer write.
//!
//! Before, each material had its own copy: a frame in which the camera moved
//! changed every tree material and a weather change every road, terrain,
//! house and tree material. A changed material is cloned into the render
//! world, gets new buffers and a new bind group, and every entity drawn with
//! it is specialised and queued again.
//!
//! **How it reaches the shaders.** A system writes its field of
//! [`WorldGlobals`] (main world); [`extract`] writes the buffer when a value
//! differs from the last one written. The buffer is made once and never
//! replaced, so the materials' bind groups stay valid. [`WithGlobals`] adds
//! the binding to a material extension; `world_globals.wesl` declares it
//! (`world`).
//!
//! **A uniform buffer, on every platform.** A storage buffer would leave out
//! WebGL 2, and a data texture would cost it a texture unit. The binding
//! takes the place of the terrain shadow's own uniform (120), so no material
//! has a uniform buffer more than before (WebGL 2 guarantees only 12 a
//! stage, and Bevy's view alone uses 8).
//!
//! **A new shared value** (a colour grade, the sky's colours …) gets a field
//! here and in `world_globals.wesl`, in the same order; the test
//! `the_shader_has_the_same_fields` compares them. Only values that are the
//! same for every material and every view belong here.

use bevy::ecs::system::SystemParamItem;
use bevy::ecs::system::lifetimeless::SRes;
use bevy::material::descriptor::{BindGroupLayoutDescriptor, RenderPipelineDescriptor};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline};
use bevy::prelude::*;
use bevy::render::render_resource::encase::UniformBuffer;
use bevy::render::render_resource::{
    AsBindGroup, AsBindGroupError, BindGroupBuilder, BindGroupLayout, BindGroupLayoutEntry,
    BindingType, Buffer, BufferBindingType, BufferInitDescriptor, BufferUsages, SamplerBindingType,
    ShaderStages, ShaderType, SpecializedMeshPipelineError, TextureViewDimension,
    UnpreparedBindingResource,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::{Extract, ExtractSchedule, RenderApp, RenderStartup};
use bevy::shader::ShaderRef;

use crate::light_grid::{LightGridUniform, gpu};
use crate::terrain_shadow::TerrainShadowUniform;

/// The binding in the material's bind group (`world_globals.wesl`).
pub const BINDING: u32 = 120;

/// The values every world material shares (`world_globals.wesl`'s `World`,
/// field by field).
#[derive(Resource, Debug, Clone, Copy, PartialEq, ShaderType)]
pub struct WorldGlobals {
    /// The mountains' shadow: the texture's transform, the patterns' frame
    /// and what wet surfaces mirror ([`crate::terrain_shadow`]).
    pub shadow: TerrainShadowUniform,
    /// The weather ([`crate::weather::surface_uniform`]): x wetness, y
    /// puddles, z snow cover, w wind sway.
    pub weather: Vec4,
    /// x / z the wind's direction (scene axes), y how much the trees sway
    /// (0–1), w snow on the crowns (0–1).
    pub wind: Vec4,
    /// The water's ripples ([`crate::water::wind_params`]): x their
    /// strength, y the wind (m/s), z the direction it blows to (rad), w the
    /// reflection's strength.
    pub water: Vec4,
    /// The drawn sky for what mirrors it ([`crate::sky_dome::DrawnSky`]; as
    /// displayed, linear): rgb over the hills away from the sun, w: 1
    /// on, 0 off (the fog's colour stands in for the sky) …
    pub sky_away: Vec4,
    /// … rgb below the sun, w the x of the unit vector towards it across the
    /// ground …
    pub sky_sun: Vec4,
    /// … rgb high up, w that vector's z.
    pub sky_high: Vec4,
    /// xyz: the camera's focus (the rider's head); w: where the sight fade
    /// ends before it, negative: no focus ([`crate::see_through`]).
    pub focus: Vec4,
    /// The close level of the plants ([`crate::close_plants`]): x, y the
    /// camera across the ground (x, z), z the close radius, w the shadow
    /// radius (m; 0: off).
    pub close: Vec4,
    /// The ambient light by where a surface faces, as shares of the flat
    /// ambient light ([`crate::hemisphere`]): from the sky above …
    pub sky_light: Vec4,
    /// … from the ground below, without the sun …
    pub ground_light: Vec4,
    /// … and what the sun on the ground adds to it.
    pub ground_sun: Vec4,
    /// The season ([`crate::season::terrain_uniform`]): altitude ramps of
    /// the snow, the grass and the degree days, and the crop calendars.
    pub season: [Vec4; 10],
    /// Where the light grid is and how bright its numbers count
    /// ([`crate::light_grid`]; its texture is bound beside this buffer).
    pub grid: LightGridUniform,
}

impl Default for WorldGlobals {
    fn default() -> Self {
        Self {
            shadow: TerrainShadowUniform::default(),
            weather: Vec4::ZERO,
            wind: Vec4::new(1.0, 0.0, 0.0, 0.0),
            water: Vec4::new(1.0, 3.0, 0.6, 1.0),
            sky_away: Vec4::ZERO,
            sky_sun: Vec4::ZERO,
            sky_high: Vec4::ZERO,
            focus: crate::see_through::focus_uniform(None),
            close: Vec4::ZERO,
            sky_light: Vec3::ONE.extend(0.0),
            ground_light: Vec3::ONE.extend(0.0),
            ground_sun: Vec4::ZERO,
            season: [Vec4::ZERO; 10],
            grid: LightGridUniform::default(),
        }
    }
}

impl WorldGlobals {
    /// The buffer's bytes.
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = UniformBuffer::new(Vec::new());
        b.write(self).expect("a uniform of vectors");
        b.into_inner()
    }
}

/// The one buffer the materials bind (render world).
#[derive(Resource)]
pub struct WorldGlobalsBuffer {
    buffer: Buffer,
    /// What it holds.
    written: WorldGlobals,
}

fn make_buffer(mut commands: Commands, device: Res<RenderDevice>) {
    let written = WorldGlobals::default();
    commands.insert_resource(WorldGlobalsBuffer {
        buffer: device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("world globals"),
            contents: &written.bytes(),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        }),
        written,
    });
}

/// Writes the frame's values into the buffer when one changed.
fn extract(
    now: Extract<Option<Res<WorldGlobals>>>,
    buffer: Option<ResMut<WorldGlobalsBuffer>>,
    queue: Res<RenderQueue>,
) {
    let (Some(now), Some(mut buffer)) = (now.as_deref(), buffer) else {
        return;
    };
    if buffer.written != *now {
        queue.write_buffer(&buffer.buffer, 0, &now.bytes());
        buffer.written = *now;
    }
}

/// Before every material that binds the globals.
pub struct WorldGlobalsPlugin;

impl Plugin for WorldGlobalsPlugin {
    fn build(&self, app: &mut App) {
        bevy::shader::load_shader_library!(app, "world_globals.wesl");
        app.init_resource::<WorldGlobals>();
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render
                .add_systems(RenderStartup, make_buffer)
                .add_systems(ExtractSchedule, extract);
        }
    }
}

/// The material extension `E` with the world globals bound beside its own
/// bindings. Derefs to `E`.
#[derive(Asset, TypePath, Debug, Clone, Default, Deref, DerefMut)]
pub struct WithGlobals<E: MaterialExtension>(pub E);

impl<E: MaterialExtension> From<E> for WithGlobals<E> {
    fn from(e: E) -> Self {
        Self(e)
    }
}

/// The binding's layout.
fn layout_entry() -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding: BINDING,
        visibility: ShaderStages::VERTEX_FRAGMENT,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: Some(WorldGlobals::min_size()),
        },
        count: None,
    }
}

impl<E: MaterialExtension> AsBindGroup for WithGlobals<E> {
    type Data = E::Data;
    type Param = (
        SRes<WorldGlobalsBuffer>,
        Option<SRes<gpu::GridTexture>>,
        E::Param,
    );

    fn label() -> &'static str {
        E::label()
    }

    fn bind_group_data(&self) -> Self::Data {
        self.0.bind_group_data()
    }

    fn build_bind_group(
        &self,
        layout: &BindGroupLayout,
        render_device: &RenderDevice,
        (globals, grid, inner): &mut SystemParamItem<'_, '_, Self::Param>,
        _force_no_bindless: bool,
        output: &mut BindGroupBuilder,
    ) -> Result<(), AsBindGroupError> {
        self.0
            .build_bind_group(layout, render_device, inner, true, output)?;
        output.push((
            BINDING,
            UnpreparedBindingResource::Buffer(globals.buffer.clone()),
        ));
        // There exactly where the layout has it ([`crate::light_grid::supported`]).
        if let Some(grid) = grid {
            output.push((
                gpu::TEXTURE,
                UnpreparedBindingResource::TextureView(TextureViewDimension::D3, grid.view.clone()),
            ));
            output.push((
                gpu::SAMPLER,
                UnpreparedBindingResource::Sampler(
                    SamplerBindingType::Filtering,
                    grid.sampler.clone(),
                ),
            ));
        }
        Ok(())
    }

    fn bind_group_layout_entries(
        render_device: &RenderDevice,
        _force_no_bindless: bool,
    ) -> Vec<BindGroupLayoutEntry> {
        let mut entries = E::bind_group_layout_entries(render_device, true);
        entries.push(layout_entry());
        if crate::light_grid::supported(render_device) {
            entries.extend(gpu::layout_entries());
        }
        entries
    }
}

/// The fragment shader reads the light grid where its texture is bound.
fn read_light_grid(d: &mut RenderPipelineDescriptor) {
    let bound = |l: &BindGroupLayoutDescriptor| l.entries.iter().any(|e| e.binding == gpu::TEXTURE);
    if d.layout.iter().any(bound)
        && let Some(f) = d.fragment.as_mut()
    {
        f.shader_defs.push(gpu::SHADER_DEF.into());
    }
}

impl<E: MaterialExtension> MaterialExtension for WithGlobals<E> {
    fn vertex_shader() -> ShaderRef {
        E::vertex_shader()
    }
    fn fragment_shader() -> ShaderRef {
        E::fragment_shader()
    }
    fn alpha_mode() -> Option<AlphaMode> {
        E::alpha_mode()
    }
    fn enable_prepass() -> bool {
        E::enable_prepass()
    }
    fn enable_shadows() -> bool {
        E::enable_shadows()
    }
    fn enable_oit() -> bool {
        E::enable_oit()
    }
    fn prepass_vertex_shader() -> ShaderRef {
        E::prepass_vertex_shader()
    }
    fn prepass_fragment_shader() -> ShaderRef {
        E::prepass_fragment_shader()
    }
    fn deferred_vertex_shader() -> ShaderRef {
        E::deferred_vertex_shader()
    }
    fn deferred_fragment_shader() -> ShaderRef {
        E::deferred_fragment_shader()
    }
    fn specialize(
        pipeline: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        read_light_grid(descriptor);
        E::specialize(
            pipeline,
            descriptor,
            layout,
            MaterialExtensionKey {
                mesh_key: key.mesh_key,
                bind_group_data: key.bind_group_data,
            },
        )
    }
}

#[cfg(test)]
#[path = "world_globals/tests.rs"]
mod tests;
