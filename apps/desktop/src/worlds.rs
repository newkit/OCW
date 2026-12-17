//! World packages in the desktop app (spec §4.7, §12): `--world PATH | ID`,
//! the local cache, `--fetch-world`, the trust flags, the installed
//! neighbouring packages (spec §2.2.2, `--no-neighbours`) and the console
//! commands `worlds.info`, `worlds.list` and `worlds.verify`. The logic
//! lives in `ocw-worldstore`; this is the glue.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::PackageIdentity;
use ocw_world::manifest::UnsignedPolicy;
use ocw_worldstore::trust::TrustConfig;
use ocw_worldstore::{LoadOptions, LoadedWorld, Neighbourhood, WorldCache, load_world};

use crate::Args;

/// The loaded world package: what it is and whether it is trusted.
#[derive(Resource, Debug, Clone)]
pub struct WorldInfo {
    /// What `--world` said (path or id).
    pub spec: String,
    /// The package file.
    pub file: std::path::PathBuf,
    pub identity: PackageIdentity,
    /// One line: identity, trust, file.
    pub description: String,
    pub trusted: bool,
    /// Credits (spec §13), of the neighbours too.
    pub attributions: Vec<String>,
    /// The joined neighbouring packages, one line each.
    pub neighbours: Vec<String>,
    /// A grid world's version, root and blocks (spec 4.7.4 S-3c): compared
    /// with the version a shared session's server names.
    pub grid: Option<ocw_protocol::v1::WorldGridId>,
}

impl WorldInfo {
    pub fn of(spec: &str, w: &LoadedWorld, hood: &Neighbourhood) -> Self {
        let mut attributions = w.attributions();
        for n in &hood.worlds {
            for a in n.attributions() {
                if !attributions.contains(&a) {
                    attributions.push(a);
                }
            }
        }
        Self {
            spec: spec.into(),
            file: w.path.clone(),
            identity: w.identity.clone(),
            description: w.describe(),
            trusted: w.trust.is_trusted() && hood.worlds.iter().all(|n| n.trust.is_trusted()),
            attributions,
            neighbours: hood.worlds.iter().map(LoadedWorld::describe).collect(),
            grid: w.grid.as_ref().map(ocw_client::world_trust::grid_id),
        }
    }
}

/// The installed neighbours of the loaded package that its roads continue
/// into, verified like it (none with `--no-neighbours`).
pub fn try_neighbourhood(
    args: &Args,
    spec: &str,
    home: &LoadedWorld,
) -> Result<Neighbourhood, String> {
    let opts = load_options(args)?;
    // A world streamed from a files site rides alone (its neighbours come
    // with the global grid, 4.7.4 S-3).
    let alone = args.no_neighbours || crate::world_stream::is_url(spec);
    let hood = ocw_worldstore::neighbourhood(home, spec, &opts, !alone);
    for line in &hood.log {
        info!("{line}");
        println!("{line}");
    }
    Ok(hood)
}

/// The render resource: the world set, with a loader that reads (and
/// verifies) a neighbour's tiles again when the rider comes near it.
pub fn package_world(args: &Args, hood: Neighbourhood) -> ocw_render::package::PackageWorld {
    ocw_ui::worlds::package_world(hood, load_options(args).ok())
}

pub fn cache(args: &Args) -> WorldCache {
    WorldCache::new(
        args.world_cache
            .clone()
            .unwrap_or_else(WorldCache::default_root),
    )
}

/// What this run trusts: the built-in and extra roots, the user's trusted
/// keys (`<data dir>/ocw/trusted-keys.json`, spec §4.7 *User keys*) and
/// the keys accepted with *Load once*.
pub fn trust_config(args: &Args) -> TrustConfig {
    TrustConfig {
        dev_roots: cfg!(debug_assertions) || args.trust_dev_root,
        root_files: args.trust_root.clone(),
        ..TrustConfig::for_build()
    }
}

