//! OSM areas for land use and buildings (spec §4.1, §4.6): closed ways and
//! multipolygon relations (outer and inner rings), plus open waterway lines.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::osm::{OsmError, Tags, Way};
use crate::water::network::{Control, Controls};

/// Keys whose ways or relations are read as areas or water lines.
const AREA_KEYS: [&str; 8] = [
    "landuse",
    "natural",
    "leisure",
    "building",
    "building:part",
    "waterway",
    "water",
    "man_made",
];

fn wanted(tags: &Tags) -> bool {
    AREA_KEYS.iter().any(|k| tags.contains_key(*k))
}

/// Tags kept on the ways read as areas: the area keys, building shape,
/// widths, and – for the water and bridge passes (spec §4.8) – culverts and
/// underground waterways (`waterway_width` leaves them out; before v2.32
/// the tag was dropped here, so culverts under roads were drawn as water),
/// names (river chains) and layers.
pub fn kept_key(k: &str) -> bool {
    AREA_KEYS.contains(&k)
        || k.starts_with("building")
        || k.starts_with("roof")
        || k.starts_with("bridge")
        || matches!(
            k,
            "height" | "min_height" | "width" | "area" | "tunnel" | "location" | "layer" | "name"
                | "intermittent" | "seasonal" | "embankment" | "tidal" | "lock" | "ford" | "barrier"
                // What grows on fields and plantations (VEGE, spec §14 Phase 8 T8).
                | "crop" | "produce" | "trees"
        )
}

/// Role of a multipolygon member way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Outer,
    Inner,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Relation {
    pub id: i64,
    pub tags: Tags,
    pub members: Vec<(i64, Role)>,
}

/// A ring or line of (lat, lon) points.
pub type LatLonRing = Vec<(f64, f64)>;

/// An area in lat/lon: rings closed implicitly (first point not repeated).
#[derive(Debug, Clone, PartialEq)]
pub struct OsmArea<'a> {
    /// OSM way id (positive) or relation id (negative).
    pub id: i64,
    pub tags: &'a Tags,
    pub outer: Vec<Vec<(f64, f64)>>,
    pub inner: Vec<Vec<(f64, f64)>>,
}

/// Tagged areas, multipolygons and waterways of an extract.
#[derive(Debug, Clone, Default)]
pub struct AreaData {
    pub nodes: HashMap<i64, (f64, f64)>,
    /// Tagged ways and untagged multipolygon members, by id.
    pub ways: HashMap<i64, Way>,
    /// Multipolygon relations with a wanted tag.
    pub relations: Vec<Relation>,
}

impl AreaData {
    /// Reads the areas from a PBF in three passes: relations (to know
    /// their member ways), ways, nodes.
    pub fn read_pbf(path: &Path) -> Result<Self, OsmError> {
        Self::read_pbf_with(path, Self::read_relations(path)?, None)
    }

    /// Also collect the tagged waterway nodes in the existing node pass.
    pub fn read_water_pbf(path: &Path) -> Result<(Self, Controls), OsmError> {
        let mut controls = Controls::new();
        let data = Self::read_pbf_with(path, Self::read_relations(path)?, Some(&mut controls))?;
        Ok((data, controls))
    }

    /// The first pass of [`AreaData::read_pbf`]: the multipolygon
    /// relations with a wanted tag.
    pub fn read_relations(path: &Path) -> Result<Vec<Relation>, OsmError> {
        // Blobs decoded on all cores, results in file order (par_elements).
        crate::osm::par_elements(path, |el, relations| {
            if let osmpbf::Element::Relation(r) = el {
                let tags: Tags = r
                    .tags()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                if tags.get("type").map(String::as_str) != Some("multipolygon") || !wanted(&tags) {
                    return;
                }
                let members = r
                    .members()
                    .filter(|m| m.member_type == osmpbf::RelMemberType::Way)
                    .map(|m| {
                        let role = if m.role().unwrap_or("") == "inner" {
                            Role::Inner
                        } else {
                            Role::Outer
                        };
                        (m.member_id, role)
                    })
                    .collect();
                relations.push(Relation {
                    id: r.id(),
                    tags,
                    members,
                });
            }
        })
    }

