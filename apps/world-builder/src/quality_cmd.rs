//! The findings, the quality level and the invariants of a world build
//! (spec 4.8.10 W1, Q4 (a); `ocw_worldgen::findings`):
//!
//! - `world-builder quality --world PKG --out DIR` measures a package:
//!   `DIR/findings.jsonl` (every finding: class, place, size, road or
//!   junction with its OSM ways, the causing stage), `DIR/quality.json`
//!   (the quality level per world and per class, the safety counts, the
//!   per-tile counts for the dashboard's map, the acceptance at the
//!   world's `quality_min`, the golden set's cases, optionally the object
//!   section estimate of Q6) and a summary on stdout. Read-only.
//! - `package` and the post-steps run the invariants after their stages
//!   ([`Checks`], [`after_post_step`]): the global `--invariants`
//!   (`fail`, the default: the safety classes whose stage is built fail
//!   the build at their first finding; `strict`: every safety class;
//!   `report`: measure only).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ocw_world::WorldPackage;
use ocw_worldgen::findings::{self, Mode, ProfileLedger, StageCheck};
use ocw_worldgen::lint::Parts;

static MODE: OnceLock<Mode> = OnceLock::new();

/// Sets the invariants' mode of this run (`--invariants`).
pub fn set_mode(m: Mode) {
    let _ = MODE.set(m);
}

pub fn mode() -> Mode {
    MODE.get().copied().unwrap_or_default()
}

/// Prints a stage's check and stops the build on a failing one.
fn conclude(c: &StageCheck) {
    println!("{}", c.summary());
    if let Some((class, text)) = &c.failure {
        eprintln!(
            "invariant broken after {}: {class} – {text} (spec 4.8.10 Q4: a safety class fails the build; `--invariants report` measures only)",
            c.stage
        );
        std::process::exit(1);
    }
}

/// The checks of one build: the profile ledger of the road graph and the
/// stage results.
#[derive(Default)]
pub struct Checks {
    pub ledger: ProfileLedger,
    pub done: Vec<StageCheck>,
    /// The joint height solve made the road heights (spec 4.8.10 B3): from
    /// then on no stage may write one (Q2 (b)).
    pub solved: bool,
}

impl Checks {
    /// After a stage that may write road heights: the ledger notes who
    /// wrote what, I5 is checked.
    pub fn graph(&mut self, stage: &'static str, g: &ocw_world::graph::RoadGraph) {
        self.ledger.record(stage, g);
        let c = findings::check_graph(stage, g, &self.ledger, mode());
        conclude(&c);
        self.done.push(c);
        if self.solved {
            let c = findings::check_b3_last(stage, g, &self.ledger, mode());
            conclude(&c);
        }
    }

    /// After a stage of the package: the lint's `parts`.
    pub fn package(&mut self, stage: &str, pkg: &WorldPackage, parts: Parts) {
        let r = ocw_worldgen::lint::lint_parts(pkg, None, parts);
        let c = findings::check_report(stage, pkg, &r, mode());
        conclude(&c);
        self.done.push(c);
    }
}

/// The checks of the `package` build running in this process.
static BUILD: std::sync::Mutex<Option<Checks>> = std::sync::Mutex::new(None);

fn with_build(f: impl FnOnce(&mut Checks)) {
    let mut b = BUILD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = b.as_mut() {
        f(c);
    }
}

/// `package` starts: its stages are checked from here on.
pub fn begin_build() {
    *BUILD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Checks::default());
}

/// After a road-height stage of the build's own graph (I5, the ledger).
pub fn graph_stage(stage: &'static str, g: &ocw_world::graph::RoadGraph) {
    with_build(|c| c.graph(stage, g));
}

/// The joint height solve made the build's road heights: every later
/// check verifies that it wrote every road last (spec 4.8.10 Q2 (b)).
pub fn heights_solved() {
    with_build(|c| c.solved = true);
}

/// After a stage of the package (the lint's `parts`).
pub fn package_stage(stage: &str, pkg: &WorldPackage, parts: Parts) {
    with_build(|c| c.package(stage, pkg, parts));
}