/// The trusted world keys of the World menu and `world trust` (the file
/// the trust store reads).
pub fn trusted_keys(args: &Args) -> ocw_ui::trust::TrustedKeys {
    let builtin = trust_config(args).builtin_store().unwrap_or_default();
    let store = ocw_worldstore::userkeys::default_path()
        .map(|p| Box::new(ocw_ui::settings::FileStore(p)) as Box<dyn ocw_ui::settings::TextStore>);
    let keys = ocw_ui::trust::TrustedKeys::load(store, builtin);
    if let Some(w) = &keys.warning {
        warn!("{w}");
    }
    keys
}

/// `--world` signed by a user key nobody here trusts (spec §4.7 *User
/// keys*): the trust dialog's request; the app starts on the built-in
/// loop and switches once the user trusted the key.
pub fn startup_consent(args: &Args) -> Option<ocw_worldstore::userkeys::TrustRequest> {
    let spec = args.world.as_deref()?;
    let opts = load_options(args).ok()?;
    ocw_worldstore::consent_needed(spec, &opts).ok().flatten()
}

/// The far view's index (spec 4.7.4 S-3b, S-3c): `--far-view`, else a
/// grid's signed `root.json` (or its `latest`), else the `lod.json` beside
/// the `--world` file or grid folder; for a world on a files site the
/// signed `root.json` beside its manifest.
pub fn far_view_index(args: &Args) -> Option<String> {
    match args.far_view.as_deref() {
        Some("off") => None,
        Some(x) => Some(x.to_string()),
        None => {
            let w = args.world.as_deref()?;
            if w.starts_with("http://") || w.starts_with("https://") {
                return Some(ocw_ui::far_view::index_beside(w));
            }
            let path = w.split('#').next().unwrap_or(w);
            if !std::path::Path::new(path).exists() {
                return None;
            }
            // A grid's own index: the root of the version ridden.
            if let Some(g) = ocw_worldstore::stream::file::grid_spec(w)
                && ocw_worldstore::stream::grid::source_of(&g.index.to_string_lossy())
                    .is_some_and(|s| s.kind != ocw_worldstore::stream::grid::IndexKind::Unsigned)
            {
                return Some(g.index.to_string_lossy().into_owned());
            }
            let ix = ocw_ui::far_view::index_beside(w);
            let root = ocw_worldstore::farview::join(
                &ocw_worldstore::farview::base_of(&ix),
                ocw_world::grid::root::ROOT_FILE,
            );
            if std::path::Path::new(&root).is_file() {
                return Some(root);
            }
            std::path::Path::new(&ix).is_file().then_some(ix)
        }
    }
}

/// The far view's index the app's loader was made with at the start
/// ([`far_view_index`] of the start's arguments; `None`: no loader).
static FAR_VIEW_LOADED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Notes the far view index the app's loader draws (main, once).
pub fn far_view_loaded(index: Option<String>) {
    let _ = FAR_VIEW_LOADED.set(index);
}

/// The coarse far level's spacing for opening `spec` (spec 4.7.4 S-1),
/// or `None` when it is not built: a grid zone whose far view the app's
/// pyramid draws (the far terrain gives way to it, `FarView::replaced`)
/// needs none – for the Black Forest north grid it was the land use, look
/// and coarse heights of all 8199 tiles, 600 – 700 MB of the desktop's
/// memory at the start (2026-12-15), as the browser's lean ride never
/// built it. A grid opened later than the start (World → Change world),
/// whose index the loader does not have, keeps it.
pub fn far_level_spacing(args: &Args, spec: &str) -> Option<f64> {
    let grid = ocw_worldstore::stream::file::grid_spec(spec).is_some()
        || ocw_worldstore::stream::grid::is_grid_url(spec);
    far_level_for(grid, far_view_index(args), FAR_VIEW_LOADED.get())
}