    /// The ways and nodes of [`AreaData::read_pbf`] for its `relations`.
    fn read_pbf_with(
        path: &Path,
        relations: Vec<Relation>,
        controls: Option<&mut Controls>,
    ) -> Result<Self, OsmError> {
        use crate::osm::par_elements;
        let members: HashSet<i64> = relations
            .iter()
            .flat_map(|r| r.members.iter().map(|m| m.0))
            .collect();
        let found = par_elements(path, |el, out| {
            if let osmpbf::Element::Way(w) = el {
                let tags: Tags = w
                    .tags()
                    .filter(|(k, _)| kept_key(k))
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                if wanted(&tags) || members.contains(&w.id()) {
                    out.push(Way {
                        id: w.id(),
                        nodes: w.refs().collect(),
                        tags,
                    });
                }
            }
        })?;
        let mut ways = HashMap::with_capacity(found.len());
        ways.extend(found.into_iter().map(|w| (w.id, w)));
        let needed: HashSet<i64> = ways
            .values()
            .flat_map(|w| w.nodes.iter().copied())
            .collect();
        // Keep the large node list the same size as the ordinary import.
        // Only the rare control nodes need a separate entry or a lock.
        let controls = controls.map(std::sync::Mutex::new);
        let record = |id, control: Option<Control>| {
            if let (Some(mark), Some(map)) = (control, controls.as_ref()) {
                map.lock()
                    .unwrap()
                    .entry(id)
                    .and_modify(|m| *m = (*m).max(mark))
                    .or_insert(mark);
            }
        };
        let found = par_elements(path, |el, out| match el {
            osmpbf::Element::Node(n) if needed.contains(&n.id()) => {
                if controls.is_some() {
                    record(n.id(), Control::from_tags(n.tags()));
                }
                out.push((n.id(), (n.lat(), n.lon())));
            }
            osmpbf::Element::DenseNode(n) if needed.contains(&n.id()) => {
                if controls.is_some() {
                    record(n.id(), Control::from_tags(n.tags()));
                }
                out.push((n.id(), (n.lat(), n.lon())));
            }
            _ => {}
        })?;
        let mut nodes = HashMap::with_capacity(found.len());
        nodes.extend(found);
        Ok(Self {
            nodes,
            ways,
            relations,
        })
    }

    /// Reads several extracts and merges them (by id, see
    /// [`crate::osm::OsmData::read_pbfs`]).
    pub fn read_pbfs(paths: &[std::path::PathBuf]) -> Result<Self, String> {
        let mut out = Self::default();
        for p in paths {
            out.merge(Self::read_pbf(p).map_err(|e| format!("{}: {e}", p.display()))?);
        }
        Ok(out)
    }

    /// [`AreaData::read_pbfs`] for a part (spec 4.7 *Build memory*): each
    /// extract is thinned right after it is read, so only one extract is
    /// held whole at a time. What it keeps is a superset of what
    /// [`AreaData::retain_near`] keeps of the whole merge – every relation,
    /// every way that is a member of a relation of any extract, every
    /// coastline, every way that overlaps or lacks a node in its extract,
    /// with their nodes – so `retain_near(bounds)` afterwards gives exactly
    /// the same data as reading everything first.
    pub fn read_pbfs_near(
        paths: &[std::path::PathBuf],
        bounds: (f64, f64, f64, f64),
    ) -> Result<Self, String> {
        Self::read_near(paths, bounds, None)
    }

    /// The same bounded merge, retaining the control nodes of the surviving
    /// ways. This does not require re-reading the extract for each tile.
    pub fn read_water_pbfs_near(
        paths: &[std::path::PathBuf],
        bounds: (f64, f64, f64, f64),
    ) -> Result<(Self, Controls), String> {
        let mut controls = Controls::new();
        let data = Self::read_near(paths, bounds, Some(&mut controls))?;
        controls.retain(|id, _| data.nodes.contains_key(id));
        Ok((data, controls))
    }

    fn read_near(
        paths: &[std::path::PathBuf],
        bounds: (f64, f64, f64, f64),
        mut controls: Option<&mut Controls>,
    ) -> Result<Self, String> {
        let err = |p: &std::path::PathBuf, e: OsmError| format!("{}: {e}", p.display());
        let relations = paths
            .iter()
            .map(|p| Self::read_relations(p).map_err(|e| err(p, e)))
            .collect::<Result<Vec<_>, _>>()?;
        let members: HashSet<i64> = relations
            .iter()
            .flatten()
            .flat_map(|r| r.members.iter().map(|m| m.0))
            .collect();
        let mut out = Self::default();
        for (p, rels) in paths.iter().zip(relations) {
            let mut d =
                Self::read_pbf_with(p, rels, controls.as_deref_mut()).map_err(|e| err(p, e))?;
            d.retain_candidates(bounds, &members);
            out.merge(d);
        }
        Ok(out)
    }

