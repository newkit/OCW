//! `ocw-assets`: export the generated models into `artwork/3dmodels/`
//! (spec §14 Phase 15, M1), validate a model folder (spec §8.1 step 5), or
//! list a model's nodes.
//!
//! ```text
//! ocw-assets model export-all [--out artwork/3dmodels] [--check]
//! ocw-assets model import SRC.glb|SRC.gltf --kind K --id ID [--license L --source S --author A]
//!                         [--profile P --species S --variant V --anchor A] [--out artwork/3dmodels] [--dry-run]
//! ocw-assets model export ID|FILE [--gltf] --out DIR [--models artwork/3dmodels]
//! ocw-assets model diff A B [--json] [--ignore-manifest]    (files or ids of the model folder)
//! ocw-assets model validate [DIR] [--json]                 (findings with codes and fixes)
//! ocw-assets generate [--out artwork/3dmodels] [--check]   (the same)
//! ocw-assets validate [DIR]
//! ocw-assets info FILE.glb|FILE.gltf
//! ocw-assets materials fetch [--manifest assets/materials.toml] [--out assets/materials]
//! ocw-assets materials validate [--manifest assets/materials.toml] [DIR]
//! ocw-assets materials credits [--manifest assets/materials.toml]
//! ocw-assets materials relief [--manifest assets/materials.toml]
//! ocw-assets materials domes DIR
//! ocw-assets materials workshop-floor [--manifest assets/materials.toml] [--out artwork/textures]
//! ocw-assets parts validate [--file assets/parts.toml] [--sources assets/parts-sources.toml]
//! ocw-assets parts reprice [--file assets/parts.toml] [--sources assets/parts-sources.toml]
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ocw_assets::posters::tiny_skia;

#[derive(Parser)]
#[command(about = "Open Cycling World 3D assets: generator and validator")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// The same as `model export-all` (the old name).
    Generate {
        #[arg(long, default_value = "artwork/3dmodels")]
        out: PathBuf,
        /// Only check that the files there are what the generators make.
        #[arg(long)]
        check: bool,
    },
    /// The model files (spec §14 Phase 15).
    #[command(subcommand)]
    Model(ModelCmd),
    /// Check the manifest and every model below a directory.
    Validate {
        #[arg(default_value = "artwork/3dmodels")]
        dir: PathBuf,
        /// Every finding as one JSON object per line.
        #[arg(long)]
        json: bool,
    },
    /// Print a model's nodes, materials and triangle counts.
    Info { file: PathBuf },
    /// The completeness check of the bike and rider options (spec 14
    /// Phase 4, 4C): every option built, its list entry, its nodes and
    /// status (tab-separated); exits 1 on a gap.
    Coverage {
        /// Only the gaps and the entries to decide.
        #[arg(long)]
        gaps: bool,
    },
    /// The material library (spec §4.6, Phase 8 T1).
    #[command(subcommand)]
    Materials(MaterialsCmd),
    /// The plant pictures (bark, leaf and needle sheets, crown patterns;
    /// spec 4.6 *Plant pictures*).
    #[command(subcommand)]
    Plants(PlantsCmd),
    /// The parts catalogue of the workshop (spec §14 Phase 4, 4H, 4I).
    #[command(subcommand)]
    Parts(PartsCmd),
    /// The workshop's posters (spec 14 Phase 4, 4P W-P3): every template
    /// in every palette and composition as PNG, a contact sheet and a
    /// rider's whole poster atlas, for review and the art project.
    Posters {
        #[arg(long)]
        out: PathBuf,
        /// The headings' font (default: the brand font in
        /// config/fonts/brand/ or OCW_BRAND_FONT_DIR when present, else
        /// Oswald Bold).
        #[arg(long)]
        font: Option<PathBuf>,
        /// Poster size (px wide; 2 : 3).
        #[arg(long, default_value_t = 512)]
        width: u32,
    },
}

/// The headings' font for `ocw-assets posters`: the given file, the brand
/// font where present (never in the repository, spec 3.2.7), else the
/// open fallback.
fn poster_font(font: Option<PathBuf>) -> (Vec<u8>, String) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut tries: Vec<PathBuf> = font.into_iter().collect();
    if let Some(d) = std::env::var_os("OCW_BRAND_FONT_DIR") {
        tries.push(PathBuf::from(d).join("gobold-uplow.otf"));
    }
    tries.push(root.join("config/fonts/brand/gobold-uplow.otf"));
    tries.push(root.join("crates/ocw-render/assets/fonts/Oswald-Bold.ttf"));
    for p in tries {
        if let Ok(b) = std::fs::read(&p) {
            let name = p
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into());
            return (b, name);
        }
    }
    (Vec::new(), "none".into())
}