/// [`far_level_spacing`]: `grid` – the world is a grid zone; `index` –
/// its far view's index by the arguments; `loaded` – the index the app's
/// loader has (`None`: not made yet).
fn far_level_for(
    grid: bool,
    index: Option<String>,
    loaded: Option<&Option<String>>,
) -> Option<f64> {
    let drawn = index.is_some() && loaded.is_some_and(|l| *l == index);
    (!(grid && drawn)).then_some(ocw_render::far_terrain::FAR_SPACING_M)
}

/// How the far view checks its index: this run's trust store; an
/// unsigned `lod.json` or untrusted root only from this computer's files
/// (local builds) unless `--require-signed`, from the network only with
/// `--allow-unsigned` (spec 4.7.4 S-3c).
pub fn far_view_params(args: &Args, index: &str) -> ocw_worldstore::stream::grid::IndexParams {
    use ocw_world::manifest::UnsignedPolicy;
    let remote = index.starts_with("http://") || index.starts_with("https://");
    let warn = if remote {
        args.allow_unsigned
    } else {
        !args.require_signed
    };
    let opts = load_options(args).ok();
    ocw_worldstore::stream::grid::IndexParams {
        trust: opts.as_ref().map(|o| o.trust.clone()).unwrap_or_default(),
        now_unix_s: opts.map_or_else(ocw_worldstore::now_unix_s, |o| o.now_unix_s),
        policy: if warn {
            UnsignedPolicy::Warn
        } else {
            UnsignedPolicy::Refuse
        },
    }
}

pub fn load_options(args: &Args) -> Result<LoadOptions, String> {
    let trust = trust_config(args).trust_store()?;
    Ok(LoadOptions {
        allow_unsigned: args.allow_unsigned,
        require_signed: args.require_signed,
        ..LoadOptions::new(trust, cache(args))
    })
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("{msg}");
    std::process::exit(1);
}

/// `--list-worlds` and `--fetch-world`; exits when there is nothing to
/// ride afterwards.
pub fn handle_cli(args: &Args) {
    if args.list_worlds {
        println!("{}", list(args));
        std::process::exit(0);
    }
    if let Some(url) = &args.keep_region {
        keep_region(args, url);
    }
    let Some(url) = &args.fetch_world else {
        return;
    };
    let opts = load_options(args).unwrap_or_else(|e| fail(e));
    let policy = if args.allow_unsigned {
        UnsignedPolicy::Warn
    } else {
        UnsignedPolicy::Refuse
    };
    let transport = ocw_worldstore::fetch::transport_for(url);
    let mut last = 0u64;
    let fetched = ocw_worldstore::fetch(
        url,
        &opts.cache,
        &opts.trust,
        policy,
        opts.now_unix_s,
        &*transport,
        &mut |file, done, total| {
            // Every 10 %.
            let step = (total / 10).max(1);
            if done / step != last / step || done == total {
                println!(
                    "{file}: {:.1} / {:.1} MB",
                    done as f64 / 1e6,
                    total as f64 / 1e6
                );
            }
            last = done;
        },
    )
    .unwrap_or_else(|e| fail(format!("{url}: {e}")));
    println!(
        "installed {}@{} in {} ({:.1} MB downloaded) [{}]",
        fetched.entry.id,
        fetched.entry.version,
        fetched.entry.dir.display(),
        fetched.downloaded as f64 / 1e6,
        fetched.trust
    );
    if args.world.is_none() {
        println!(
            "ride it with: ocw-desktop --world {} --free-ride",
            fetched.entry.id
        );
        std::process::exit(0);
    }
}

