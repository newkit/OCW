//! Publishing the earth folder and its GC (spec 4.7.5 *E4d – built*): a
//! made-up earth of two strips (Vaduz, Andorra) merged on "marge", sent
//! to a site folder incrementally with a reader checking the site between
//! every two writes, and the GC keeping the files of the kept versions.
//! Made-up land and keys only.

use super::*;
use ocw_worldstore::stream::made_up::earth as made_up;

fn check() -> Check {
    Check {
        trust: made_up::trust(),
        allow_unsigned: false,
    }
}

/// A Vaduz strip with every height of one tile raised (a rebuild: that
/// tile's file changes, the others stay byte for byte).
fn vaduz_rebuilt() -> ocw_world::WorldPackage {
    let mut pkg = made_up::vaduz();
    let t = pkg.tiles.values_mut().next().unwrap();
    for h in &mut t.heights {
        *h += 1.0;
    }
    ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
}

/// A reader of the site as an app is: `root.json` (if any) opened and
/// every super-square, manifest and object it names found and intact.
fn reader_finds_everything(site: &Path) -> Result<(), String> {
    if !site.join(EARTH_ROOT_FILE).exists() {
        return Ok(());
    }
    crate::earth_cmd::verify(site, &made_up::trust(), false, true).map(|_| ())
}