/// The build's last check, on the finished package before it is written:
/// every invariant, and the findings report and quality level beside the
/// package (`<out>.findings.jsonl`, `<out>.quality.json`).
pub fn finish_build(pkg: &WorldPackage, out: &Path) {
    let Some(mut checks) = BUILD.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    // The stored heights are the height solve's (Q2 (b)): the package's
    // graph against the ledger.
    if checks.solved
        && let Some(g) = pkg.graph.as_deref()
    {
        checks.ledger.record("package (after the height solve)", g);
        let b3 = findings::check_b3_last("package", g, &checks.ledger, mode());
        println!(
            "invariants after package: {} road profiles, the height solve wrote every one last: {}",
            g.edges.len(),
            if b3.counts.is_empty() { "yes" } else { "no" }
        );
        conclude(&b3);
        checks.done.push(b3);
    }
    use ocw_worldgen::stages::time as stage;
    let mut r = stage("lint", || ocw_worldgen::lint::lint_all(pkg, None));
    stage("steep roads as ridden", || {
        crate::steep_cmd::check(pkg, &mut r)
    });
    // Holes in the road surface as both apps draw it (I14, W2b (6)).
    stage("road surface holes", || {
        crate::holes_cmd::check(pkg, &mut r)
    });
    // The road rules on the drawn meshes (I18 – I23, W2c (7)).
    stage("road rules", || crate::road_rules_cmd::check(pkg, &mut r));
    // Windows and doors under the drawn ground (4.8.11 (d)).
    stage("building openings", || {
        crate::buildings_cmd::check(pkg, &mut r)
    });
    // No plant on a road (I1, spec 4.6.1; decision 2026-12-11: `package`
    // fails on one, OSM-mapped trees excepted), after the final plants.
    stage("plants (I1)", || plants(pkg, &mut r));
    // No wall, railing or pillar on a road (I25, decision 2026-12-20):
    // the bridges' structures and the road dress's walls as drawn.
    stage("walls on roads (I25)", || {
        crate::walls_cmd::check(pkg, &mut r)
    });
    let (c, records, level) = stage("findings, quality level", || {
        (
            findings::check_report("package", pkg, &r, mode()),
            findings::records(pkg, &r),
            findings::quality_level(pkg, &r),
        )
    });
    let min = ocw_world::recipe::Recipe::read_beside(out)
        .ok()
        .flatten()
        .and_then(|r| r.quality_min);
    let quality_min = findings::quality_min(None, min).unwrap_or(findings::QUALITY_MIN_DEFAULT);
    let acc = findings::accept(&level, quality_min, None, mode());
    let stages: Vec<serde_json::Value> = checks
        .done
        .drain(..)
        .chain(std::iter::once(c.clone()))
        .map(|s| serde_json::json!({ "stage": s.stage, "counts": s.counts }))
        .collect();
    let beside = |ext: &str| {
        let mut p = out.as_os_str().to_owned();
        p.push(ext);
        PathBuf::from(p)
    };
    let _ = std::fs::write(beside(".findings.jsonl"), findings::jsonl(&records));
    let summary = serde_json::json!({
        "world": world_name(out),
        "measured": jiff_now(),
        "findings": records.len(),
        "level": level,
        "acceptance": acc,
        "stages": stages,
        "invariants_mode": format!("{:?}", mode()).to_lowercase(),
    });
    let _ = std::fs::write(
        beside(".quality.json"),
        serde_json::to_string_pretty(&summary).expect("quality json"),
    );
    println!(
        "quality level {:.2} % of {:.1} km (quality_min {quality_min} %): {}; {} findings in {}",
        level.level_pct,
        level.road_m / 1000.0,
        if acc.accepted {
            "accepted"
        } else {
            "not accepted"
        },
        records.len(),
        beside(".findings.jsonl").display()
    );
    conclude(&c);
}

/// The plants on roads (I1) as lint findings; the OSM-mapped trees at or
/// on a road stand where mapped (decision 2026-12-11) and are only
/// counted on stdout.
pub fn plants(pkg: &WorldPackage, r: &mut ocw_worldgen::lint::LintReport) {
    let rep = ocw_world::road_clear::check_package(pkg);
    let mapped = rep.mapped_by_spot();
    if !mapped.is_empty() {
        let spots: Vec<String> = mapped
            .into_iter()
            .map(|(s, n)| format!("{} {n}", s.label()))
            .collect();
        println!(
            "plants: {} OSM-mapped trees at or on a road stand where mapped (not a failure): {}",
            rep.mapped_drawn().count(),
            spots.join(", ")
        );
    }
    for v in rep.in_water {
        r.found.push(ocw_worldgen::lint::Found {
            key: "plants.in_water".into(),
            amount: 1.0,
            case: ocw_worldgen::lint::Case {
                value: 1.0,
                at: [v.plant.foot[0], v.plant.foot[2]],
                osm: 0,
                note: format!("{} in detailed water", v.plant.source.label()),
            },
            place: ocw_worldgen::lint::Place::Point,
        });
    }
    for v in rep.violations {
        r.found.push(ocw_worldgen::lint::Found {
            key: match v.conflict.surface {
                ocw_world::road_clear::OnSurface::Tunnel(_) => "plants.in_tunnel".into(),
                _ => "plants.on_road".into(),
            },
            amount: 1.0,
            case: ocw_worldgen::lint::Case {
                value: v.conflict.by_m,
                at: [v.plant.foot[0], v.plant.foot[2]],
                osm: 0,
                note: format!(
                    "{} on a {} ({})",
                    v.plant.source.label(),
                    v.conflict.surface.label(),
                    v.conflict.part.label()
                ),
            },
            place: ocw_worldgen::lint::Place::Point,
        });
    }
}