/// `--keep-region URL`: *Keep for offline* of a region of a world on a
/// files site (spec 4.7.4 S-2).
fn keep_region(args: &Args, url: &str) {
    use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
    use ocw_worldstore::region_http::{HttpRegionSource, keep_area};
    let opts = load_options(args).unwrap_or_else(|e| fail(e));
    let hosts = ocw_client::public::world_hosts(&args.world_extra_hosts);
    hosts.check(url).unwrap_or_else(|e| fail(e));
    let started = std::time::Instant::now();
    // The centre: --keep-at, else the first route's start (the base is
    // streamed for it, into the stream's cache).
    let (centre, tile_m) = match args.keep_at {
        Some((x, z)) => ([x, z], None),
        None => {
            let o = crate::world_stream::open_url(args, url).unwrap_or_else(|e| fail(e));
            let pkg = o.base.package.base();
            let c = first_route_start(pkg).unwrap_or_else(|| {
                fail(format!(
                    "{url}: no route to keep a region around; give --keep-at X,Z"
                ))
            });
            (c, Some(f64::from(pkg.tile_size_m)))
        }
    };
    let tile_m = tile_m.unwrap_or(1000.0);
    let rings = ((args.keep_radius_km * 1000.0) / tile_m).ceil().max(0.0) as i32;
    let mut source = HttpRegionSource::new(
        HttpRangeFetch::new(HttpConfig {
            hosts,
            ..HttpConfig::default()
        }),
        "",
        opts.trust.clone(),
        opts.now_unix_s,
    )
    .with_meta(ocw_worldstore::stream::disk::meta_dir(opts.cache.root()));
    let regions = ocw_worldstore::stream::disk::RegionChunks::in_cache(opts.cache.root());
    let mut last = std::time::Instant::now();
    let st = keep_area(&mut source, url, centre, rings, &regions, &mut |s| {
        if last.elapsed().as_secs_f64() >= 1.0 {
            last = std::time::Instant::now();
            println!(
                "keeping: {} of {} chunks, {:.1} MB",
                s.fetched,
                s.chunks,
                s.fetched_bytes as f64 / 1e6
            );
        }
    })
    .unwrap_or_else(|e| fail(format!("{url}: {e}")));
    println!(
        "kept for offline: {} tiles around {:.0},{:.0} ({} rings) and the base – {} chunks, {:.1} MB ({:.1} MB fetched now) in {:.1} s",
        st.tiles,
        centre[0],
        centre[1],
        rings,
        st.chunks,
        st.bytes as f64 / 1e6,
        st.fetched_bytes as f64 / 1e6,
        started.elapsed().as_secs_f64()
    );
    if args.world.is_none() {
        std::process::exit(0);
    }
}

/// Where a package's first route starts (package metres).
fn first_route_start(pkg: &ocw_world::WorldPackage) -> Option<[f64; 2]> {
    let graph = pkg.graph.as_deref()?;
    let route = pkg.routes.first()?;
    let (id, from_m) = route.steps.iter().find_map(|s| match s {
        ocw_world::RouteStep::Edge { id, from_m, .. } => Some((*id, *from_m)),
        _ => None,
    })?;
    let edge = graph.edges.iter().find(|e| e.id == id)?;
    let p = ocw_world::network::EdgeGeometry::new(edge).point_at(from_m);
    Some([p[0], p[2]])
}

/// Loads `--world`, verified; the reason if it is refused.
pub fn try_load(args: &Args, spec: &str) -> Result<LoadedWorld, String> {
    let opts = load_options(args)?;
    let w = load_world(spec, &opts).map_err(|e| {
        format!(
            "{e}\n(world packages: spec §4.7; local builds load with a warning, cached ones must be signed unless --allow-unsigned)"
        )
    })?;
    if w.trust.is_trusted() {
        info!("world package {}", w.describe());
    } else {
        warn!("world package {}", w.describe());
        eprintln!("warning: world package {}", w.describe());
    }
    Ok(w)
}

