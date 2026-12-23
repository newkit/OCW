# Vendored crates

Third-party crates kept in the tree because OCW needs a version that is not
published. They form their own Cargo workspace (`vendor/Cargo.toml`); the
root workspace excludes this directory, so its clippy / fmt rules do not
apply to upstream code.

| Crate | Origin | Version | Licence | Our changes |
|---|---|---|---|---|
| `bevy_mod_xr` | <https://github.com/awtterpip/bevy_oxr> (crates.io `bevy_mod_xr` 0.6.0) | 0.6.0 → `0.6.0-ocw.1` | MIT OR Apache-2.0 | Ported from Bevy 0.19 to Bevy 0.20.1 (spec §14 Phase 11 X1, Q3 variant A); clean manifest on our pinned Bevy crates |
| `bevy_mod_openxr` | <https://github.com/awtterpip/bevy_oxr> (crates.io `bevy_mod_openxr` 0.6.0) | 0.6.0 → `0.6.0-ocw.1` | MIT OR Apache-2.0 | Ported from Bevy 0.19 / wgpu 29 to Bevy 0.20.1 / wgpu 30.0.1 (spec §14 Phase 11 X1, Q3 variant A); clean manifest |

| `bevy_render` | <https://github.com/bevyengine/bevy> (crates.io `bevy_render` 0.20.1) | 0.20.1 (same version: `[patch.crates-io]` in the root `Cargo.toml`) | MIT OR Apache-2.0 | `render_resource/pipeline_cache.rs` only (spec 14 Phase 10, 10G *Bisecting a phone's crash*): `PipelineCache::compile_budget` (at most N pipelines start compiling per frame, the oldest first; a pipeline waiting for a shader or import does not count) and `PipelineCache::compile_log` (a callback with each attempt's label, shader, ms and outcome, `PipelineCompileReport`). Both `None` by default: Bevy's behaviour. And (v6.77) `render_resource/gpu_allocated.rs` with a counted field in `Texture` and `Buffer` (`texture.rs`, `buffer.rs`): the bytes of every texture and buffer made through the wrappers while it lives (`gpu_allocated()`, for the browser's page log; no change of behaviour). And (v10.17, spec 14 Phase 10, 10G *Draws by kind*) `mesh/allocator.rs`: without storage buffers (WebGL 2) a mesh gets its own metadata uniform buffer only when a shader reads it – compressed positions or UV ranges (`metadata_needed`); plain `Float32x3` meshes use the fallback slab, so `prepare_mesh_bind_groups` no longer makes four bind groups per mesh each frame. And (v-next, spec 11.4.2 *Render counters*) `render_phase/draw_count.rs` with a counter in `TrackedRenderPass` (`draw_state.rs`; its class set from the pass's label in `renderer/render_context.rs`): every draw command a tracked pass records, by class (main view / shadow / other), as commands and the draws they stand for, summed per frame (`draw_count::finish_frame`, `last`; no change of behaviour). And (v-next, spec 11.4.2 *Upload pacing*) `mesh/upload_count.rs`: what a frame uploads – meshes and their bytes, slabs made or grown and the bytes copied for it, the allocator's time (`mesh/allocator.rs`, `mesh/slab_allocator.rs`), texture bytes (`texture/gpu_image.rs`) – and `slab_uses()`, the slabs with their size and use by layout (no change of behaviour). And (v-next, spec 11.4.2 *GPU pass times*) `diagnostic/gpu_frames.rs` with changes in `diagnostic/internal.rs` and `renderer/render_context.rs`: with a `DiagnosticsRecorder` tracked render passes are timed at their boundaries (also on WebGPU and Metal), raw passes there between two empty passes around their render system, every frame's times are kept with the app's frame number, unwritten timestamps give no time, no pipeline statistics (nothing changes without the `RenderDiagnosticsPlugin`). Drop the patch when upstream has an equivalent |

`bevy_render` is used by the main workspace through the patch (it is not a
member of `vendor/Cargo.toml`'s workspace). The first commit that added them holds the sources exactly as published on
crates.io; `git diff` against it shows the port. Check the port with

```bash
cd vendor && CARGO_TARGET_DIR=../target cargo check --workspace --examples
```