/// Publish: the first publish sends everything, root last; a second
/// version sends only its new files (the Vaduz objects already there are
/// not sent again); between any two writes a reader finds every file the
/// site's root names; a dry run changes nothing; nothing is deleted.
#[test]
fn publishing_is_incremental_and_never_shows_a_root_without_its_files() {
    let tmp = tempfile::tempdir().unwrap();
    let (src, site) = (
        tmp.path().join("marge-earth"),
        tmp.path().join("site/worlds/earth"),
    );
    let now = now_unix();
    let (v1, _) = made_up::merge(&src, "vaduz", &made_up::vaduz(), now);
    let mut writes = Vec::new();
    let mut observe = |p: &str| {
        writes.push(p.to_string());
        reader_finds_everything(&site).unwrap_or_else(|e| panic!("after {p}: {e}"));
    };
    let r1 = publish(&src, &site, &check(), false, &mut observe).unwrap();
    assert_eq!(r1.versions, vec![v1.clone()]);
    assert_eq!(r1.root_moved_to.as_deref(), Some(v1.as_str()));
    assert_eq!(
        &writes[writes.len() - 2..],
        &["root.json".to_string(), "latest".to_string()],
        "the root last"
    );
    let first_objects = r1.written["objects"];
    assert!(first_objects > 5, "{r1:?}");
    // The site is whole and names v1.
    let rep = crate::earth_cmd::verify(&site, &made_up::trust(), false, true).unwrap();
    assert_eq!(rep.version, v1);

    // Andorra merged: version 2. A dry run counts and writes nothing.
    let (v2, sha2) = made_up::merge(&src, "andorra", &made_up::andorra(), now + 60);
    let dry = publish(&src, &site, &check(), true, &mut |_| {
        panic!("a dry run writes")
    })
    .unwrap();
    assert_eq!(dry.versions, vec![v2.clone()]);
    assert_eq!(latest_of(&site).map(|v| v.to_string()), Some(v1.clone()));
    // The plan for another machine: the same order, root from versions/.
    let plan_json = plan(&src, Some(&site), None, &check()).unwrap().to_json();
    let pj: serde_json::Value = serde_json::from_str(&plan_json).unwrap();
    let names: Vec<&str> = pj["phases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, PHASES);
    assert_eq!(pj["root_sha256"], sha2.to_string());
    assert_eq!(pj["root_json_from"], format!("versions/{v2}.json"));

    writes.clear();
    let mut observe = |p: &str| {
        writes.push(p.to_string());
        reader_finds_everything(&site).unwrap_or_else(|e| panic!("after {p}: {e}"));
    };
    let r2 = publish(&src, &site, &check(), false, &mut observe).unwrap();
    assert_eq!(r2.written, dry.written, "the dry run counted the same");
    assert!(
        r2.had > 0,
        "files of the version already on the site are not sent again: {r2:?}"
    );
    assert!(
        r2.written["objects"] <= first_objects,
        "only Andorra's objects: {r2:?}"
    );
    assert_eq!(writes.last().map(String::as_str), Some("latest"));
    let rep = crate::earth_cmd::verify(&site, &made_up::trust(), false, true).unwrap();
    assert_eq!(rep.version, v2);
    assert!(rep.squares >= 2, "both strips' squares: {rep:?}");
    // Both versions stay on the site (a ride pinned to v1 reads it).
    assert!(site.join(format!("versions/{v1}.json")).is_file());
    // Published again: nothing to do.
    let r3 = publish(&src, &site, &check(), false, &mut |_| panic!("nothing new")).unwrap();
    assert!(
        r3.versions.is_empty() && r3.root_moved_to.is_none(),
        "{r3:?}"
    );
}

/// A site that is newer than the source (another publisher moved it on)
/// keeps its root: the older versions are added, `latest` stays.
#[test]
fn a_newer_site_keeps_its_root() {
    let tmp = tempfile::tempdir().unwrap();
    let (src, site) = (tmp.path().join("src"), tmp.path().join("site"));
    let now = now_unix();
    made_up::merge(&src, "vaduz", &made_up::vaduz(), now);
    let full = tmp.path().join("full");
    made_up::merge(&full, "vaduz", &made_up::vaduz(), now);
    let (v2, _) = made_up::merge(&full, "andorra", &made_up::andorra(), now + 60);
    publish(&full, &site, &check(), false, &mut |_| {}).unwrap();
    let r = publish(&src, &site, &check(), false, &mut |_| {}).unwrap();
    assert!(r.root_moved_to.is_none(), "{r:?}");
    assert_eq!(latest_of(&site).map(|v| v.to_string()), Some(v2));
}

/// The GC keeps every `versions/` file and the files of the kept versions;
/// a dry run deletes nothing; only files no kept version names go, and a
/// pinned version (`--keep`) keeps its files.
#[test]
fn the_gc_keeps_the_files_of_kept_versions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("earth");
    let now = now_unix();
    let (v1, _) = made_up::merge(&dir, "vaduz", &made_up::vaduz(), now - 40 * 86_400);
    let (v2, _) = made_up::merge(&dir, "vaduz", &vaduz_rebuilt(), now - 30 * 86_400);
    let (v3, _) = made_up::merge(&dir, "andorra", &made_up::andorra(), now - 20 * 86_400);
    let rule = GcRule {
        keep_newest: 1,
        keep_days: 14,
        keep: Vec::new(),
        min_age: Duration::ZERO,
    };
    // Kept: v3 only. v1's and v2's own tile, manifest and super-square go.
    let dry = gc(&dir, &rule, &check(), false, now).unwrap();
    assert_eq!(dry.kept, vec![v3.clone()]);
    assert_eq!(dry.not_kept, vec![v1.clone(), v2.clone()]);
    assert!(!dry.removable.is_empty());
    assert!(
        dry.removable.iter().all(|(p, _)| dir.join(p).is_file()),
        "a dry run deletes nothing"
    );
    let objects = dry
        .removable
        .iter()
        .filter(|(p, _)| p.starts_with("objects/"))
        .count();
    assert!(
        objects >= 1,
        "v1's tile before the rebuild: {:?}",
        dry.removable
    );
    // Pinned v1: its files stay.
    let pinned = gc(
        &dir,
        &GcRule {
            keep: vec![v1.clone()],
            ..rule.clone()
        },
        &check(),
        false,
        now,
    )
    .unwrap();
    assert!(
        pinned
            .removable
            .iter()
            .all(|(p, _)| !p.starts_with("objects/")),
        "{:?}",
        pinned.removable
    );
    // Too young: nothing goes.
    let young = gc(
        &dir,
        &GcRule {
            min_age: Duration::from_secs(3600),
            ..rule.clone()
        },
        &check(),
        true,
        now,
    )
    .unwrap();
    assert_eq!((young.removed, young.too_young), (0, dry.removable.len()));
    // Deleted: the kept version is whole, every versions/ file stays.
    let done = gc(&dir, &rule, &check(), true, now).unwrap();
    assert_eq!(done.removed, dry.removable.len());
    crate::earth_cmd::verify(&dir, &made_up::trust(), false, true).unwrap();
    for v in [&v1, &v2, &v3] {
        assert!(dir.join(format!("versions/{v}.json")).is_file(), "{v}");
    }
    // Version 1 lost its own files: pinned afterwards, the GC says so and
    // removes nothing (a kept version must be whole).
    let e = gc(
        &dir,
        &GcRule {
            keep: vec![v1.clone()],
            ..rule
        },
        &check(),
        true,
        now,
    )
    .unwrap_err();
    assert!(e.contains(&v1), "{e}");
}
