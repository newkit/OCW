//! The 3D views wait for Bevy's shader library (spec 14 Phase 10, 10G
//! *Pipelines under the cover*; the page log of 2026-12-16).
//!
//! Bevy 0.20 loads the WESL module `bevy_pbr::render::mesh_bindings` last
//! (`MeshRenderPlugin::finish`: its shader defs depend on the GPU's
//! limits), and in the browser the embedded shaders arrive one by one
//! over the first second of frames. Every mesh pipeline imports that
//! module, so none can compile before it is there. Our own shaders
//! (`far.wesl`, `curved.wesl`, `see_through.wesl`, `spray.wesl`, …) often
//! arrive first: a pipeline queued with one of them then fails to resolve
//! the import, Bevy logs `Shader … has an unresolved import: error: module
//! not found: bevy_pbr::render::mesh_bindings (no shader registered for
//! this module path)` once per shader, and retries the WESL compile every
//! other frame until the module comes – a frightening line in the page
//! log, and wasted composes on the page's thread at the start.
//!
//! So, until the module is in [`Assets<Shader>`] ([`ShaderLibrary::ready`]),
//! every 3D camera without render layers of its own sees only
//! [`HOLD_LAYER`], where nothing stands: no mesh pipeline is queued for
//! it, and nothing could have been drawn anyway. The warm-up's specimens
//! (`crate::warmup`) wait for it too. Once the module is there the
//! cameras get their view back the same frame.

use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::shader::ShaderImport;

/// The module every mesh pipeline imports, loaded last by Bevy.
pub const MESH_BINDINGS: &str = "bevy_pbr::render::mesh_bindings";

/// The render layer a held camera sees: nothing is ever put on it.
pub const HOLD_LAYER: usize = 29;

/// Whether Bevy's shader library is in.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct ShaderLibrary {
    /// [`MESH_BINDINGS`] is loaded: mesh pipelines can compile.
    pub ready: bool,
    /// Frames it took (the page log's line).
    pub frames: u32,
}

/// A camera this module holds (it had no render layers of its own).
#[derive(Component, Debug)]
pub struct HeldView;

/// The module path a shader registers (a WESL shader from
/// `embedded://bevy_pbr/render/mesh_bindings.wesl` registers
/// `bevy_pbr::render::mesh_bindings`).
pub fn registers(shader: &Shader, module: &str) -> bool {
    matches!(&shader.import_path, ShaderImport::Custom(p) if p == module)
}

pub struct ShaderLibraryPlugin;

impl Plugin for ShaderLibraryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ShaderLibrary>()
            .add_systems(PostUpdate, hold_views.before(TransformSystems::Propagate));
    }
}

/// A 3D camera without render layers of its own, not held yet.
type Unheld = (With<Camera3d>, Without<RenderLayers>, Without<HeldView>);

