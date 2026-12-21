//! The close plant models (spec 4.6.1 *Close plant models*, T1):
//! `flora/close/*.glb`, made offline by tools/plantgen from TreeGen Studio
//! (threejs-tree-gen). Every one loads through the model library, keeps the
//! contract (origin at the stem base, the crown slot and `bark`, vertex
//! colours and no textures, its triangle budget) and has the height and
//! crown size of the basic model it stands in for, so placement and the
//! road rules stay the same.

use glam::Vec3;
use ocw_assets::check::{self, Severity};
use ocw_assets::kinds::{self, Kind};
use ocw_assets::library::ModelLibrary;
use ocw_assets::model::Model;

/// The bounds of a model's `plant` node (its near model, without `lod1`).
fn near_bounds(m: &Model) -> (Vec3, Vec3) {
    let plant = m.node("plant").expect("node `plant`");
    m.bounds_where(|i| i == plant).expect("vertices")
}

/// The crown's half width across (x and z averaged), from its slot's
/// primitives.
fn crown_radius(m: &Model, slot: &str) -> f32 {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let plant = m.node("plant").expect("node `plant`");
    for p in &m.nodes[plant].primitives {
        if m.materials[p.material].name != slot {
            continue;
        }
        for v in &p.positions {
            lo = lo.min(Vec3::from(*v));
            hi = hi.max(Vec3::from(*v));
        }
    }
    (hi.x - lo.x + hi.z - lo.z) / 4.0
}

fn crown_slot(m: &Model) -> String {
    m.materials
        .iter()
        .map(|x| x.name.clone())
        .find(|n| n != "bark")
        .expect("a crown slot")
}

