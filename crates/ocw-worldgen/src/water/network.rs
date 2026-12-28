//! Directed waterways before cutting the world into tiles. Connectivity
//! comes from shared OSM nodes, including interior nodes and hidden reaches.
//! A crossing in plan alone does not join streams on different levels.

use std::collections::{BTreeMap, HashMap};

use ocw_world::landuse::LandClass;

use crate::areas::{AreaData, Role, inside_rings};
use crate::landuse::{Area, channel_width, classify, covered_waterway};
use crate::osm::Tags;
use crate::projection::Projection;

/// Locations where a change of level or direction can be deliberate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Control {
    Shore,
    Crossing,
    Portal,
    Lock,
    Rapids,
    Weir,
    Dam,
    Waterfall,
}

impl Control {
    pub fn from_tags<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Self> {
        // Stable priority even when input tags come from a hash table.
        tags.filter_map(|tag| {
            Some(match tag {
                ("waterway", "waterfall") | ("natural", "waterfall") => Self::Waterfall,
                ("waterway", "dam") => Self::Dam,
                ("waterway", "weir") => Self::Weir,
                ("waterway", "rapids") => Self::Rapids,
                ("waterway", "lock_gate") | ("lock", "yes") => Self::Lock,
                ("tunnel", "culvert") => Self::Portal,
                ("highway", "ford") | ("ford" | "bridge", "yes") => Self::Crossing,
                _ => return None,
            })
        })
        .max()
    }
}

pub type Controls = HashMap<i64, Control>;

#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub way: i64,
    /// OSM waterway classification, kept even on a hidden reach.
    pub kind: String,
    /// Ordered upstream to downstream as mapped.
    pub nodes: Vec<i64>,
    pub width_m: f64,
    pub measured_width: bool,
    pub layer: i32,
    pub covered: bool,
    pub engineered: bool,
    pub intermittent: bool,
    pub seasonal: Option<String>,
    pub tidal: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub point: [f64; 2],
    pub control: Option<Control>,
    /// Way IDs. A tributary can end in the middle of another way.
    pub incoming: Vec<i64>,
    pub outgoing: Vec<i64>,
}

impl Node {
    /// At a split, a pair of opposed ends or an unlabelled source shared
    /// by several ways, flow needs review before joining profiles.
    pub fn ambiguous(&self) -> bool {
        self.outgoing.len() > 1 || (self.outgoing.is_empty() && self.incoming.len() > 1)
    }

    pub fn anchored(&self) -> bool {
        self.control.is_some()
            || self.incoming.len() != 1
            || self.outgoing.len() != 1
            || self.incoming != self.outgoing
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Basin {
    /// The area ID, negative for a relation.
    pub id: i64,
    /// Outer rings first, then the islands.
    pub shape: Area,
    pub outer_count: usize,
    /// Channel nodes shared with a mapped outer bank, in ID order.
    pub connections: Vec<i64>,
    pub flowing: bool,
    pub engineered: bool,
    pub intermittent: bool,
    pub seasonal: Option<String>,
}

impl Basin {
    pub fn contains(&self, [x, z]: [f64; 2]) -> bool {
        let [x0, z0, x1, z1] = self.shape.bbox;
        (x0..=x1).contains(&x) && (z0..=z1).contains(&z) && inside_rings([x, z], &self.shape.rings)
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct Network {
    pub channels: BTreeMap<i64, Channel>,
    pub nodes: BTreeMap<i64, Node>,
    pub basins: Vec<Basin>,
}

fn enabled(tags: &Tags, key: &str) -> bool {
    tags.get(key)
        .is_some_and(|s| !matches!(s.as_str(), "no" | "false" | "0"))
}

fn season(tags: &Tags) -> Option<String> {
    tags.get("seasonal")
        .filter(|_| enabled(tags, "seasonal"))
        .cloned()
}

fn engineered(tags: &Tags) -> bool {
    ["waterway", "water"].iter().any(|key| {
        matches!(
            tags.get(*key).map(String::as_str),
            Some("canal" | "drain" | "ditch" | "lock")
        )
    }) || enabled(tags, "embankment")
        || enabled(tags, "man_made")
        || matches!(
            tags.get("barrier").map(String::as_str),
            Some("retaining_wall" | "wall")
        )
}

impl Network {
    pub fn from_areas(data: &AreaData, controls: &Controls, proj: &Projection) -> Self {
        let mut network = Self::default();
        let mut marks = controls.clone();
        for w in data.ways.values() {
            if let Some(mark) =
                Control::from_tags(w.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            {
                for (i, &id) in w.nodes.iter().enumerate() {
                    if mark == Control::Portal && i > 0 && i + 1 < w.nodes.len() {
                        continue;
                    }
                    marks
                        .entry(id)
                        .and_modify(|m| *m = (*m).max(mark))
                        .or_insert(mark);
                }
            }
        }
        for (w, coords) in data.waterways() {
            let Some((width_m, measured_width)) = channel_width(&w.tags) else {
                continue;
            };
            let covered = covered_waterway(&w.tags);
            for (i, (&id, (lat, lon))) in w.nodes.iter().zip(coords).enumerate() {
                let node = network.nodes.entry(id).or_insert_with(|| Node {
                    point: proj.project(lat, lon),
                    control: marks.get(&id).copied(),
                    incoming: vec![],
                    outgoing: vec![],
                });
                if i > 0 {
                    node.incoming.push(w.id);
                }
                if i + 1 < w.nodes.len() {
                    node.outgoing.push(w.id);
                }
                if covered && (i == 0 || i + 1 == w.nodes.len()) {
                    node.control.get_or_insert(Control::Portal);
                }
            }
            network.channels.insert(
                w.id,
                Channel {
                    way: w.id,
                    kind: w.tags["waterway"].clone(),
                    nodes: w.nodes.clone(),
                    width_m,
                    measured_width,
                    layer: w
                        .tag("layer")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or_default(),
                    covered,
                    engineered: engineered(&w.tags),
                    intermittent: enabled(&w.tags, "intermittent"),
                    seasonal: season(&w.tags),
                    tidal: enabled(&w.tags, "tidal"),
                },
            );
        }
        let relations: HashMap<_, _> = data.relations.iter().map(|r| (-r.id, r)).collect();
        for a in data.areas() {
            if classify(a.tags) != Some(LandClass::Water) {
                continue;
            }
            let rings = a
                .outer
                .iter()
                .chain(&a.inner)
                .map(|r| r.iter().map(|&(lat, lon)| proj.project(lat, lon)).collect())
                .collect();
            let mut connections = Vec::new();
            let mut connect = |way: i64| {
                if let Some(w) = data.ways.get(&way) {
                    for &id in &w.nodes {
                        if let Some(node) = network.nodes.get_mut(&id) {
                            node.control.get_or_insert(Control::Shore);
                            connections.push(id);
                        }
                    }
                }
            };
            if let Some(r) = relations.get(&a.id) {
                for &(way, role) in &r.members {
                    if role == Role::Outer {
                        connect(way);
                    }
                }
            } else {
                connect(a.id);
            }
            connections.sort_unstable();
            connections.dedup();
            network.basins.push(Basin {
                id: a.id,
                shape: Area::new(LandClass::Water, rings),
                outer_count: a.outer.len(),
                connections,
                flowing: super::is_river_surface(a.tags),
                engineered: engineered(a.tags),
                intermittent: enabled(a.tags, "intermittent"),
                seasonal: season(a.tags),
            });
        }
        network.basins.sort_by_key(|basin| basin.id);
        network
    }
}

#[cfg(test)]
mod tests;