/// The invariants of a post-step on a built package (4.8.10 W1: each
/// post-step ends with its invariants), before it is written.
pub fn after_post_step(name: &str, pkg: &WorldPackage) {
    let mut parts = Parts::NONE;
    // The road rules on the drawn meshes (I18 – I23, W2c (7)).
    let mut road_rules = false;
    match name {
        "junctions" => {
            parts.roads = true;
            parts.junctions = true;
            road_rules = true;
        }
        "smooth-terrain" => {
            parts.roads = true;
            parts.borders = true;
        }
        "tunnels" => {
            parts.roads = true;
            parts.tunnels = true;
            parts.borders = true;
        }
        "shores" => {
            parts.water = true;
            parts.borders = true;
        }
        "street-lamps" => parts.objects = true,
        // The barrier lines are cut at the kerb (W2c (5)): I23.
        "obstacles" => {
            parts.objects = true;
            road_rules = true;
        }
        "vegetation" => {
            let mut r = ocw_worldgen::lint::LintReport::default();
            plants(pkg, &mut r);
            let c = findings::check_report(name, pkg, &r, mode());
            conclude(&c);
            return;
        }
        _ => return,
    }
    let mut c = Checks::default();
    c.package(name, pkg, parts);
    // The junction sections change the drawn surfaces: their holes (I14)
    // and the road rules (I18 – I23); the barrier cut the barriers (I23).
    if name == "junctions" || road_rules {
        let mut r = ocw_worldgen::lint::LintReport {
            keep_all: true,
            ..Default::default()
        };
        if name == "junctions" {
            crate::holes_cmd::check(pkg, &mut r);
        }
        if road_rules {
            crate::road_rules_cmd::check(pkg, &mut r);
        }
        conclude(&findings::check_report(name, pkg, &r, mode()));
    }
}

/// The arguments of `world-builder quality`.
pub struct QualityArgs {
    pub world: PathBuf,
    pub out: PathBuf,
    pub pbf: Vec<PathBuf>,
    pub quality_min: Option<f64>,
    pub published: Option<PathBuf>,
    pub golden: Option<PathBuf>,
    pub name: Option<String>,
    pub plants: bool,
    pub objects: bool,
    /// Skip the measure of holes (I14; a quick look only).
    pub no_holes: bool,
    /// Skip the road rules' detectors (I18 – I23; a quick look only).
    pub no_road_rules: bool,
    /// The packages of the neighbouring UTM zones (R4).
    pub across: Vec<PathBuf>,
}

/// The world's name for the golden set: the package's file stem.
fn world_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.trim_end_matches(".ocwpkg").to_string())
        .unwrap_or_default()
}