#[test]
fn close_plant_models_load_keep_the_contract_and_match_their_basic_model() {
    let lib = ModelLibrary::embedded();
    let close: Vec<_> = lib
        .of_kind(Kind::Plant)
        .filter(|e| kinds::is_close_plant(&e.file))
        .cloned()
        .collect();
    // T1: beech, Norway spruce and Canary pine, three seeds each.
    for stem in [
        "tree-beech-round",
        "tree-spruce-conical",
        "tree-pine-canary",
    ] {
        let n = close
            .iter()
            .filter(|e| e.file.starts_with(&format!("flora/close/{stem}-")))
            .count();
        assert!(n >= 2, "{stem}: {n} close models");
    }
    for e in &close {
        let id = e.id();
        let m = lib.get(id).unwrap_or_else(|err| panic!("{id}: {err}"));
        let bytes = lib.bytes(id).unwrap();
        // The validator: no error (the close budget, no `lod1`).
        let errors: Vec<String> = check::check(e, &m, bytes.len())
            .into_iter()
            .filter(|f| f.severity == Severity::Error)
            .map(|f| f.to_string())
            .collect();
        assert!(errors.is_empty(), "{id}: {errors:#?}");
        let ocw = m.ocw().expect("extras.ocw");
        assert_eq!(ocw["kind"], "plant", "{id}");
        assert_eq!(ocw["level"], "close", "{id}");
        assert_eq!(ocw["id"], id, "{id}");
        assert_eq!(ocw["species"].as_str(), e.species.as_deref(), "{id}");
        // No textures, no alpha cutouts: plain glTF materials, vertex
        // colours at most 1 (× shade_scale when drawn) and the sway height.
        let json = String::from_utf8_lossy(
            &bytes[20..20 + u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize],
        )
        .into_owned();
        for key in [
            "\"images\"",
            "\"textures\"",
            "\"samplers\"",
            "alphaMode",
            "Texture\"",
        ] {
            assert!(!json.contains(key), "{id}: {key} in the file");
        }
        // One node, the crown slot and bark.
        assert_eq!(m.nodes.len(), 1, "{id}: nodes");
        assert_eq!(m.nodes[0].name, "plant", "{id}");
        assert!(
            m.node("lod1").is_none(),
            "{id}: lod1 (the basic model is the far level)"
        );
        let basic_id = ocw["matches"].as_str().expect("extras.ocw.matches");
        let basic = lib
            .get(basic_id)
            .unwrap_or_else(|err| panic!("{basic_id}: {err}"));
        assert_eq!(
            basic.ocw().unwrap()["species"],
            ocw["species"],
            "{id}: the basic model's species"
        );
        let slot = crown_slot(&basic);
        let mut names: Vec<&str> = m.materials.iter().map(|x| x.name.as_str()).collect();
        names.sort_unstable();
        let mut want = vec!["bark", slot.as_str()];
        want.sort_unstable();
        assert_eq!(names, want, "{id}: materials are the basic model's slots");
        for p in &m.nodes[0].primitives {
            assert_eq!(p.colors.len(), p.positions.len(), "{id}: COLOR_0");
            assert_eq!(
                p.uvs.len(),
                p.positions.len(),
                "{id}: TEXCOORD_0 (sway height)"
            );
            for c in &p.colors {
                assert!(
                    c.iter().all(|&x| (0.0..=1.0).contains(&x)),
                    "{id}: colour {c:?}"
                );
            }
            // Every triangle faces where its normals point (wound
            // outwards; the renderer culls back faces).
            let mut wrong = 0;
            for t in p.indices.chunks(3) {
                let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(p.positions[t[k] as usize]));
                let n: Vec3 = [0, 1, 2]
                    .map(|k| Vec3::from(p.normals[t[k] as usize]))
                    .iter()
                    .sum();
                if (b - a).cross(c - a).dot(n) <= 0.0 {
                    wrong += 1;
                }
            }
            assert!(
                wrong == 0,
                "{id}: {wrong} triangles face away from their normals"
            );
            for (v, uv) in p.positions.iter().zip(&p.uvs) {
                assert!(
                    (uv[0] - v[1].max(0.0)).abs() < 1e-3,
                    "{id}: uv.x is the height"
                );
            }
        }
        // Triangles: more detail than the basic model, within Q2's budget.
        let tris = m.triangles();
        let conifer = slot == "needle";
        let (lo, hi) = if conifer {
            (1_000, 2_000)
        } else {
            (1_500, kinds::CLOSE_PLANT_BUDGET)
        };
        assert!(
            (lo..=hi).contains(&tris),
            "{id}: {tris} triangles ({lo} – {hi})"
        );
        let basic_near = basic.triangles() - basic.triangles_below(basic.node("lod1"));
        assert!(
            tris > 3 * basic_near,
            "{id}: {tris} vs the basic {basic_near}"
        );
        // The origin is the stem base: on the ground, under the trunk.
        let (blo, bhi) = near_bounds(&m);
        assert!(blo.y.abs() < 0.05, "{id}: lowest point {}", blo.y);
        let mut foot = Vec3::ZERO;
        let mut n = 0.0;
        for p in &m.nodes[0].primitives {
            if m.materials[p.material].name == "bark" {
                for v in p.positions.iter().filter(|v| v[1] < 0.3) {
                    foot += Vec3::from(*v);
                    n += 1.0;
                }
            }
        }
        assert!(n > 0.0, "{id}: no trunk at the ground");
        let foot = foot / n;
        assert!(foot.x.hypot(foot.z) < 0.3, "{id}: trunk foot at {foot}");
        // The same height (within 10 %) and crown size (within 15 %) as
        // the basic model.
        let (_, top) = near_bounds(&basic);
        assert!(
            (bhi.y / top.y - 1.0).abs() <= 0.10,
            "{id}: {} m high, {basic_id} {} m",
            bhi.y,
            top.y
        );
        let (r, rb) = (crown_radius(&m, &slot), crown_radius(&basic, &slot));
        assert!(
            (r / rb - 1.0).abs() <= 0.15,
            "{id}: crown radius {r} m, {basic_id} {rb} m"
        );
    }
}

#[test]
fn close_plant_names_and_budget() {
    assert!(kinds::is_close_plant("flora/close/tree-beech-round-a.glb"));
    assert!(!kinds::is_close_plant("flora/tree-beech-round-a.glb"));
    assert!(kinds::check_name("flora/close/tree-beech-round-a.glb", Kind::Plant).is_ok());
    assert!(kinds::CLOSE_PLANT_BUDGET > Kind::Plant.budget().0);
}