    /// Adds another extract's data: relations and ways by id (the first
    /// read wins), nodes by id.
    pub fn merge(&mut self, d: Self) {
        let have: HashSet<i64> = self.relations.iter().map(|r| r.id).collect();
        self.relations
            .extend(d.relations.into_iter().filter(|r| !have.contains(&r.id)));
        for (id, w) in d.ways {
            self.ways.entry(id).or_insert(w);
        }
        self.nodes.extend(d.nodes);
    }

    /// Of one extract, what [`AreaData::retain_near`] of a merge with other
    /// extracts could keep (see [`AreaData::read_pbfs_near`]); `members`
    /// are the member ways of every extract's relations.
    fn retain_candidates(&mut self, bounds: (f64, f64, f64, f64), members: &HashSet<i64>) {
        use crate::osm::way_box_overlaps;
        let nodes = &self.nodes;
        self.ways.retain(|id, w| {
            members.contains(id)
                || is_coastline(&w.tags)
                || w.nodes.iter().any(|n| !nodes.contains_key(n))
                || way_box_overlaps(w.nodes.iter().filter_map(|n| nodes.get(n)), bounds)
        });
        let used: HashSet<i64> = self
            .ways
            .values()
            .flat_map(|w| w.nodes.iter().copied())
            .collect();
        self.nodes.retain(|id, _| used.contains(id));
        self.nodes.shrink_to_fit();
        self.ways.shrink_to_fit();
    }

    /// Keeps only what overlaps (south, west, north, east): ways whose
    /// box overlaps, relations whose member ways together overlap (with
    /// all their members), and the nodes they use.
    pub fn retain_near(&mut self, bounds: (f64, f64, f64, f64)) {
        use crate::osm::way_box_overlaps;
        let nodes = &self.nodes;
        let ways = &self.ways;
        self.relations.retain(|r| {
            way_box_overlaps(
                r.members
                    .iter()
                    .filter_map(|m| ways.get(&m.0))
                    .flat_map(|w| w.nodes.iter().filter_map(|n| nodes.get(n))),
                bounds,
            )
        });
        let members: HashSet<i64> = self
            .relations
            .iter()
            .flat_map(|r| r.members.iter().map(|m| m.0))
            .collect();
        // Coastlines are kept whole: an island's coast is many ways, and
        // only the closed ring tells land from sea (see [`Self::coastlines`]).
        self.ways.retain(|id, w| {
            members.contains(id)
                || is_coastline(&w.tags)
                || way_box_overlaps(w.nodes.iter().filter_map(|n| nodes.get(n)), bounds)
        });
        let used: HashSet<i64> = self
            .ways
            .values()
            .flat_map(|w| w.nodes.iter().copied())
            .collect();
        self.nodes.retain(|id, _| used.contains(id));
        // What was read for the whole extract goes (spec 4.7 *Build memory*).
        self.nodes.shrink_to_fit();
        self.ways.shrink_to_fit();
        self.relations.shrink_to_fit();
    }

    fn coords(&self, ring: &[i64]) -> Option<Vec<(f64, f64)>> {
        ring.iter().map(|n| self.nodes.get(n).copied()).collect()
    }