/// The cache contents, one line per package version.
fn list(args: &Args) -> String {
    let opts = match load_options(args) {
        Ok(o) => o,
        Err(e) => return e,
    };
    let entries = opts.cache.list();
    if entries.is_empty() {
        return format!(
            "no world packages in {} (install one with --fetch-world URL)",
            opts.cache.root().display()
        );
    }
    let mut s = format!("world packages in {}:", opts.cache.root().display());
    for e in entries {
        let line = match e.manifest() {
            Ok(m) => {
                let size: u64 = m.manifest.files.iter().map(|f| f.size).sum();
                let trust = match m.verify_signature(&opts.trust, opts.now_unix_s) {
                    Ok(_) => "signed, trusted".to_string(),
                    Err(err) => format!("NOT TRUSTED: {err}"),
                };
                format!(
                    "{}@{}  \"{}\"  {:.1} MB  {trust}",
                    e.id,
                    e.version,
                    m.manifest.name,
                    size as f64 / 1e6
                )
            }
            Err(err) => format!("{}@{}  broken: {err}", e.id, e.version),
        };
        s.push_str("\n  ");
        s.push_str(&line);
    }
    s
}

pub struct WorldsPlugin;

impl Plugin for WorldsPlugin {
    fn build(&self, app: &mut App) {
        // The trusted world keys (spec §4.7 *User keys*).
        if let Some(args) = app.world().get_resource::<Args>() {
            let keys = trusted_keys(args);
            app.insert_resource(keys);
        }
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("worlds.info")
                .about("The loaded world package: id, version, content hash, trust, credits"),
            |world, _| {
                let w = world
                    .get_resource::<WorldInfo>()
                    .ok_or("no world package loaded")?;
                let neighbours = if w.neighbours.is_empty() {
                    "neighbours: none".to_string()
                } else {
                    format!("neighbours:\n  {}", w.neighbours.join("\n  "))
                };
                Ok(format!(
                    "{}\nidentity: {} (sha256 {})\ntrusted: {}\n{neighbours}\n{}",
                    w.description,
                    w.identity,
                    w.identity.content_hash,
                    if w.trusted { "yes" } else { "NO" },
                    w.attributions.join("\n")
                ))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("worlds.list").about("List the world packages in the local cache"),
            |world, _| Ok(list(world.resource::<Args>())),
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("worlds.verify")
                .about("Verify a world package (hashes and signature): the loaded one, or a path / cache id")
                .arg(Arg::new("world").required(false)),
            |world, m| {
                let spec = match m.get_one::<String>("world") {
                    Some(s) => s.clone(),
                    None => world
                        .get_resource::<WorldInfo>()
                        .map(|w| w.spec.clone())
                        .ok_or("no world package loaded; give a path or id")?,
                };
                let opts = load_options(world.resource::<Args>())?;
                let w = load_world(&spec, &opts).map_err(|e| format!("REFUSED: {e}"))?;
                Ok(format!(
                    "{}\n{}",
                    w.describe(),
                    w.attributions().join("\n")
                ))
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The desktop's memory on the Black Forest north grid (2026-12-15):
    /// the coarse far level of all 8199 tiles (600 – 700 MB) was built
    /// although the far view's pyramid draws the zone's far land. A grid
    /// whose index the app's loader has gets none; a package, a grid
    /// without a far view or one opened later (another index) keeps it.
    #[test]
    fn a_grid_drawn_by_the_far_view_builds_no_far_level() {
        let ix = || Some("/w/grid/v1/root.json".to_string());
        let far = Some(ocw_render::far_terrain::FAR_SPACING_M);
        assert_eq!(far_level_for(true, ix(), Some(&ix())), None);
        assert_eq!(far_level_for(false, ix(), Some(&ix())), far, "a package");
        assert_eq!(far_level_for(true, None, Some(&None)), far, "no far view");
        assert_eq!(far_level_for(true, ix(), None), far, "no loader yet");
        let other = Some("/w/grid/v2/root.json".to_string());
        assert_eq!(far_level_for(true, ix(), Some(&other)), far, "another grid");
        // What it tells a grid folder and a grid on a files site.
        assert!(ocw_worldstore::stream::grid::is_grid_url(
            "https://files.example.org/worlds/grid/latest"
        ));
    }
}
