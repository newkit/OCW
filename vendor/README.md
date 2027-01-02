# Vendored crates

Third-party crates kept in the tree because OCW needs a version that is not
published. They form their own Cargo workspace (`vendor/Cargo.toml`); the
root workspace excludes this directory, so its clippy / fmt rules do not
apply to upstream code.

| Crate | Origin | Version | Licence | Our changes |
|---|---|---|---|---|
| `bevy_mod_xr` | <https://github.com/awtterpip/bevy_oxr> (crates.io `bevy_mod_xr` 0.6.0) | 0.6.0 → `0.6.0-ocw.1` | MIT OR Apache-2.0 | Ported from Bevy 0.19 to Bevy 0.20.1 (spec §14 Phase 11 X1, Q3 variant A); clean manifest on our pinned Bevy crates |
| `bevy_mod_openxr` | <https://github.com/awtterpip/bevy_oxr> (crates.io `bevy_mod_openxr` 0.6.0) | 0.6.0 → `0.6.0-ocw.1` | MIT OR Apache-2.0 | Ported from Bevy 0.19 / wgpu 29 to Bevy 0.20.1 / wgpu 30.0.1 (spec §14 Phase 11 X1, Q3 variant A); clean manifest |

| `bevy_render` | <https://github.com/bevyengine/bevy> (crates.io `bevy_render` 0.20.1) | 0.20.1 (same version: `[patch.crates-io]` in the root `Cargo.toml`) | MIT OR Apache-2.0 | `render_resource/pipeline_cache.rs` only (spec 14 Phase 10, 10G *Bisecting a phone's crash*): `PipelineCache::compile_budget` (at most N pipelines start compiling per frame, the oldest first; a pipeline waiting for a shader or import does not count) and `PipelineCache::compile_log` (a callback with each attempt's label, shader, ms and outcome, `PipelineCompileReport`). Both `None` by default: Bevy's behaviour. And (v12.15, spec 14I *The start on a standalone headset*) `PipelineCache::compile_slice` with `may_compile` (with a budget, no further pipeline starts in a frame whose compiles took that long already; `None` by default). And (v6.77) `render_resource/gpu_allocated.rs` with a counted field in `Texture` and `Buffer` (`texture.rs`, `buffer.rs`): the bytes of every texture and buffer made through the wrappers while it lives (`gpu_allocated()`, for the browser's page log; no change of behaviour). And (v10.17, spec 14 Phase 10, 10G *Draws by kind*) `mesh/allocator.rs`: without storage buffers (WebGL 2) a mesh gets its own metadata uniform buffer only when a shader reads it – compressed positions or UV ranges (`metadata_needed`); plain `Float32x3` meshes use the fallback slab, so `prepare_mesh_bind_groups` no longer makes four bind groups per mesh each frame. And (v-next, spec 11.4.2 *Render counters*) `render_phase/draw_count.rs` with a counter in `TrackedRenderPass` (`draw_state.rs`; its class set from the pass's label in `renderer/render_context.rs`): every draw command a tracked pass records, by class (main view / shadow / other), as commands and the draws they stand for, summed per frame (`draw_count::finish_frame`, `last`; no change of behaviour). And (v-next, spec 11.4.2 *Upload pacing*) `mesh/upload_count.rs`: what a frame uploads – meshes and their bytes, slabs made or grown and the bytes copied for it, the allocator's time (`mesh/allocator.rs`, `mesh/slab_allocator.rs`), texture bytes (`texture/gpu_image.rs`) – and `slab_uses()`, the slabs with their size and use by layout (no change of behaviour). And (v-next, spec 11.4.2 *GPU pass times*) `diagnostic/gpu_frames.rs` with changes in `diagnostic/internal.rs` and `renderer/render_context.rs`: with a `DiagnosticsRecorder` tracked render passes are timed at their boundaries (also on WebGPU and Metal), raw passes there between two empty passes around their render system, every frame's times are kept with the app's frame number, unwritten timestamps give no time, no pipeline statistics (nothing changes without the `RenderDiagnosticsPlugin`). And (v-next, spec 4.6.7) `globals.rs` / `globals.wesl`: `SceneGlobals`, 64 vectors of the app's own in the globals every view binds (`globals.scene`; zeros where the app sets none). Drop the patch when upstream has an equivalent |
| `bevy_ecs` | crates.io `bevy_ecs` 0.20.1 | 0.20.1 (`[patch.crates-io]`) | MIT OR Apache-2.0 | `archetype.rs` only (v-next, spec 14 Phase 10, 10G *Where a phone's memory goes*): `Edges::insert_bundle` holds its entries as boxes. Every archetype has an array with a slot per bundle, nearly all empty: 4 bytes a slot in the browser instead of 32 (35 MB of a ride). No change of behaviour. The examples are left out |
| `bevy_text` | crates.io `bevy_text` 0.20.1 | 0.20.1 (`[patch.crates-io]`) | MIT OR Apache-2.0 | `font_atlas.rs` only (v-next, the same section): a font atlas starts at 64 pixels and is doubled in place up to 512 before a second one is made (`GrowingAtlasBuilder`; needs `guillotiere`, which `bevy_image` uses already); published, every font size takes 512 x 512 at once, on the heap and on the GPU. The glyphs, their places in the text and the number of atlases are the same |
| `bevy_pbr` | crates.io `bevy_pbr` 0.20.1 | 0.20.1 (`[patch.crates-io]`) | MIT OR Apache-2.0 | `render/mesh_view_bindings.rs` / `.wesl` and `render/mesh.rs` add `AppViewTexture` (spec 4.6.7), one 3D texture and its sampler in the bind group of every view (bindings 39 and 40, shader def `APP_VIEW_TEXTURE`). The app inserts it before `MeshPipelineSystems` in `RenderStartup`. In `render/shadows.wesl`, desktop rides can select a four-read sun filter beyond the first cascade or a hardware comparison through `globals.scene[1].w`. A zero value keeps the upstream filter. One picture of the documentation is left out |
| `offset-allocator` | <https://github.com/pcwalton/offset-allocator> (crates.io 0.2.0) | 0.2.0 (`[patch.crates-io]`) | MIT | `lib.rs` only (v-next, the same section): the node table and the free list grow as they are used (published: 4 MB per allocator at once; every mesh slab has one). The same offsets in the same order |

In `bevy_render`, `texture/texture_cache.rs` lets an intermittent camera
defer the eviction of selected idle targets for one cleanup (spec 14
Phase 4, workshop scene). Each texture still ages and becomes available
at the end of the frame. The next normal cleanup uses the original
three-frame limit. The workshop requests reuse between ride pictures
and only for layered depth maps during a brief visit to a panel. It
stops after three seconds without a ride picture.

`bevy_render` also writes the common native terrain, road and building
vertex layouts in one pass into each staging buffer (`mesh/allocator.rs`
and `mesh/vertex_copy.rs`, spec 11.4.2 *Upload pacing*). The bytes and
allocation sizes stay the same. Small uploads, other layouts and the
browser use Bevy's original writer.

`bevy_render`, `bevy_ecs`, `bevy_text`, `bevy_pbr` and `offset-allocator` are used by the
main workspace through the patch (they are not members of
`vendor/Cargo.toml`'s workspace). The first commit that added them holds the sources exactly as published on
crates.io; `git diff` against it shows the port. Check the port with

```bash
cd vendor && CARGO_TARGET_DIR=../target cargo check --workspace --examples
```