/// `world-builder quality`.
pub fn run(a: QualityArgs) {
    let t = std::time::Instant::now();
    let pkg = crate::read_package(&a.world);
    let name = a.name.clone().unwrap_or_else(|| world_name(&a.world));
    let recipe_min = ocw_world::recipe::Recipe::read_beside(&a.world)
        .ok()
        .flatten()
        .and_then(|r| r.quality_min);
    let quality_min = findings::quality_min(a.quality_min, recipe_min).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let water = crate::read_water(&pkg, &a.pbf);
    // The ways' OSM layers separate crossings (the plan check, 4.8.10 W2).
    if !a.pbf.is_empty() {
        match ocw_worldgen::plan_check::read_layers_all(&a.pbf) {
            Ok(l) => ocw_worldgen::plan_check::keep_layers(Some(l)),
            Err(e) => eprintln!("layers: {e}"),
        }
    }
    let mut r = ocw_worldgen::lint::lint_all(&pkg, water.as_ref().map(|w| &w.0));
    // Water where OSM has land (I10): its worst places become findings.
    if let Some((_, t)) = &water
        && t.count > 0
    {
        for c in &t.worst {
            r.add_at(
                "water.on_land",
                c.value,
                c.clone(),
                ocw_worldgen::lint::Place::Point,
            );
        }
        r.tallies.insert("water.on_land".into(), t.clone());
    }
    if a.plants {
        plants(&pkg, &mut r);
    }
    if !a.no_holes {
        crate::holes_cmd::check(&pkg, &mut r);
    }
    // Windows and doors under the drawn ground (4.8.11 (d)).
    crate::buildings_cmd::check(&pkg, &mut r);
    if !a.no_road_rules {
        let across: Vec<WorldPackage> = a.across.iter().map(|p| crate::read_package(p)).collect();
        let across: Vec<&WorldPackage> = across.iter().collect();
        let rep = crate::road_rules_cmd::measure(&pkg, None, &across);
        crate::road_rules_cmd::add_findings(&pkg, &rep, &mut r);
    }
    crate::steep_cmd::check(&pkg, &mut r);
    let records = findings::records(&pkg, &r);
    let level = findings::quality_level(&pkg, &r);
    let published = a.published.as_ref().map(|p| {
        let text = std::fs::read_to_string(p).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(2);
        });
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(2);
        });
        serde_json::from_value::<findings::QualityLevel>(v["level"].clone()).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(2);
        })
    });
    let acc = findings::accept(&level, quality_min, published.as_ref(), mode());
    let golden = a.golden.as_ref().map(|p| {
        let text = std::fs::read_to_string(p).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(2);
        });
        let set = ocw_worldgen::golden::GoldenSet::parse(&text).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(2);
        });
        set.of_world(&name)
            .map(|c| ocw_worldgen::golden::measure(c, &records, mode()))
            .collect::<Vec<_>>()
    });
    let objects = a.objects.then(|| ocw_worldgen::object_size::measure(&pkg));
    let _ = std::fs::create_dir_all(&a.out);
    let write = |file: &str, text: String| {
        let p = a.out.join(file);
        std::fs::write(&p, text).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(2);
        });
    };
    write("findings.jsonl", findings::jsonl(&records));
    let package_bytes = std::fs::metadata(&a.world).ok().map(|m| m.len());
    let summary = serde_json::json!({
        "world": name,
        "package": a.world.display().to_string(),
        "package_bytes": package_bytes,
        "measured": jiff_now(),
        "findings": records.len(),
        "level": level,
        "acceptance": acc,
        "golden": golden,
        "objects": objects,
        "invariants_mode": format!("{:?}", mode()).to_lowercase(),
    });
    write(
        "quality.json",
        serde_json::to_string_pretty(&summary).expect("quality json"),
    );
    // The summary.
    println!(
        "{name}: quality level {:.2} % of {:.1} km of road free of quality findings (quality_min {quality_min} %): {}",
        level.level_pct,
        level.road_m / 1000.0,
        if acc.accepted {
            "accepted"
        } else {
            "not accepted"
        }
    );
    for (cls, l) in &level.classes {
        println!(
            "  {cls} ({}{}): {} findings, {:.0} m of road, level {:.2} %",
            l.invariant,
            match l.severity {
                Some(findings::Severity::Safety) => ", safety",
                _ => "",
            },
            l.findings,
            l.affected_m,
            l.level_pct
        );
    }
    for (cls, n) in &acc.safety_failures {
        println!("  safety class failing: {cls} ({n})");
    }
    for (cls, n, m) in &acc.safety_pending {
        println!("  safety class pending until {m}: {cls} ({n})");
    }
    for (cls, then, now) in &acc.ratchet_failures {
        println!("  worse than the published version: {cls} {then:.2} % -> {now:.2} %");
    }
    for g in golden.iter().flatten() {
        println!(
            "  golden: {} – {} {} (worst {:.2}){}",
            g.name,
            g.count,
            g.class,
            g.worst,
            if g.within {
                " within its bound".to_string()
            } else {
                format!(
                    " outside its bound{}",
                    g.since
                        .as_deref()
                        .map_or(String::new(), |s| format!(", pending until {s}"))
                )
            }
        );
    }
    if let Some(o) = &objects {
        print!("{}", o.text(package_bytes));
    }
    println!(
        "findings: {} in {} ({:.1} s)",
        records.len(),
        a.out.join("findings.jsonl").display(),
        t.elapsed().as_secs_f64()
    );
    let golden_fails = golden.iter().flatten().any(|g| g.fails);
    if mode() != Mode::Report && (!acc.safety_failures.is_empty() || golden_fails) {
        std::process::exit(1);
    }
}

/// Now as an RFC 3339 time stamp (UTC).
fn jiff_now() -> String {
    let s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // Days and seconds into a civil date (UTC).
    let (days, secs) = ((s / 86_400) as i64, s % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_stamps_are_civil_dates() {
        let s = jiff_now();
        assert_eq!(s.len(), 20, "{s}");
        assert!(s.starts_with("20"), "{s}");
        assert!(s.ends_with('Z'));
    }

    #[test]
    fn world_names_are_the_package_stems() {
        assert_eq!(
            world_name(Path::new("data/blackforest/blackforest-north.ocwpkg")),
            "blackforest-north"
        );
    }
}
