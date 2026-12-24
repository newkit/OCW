//! The small plants beside the road (spec 4.6.2 *Real plants near the
//! camera*): `flora/ground/*.glb`, made offline by tools/plantgen/ground.mjs
//! from TreeGen Studio (threejs-tree-gen). Every one loads through the model
//! library and keeps the contract: its triangle budget, the origin at its
//! foot, vertex colours whose mean shade is 1, no pictures yet but the
//! coordinates for them.

use std::collections::BTreeMap;

use glam::Vec3;
use ocw_assets::check::{self, Severity};
use ocw_assets::kinds::{self, Kind};
use ocw_assets::library::ModelLibrary;

/// The plants and how many variants each has at least.
const PLANTS: [(&str, usize); 7] = [
    ("grass-tuft-meadow", 3),
    ("grass-tuft-daisy", 2),
    ("grass-stalks-dry", 3),
    ("fern-fronds-lady", 3),
    ("shrub-bilberry-low", 3),
    ("shrub-heather-low", 3),
    ("shrub-thicket-low", 3),
];

#[test]
fn ground_plants_load_and_keep_the_contract() {
    let lib = ModelLibrary::embedded();
    let all: Vec<_> = lib
        .of_kind(Kind::Plant)
        .filter(|e| kinds::is_ground_plant(&e.file))
        .cloned()
        .collect();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &all {
        let id = e.id();
        let (name, _) = *PLANTS
            .iter()
            .find(|(n, _)| e.file.starts_with(&format!("flora/ground/{n}-")))
            .unwrap_or_else(|| panic!("{id}: not a known ground plant"));
        *seen.entry(name).or_default() += 1;
        let m = lib.get(id).unwrap_or_else(|err| panic!("{id}: {err}"));
        let bytes = lib.bytes(id).unwrap();
        let errors: Vec<String> = check::check(e, &m, bytes.len())
            .into_iter()
            .filter(|f| f.severity == Severity::Error)
            .map(|f| f.to_string())
            .collect();
        assert!(errors.is_empty(), "{id}: {errors:#?}");
        let budget = kinds::near_plant_budget(&e.file).expect("a budget");
        assert!(
            (30..=budget).contains(&m.triangles()),
            "{id}: {} triangles, at most {budget}",
            m.triangles()
        );
        let ocw = m.ocw().expect("extras.ocw");
        assert_eq!(ocw["level"], "ground", "{id}");
        assert_eq!(ocw["id"], id, "{id}");
        let size = ocw["size_m"].as_f64().expect("size_m") as f32;
        let shade = m.shade_scale();
        assert_eq!(m.nodes.len(), 1, "{id}: nodes");
        let (mut area, mut light) = (0.0_f32, 0.0_f32);
        let mut top = 0.0_f32;
        for p in &m.nodes[0].primitives {
            let slot = m.materials[p.material].name.as_str();
            assert!(
                ["leaf", "leaf_core", "bark", "petal"].contains(&slot),
                "{id}: slot {slot}"
            );
            let n = p.positions.len();
            assert_eq!((p.colors.len(), p.uvs.len()), (n, n), "{id}");
            assert_eq!(p.uvs_b.len(), n, "{id}: TEXCOORD_1, the picture's place");
            assert!(
                p.uvs_b
                    .iter()
                    .flatten()
                    .all(|v| (-1e-4..=1.0001).contains(v)),
                "{id}: picture coordinates outside 0 … 1"
            );
            for (v, uv) in p.positions.iter().zip(&p.uvs) {
                assert!(v[1] >= -1e-4, "{id}: {v:?} under the ground");
                assert!((uv[0] - v[1]).abs() < 1e-3, "{id}: uv.x is the height");
                assert!(
                    v[0].hypot(v[2]) < 1.6 * size,
                    "{id}: {v:?} far from its foot"
                );
                top = top.max(v[1]);
            }
            for t in p.indices.chunks(3) {
                let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(p.positions[t[k] as usize]));
                let cross = (b - a).cross(c - a);
                let normals: Vec3 = t.iter().map(|&i| Vec3::from(p.normals[i as usize])).sum();
                assert!(cross.dot(normals) >= -1e-7, "{id}: a back face");
                if slot == "leaf" {
                    let s: f32 = t.iter().map(|&i| p.colors[i as usize][0]).sum();
                    area += cross.length() / 2.0;
                    light += cross.length() / 2.0 * s / 3.0 * shade;
                }
            }
        }
        // As tall as the simple bit it stands in for, or nearly (the
        // simple fern's fronds droop to under half their length).
        assert!(
            (0.55..=1.25).contains(&(top / size)),
            "{id}: {top} m for a bit of {size} m"
        );
        assert!(
            (light / area - 1.0).abs() < 0.06,
            "{id}: mean shade {}",
            light / area
        );
    }
    for (name, n) in PLANTS {
        assert!(
            seen.get(name).copied().unwrap_or(0) >= n,
            "{name}: {seen:?}"
        );
    }
}

#[test]
fn ground_plant_names_and_budgets() {
    let f = "flora/ground/fern-fronds-lady-a.glb";
    assert!(kinds::is_ground_plant(f) && kinds::is_near_plant(f) && !kinds::is_close_plant(f));
    assert!(kinds::check_name(f, Kind::Plant).is_ok());
    assert!(kinds::check_name(f, Kind::Prop).is_err());
    assert_eq!(kinds::budget_of(Kind::Plant, f), (120, None));
    assert_eq!(
        kinds::budget_of(Kind::Plant, "flora/close/tree-beech-round-a.glb"),
        (kinds::CLOSE_PLANT_BUDGET, None)
    );
    // An unknown function has no budget of its own: a basic plant's rules.
    assert_eq!(
        kinds::near_plant_budget("flora/ground/moss-pad-a.glb"),
        None
    );
}

/// The second texture coordinates survive writing and reading a file.
#[test]
fn picture_coordinates_are_written_and_read() {
    let lib = ModelLibrary::embedded();
    let m = lib.get("flora/ground/grass-tuft-meadow-a").unwrap();
    let bytes = ocw_assets::glb::write(&m);
    let again = ocw_assets::glb::read(&bytes).unwrap();
    assert_eq!(
        again.nodes[0].primitives[0].uvs_b,
        m.nodes[0].primitives[0].uvs_b
    );
}