    /// All areas: closed tagged ways and multipolygon relations. Rings with
    /// missing nodes (cut by the extract) are left out.
    pub fn areas(&self) -> Vec<OsmArea<'_>> {
        let mut out = Vec::new();
        let mut ids: Vec<&i64> = self.ways.keys().collect();
        ids.sort();
        for id in ids {
            let w = &self.ways[id];
            if !wanted(&w.tags) || w.nodes.len() < 4 || w.nodes.first() != w.nodes.last() {
                continue;
            }
            if let Some(ring) = self.coords(&w.nodes[..w.nodes.len() - 1]) {
                out.push(OsmArea {
                    id: w.id,
                    tags: &w.tags,
                    outer: vec![ring],
                    inner: vec![],
                });
            }
        }
        for r in &self.relations {
            let rings = |role: Role| -> Vec<Vec<(f64, f64)>> {
                let parts: Vec<&[i64]> = r
                    .members
                    .iter()
                    .filter(|m| m.1 == role)
                    .filter_map(|m| self.ways.get(&m.0))
                    .map(|w| w.nodes.as_slice())
                    .collect();
                assemble_rings(&parts)
                    .iter()
                    .filter_map(|ring| self.coords(ring))
                    .collect()
            };
            let outer = rings(Role::Outer);
            if outer.is_empty() {
                continue;
            }
            out.push(OsmArea {
                id: -r.id,
                tags: &r.tags,
                outer,
                inner: rings(Role::Inner),
            });
        }
        out
    }

    /// The coastline (`natural=coastline` ways, land on their left, spec
    /// §4.6) joined into closed rings – the coasts of islands – and the
    /// pieces that do not close (a mainland coast cut off by the extract),
    /// both in lat/lon without the repeated closing point.
    pub fn coastlines(&self) -> (Vec<LatLonRing>, Vec<LatLonRing>) {
        let mut ids: Vec<&i64> = self
            .ways
            .iter()
            .filter(|(_, w)| is_coastline(&w.tags))
            .map(|(id, _)| id)
            .collect();
        ids.sort();
        let parts: Vec<&[i64]> = ids
            .iter()
            .map(|id| self.ways[id].nodes.as_slice())
            .collect();
        let (rings, open) = assemble(&parts);
        (
            rings.iter().filter_map(|r| self.coords(r)).collect(),
            open.iter().filter_map(|r| self.coords(r)).collect(),
        )
    }

    /// Open ways with a `waterway` tag (rivers, streams, canals).
    pub fn waterways(&self) -> Vec<(&Way, Vec<(f64, f64)>)> {
        let mut out: Vec<_> = self
            .ways
            .values()
            .filter(|w| w.tags.contains_key("waterway") && w.nodes.first() != w.nodes.last())
            .filter_map(|w| Some((w, self.coords(&w.nodes)?)))
            .collect();
        out.sort_by_key(|(w, _)| w.id);
        out
    }
}

/// Joins way node sequences into closed rings (multipolygon members are
/// often split into several ways; they may run in either direction).
/// Returns rings without the repeated closing node; pieces that do not
/// close are dropped.
pub fn assemble_rings(parts: &[&[i64]]) -> Vec<Vec<i64>> {
    assemble(parts).0
}

/// `natural=coastline`.
pub fn is_coastline(tags: &Tags) -> bool {
    tags.get("natural").is_some_and(|v| v == "coastline")
}

/// [`assemble_rings`], also returning the chains that do not close.
pub fn assemble(parts: &[&[i64]]) -> (Vec<Vec<i64>>, Vec<Vec<i64>>) {
    let mut open: Vec<Vec<i64>> = Vec::new();
    let mut rings = Vec::new();
    let mut unclosed = Vec::new();
    for p in parts.iter().filter(|p| p.len() >= 2) {
        if p.first() == p.last() {
            if p.len() >= 4 {
                rings.push(p[..p.len() - 1].to_vec());
            }
        } else {
            open.push(p.to_vec());
        }
    }
    while let Some(mut cur) = open.pop() {
        loop {
            if cur.first() == cur.last() {
                if cur.len() >= 4 {
                    cur.pop();
                    rings.push(cur);
                }
                break;
            }
            let end = *cur.last().expect("non-empty");
            let Some(j) = open
                .iter()
                .position(|p| p.first() == Some(&end) || p.last() == Some(&end))
            else {
                unclosed.push(cur); // does not close
                break;
            };
            let mut next = open.swap_remove(j);
            if next.first() != Some(&end) {
                next.reverse();
            }
            cur.extend_from_slice(&next[1..]);
        }
    }
    (rings, unclosed)
}

