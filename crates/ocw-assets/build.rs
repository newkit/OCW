//! Generates the embedded model table from `artwork/3dmodels/manifest.toml`
//! (spec §14 Phase 15, 15D): one `include_bytes!` per listed file, so
//! release builds, the AppImage and the browser need no asset paths.

use std::fmt::Write as _;
use std::path::PathBuf;

#[path = "build_rule.rs"]
mod build_rule;

// A release build (or `OCW_REQUIRE_MODELS=1`) fails when an embedded model is
// a Git LFS pointer: a cargo git dependency checkout never fetches LFS
// objects, and the shipped server then panicked at the first use of a model.
// `OCW_REQUIRE_MODELS=0` keeps the warning only.

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("../../artwork/3dmodels");
    let manifest = dir.join("manifest.toml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|e| panic!("{}: {e}", manifest.display()));
    // The `file = "…"` lines of the [[asset]] tables (the full parse and
    // its checks are the library's and the validator's).
    let mut files: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix("file")?.trim_start().strip_prefix('=')?;
            let v = rest.trim();
            let v = v.strip_prefix('"')?.strip_suffix('"')?;
            Some(v.to_owned())
        })
        .collect();
    println!("cargo:rerun-if-env-changed=OCW_REQUIRE_MODELS");
    let mut pointers: Vec<String> = Vec::new();
    files.sort();
    files.dedup();
    // The close plant models (spec 4.6.1, T1; Q3: the desktop first, the
    // browser later if a measurement allows) and the ground plants (4.6.2)
    // are not embedded in the browser build: the library reports them
    // missing there.
    let wasm = std::env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|a| a == "wasm32");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("out dir"));
    let mut out = format!(
        "/// The files are deflated: the browser holds the program's data in the\n\
         /// memory it runs in, 12 MB of models as they are, 4 MB so (spec 10G\n\
         /// *Where a phone's memory goes*).\n\
         pub const PACKED: bool = {wasm};\n"
    );
    out.push_str(
        "/// Every model file of the manifest: (path in artwork/3dmodels, bytes).\n\
         pub static FILES: &[(&str, &[u8])] = &[\n",
    );
    for (n, f) in files.iter().enumerate() {
        if wasm && (f.starts_with("flora/close/") || f.starts_with("flora/ground/")) {
            continue;
        }
        assert!(
            !f.contains("..") && !f.starts_with('/') && !f.contains('\\'),
            "manifest file `{f}`: a plain path below artwork/3dmodels"
        );
        let path = dir.join(f);
        println!("cargo:rerun-if-changed={}", path.display());
        if !path.is_file() {
            // Not embedded: the library reports it missing (and the export
            // can write it: `ocw-assets model export-all`).
            println!("cargo:warning={f}: listed in the manifest, but missing");
            continue;
        }
        let full = path;
        if std::fs::read(&full).is_ok_and(|b| b.starts_with(b"version https://git-lfs")) {
            println!(
                "cargo:warning={f} is a Git LFS pointer, not the model: run `git lfs pull` (spec 14 Phase 15, Q2)"
            );
            pointers.push(f.clone());
        }
        let full = if wasm {
            let raw = std::fs::read(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()));
            let packed = out_dir.join(format!("model-{n}.z"));
            std::fs::write(&packed, miniz_oxide::deflate::compress_to_vec_zlib(&raw, 9))
                .unwrap_or_else(|e| panic!("{}: {e}", packed.display()));
            packed
        } else {
            full
        };
        writeln!(
            out,
            "    ({f:?}, include_bytes!({:?})),",
            full.display().to_string()
        )
        .expect("write");
    }
    out.push_str("];\n");
    let profile = std::env::var("PROFILE").ok();
    let require = std::env::var("OCW_REQUIRE_MODELS").ok();
    if !pointers.is_empty() && build_rule::require_models(profile.as_deref(), require.as_deref()) {
        panic!(
            "ocw-assets: {} embedded model file(s) are Git LFS pointers, not models \
             (a build from a cargo git dependency checkout never fetches LFS objects):\n  {}\n\
             Run `git lfs pull` (or fetch the LFS objects) in the checkout and build again. \
             OCW_REQUIRE_MODELS=0 allows the pointers (warning only; the models then panic when used).",
            pointers.len(),
            pointers.join("\n  ")
        );
    }
    let dest = out_dir.join("models.rs");
    std::fs::write(&dest, out).unwrap_or_else(|e| panic!("{}: {e}", dest.display()));
}