fn posters(out: &std::path::Path, font: Option<PathBuf>, width: u32) -> ExitCode {
    use ocw_assets::posters::{PALETTES, PosterSpec, Template, render};
    use ocw_assets::workshop::decor;
    let (font, name) = poster_font(font);
    if let Err(e) = std::fs::create_dir_all(out) {
        eprintln!("{}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    eprintln!("font: {name}");
    let h = width * 3 / 2;
    let mut all = Vec::new();
    for t in Template::ALL {
        for p in 0..PALETTES {
            for v in 0..2u8 {
                let spec = PosterSpec::new(t, p, v).with_place(
                    if t == Template::WorkshopSign {
                        "Ada Rider"
                    } else {
                        "Tenerife"
                    },
                    2026,
                );
                let (w, hh) = if t.aspect() > 1.0 {
                    (width * 2, (width as f32 * 2.0 / t.aspect()) as u32)
                } else {
                    (width, h)
                };
                let pm = render(&spec, w, hh, &font);
                let path = out.join(format!("{}-p{p}-v{v}.png", t.slug()));
                if let Err(e) = pm.save_png(&path) {
                    eprintln!("{}: {e}", path.display());
                    return ExitCode::FAILURE;
                }
                if t.aspect() < 1.0 && v == 0 {
                    all.push(pm);
                }
            }
        }
    }
    // The contact sheet: every poster template in its first composition,
    // palettes side by side (one picture for the user).
    let cols = 9u32;
    let (cw, ch) = (width / 2, h / 2);
    let rows = (all.len() as u32).div_ceil(cols);
    let gap = 8;
    let mut sheet = tiny_skia_sheet(cols * (cw + gap) + gap, rows * (ch + gap) + gap);
    for (k, pm) in all.iter().enumerate() {
        let (x, y) = (
            (k as u32 % cols) * (cw + gap) + gap,
            (k as u32 / cols) * (ch + gap) + gap,
        );
        let paint = tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            ..tiny_skia::PixmapPaint::default()
        };
        sheet.draw_pixmap(
            0,
            0,
            pm.as_ref(),
            &paint,
            tiny_skia::Transform::from_row(0.5, 0.0, 0.0, 0.5, x as f32, y as f32),
            None,
        );
    }
    let _ = sheet.save_png(out.join("contact-sheet.png"));
    // Three riders' atlases (made-up riders), at the computer's size.
    for (k, rider) in ["Ada Rider", "Bea Climber", "Cy Sprinter"]
        .iter()
        .enumerate()
    {
        let l = ocw_assets::workshop::layout(3 + k * 4);
        let input = decor::DecorInput {
            seed: decor::seed_of(rider),
            rider: (*rider).into(),
            ..Default::default()
        };
        let plan = decor::decor_plan(&l, &input);
        let mut atlas = decor::PosterAtlas::new(&plan, &input, decor::CardLook::default(), 2048);
        atlas.step(usize::MAX, &font);
        let slug = rider.to_lowercase().replace(' ', "-");
        let _ = atlas
            .pixmap()
            .save_png(out.join(format!("atlas-{slug}.png")));
    }
    eprintln!("{} files in {}", Template::ALL.len() * 6 + 4, out.display());
    ExitCode::SUCCESS
}

fn tiny_skia_sheet(w: u32, h: u32) -> tiny_skia::Pixmap {
    let mut pm = tiny_skia::Pixmap::new(w, h).expect("a sheet");
    pm.fill(tiny_skia::Color::from_rgba8(0x2C, 0x2E, 0x33, 255));
    pm
}

#[derive(Subcommand)]
enum ModelCmd {
    /// Export every model of this crate's generators (bikes, riders,
    /// helmets) with their manifest entries; the plants come from
    /// `cargo run -p ocw-render --example export-flora`.
    ExportAll {
        #[arg(long, default_value = "artwork/3dmodels")]
        out: PathBuf,
        /// Only check that the files and the manifest are what the
        /// generators make (byte for byte).
        #[arg(long)]
        check: bool,
    },
    /// Import a glTF from Blender or any tool: normalise it, check it
    /// against the contract, write the canonical `.glb` into the model
    /// folder and add or update its manifest entry (15D).
    Import {
        src: PathBuf,
        #[arg(long)]
        kind: String,
        /// `bike-road-test` or `bikes/bike-road-test`.
        #[arg(long)]
        id: String,
        #[arg(long, default_value = ocw_assets::export::LICENSE)]
        license: String,
        #[arg(
            long,
            default_value = "own work, imported with `ocw-assets model import` (spec §14 Phase 15, 15D)"
        )]
        source: String,
        #[arg(long, default_value = ocw_assets::export::AUTHOR)]
        author: String,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        species: Option<String>,
        #[arg(long)]
        variant: Option<String>,
        #[arg(long)]
        anchor: Option<String>,
        #[arg(long, default_value = "artwork/3dmodels")]
        out: PathBuf,
        /// Check and report only; write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Write an editable copy of a model (a `.glb`, or `.gltf` + `.bin`
    /// with readable JSON) for Blender, extras kept as custom properties.
    Export {
        /// A model id of the folder (`bikes/bike-tt`) or a file.
        model: String,
        #[arg(long)]
        gltf: bool,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value = "artwork/3dmodels")]
        models: PathBuf,
    },
    /// The structural diff of two models (nodes, meshes, materials,
    /// extras, manifest entries); exit 1 when they differ.
    Diff {
        a: String,
        b: String,
        #[arg(long, default_value = "artwork/3dmodels")]
        models: PathBuf,
        #[arg(long)]
        json: bool,
        /// Compare only the two models, not their manifest entries (the
        /// Blender round trip passes the entry itself).
        #[arg(long)]
        ignore_manifest: bool,
    },
    /// The extended validator (the same as `validate`).
    Validate {
        #[arg(default_value = "artwork/3dmodels")]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

/// A model argument: a file, or an id of the model folder `models`; with
/// its manifest entry when there is one.
fn resolve_model(
    arg: &str,
    models: &std::path::Path,
) -> Result<(PathBuf, Option<ocw_assets::manifest::Entry>), String> {
    let as_file = PathBuf::from(arg);
    let path = if as_file.is_file() {
        as_file
    } else {
        let id = ocw_assets::kinds::id_of(arg);
        let p = models.join(format!("{id}.glb"));
        if !p.is_file() {
            return Err(format!(
                "{arg}: no such file, and no model `{id}` in {}",
                models.display()
            ));
        }
        p
    };
    // The manifest of the folder the file is in (walking up).
    let abs = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    let mut dir = abs.parent();
    while let Some(d) = dir {
        let man = d.join(ocw_assets::manifest::MANIFEST);
        if man.is_file() {
            let rel = abs
                .strip_prefix(d)
                .map(|r| {
                    r.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            let entry = std::fs::read_to_string(&man)
                .ok()
                .and_then(|t| ocw_assets::manifest::Manifest::parse(&t).ok())
                .and_then(|m| m.assets.into_iter().find(|e| e.file == rel));
            return Ok((path, entry));
        }
        dir = d.parent();
    }
    Ok((path, None))
}

fn print_report(dir: &std::path::Path, json: bool) -> ExitCode {
    let report = match ocw_assets::manifest::report_dir(dir) {
        Ok(r) => r,
        Err(errors) => return report(&errors),
    };
    if json {
        for f in &report.findings {
            println!("{}", f.json());
        }
    } else {
        for c in &report.checked {
            let mark = if c.findings.iter().any(|f| f.is_error()) {
                "ERR"
            } else {
                "ok "
            };
            println!(
                "{mark} {:44} {:9} {:6} triangles {:7} B, {} ({})",
                c.entry.file,
                c.entry.kind.name(),
                c.triangles,
                c.bytes,
                c.entry.license,
                c.entry.author
            );
        }
        for f in &report.findings {
            eprintln!("{f}");
        }
        let (e, w) = (report.errors().count(), report.warnings().count());
        println!("{} models, {e} errors, {w} warnings", report.checked.len());
    }
    if report.errors().next().is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn import(
    src: &std::path::Path,
    opts: ocw_assets::import::ImportOptions,
    out: &std::path::Path,
    dry_run: bool,
) -> ExitCode {
    let (mut model, mut notes) = match ocw_assets::glb::read_file_lenient(src) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{}: {e}", src.display());
            return ExitCode::FAILURE;
        }
    };
    // What Blender drops (asset extras, copyright) from the file replaced.
    let previous = std::fs::read(out.join(opts.entry().file))
        .ok()
        .and_then(|b| ocw_assets::glb::read(&b).ok());
    if let Some(prev) = &previous {
        notes.extend(ocw_assets::import::keep_from_previous(&mut model, prev));
    }
    let imported = match ocw_assets::import::import(model, notes, &opts) {
        Ok(i) => i,
        Err(errors) => return report(&errors),
    };
    for n in &imported.notes {
        println!("normalised: {n}");
    }
    for w in &imported.warnings {
        eprintln!("{w}");
    }
    let path = out.join(&imported.entry.file);
    let manifest = out.join(ocw_assets::manifest::MANIFEST);
    let old = std::fs::read_to_string(&manifest).unwrap_or_default();
    let text = match ocw_assets::import::upsert_manifest(&old, &imported.entry) {
        Ok(t) => t,
        Err(errors) => return report(&errors),
    };
    if let Ok(before) = std::fs::read(&path)
        && let Ok(a) = ocw_assets::glb::read(&before)
    {
        let d = ocw_assets::diff::diff(&a, &imported.model);
        for l in d.lines() {
            println!("diff: {l}");
        }
    }
    if dry_run {
        println!(
            "would write {} ({} KiB) and its manifest entry",
            path.display(),
            imported.bytes.len() / 1024
        );
        return ExitCode::SUCCESS;
    }
    if let Some(dir) = path.parent()
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        eprintln!("{}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    if let Err(e) = std::fs::write(&path, &imported.bytes) {
        eprintln!("{}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    if let Err(e) = std::fs::write(&manifest, text) {
        eprintln!("{}: {e}", manifest.display());
        return ExitCode::FAILURE;
    }
    println!(
        "{} ({} KiB), manifest entry in {}",
        path.display(),
        imported.bytes.len() / 1024,
        manifest.display()
    );
    ExitCode::SUCCESS
}

fn model_export(
    model: &str,
    gltf: bool,
    out: &std::path::Path,
    models: &std::path::Path,
) -> ExitCode {
    let (path, entry) = match resolve_model(model, models) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let m = match ocw_assets::glb::read_file(&path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let id = entry
        .as_ref()
        .map(|e| e.id().to_owned())
        .unwrap_or_else(|| {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    if let Err(e) = std::fs::create_dir_all(out) {
        eprintln!("{}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    for (name, bytes) in ocw_assets::import::export_files(&id, &m, gltf) {
        let p = out.join(&name);
        if let Err(e) = std::fs::write(&p, &bytes) {
            eprintln!("{}: {e}", p.display());
            return ExitCode::FAILURE;
        }
        println!("{} ({} KiB)", p.display(), bytes.len() / 1024);
    }
    ExitCode::SUCCESS
}

fn model_diff(
    a: &str,
    b: &str,
    models: &std::path::Path,
    json: bool,
    ignore_manifest: bool,
) -> ExitCode {
    let mut read = Vec::new();
    for arg in [a, b] {
        let (path, entry) = match resolve_model(arg, models) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        };
        match ocw_assets::glb::read_file(&path) {
            Ok(m) => read.push((m, entry)),
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                return ExitCode::from(2);
            }
        }
    }
    let (mb, eb) = read.pop().expect("b");
    let (ma, ea) = read.pop().expect("a");
    let mut d = ocw_assets::diff::diff(&ma, &mb);
    // The manifest entries, without the file name (the point of a diff).
    let strip = |e: Option<ocw_assets::manifest::Entry>| {
        e.map(|mut e| {
            e.file.clear();
            e
        })
    };
    if !ignore_manifest {
        d.changes.extend(ocw_assets::diff::diff_entries(
            strip(ea).as_ref(),
            strip(eb).as_ref(),
        ));
    }
    if json {
        println!("{}", serde_json::to_string(&d).expect("JSON"));
    } else {
        for l in d.lines() {
            println!("{l}");
        }
        if d.is_empty() {
            println!("no structural change");
        }
    }
    if d.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Writes (or with `check` compares) the exported files and the manifest.
fn export_all(out: &std::path::Path, check: bool) -> ExitCode {
    let files = ocw_assets::export::files();
    let mut stale = 0;
    for (e, bytes) in &files {
        let path = out.join(&e.file);
        if check {
            if !std::fs::read(&path).is_ok_and(|old| old == *bytes) {
                println!("{} differs", path.display());
                stale += 1;
            }
            continue;
        }
        if let Some(dir) = path.parent()
            && let Err(err) = std::fs::create_dir_all(dir)
        {
            eprintln!("{}: {err}", dir.display());
            return ExitCode::FAILURE;
        }
        if let Err(err) = std::fs::write(&path, bytes) {
            eprintln!("{}: {err}", path.display());
            return ExitCode::FAILURE;
        }
        println!("{} ({} KiB)", path.display(), bytes.len() / 1024);
    }
    let manifest = out.join(ocw_assets::manifest::MANIFEST);
    let old = std::fs::read_to_string(&manifest).unwrap_or_default();
    let entries: Vec<_> = files.into_iter().map(|(e, _)| e).collect();
    let text =
        match ocw_assets::export::write_manifest(&old, &ocw_assets::export::OWN_PREFIXES, &entries)
        {
            Ok(t) => t,
            Err(errors) => return report(&errors),
        };
    if check {
        if text != old {
            println!("{} differs", manifest.display());
            stale += 1;
        }
    } else if let Err(err) = std::fs::write(&manifest, text) {
        eprintln!("{}: {err}", manifest.display());
        return ExitCode::FAILURE;
    }
    if stale > 0 {
        eprintln!("{stale} stale: run `cargo run -p ocw-assets -- model export-all`");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[derive(Subcommand)]
enum PartsCmd {
    /// Check the catalogue: ids, prices = ceil(median) of the sources,
    /// base parts, brand names, model references, source age.
    Validate {
        #[arg(long, default_value = "assets/parts.toml")]
        file: PathBuf,
        #[arg(long, default_value = "assets/parts-sources.toml")]
        sources: PathBuf,
    },
    /// Recompute the hearts from the sources and rewrite them in the
    /// catalogue (comments and layout stay), printing the changes.
    Reprice {
        #[arg(long, default_value = "assets/parts.toml")]
        file: PathBuf,
        #[arg(long, default_value = "assets/parts-sources.toml")]
        sources: PathBuf,
    },
}

fn read_text(path: &std::path::Path) -> Result<String, ExitCode> {
    std::fs::read_to_string(path).map_err(|e| {
        eprintln!("{}: {e}", path.display());
        ExitCode::FAILURE
    })
}

fn report(errors: &[String]) -> ExitCode {
    for e in errors {
        eprintln!("error: {e}");
    }
    ExitCode::FAILURE
}

fn parts(cmd: PartsCmd) -> ExitCode {
    use ocw_assets::parts::{self, Catalogue, Severity, Sources};
    let (PartsCmd::Validate { file, sources } | PartsCmd::Reprice { file, sources }) = &cmd;
    let (text, src) = match (read_text(file), read_text(sources)) {
        (Ok(t), Ok(s)) => (t, s),
        (Err(c), _) | (_, Err(c)) => return c,
    };
    let src = match Sources::parse(&src) {
        Ok(s) => s,
        Err(e) => return report(&e),
    };
    match cmd {
        PartsCmd::Validate { .. } => {
            let cat = match Catalogue::parse(&text) {
                Ok(c) => c,
                Err(e) => return report(&e),
            };
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let (y, m, d, ..) = ocw_core::timestamp::civil(now);
            let problems = parts::validate(&cat, &src, (y as i32, m, d));
            for p in &problems {
                eprintln!("{p}");
            }
            let n = cat.parts.len();
            if problems.iter().any(|p| p.severity == Severity::Error) {
                ExitCode::FAILURE
            } else {
                println!("ok  {n} parts, {} price sources", src.sources.len());
                ExitCode::SUCCESS
            }
        }
        PartsCmd::Reprice { file, .. } => {
            let (new, changes) = parts::reprice(&text, &src);
            for c in &changes {
                println!("{:32} {:>6} -> {:>6} hearts", c.id, c.old, c.new);
            }
            if changes.is_empty() {
                println!("all prices are up to date");
                return ExitCode::SUCCESS;
            }
            if let Err(e) = std::fs::write(&file, new) {
                eprintln!("{}: {e}", file.display());
                return ExitCode::FAILURE;
            }
            println!("{} prices changed in {}", changes.len(), file.display());
            ExitCode::SUCCESS
        }
    }
}

#[derive(Subcommand)]
enum MaterialsCmd {
    /// Download the pinned sources (cached), check their SHA-256, convert
    /// them to KTX2, bake the shipped plant pictures and write the library
    /// folder.
    Fetch {
        #[arg(long, default_value = "assets/materials.toml")]
        manifest: PathBuf,
        #[arg(long, default_value = "assets/plants.toml")]
        plants: PathBuf,
        #[arg(long, default_value = "assets/materials")]
        out: PathBuf,
        /// Download cache (default: $OCW_MATERIAL_CACHE or the user cache).
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Only these material ids (comma-separated).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// Check the manifests (licences, pins) and, if given, a library folder.
    Validate {
        #[arg(long, default_value = "assets/materials.toml")]
        manifest: PathBuf,
        #[arg(long, default_value = "assets/plants.toml")]
        plants: PathBuf,
        dir: Option<PathBuf>,
    },
    /// Write the browser app's texture set (`ocw_assets::web_set`): texture
    /// arrays in ASTC, ETC2 / EAC and BC with an index and checksums.
    Web {
        #[arg(long, default_value = "assets/materials.toml")]
        manifest: PathBuf,
        #[arg(long, default_value = "assets/materials-web")]
        out: PathBuf,
        /// Download cache (default: $OCW_MATERIAL_CACHE or the user cache).
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Only these format families (bc, astc, etc2; comma-separated).
        #[arg(long, value_delimiter = ',')]
        families: Vec<String>,
        #[arg(long, default_value = "assets/plants.toml")]
        plants: PathBuf,
        /// Also the plant pictures the app does not draw yet.
        #[arg(long)]
        all_plants: bool,
    },
    /// How close every block format comes to the sources (PSNR per
    /// material) and the mean albedos for the manifest.
    Quality {
        #[arg(long, default_value = "assets/materials.toml")]
        manifest: PathBuf,
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Only these material ids (comma-separated).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// Which way every source's relief goes (`ocw_assets::relief`): how well
    /// its green goes up the picture, and its hollows are the dark places.
    Relief {
        #[arg(long, default_value = "assets/materials.toml")]
        manifest: PathBuf,
        #[arg(long, default_value = "assets/plants.toml")]
        plants: PathBuf,
        #[arg(long)]
        cache: Option<PathBuf>,
    },
    /// Turn a COPY of a library folder into a test of the shaders: every
    /// material one even colour with round domes for a relief. Run the app
    /// with OCW_MATERIALS=DIR and a low sun: each dome must be bright on the
    /// sun's side.
    Domes { dir: PathBuf },
    /// Pictures of the shutters and front doors for review
    /// (`ocw_assets::joinery`), in some houses' colours.
    Joinery {
        #[arg(long)]
        out: PathBuf,
    },
    /// Print the credits (Markdown).
    Credits {
        #[arg(long, default_value = "assets/materials.toml")]
        manifest: PathBuf,
        #[arg(long, default_value = "assets/plants.toml")]
        plants: PathBuf,
    },
    /// Write the workshop's oak floor textures shipped in the binary
    /// (`ocw_assets::oak_floor`, spec 14 Phase 4, 4O) from their pins:
    /// 1024² JPEGs into OUT/workshop/; prints their SHA-256 for
    /// `oak_floor::FILES`.
    WorkshopFloor {
        #[arg(long, default_value = "assets/materials.toml")]
        manifest: PathBuf,
        #[arg(long, default_value = "artwork/textures")]
        out: PathBuf,
        /// Download cache (default: $OCW_MATERIAL_CACHE or the user cache).
        #[arg(long)]
        cache: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum PlantsCmd {
    /// Make all the pictures from their pinned sources (cached) into a
    /// folder, also those the app does not draw yet (`materials fetch` puts
    /// the others into the material library).
    Bake {
        #[arg(long, default_value = "assets/plants.toml")]
        manifest: PathBuf,
        #[arg(long, default_value = "target/plants")]
        out: PathBuf,
        /// Download cache (default: $OCW_MATERIAL_CACHE or the user cache).
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Only these pictures (comma-separated).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// Pictures of them for review, with a 10 cm scale, and a table: mean
    /// colour, cracks per 10 cm, covered share, fingerprint.
    Pictures {
        #[arg(long, default_value = "assets/plants.toml")]
        manifest: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        cache: Option<PathBuf>,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// Check the manifest (licences, pins) and print the credits.
    Validate {
        #[arg(long, default_value = "assets/plants.toml")]
        manifest: PathBuf,
    },
}

fn read_plants(path: &std::path::Path) -> Result<ocw_assets::plants::PlantManifest, ExitCode> {
    std::fs::read_to_string(path)
        .map_err(|e| vec![format!("{}: {e}", path.display())])
        .and_then(|t| ocw_assets::plants::PlantManifest::parse(&t))
        .map_err(|errors| {
            errors.iter().for_each(|e| eprintln!("error: {e}"));
            ExitCode::FAILURE
        })
}

fn plants(cmd: PlantsCmd) -> ExitCode {
    let done = |r: Result<(), String>| match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    };
    match cmd {
        PlantsCmd::Bake {
            manifest,
            out,
            cache,
            only,
        } => {
            let m = match read_plants(&manifest) {
                Ok(m) => m,
                Err(c) => return c,
            };
            let cache = cache.unwrap_or_else(ocw_assets::fetch::default_cache);
            let only = (!only.is_empty()).then_some(only.as_slice());
            done(
                ocw_assets::plantbake::bake(&m, &out, &cache, only).map(|r| {
                    println!(
                        "plants: {} baked, {} up to date; {}",
                        r.converted.len(),
                        r.up_to_date.len(),
                        out.display()
                    );
                }),
            )
        }
        PlantsCmd::Pictures {
            manifest,
            out,
            cache,
            only,
        } => {
            let m = match read_plants(&manifest) {
                Ok(m) => m,
                Err(c) => return c,
            };
            let cache = cache.unwrap_or_else(ocw_assets::fetch::default_cache);
            done(plant_pictures(&m, &out, &cache, &only))
        }
        PlantsCmd::Validate { manifest } => match read_plants(&manifest) {
            Ok(m) => {
                m.credits()
                    .iter()
                    .for_each(|c| println!("ok  {}", c.line()));
                ExitCode::SUCCESS
            }
            Err(c) => c,
        },
    }
}

/// The shutters and doors in some houses' colours, one PNG per sheet.
fn joinery(out: &std::path::Path) -> Result<(), String> {
    use ocw_assets::joinery::{SHEET_IDS, bake, cells};
    let rgb = |v: u32| [v >> 16, v >> 8, v].map(|c| (c & 255) as f32 / 255.0);
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    for id in SHEET_IDS {
        let tones = match id {
            "doors" => [0x6b4a33, 0x3f5b3a, 0x4a4d50].map(rgb),
            _ => [0x3d5a3b, 0x553621, 0x8a2f2a].map(rgb),
        };
        let path = out.join(format!("{id}.png"));
        let img = bake::review(id, &tones).ok_or_else(|| format!("no sheet {id}"))?;
        img.save(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let sheet = bake::Sheet::draw(id).ok_or_else(|| format!("no sheet {id}"))?;
        for (c, name) in cells(id).iter().enumerate() {
            println!("{id} {name}: bare {:.4}", sheet.bare(c));
        }
        let (p, _) = sheet.maps(ocw_assets::materials::TEXTURE_SIZE)?;
        println!("{id}: mean {:.4}; {}", p.mean(0), path.display());
    }
    Ok(())
}

fn plant_pictures(
    m: &ocw_assets::plants::PlantManifest,
    out: &std::path::Path,
    cache: &std::path::Path,
    only: &[String],
) -> Result<(), String> {
    use ocw_assets::plantbake::{self, pictures};
    use ocw_assets::plants::Kind;
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let (font, _) = poster_font(None);
    let mut report = ocw_assets::fetch::Report::default();
    let save = |name: &str, img: &image::RgbImage| {
        let path = out.join(format!("{name}.png"));
        img.save(&path)
            .map_err(|e| format!("{}: {e}", path.display()))
    };
    println!("picture | mean (linear) | cracks per 10 cm across / along | covered | fingerprint");
    let mut barks = Vec::new();
    for p in &m.plants {
        if !only.is_empty() && !only.contains(&p.id) {
            continue;
        }
        let img = plantbake::paint(m, p, cache, &mut report)?;
        let l = plantbake::levels(p.kind, &img, 1024);
        let [r, g, b] = l.mean;
        let print = plantbake::fingerprint(p, &img, 1024);
        let covered = l
            .coverage
            .map_or("-".into(), |c| format!("{:.0} %", c * 100.0));
        let cracks = if p.kind == Kind::Bark {
            let (across, along) = pictures::cracks(p, &img);
            format!("{across:.1} / {along:.1}")
        } else {
            "-".into()
        };
        println!(
            "{} | [{r:.4}, {g:.4}, {b:.4}] | {cracks} | {covered} | {}",
            p.id,
            &print[..16]
        );
        match p.kind {
            Kind::Bark => {
                save(&p.id, &pictures::bark(p, &img, &font))?;
                barks.push((p, img));
            }
            Kind::Sheet => save(&p.id, &pictures::sheet(p, &img, &font))?,
            Kind::Pattern => save(&p.id, &pictures::pattern(p, &img, &font))?,
        }
    }
    if barks.len() > 1 {
        let all: Vec<_> = barks.iter().map(|(p, i)| (*p, i)).collect();
        save("all-trunks", &pictures::trunks(&all, &font))?;
    }
    Ok(())
}

fn read_manifest(
    path: &std::path::Path,
) -> Result<ocw_assets::materials::MaterialManifest, ExitCode> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        eprintln!("{}: {e}", path.display());
        ExitCode::FAILURE
    })?;
    ocw_assets::materials::MaterialManifest::parse(&text).map_err(|errors| {
        for e in &errors {
            eprintln!("error: {e}");
        }
        ExitCode::FAILURE
    })
}

/// `ocw-assets materials domes`.
fn domes(dir: &std::path::Path) -> Result<usize, String> {
    let lib = ocw_assets::materials::load_library(dir).map_err(|e| e.join("\n"))?;
    ocw_assets::relief::dome_library(&lib.manifest, dir)
}

fn materials(cmd: MaterialsCmd) -> ExitCode {
    use ocw_assets::materials;
    match cmd {
        MaterialsCmd::Fetch {
            manifest,
            plants,
            out,
            cache,
            only,
        } => {
            let (m, plants) = match (read_manifest(&manifest), read_plants(&plants)) {
                (Ok(m), Ok(p)) => (m, p),
                (Err(c), _) | (_, Err(c)) => return c,
            };
            let cache = cache.unwrap_or_else(ocw_assets::fetch::default_cache);
            let only = (!only.is_empty()).then_some(only.as_slice());
            match ocw_assets::fetch::fetch(&m, &plants, &out, &cache, only) {
                Ok(r) => {
                    println!(
                        "materials: {} converted, {} up to date, {:.1} MB downloaded; library {}",
                        r.converted.len(),
                        r.up_to_date.len(),
                        r.downloaded_bytes as f64 / 1e6,
                        out.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        MaterialsCmd::Validate {
            manifest,
            plants,
            dir,
        } => {
            let (mut m, plants) = match (read_manifest(&manifest), read_plants(&plants)) {
                (Ok(m), Ok(p)) => (m, p),
                (Err(c), _) | (_, Err(c)) => return c,
            };
            m.materials.extend(plants.shipped().materials());
            let missing = m.missing_layers();
            if !missing.is_empty() {
                eprintln!("error: the renderer needs these materials: {missing:?}");
                return ExitCode::FAILURE;
            }
            for x in &m.materials {
                println!(
                    "ok  {:14} {:?} {} ({}, {})",
                    x.id, x.group, x.license, x.author, x.source
                );
            }
            if let Some(dir) = dir {
                match materials::load_library(&dir) {
                    Ok(lib) => {
                        if lib.manifest != m {
                            eprintln!(
                                "error: {} was fetched from another manifest: run scripts/fetch-materials.sh",
                                dir.display()
                            );
                            return ExitCode::FAILURE;
                        }
                        println!(
                            "library {}: {} materials loaded",
                            dir.display(),
                            lib.materials.len()
                        );
                    }
                    Err(errors) => {
                        for e in &errors {
                            eprintln!("error: {e}");
                        }
                        return ExitCode::FAILURE;
                    }
                }
            }
            ExitCode::SUCCESS
        }
        MaterialsCmd::WorkshopFloor {
            manifest,
            out,
            cache,
        } => {
            let m = match read_manifest(&manifest) {
                Ok(m) => m,
                Err(c) => return c,
            };
            let cache = cache.unwrap_or_else(ocw_assets::fetch::default_cache);
            match ocw_assets::oak_floor::export(&m, &cache, &out) {
                Ok(files) => {
                    for (f, sha) in files {
                        println!("{sha}  {f}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        MaterialsCmd::Web {
            manifest,
            out,
            cache,
            families,
            plants,
            all_plants,
        } => {
            let plants = match read_plants(&plants) {
                Ok(p) if all_plants => p,
                Ok(p) => p.shipped(),
                Err(c) => return c,
            };
            use ocw_assets::web_set::{Family, Tier};
            let m = match read_manifest(&manifest) {
                Ok(m) => m,
                Err(c) => return c,
            };
            let wanted: Vec<Family> = Family::ALL
                .into_iter()
                .filter(|f| families.is_empty() || families.iter().any(|n| n == f.name()))
                .collect();
            let cache = cache.unwrap_or_else(ocw_assets::fetch::default_cache);
            let index = match ocw_assets::web_set::build(&m, &plants, &out, &cache, &wanted) {
                Ok(i) => i,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let mb = |b: u64| b as f64 / 1e6;
            let total: u64 = index.files.iter().map(|f| f.bytes).sum();
            println!(
                "{}: {} files, {:.1} MB",
                out.display(),
                index.files.len(),
                mb(total)
            );
            for f in wanted {
                for t in [Tier::Full, Tier::Phone] {
                    let packs = [
                        "ground-default",
                        "road",
                        "building",
                        "gear",
                        "bark",
                        "crowns",
                    ];
                    let each: Vec<String> = packs
                        .iter()
                        .map(|p| format!("{p} {:.1}", mb(index.bytes(&[p], f, t))))
                        .collect();
                    println!(
                        "{:5} {:6} {:5.1} MB a place ({})",
                        f.name(),
                        t.name(),
                        mb(index.bytes(&packs, f, t)),
                        each.join(", ")
                    );
                }
            }
            ExitCode::SUCCESS
        }
        MaterialsCmd::Quality {
            manifest,
            cache,
            only,
        } => {
            let m = match read_manifest(&manifest) {
                Ok(m) => m,
                Err(c) => return c,
            };
            let cache = cache.unwrap_or_else(ocw_assets::fetch::default_cache);
            match ocw_assets::fetch::quality(&m, &cache, &only) {
                Ok(table) => {
                    print!("{table}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        MaterialsCmd::Relief {
            manifest,
            plants,
            cache,
        } => {
            let (mut m, plants) = match (read_manifest(&manifest), read_plants(&plants)) {
                (Ok(m), Ok(p)) => (m, p),
                (Err(c), _) | (_, Err(c)) => return c,
            };
            m.materials.extend(plants.materials());
            let cache = cache.unwrap_or_else(ocw_assets::fetch::default_cache);
            match ocw_assets::relief::report(&m, &cache) {
                Ok(table) => {
                    print!("{table}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        MaterialsCmd::Domes { dir } => match domes(&dir) {
            Ok(n) => {
                println!("{n} materials of {} are domes now", dir.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        MaterialsCmd::Joinery { out } => match joinery(&out) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        MaterialsCmd::Credits { manifest, plants } => {
            let (m, plants) = match (read_manifest(&manifest), read_plants(&plants)) {
                (Ok(m), Ok(p)) => (m, p.shipped()),
                (Err(c), _) | (_, Err(c)) => return c,
            };
            print!("{}", materials::credits_markdown(&m, &plants.credits()));
            ExitCode::SUCCESS
        }
    }
}

/// `ocw-assets coverage`: the table of [`ocw_assets::coverage`].
fn coverage(only_gaps: bool) -> ExitCode {
    use ocw_assets::coverage::{self, Status};
    let all = coverage::entries();
    let shown: Vec<coverage::Entry> = all
        .iter()
        .filter(|e| !only_gaps || matches!(e.status, Status::Gap(_) | Status::ToDecide(_)))
        .cloned()
        .collect();
    print!("{}", coverage::table(&shown));
    let stale = coverage::unused_exceptions(&all);
    for k in &stale {
        println!("stale exception: {k}");
    }
    if coverage::gaps(&all).is_empty() && stale.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    match Cli::parse().cmd {
        Cmd::Materials(m) => materials(m),
        Cmd::Plants(p) => plants(p),
        Cmd::Parts(p) => parts(p),
        Cmd::Posters { out, font, width } => posters(&out, font, width),
        Cmd::Generate { out, check } | Cmd::Model(ModelCmd::ExportAll { out, check }) => {
            export_all(&out, check)
        }
        Cmd::Validate { dir, json } | Cmd::Model(ModelCmd::Validate { dir, json }) => {
            print_report(&dir, json)
        }
        Cmd::Model(ModelCmd::Import {
            src,
            kind,
            id,
            license,
            source,
            author,
            profile,
            species,
            variant,
            anchor,
            out,
            dry_run,
        }) => {
            let Some(kind) = ocw_assets::kinds::Kind::parse(&kind) else {
                let all: Vec<&str> = ocw_assets::kinds::Kind::ALL
                    .iter()
                    .map(|k| k.name())
                    .collect();
                eprintln!("unknown kind `{kind}` (one of {})", all.join(", "));
                return ExitCode::FAILURE;
            };
            let opts = ocw_assets::import::ImportOptions {
                kind,
                id,
                license,
                source,
                author,
                profile,
                species,
                variant,
                anchor,
            };
            import(&src, opts, &out, dry_run)
        }
        Cmd::Model(ModelCmd::Export {
            model,
            gltf,
            out,
            models,
        }) => model_export(&model, gltf, &out, &models),
        Cmd::Model(ModelCmd::Diff {
            a,
            b,
            models,
            json,
            ignore_manifest,
        }) => model_diff(&a, &b, &models, json, ignore_manifest),
        Cmd::Coverage { gaps } => coverage(gaps),
        Cmd::Info { file } => match ocw_assets::glb::read_file(&file) {
            Ok(m) => {
                println!("copyright: {}", m.copyright);
                if !m.extras.is_null() {
                    println!("extras: {}", m.extras);
                }
                for (i, n) in m.nodes.iter().enumerate() {
                    let depth = std::iter::successors(n.parent, |p| m.nodes[*p].parent).count();
                    println!(
                        "{:indent$}{} {:?} – {} triangles",
                        "",
                        n.name,
                        m.position(&n.name).unwrap_or_default(),
                        m.triangles_below(Some(i)),
                        indent = depth * 2
                    );
                }
                let mats: Vec<&str> = m.materials.iter().map(|x| x.name.as_str()).collect();
                println!("materials: {}", mats.join(", "));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{}: {e}", file.display());
                ExitCode::FAILURE
            }
        },
    }
}