/// Even-odd point-in-polygon over any number of rings (holes included).
pub fn inside_rings(p: [f64; 2], rings: &[Vec<[f64; 2]>]) -> bool {
    let mut inside = false;
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                if p[0] < x {
                    inside = !inside;
                }
            }
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (spec §4.8): `tunnel=culvert` was dropped when reading,
    /// so culverts under roads became water bands and carved holes.
    #[test]
    fn culvert_and_bridge_tags_are_kept() {
        // `min_height` (and `building:min_level`, `building:part`) for the
        // houses: before v3.26 `min_height` was dropped here, so canopies and
        // parts over a passage stood on the ground.
        for k in [
            "min_height",
            "building:min_level",
            "building:part",
            "tunnel",
            "location",
            "name",
            "layer",
            "man_made",
            "bridge:structure",
            "width",
        ] {
            assert!(kept_key(k), "{k}");
        }
        for k in ["highway", "surface", "source", "note"] {
            assert!(!kept_key(k), "{k}");
        }
        let tags: Tags = [("waterway", "stream"), ("tunnel", "culvert")]
            .iter()
            .filter(|(k, _)| kept_key(k))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(crate::landuse::waterway_width(&tags), None);
    }

    #[test]
    fn areas_shrink_to_the_part_being_built() {
        let w = |id: i64, nodes: &[i64], tag: &str| Way {
            id,
            nodes: nodes.to_vec(),
            tags: [(tag.to_string(), "forest".to_string())].into(),
        };
        let mut d = AreaData {
            nodes: [
                (1, (48.0, 8.0)),
                (2, (48.0, 8.1)),
                (3, (48.1, 8.1)),
                (4, (50.0, 10.0)),
                (5, (50.0, 10.1)),
                (6, (50.1, 10.1)),
            ]
            .into(),
            ways: [
                (10, w(10, &[1, 2, 3, 1], "landuse")),
                (11, w(11, &[4, 5, 6, 4], "landuse")),
                // Member of a relation near the box, far away itself.
                (12, w(12, &[4, 5], "x")),
            ]
            .into(),
            relations: vec![
                Relation {
                    id: 1,
                    tags: Tags::new(),
                    members: vec![(10, Role::Outer), (12, Role::Inner)],
                },
                Relation {
                    id: 2,
                    tags: Tags::new(),
                    members: vec![(11, Role::Outer)],
                },
            ],
        };
        d.retain_near((47.9, 7.9, 48.2, 8.2));
        assert_eq!(d.relations.len(), 1);
        let mut ids: Vec<i64> = d.ways.keys().copied().collect();
        ids.sort();
        assert_eq!(ids, vec![10, 12]);
        assert!(!d.nodes.contains_key(&6) && d.nodes.contains_key(&4));
    }

    #[test]
    fn rings_are_assembled_from_split_ways_in_any_direction() {
        // Square 1-2-3-4 split into three ways, the middle one reversed,
        // plus a closed triangle and a piece that never closes.
        let a = [1, 2];
        let b = [4, 3, 2];
        let c = [4, 1];
        let tri = [10, 11, 12, 10];
        let dangling = [20, 21];
        let rings = assemble_rings(&[&a, &b, &c, &tri, &dangling]);
        assert_eq!(rings.len(), 2);
        assert!(rings.contains(&vec![10, 11, 12]));
        let sq = rings.iter().find(|r| r.len() == 4).unwrap();
        let mut sorted = sq.clone();
        sorted.sort();
        assert_eq!(sorted, vec![1, 2, 3, 4]);
        // Consecutive nodes of the ring are neighbours on the square.
        for i in 0..4 {
            let (p, q) = (sq[i], sq[(i + 1) % 4]);
            assert!(matches!(
                (p, q),
                (1, 2) | (2, 1) | (2, 3) | (3, 2) | (3, 4) | (4, 3) | (4, 1) | (1, 4)
            ));
        }
    }

    #[test]
    fn point_in_rings_respects_holes() {
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = vec![[3.0, 3.0], [7.0, 3.0], [7.0, 7.0], [3.0, 7.0]];
        let rings = vec![outer, hole];
        assert!(inside_rings([1.0, 1.0], &rings));
        assert!(!inside_rings([5.0, 5.0], &rings));
        assert!(!inside_rings([11.0, 5.0], &rings));
    }

    #[test]
    fn areas_come_from_closed_ways_and_multipolygons() {
        let mut d = AreaData::default();
        for (id, lat, lon) in [(1, 0.0, 0.0), (2, 0.0, 1.0), (3, 1.0, 1.0), (4, 1.0, 0.0)] {
            d.nodes.insert(id, (lat, lon));
        }
        let tags = |k: &str, v: &str| Tags::from([(k.to_string(), v.to_string())]);
        d.ways.insert(
            1,
            Way {
                id: 1,
                nodes: vec![1, 2, 3, 4, 1],
                tags: tags("landuse", "forest"),
            },
        );
        // Open untagged members of a relation.
        d.ways.insert(
            2,
            Way {
                id: 2,
                nodes: vec![1, 2, 3],
                tags: Tags::new(),
            },
        );
        d.ways.insert(
            3,
            Way {
                id: 3,
                nodes: vec![3, 4, 1],
                tags: Tags::new(),
            },
        );
        d.ways.insert(
            4,
            Way {
                id: 4,
                nodes: vec![1, 3],
                tags: tags("waterway", "stream"),
            },
        );
        // A ring with a node outside the extract is dropped.
        d.ways.insert(
            5,
            Way {
                id: 5,
                nodes: vec![1, 2, 99, 1],
                tags: tags("natural", "water"),
            },
        );
        d.relations.push(Relation {
            id: 7,
            tags: tags("natural", "water"),
            members: vec![(2, Role::Outer), (3, Role::Outer), (42, Role::Inner)],
        });
        let areas = d.areas();
        assert_eq!(areas.len(), 2);
        assert_eq!(areas[0].id, 1);
        assert_eq!(areas[0].outer[0].len(), 4);
        assert_eq!(areas[1].id, -7);
        assert_eq!(areas[1].outer.len(), 1);
        assert!(areas[1].inner.is_empty());
        let ww = d.waterways();
        assert_eq!(ww.len(), 1);
        assert_eq!(ww[0].1, vec![(0.0, 0.0), (1.0, 1.0)]);
    }

    /// Two extracts that overlap at their border: a relation in one whose
    /// member is only in the other, a way cut by an extract, a way whose
    /// nodes lie on both sides of the box.
    #[test]
    fn thinning_each_extract_keeps_what_retain_near_keeps_of_the_merge() {
        let way = |id: i64, nodes: &[i64], tags: &[(&str, &str)]| Way {
            id,
            nodes: nodes.to_vec(),
            tags: tags
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        };
        let wood = [("landuse", "forest")];
        let rel = |id: i64, members: &[i64]| Relation {
            id,
            tags: [("type", "multipolygon"), ("natural", "wood")]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            members: members.iter().map(|&m| (m, Role::Outer)).collect(),
        };
        // The box: 0..1 lat, 0..1 lon.
        let bounds = (0.0, 0.0, 1.0, 1.0);
        let mut a = AreaData::default();
        let mut b = AreaData::default();
        // Nodes: 1, 2 inside; 3, 4 west of the box; 5, 6 east; 7 north.
        let pts = [
            (1, (0.5, 0.5)),
            (2, (0.6, 0.5)),
            (3, (0.5, -2.0)),
            (4, (0.6, -2.0)),
            (5, (0.5, 3.0)),
            (6, (0.6, 3.0)),
            (7, (4.0, 0.5)),
        ];
        for (id, p) in pts {
            a.nodes.insert(id, p);
        }
        for (id, p) in pts.iter().filter(|(id, _)| *id != 7) {
            b.nodes.insert(*id, *p);
        }
        // Relation 100 (only in a): members 10 (west, in both) and 11
        // (east, only in b) – their joint box spans the region.
        a.relations.push(rel(100, &[10, 11]));
        a.ways.insert(10, way(10, &[3, 4, 3], &[]));
        b.ways.insert(10, way(10, &[3, 4, 3], &[]));
        b.ways.insert(11, way(11, &[5, 6, 5], &wood));
        // A way west of the box, and one spanning it, in both.
        for d in [&mut a, &mut b] {
            d.ways.insert(20, way(20, &[3, 4, 3], &wood));
            d.ways.insert(21, way(21, &[3, 5, 6, 3], &wood));
            d.ways.insert(22, way(22, &[1, 2, 1], &wood));
        }
        // A way cut in b (node 7 missing there): far north, so dropped.
        a.ways.insert(23, way(23, &[1, 7, 1], &wood));
        b.ways.insert(23, way(23, &[1, 7, 1], &wood));
        b.ways.insert(24, way(24, &[7, 7], &wood));
        let mut whole = a.clone();
        whole.merge(b.clone());
        whole.retain_near(bounds);
        let members: HashSet<i64> = [10, 11].into();
        let mut thin = AreaData::default();
        for mut d in [a, b] {
            d.retain_candidates(bounds, &members);
            thin.merge(d);
        }
        thin.retain_near(bounds);
        assert_eq!(thin.relations, whole.relations);
        let ids = |d: &AreaData| {
            let mut v: Vec<i64> = d.ways.keys().copied().collect();
            v.sort_unstable();
            v
        };
        assert_eq!(ids(&thin), ids(&whole));
        assert_eq!(ids(&whole), vec![10, 11, 21, 22, 23]);
        for (id, w) in &whole.ways {
            assert_eq!(&thin.ways[id], w);
        }
        assert_eq!(thin.nodes, whole.nodes);
    }
}