fn hold_views(
    mut commands: Commands,
    mut lib: ResMut<ShaderLibrary>,
    shaders: Option<Res<Assets<Shader>>>,
    unheld: Query<Entity, Unheld>,
    held: Query<Entity, With<HeldView>>,
) {
    if lib.ready {
        return;
    }
    lib.frames += 1;
    // Without a renderer (headless tests) there is nothing to wait for.
    lib.ready = shaders.is_none_or(|s| s.iter().any(|(_, s)| registers(s, MESH_BINDINGS)));
    if lib.ready {
        for e in &held {
            commands.entity(e).remove::<(HeldView, RenderLayers)>();
        }
        info!(
            "shader library in after {} frames: the 3D views draw",
            lib.frames
        );
        return;
    }
    for e in &unheld {
        commands
            .entity(e)
            .insert((HeldView, RenderLayers::layer(HOLD_LAYER)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Shader>()
            .add_plugins(ShaderLibraryPlugin);
        app
    }

    /// Regression (the page log of 2026-12-16, Liechtenstein: Vaduz –
    /// Malbun): the 3D camera sees nothing until Bevy's mesh bindings are
    /// loaded, then its own view again – and a camera with render layers
    /// of its own (the globe) is never touched.
    #[test]
    fn cameras_wait_for_the_mesh_bindings() {
        let mut app = app();
        let cam = app.world_mut().spawn(Camera3d::default()).id();
        let globe = app
            .world_mut()
            .spawn((Camera3d::default(), RenderLayers::layer(3)))
            .id();
        for _ in 0..3 {
            app.update();
        }
        let w = app.world();
        assert!(!w.resource::<ShaderLibrary>().ready);
        assert_eq!(
            w.get::<RenderLayers>(cam),
            Some(&RenderLayers::layer(HOLD_LAYER))
        );
        assert_eq!(w.get::<RenderLayers>(globe), Some(&RenderLayers::layer(3)));
        // Another shader comes: still waiting.
        // (The handles are kept, as Bevy keeps its library's.)
        let _other = app
            .world_mut()
            .resource_mut::<Assets<Shader>>()
            .add(Shader::from_wesl(
                "fn f() {}",
                "embedded://bevy_pbr/render/mesh_view_bindings.wesl",
            ));
        app.update();
        assert!(!app.world().resource::<ShaderLibrary>().ready);
        // The mesh bindings come.
        let s = Shader::from_wesl("fn g() {}", "embedded://bevy_pbr/render/mesh_bindings.wesl");
        assert!(registers(&s, MESH_BINDINGS));
        let _bindings = app.world_mut().resource_mut::<Assets<Shader>>().add(s);
        app.update();
        app.update();
        let w = app.world();
        assert!(w.resource::<ShaderLibrary>().ready);
        assert!(w.get::<RenderLayers>(cam).is_none());
        assert!(w.get::<HeldView>(cam).is_none());
        assert_eq!(w.get::<RenderLayers>(globe), Some(&RenderLayers::layer(3)));
        // A camera spawned later is not held.
        let late = app.world_mut().spawn(Camera3d::default()).id();
        app.update();
        assert!(app.world().get::<RenderLayers>(late).is_none());
    }

    /// The full paths a WESL file imports (`import a::b::{c, d::e};` →
    /// `a::b::c`, `a::b::d::e`), comments skipped.
    pub(crate) fn wesl_imports(src: &str) -> Vec<String> {
        let text: String = src
            .lines()
            .map(|l| l.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = Vec::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find("import ") {
            let starts_line = rest[..at].trim_end_matches([' ', '\t']).ends_with('\n') || at == 0;
            let tail = &rest[at + "import ".len()..];
            let Some(end) = tail.find(';') else { break };
            if starts_line {
                // `a::b as c` – the alias is not part of the path.
                let mut spec = String::new();
                let mut words = tail[..end].split_whitespace();
                while let Some(w) = words.next() {
                    if w == "as" {
                        // Keep what follows the alias (`a as b,` → `,`).
                        if let Some(alias) = words.next() {
                            spec.extend(
                                alias
                                    .chars()
                                    .filter(|c| !(c.is_alphanumeric() || *c == '_')),
                            );
                        }
                    } else {
                        spec.push_str(w);
                    }
                }
                expand("", &spec, &mut out);
            }
            rest = &tail[end..];
        }
        out
    }

    fn expand(prefix: &str, spec: &str, out: &mut Vec<String>) {
        // Split `a::b::{x, y::{z}}` at the first brace.
        let Some(open) = spec.find('{') else {
            let spec = spec.trim_end_matches("::");
            out.push(format!("{prefix}{spec}"));
            return;
        };
        let head = &spec[..open];
        let body = &spec[open + 1..spec.rfind('}').unwrap_or(spec.len())];
        let mut depth = 0;
        let mut start = 0;
        let bytes: Vec<char> = body.chars().collect();
        for (i, c) in bytes.iter().enumerate() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                ',' if depth == 0 => {
                    let part: String = bytes[start..i].iter().collect();
                    if !part.is_empty() {
                        expand(&format!("{prefix}{head}"), &part, out);
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
        let part: String = bytes[start..].iter().collect();
        if !part.is_empty() {
            expand(&format!("{prefix}{head}"), &part, out);
        }
    }

    /// The module paths of the `.wesl` files under `src` of crate `name`
    /// (`bevy_pbr/src/render/mesh_bindings.wesl` →
    /// `bevy_pbr::render::mesh_bindings`), as `embedded_asset!` and
    /// `load_shader_library!` register them.
    fn modules_of(name: &str, src: &std::path::Path, out: &mut std::collections::BTreeSet<String>) {
        fn walk(
            dir: &std::path::Path,
            base: &std::path::Path,
            name: &str,
            out: &mut std::collections::BTreeSet<String>,
        ) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, base, name, out);
                } else if p.extension().is_some_and(|x| x == "wesl") {
                    let rel = p.strip_prefix(base).unwrap().with_extension("");
                    let parts: Vec<String> = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    out.insert(format!("{name}::{}", parts.join("::")));
                }
            }
        }
        walk(src, src, name, out);
    }

    /// The source folders of the Bevy crates of Cargo.lock's version in
    /// the cargo registry (None where there is none, e.g. vendored).
    fn bevy_sources() -> Option<Vec<(String, std::path::PathBuf)>> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let lock = std::fs::read_to_string(root.join("Cargo.lock")).ok()?;
        let version = lock
            .split("[[package]]")
            .find(|p| p.contains("name = \"bevy_pbr\""))?
            .lines()
            .find_map(|l| l.strip_prefix("version = \""))?
            .trim_end_matches('"')
            .to_string();
        let home = std::env::var_os("CARGO_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|h| std::path::PathBuf::from(h).join(".cargo"))
            })?;
        let mut found = Vec::new();
        for index in std::fs::read_dir(home.join("registry/src")).ok()?.flatten() {
            for c in std::fs::read_dir(index.path()).ok()?.flatten() {
                let n = c.file_name().to_string_lossy().into_owned();
                if let Some(name) = n.strip_suffix(&format!("-{version}"))
                    && name.starts_with("bevy_")
                {
                    found.push((name.to_string(), c.path().join("src")));
                }
            }
        }
        // The Bevy crates the workspace patches (`[patch.crates-io]`,
        // `vendor/`) are built from there: the registry need not hold
        // them at all (GitHub's runner has no bevy_render-0.20.1 there,
        // only machines that extracted it before the patch do).
        let toml = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
        for (name, _) in vendored(&toml) {
            found.retain(|(n, _)| *n != name);
            found.push((name.clone(), root.join("vendor").join(&name).join("src")));
        }
        found.iter().any(|(n, _)| n == "bevy_pbr").then_some(found)
    }

    /// The Bevy crates of `[patch.crates-io]` in the workspace's
    /// Cargo.toml taken from `vendor/` (name, path).
    fn vendored(toml: &str) -> Vec<(String, String)> {
        toml.split("[patch.crates-io]")
            .nth(1)
            .unwrap_or("")
            .lines()
            .take_while(|l| !l.trim_start().starts_with('['))
            .filter_map(|l| {
                let (name, rest) = l.split_once('=')?;
                let name = name.trim();
                let path = rest.split("path = \"").nth(1)?.split('"').next()?;
                (name.starts_with("bevy_") && path == format!("vendor/{name}"))
                    .then(|| (name.to_string(), path.to_string()))
            })
            .collect()
    }

    /// Regression (CI, 2026-12-18): the patched bevy_render is read from
    /// `vendor/`, not from a stale registry copy that only some machines
    /// have – on GitHub's runner `bevy_render::bindless` was "no
    /// registered module".
    #[test]
    fn the_patched_bevy_crates_come_from_vendor() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let toml = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let v = vendored(&toml);
        assert!(
            v.iter()
                .any(|(n, p)| n == "bevy_render" && p == "vendor/bevy_render"),
            "{v:?}"
        );
        assert!(root.join("vendor/bevy_render/src/bindless.wesl").exists());
        let mut modules = std::collections::BTreeSet::new();
        modules_of(
            "bevy_render",
            &root.join("vendor/bevy_render/src"),
            &mut modules,
        );
        assert!(modules.contains("bevy_render::bindless"), "{modules:?}");
        assert_eq!(
            vendored(
                "[patch.crates-io]\nbevy_x = { path = \"vendor/bevy_x\" }\nfoo = { path = \"vendor/foo\" }\n[other]\nbevy_y = { path = \"vendor/bevy_y\" }\n"
            ),
            [("bevy_x".to_string(), "vendor/bevy_x".to_string())]
        );
    }

    #[test]
    fn imports_are_expanded() {
        let src = "// import nothing::here;\nimport bevy_pbr::render::{\n    forward_io::{Vertex, VertexOutput},\n    mesh_bindings::mesh, // the mesh\n    mesh_functions,\n};\nimport ocw_render::lod_blend;\nimport bevy_pbr::prepass::io as prepass_io;\nimport a::{b as c, d};\nfn f() { let important = 1; }\n";
        assert_eq!(
            wesl_imports(src),
            [
                "bevy_pbr::render::forward_io::Vertex",
                "bevy_pbr::render::forward_io::VertexOutput",
                "bevy_pbr::render::mesh_bindings::mesh",
                "bevy_pbr::render::mesh_functions",
                "ocw_render::lod_blend",
                "bevy_pbr::prepass::io",
                "a::b",
                "a::d",
            ]
        );
    }

    /// Every module a `.wesl` of ours imports is one that Bevy (the
    /// version in Cargo.lock) or this crate registers – a wrong path (the
    /// WGSL `bevy_pbr::mesh_view_bindings` of 2026-12-06) waits forever and
    /// logs "module not found" (spec 10G; the page log of 2026-12-16).
    #[test]
    fn every_wesl_import_is_a_registered_module() {
        let Some(bevy) = bevy_sources() else {
            eprintln!("no Bevy sources in the cargo registry: skipped");
            return;
        };
        let mut modules = std::collections::BTreeSet::new();
        for (name, src) in &bevy {
            modules_of(name, src, &mut modules);
        }
        let ours = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        modules_of("ocw_render", &ours, &mut modules);
        assert!(
            modules.contains(MESH_BINDINGS),
            "{} Bevy crates",
            bevy.len()
        );
        let mut files = Vec::new();
        fn walk(d: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, files);
                } else if p.extension().is_some_and(|x| x == "wesl") {
                    files.push(p);
                }
            }
        }
        walk(&ours, &mut files);
        assert!(files.len() >= 10, "found the shaders");
        let mut bad = Vec::new();
        let mut checked = 0;
        for f in &files {
            // `render_sky.wesl` and `pbr_ambient.wesl` take the place of
            // bevy_pbr's own (`sky_dome`, `hemisphere`): their `package` is
            // that crate.
            let package = if f.ends_with("render_sky.wesl") || f.ends_with("pbr_ambient.wesl") {
                "bevy_pbr::"
            } else {
                "package::"
            };
            for import in wesl_imports(&std::fs::read_to_string(f).unwrap()) {
                checked += 1;
                let import = match import.strip_prefix("package::") {
                    Some(rest) => format!("{package}{rest}"),
                    None => import,
                };
                let parts: Vec<&str> = import.split("::").collect();
                let ok = (2..=parts.len()).any(|n| modules.contains(&parts[..n].join("::")));
                if !ok {
                    bad.push(format!("{}: {import}", f.display()));
                }
            }
        }
        assert!(checked > 30, "{checked} imports");
        assert!(
            bad.is_empty(),
            "imports of no registered module:\n{}",
            bad.join("\n")
        );
        // The check bites: the path of 2026-12-06 is not a module.
        let wrong = "bevy_pbr::mesh_view_bindings::view";
        let parts: Vec<&str> = wrong.split("::").collect();
        assert!(!(2..=parts.len()).any(|n| modules.contains(&parts[..n].join("::"))));
    }

    /// Without the shader assets (no renderer) nothing is held.
    #[test]
    fn without_a_renderer_nothing_waits() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(ShaderLibraryPlugin);
        let cam = app.world_mut().spawn(Camera3d::default()).id();
        app.update();
        assert!(app.world().resource::<ShaderLibrary>().ready);
        assert!(app.world().get::<RenderLayers>(cam).is_none());
    }
}
