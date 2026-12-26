//! The in-memory model of a glTF asset: a node hierarchy of rigid parts
//! with triangle meshes and named materials (spec §8.1).
//!
//! Coordinates are the app's (Bevy's): metres, Y up, the model faces **−Z**,
//! +X is its right. glTF files face +Z (glTF 2.0 §3.4); [`crate::glb`]
//! turns models by 180° about Y when writing and reading, so code never
//! sees the file convention.

use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// A material, named after its paint slot (see [`crate::slots`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub name: String,
    /// Linear RGBA (glTF `baseColorFactor`).
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    /// Linear RGB (glTF `emissiveFactor`; written only when not black).
    /// The default glow of a light's slot (`bulb`), set in OCW Studio
    /// (16B *Materials*).
    #[serde(default)]
    pub emissive: [f32; 3],
}

/// Converts an sRGB `0xRRGGBB` colour to linear RGBA.
pub fn srgb(hex: u32) -> [f32; 4] {
    let ch = |s: u32| {
        let c = ((hex >> s) & 0xFF) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [ch(16), ch(8), ch(0), 1.0]
}

/// Triangles in one material.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Primitive {
    pub material: usize,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Counter-clockwise triangles (front faces).
    pub indices: Vec<u32>,
    /// Vertex colours, linear RGBA (glTF `COLOR_0`, multiplied with the
    /// material's base colour); empty: none.
    pub colors: Vec<[f32; 4]>,
    /// Texture coordinates (glTF `TEXCOORD_0`); empty: none. The plants
    /// keep the height above the stem base in `u` (the wind sway).
    pub uvs: Vec<[f32; 2]>,
    /// Picture coordinates (glTF `TEXCOORD_1`); empty: none. The ground
    /// plants (spec 4.6.2 *Real plants near the camera*) keep them for the
    /// pictures of a later stage: across the part and along it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uvs_b: Vec<[f32; 2]>,
    /// Morph targets (glTF `targets`, POSITION only): per target the
    /// offset of every vertex; empty: none. The faces' one target is the
    /// face's female end (spec 14 Phase 4, 4S F3; N8: baked on the CPU
    /// once per look, [`Primitive::morphed`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<Vec<[f32; 3]>>,
}

impl Primitive {
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// This primitive with its morph targets applied at `weights` (a
    /// missing weight is 0) and without targets: the positions moved, the
    /// normals turned by as much as the smooth normals of the moved
    /// triangles turn (the authored normals keep their creases). Without
    /// targets or with all weights 0: a copy without targets.
    pub fn morphed(&self, weights: &[f32]) -> Primitive {
        let mut out = Primitive {
            targets: Vec::new(),
            ..self.clone()
        };
        let active: Vec<(&Vec<[f32; 3]>, f32)> = self
            .targets
            .iter()
            .zip(weights)
            .filter(|(t, w)| **w != 0.0 && t.len() == self.positions.len())
            .map(|(t, w)| (t, *w))
            .collect();
        if active.is_empty() {
            return out;
        }
        for (t, w) in active {
            for (p, d) in out.positions.iter_mut().zip(t) {
                for k in 0..3 {
                    p[k] += d[k] * w;
                }
            }
        }
        let before = crate::glb::compute_normals(&self.positions, &self.indices);
        let after = crate::glb::compute_normals(&out.positions, &out.indices);
        for ((n, b), a) in out.normals.iter_mut().zip(&before).zip(&after) {
            let turn = glam::Quat::from_rotation_arc(Vec3::from(*b), Vec3::from(*a));
            *n = (turn * Vec3::from(*n))
                .normalize_or(Vec3::from(*a))
                .to_array();
        }
        out
    }
}

/// A node: a rigid part (or an empty anchor) at a transform relative to
/// its parent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub primitives: Vec<Primitive>,
    /// glTF node `extras` (Blender's custom properties); `Null`: none.
    pub extras: serde_json::Value,
}

impl Node {
    pub fn new(name: &str, parent: Option<usize>, translation: Vec3) -> Self {
        Self {
            name: name.into(),
            parent,
            translation,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            primitives: Vec::new(),
            extras: serde_json::Value::Null,
        }
    }

    pub fn local(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

/// Whether a node of this name holds a far level of detail (15B: `lod1`,
/// and for plants `lod2` and `billboard`).
pub fn is_far_level(name: &str) -> bool {
    matches!(name, "lod1" | "lod2" | "billboard")
}

/// The prefix of a close level's nodes (the bikes, spec 14 Phase 15, 15B
/// *Three levels*): `close_<node>` is a child of the rig node `<node>`
/// and holds the meshes shown instead of that node's own (the group
/// level's) when the bike is close to the camera. A rig node without such
/// a child shows its own meshes at the close level too.
pub const CLOSE_PREFIX: &str = "close_";

/// Whether a node of this name holds a close level of detail
/// ([`CLOSE_PREFIX`]).
pub fn is_close_level(name: &str) -> bool {
    name.starts_with(CLOSE_PREFIX)
}

/// The close level's node of the rig node `node`.
pub fn close_name(node: &str) -> String {
    format!("{CLOSE_PREFIX}{node}")
}

/// The rig node a node's meshes belong to: `node` itself, or the rig node
/// of a close level's node (materials and the shader's kinds go by it).
pub fn rig_name(node: &str) -> &str {
    node.strip_prefix(CLOSE_PREFIX).unwrap_or(node)
}

/// The `extras.ocw` key that marks a model held in the hand (`true`): it
/// has no ground, its origin is where the hand holds it, so the validator
/// does not check its height against its origin (spec 15B, Phase 15 Q10
/// (a); the phone of the status signs).
pub const HELD: &str = "held";

/// The `extras.ocw` key of the factor the vertex colours are drawn with
/// ([`Model::shade_scale`], spec 15G Q11 (a)).
pub const SHADE_SCALE: &str = "shade_scale";
/// The values `extras.ocw.shade_scale` may take (the validator's range):
/// 1 does nothing, 2 doubles the colours – more would be a file whose
/// shading does not fit its paint colour.
pub const SHADE_SCALE_RANGE: (f32, f32) = (1.0, 2.0);

/// A vertex colour `c` as drawn with the model's shade scale `s`: the
/// colour times `s`, the alpha as it is.
pub fn shaded(c: [f32; 4], s: f32) -> [f32; 4] {
    [c[0] * s, c[1] * s, c[2] * s, c[3]]
}

/// A whole asset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub materials: Vec<Material>,
    /// Parents come before their children.
    pub nodes: Vec<Node>,
    /// glTF `asset.copyright`.
    pub copyright: String,
    /// glTF `asset.generator`.
    pub generator: String,
    /// glTF `asset.extras` (spec §14 Phase 15, 15B: `{"ocw": {"schema",
    /// "kind", "id", …}}`); `Null`: none.
    pub extras: serde_json::Value,
}

impl Model {
    /// The model's `extras.ocw` table (15B), if any.
    pub fn ocw(&self) -> Option<&serde_json::Map<String, serde_json::Value>> {
        self.extras.get("ocw")?.as_object()
    }

    /// Index of the node called `name`.
    pub fn node(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name == name)
    }

    /// Whether it is held in the hand (`extras.ocw.held = true`, [`HELD`]).
    pub fn is_held(&self) -> bool {
        self.ocw()
            .and_then(|o| o.get(HELD))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    /// The factor its vertex colours are drawn with (spec 15G Q11 (a)):
    /// `extras.ocw.shade_scale` – the exporter kept the colours at most 1
    /// (Blender stores them as 8 bits, clamped to 1) by dividing them by it,
    /// and the renderer multiplies them back. 1 without the key; a value
    /// out of [`SHADE_SCALE_RANGE`] is clamped into it (the validator
    /// reports it), anything that is not a number counts as 1.
    pub fn shade_scale(&self) -> f32 {
        let (lo, hi) = SHADE_SCALE_RANGE;
        self.ocw()
            .and_then(|o| o.get(SHADE_SCALE))
            .and_then(serde_json::Value::as_f64)
            .filter(|s| s.is_finite())
            .map_or(1.0, |s| (s as f32).clamp(lo, hi))
    }

    /// Scales the vertex colours down to at most 1 where they are brighter
    /// and writes the factor as `extras.ocw.shade_scale` (rounded up to
    /// 1/1000, so every colour stays ≤ 1); [`Model::shade_scale`] times a
    /// stored colour is the colour as it was (to the float's precision).
    /// Colours at most 1 are left alone and no key is written. Returns the
    /// factor (1: none). Alpha is not scaled.
    pub fn fit_shading(&mut self) -> f32 {
        let max = self
            .nodes
            .iter()
            .flat_map(|n| &n.primitives)
            .flat_map(|p| &p.colors)
            .map(|c| c[0].max(c[1]).max(c[2]))
            .fold(0.0f32, f32::max);
        if max <= 1.0 {
            return 1.0;
        }
        // (Less a hair, so that an f32 just above 1.08 gives 1.08, not 1.081;
        // the clamp below keeps the colours ≤ 1.)
        let s = (f64::from(max) * 1000.0 - 1e-3).ceil() / 1000.0;
        assert!(
            s <= f64::from(SHADE_SCALE_RANGE.1),
            "vertex colours up to {max}: more than the shade scale allows"
        );
        let k = s as f32;
        for c in self
            .nodes
            .iter_mut()
            .flat_map(|n| &mut n.primitives)
            .flat_map(|p| &mut p.colors)
        {
            for ch in &mut c[..3] {
                *ch = (*ch / k).min(1.0);
            }
        }
        if !self.extras.is_object() {
            self.extras = serde_json::json!({});
        }
        let root = self.extras.as_object_mut().expect("an object");
        let ocw = root.entry("ocw").or_insert_with(|| serde_json::json!({}));
        if !ocw.is_object() {
            *ocw = serde_json::json!({});
        }
        ocw.as_object_mut()
            .expect("an object")
            .insert(SHADE_SCALE.into(), serde_json::json!(s));
        k
    }

    /// Index of the material called `name`.
    pub fn material(&self, name: &str) -> Option<usize> {
        self.materials.iter().position(|m| m.name == name)
    }

    /// The model-space transform of node `i`.
    pub fn world(&self, i: usize) -> Affine3A {
        let n = &self.nodes[i];
        match n.parent {
            Some(p) => self.world(p) * n.local(),
            None => n.local(),
        }
    }

    /// Model-space position of the node called `name`.
    pub fn position(&self, name: &str) -> Option<Vec3> {
        self.node(name)
            .map(|i| Vec3::from(self.world(i).translation))
    }

    /// Whether node `i` is `ancestor` or below it.
    pub fn is_below(&self, mut i: usize, ancestor: usize) -> bool {
        loop {
            if i == ancestor {
                return true;
            }
            match self.nodes[i].parent {
                Some(p) => i = p,
                None => return false,
            }
        }
    }

    /// Whether the model has a close level ([`CLOSE_PREFIX`]).
    pub fn has_close_level(&self) -> bool {
        self.nodes.iter().any(|n| is_close_level(&n.name))
    }

    /// The triangles of the close level: its own nodes' and those of the
    /// rig nodes without one (they show their group meshes close by too);
    /// 0 for a model without a close level.
    pub fn close_triangles(&self) -> usize {
        if !self.has_close_level() {
            return 0;
        }
        let replaced = |i: usize| {
            let close = close_name(&self.nodes[i].name);
            self.nodes
                .iter()
                .any(|n| n.parent == Some(i) && n.name == close)
        };
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.under_named(*i, is_far_level) && !replaced(*i))
            .map(|(_, n)| n.primitives.iter().map(Primitive::triangles).sum::<usize>())
            .sum()
    }

    /// The triangles of the close level's own nodes (what a file with a
    /// close level holds beyond its group and far levels).
    pub fn close_only_triangles(&self) -> usize {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| self.under_named(*i, is_close_level))
            .map(|(_, n)| n.primitives.iter().map(Primitive::triangles).sum::<usize>())
            .sum()
    }

    /// The model without its close level (what every reader that knows no
    /// levels draws: the group level and the far one) and the close level
    /// alone – its nodes under empty copies of the nodes above them, the
    /// same names and places –, `None` without one.
    pub fn split_close(&self) -> (Model, Option<Model>) {
        if !self.has_close_level() {
            return (self.clone(), None);
        }
        let keep = |close: bool| {
            let mut out = Model {
                // The group and far levels keep the file's materials and
                // their indices; the close level only its own.
                materials: if close {
                    Vec::new()
                } else {
                    self.materials.clone()
                },
                nodes: Vec::new(),
                copyright: self.copyright.clone(),
                generator: self.generator.clone(),
                extras: self.extras.clone(),
            };
            let mut map = vec![usize::MAX; self.nodes.len()];
            for (i, n) in self.nodes.iter().enumerate() {
                let is_close = is_close_level(&n.name);
                // The close model: the close nodes and what is above them.
                let wanted = if close {
                    is_close
                        || self
                            .nodes
                            .iter()
                            .enumerate()
                            .any(|(k, c)| is_close_level(&c.name) && self.is_below(k, i))
                } else {
                    !is_close
                };
                if !wanted {
                    continue;
                }
                let mut node = n.clone();
                node.parent = n.parent.map(|p| map[p]);
                if close {
                    if !is_close {
                        node.primitives.clear();
                    }
                    for p in &mut node.primitives {
                        p.material = out.material_or_add(self.materials[p.material].clone());
                    }
                }
                map[i] = out.add(node);
            }
            out
        };
        (keep(false), Some(keep(true)))
    }

    /// Hangs the close level `close` (a model of rig nodes with
    /// `close_<node>` children, [`Model::split_close`]'s second) under
    /// this model's rig nodes of the same names.
    pub fn merge_close(&mut self, close: &Model) {
        for n in &close.nodes {
            if !is_close_level(&n.name) {
                continue;
            }
            let parent = n
                .parent
                .and_then(|p| self.node(&close.nodes[p].name))
                .unwrap_or_else(|| panic!("{}: no rig node to hang it on", n.name));
            let mut node = n.clone();
            node.parent = Some(parent);
            for p in &mut node.primitives {
                p.material = self.material_or_add(close.materials[p.material].clone());
            }
            self.add(node);
        }
        self.depth_first();
    }

    /// Puts the nodes in the order a file holds them: depth first, a
    /// node's children in the order they had (a model read back from its
    /// file has this order).
    pub fn depth_first(&mut self) {
        let n = self.nodes.len();
        let mut children = vec![Vec::new(); n];
        let mut stack = Vec::new();
        for (i, node) in self.nodes.iter().enumerate() {
            match node.parent {
                Some(p) => children[p].push(i),
                None => stack.push(i),
            }
        }
        stack.reverse();
        let mut order = Vec::with_capacity(n);
        while let Some(i) = stack.pop() {
            order.push(i);
            stack.extend(children[i].iter().rev());
        }
        let mut place = vec![0; n];
        for (new, old) in order.iter().enumerate() {
            place[*old] = new;
        }
        let mut old: Vec<Option<Node>> = std::mem::take(&mut self.nodes)
            .into_iter()
            .map(Some)
            .collect();
        self.nodes = order
            .iter()
            .map(|i| {
                let mut node = old[*i].take().expect("each node once");
                node.parent = node.parent.map(|p| place[p]);
                node
            })
            .collect();
    }

    /// Triangles of the nodes below `root` (all nodes for `None`).
    pub fn triangles_below(&self, root: Option<usize>) -> usize {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| root.is_none_or(|r| self.is_below(*i, r)))
            .map(|(_, n)| n.primitives.iter().map(Primitive::triangles).sum::<usize>())
            .sum()
    }

    pub fn triangles(&self) -> usize {
        self.triangles_below(None)
    }

    /// Vertices of the nodes below `root` (all nodes for `None`).
    pub fn vertices_below(&self, root: Option<usize>) -> usize {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| root.is_none_or(|r| self.is_below(*i, r)))
            .map(|(_, n)| {
                n.primitives
                    .iter()
                    .map(|p| p.positions.len())
                    .sum::<usize>()
            })
            .sum()
    }

    pub fn vertices(&self) -> usize {
        self.vertices_below(None)
    }

    /// The model-space bounds (min, max) of the meshes of the nodes `keep`
    /// accepts; `None` without a vertex.
    pub fn bounds_where(&self, keep: impl Fn(usize) -> bool) -> Option<(Vec3, Vec3)> {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for (i, n) in self.nodes.iter().enumerate() {
            if n.primitives.is_empty() || !keep(i) {
                continue;
            }
            let w = self.world(i);
            for p in &n.primitives {
                for v in &p.positions {
                    let q = w.transform_point3(Vec3::from(*v));
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
            }
        }
        lo.x.is_finite().then_some((lo, hi))
    }

    /// The node `i` or one of its ancestors is called like `pred` accepts.
    pub fn under_named(&self, i: usize, pred: impl Fn(&str) -> bool) -> bool {
        let mut at = Some(i);
        while let Some(n) = at {
            if pred(&self.nodes[n].name) {
                return true;
            }
            at = self.nodes[n].parent;
        }
        false
    }

    /// The bounds of the near model: every mesh except the far levels
    /// (`lod1`, `lod2`, `billboard`) and the collision proxies (`col_*`).
    pub fn near_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.bounds_where(|i| !self.under_named(i, |n| is_far_level(n) || n.starts_with("col_")))
    }

    /// Adds a node and returns its index.
    /// This model with every morph target applied at `weights`
    /// ([`Primitive::morphed`]; the faces' female end at `[w]`, 4S F3).
    pub fn morphed(&self, weights: &[f32]) -> Model {
        let mut m = self.clone();
        for n in &mut m.nodes {
            for p in &mut n.primitives {
                if !p.targets.is_empty() {
                    *p = p.morphed(weights);
                }
            }
        }
        m
    }

    pub fn add(&mut self, node: Node) -> usize {
        debug_assert!(node.parent.is_none_or(|p| p < self.nodes.len()));
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// The material index for `name`, added with these values if new.
    pub fn material_or_add(&mut self, m: Material) -> usize {
        match self.material(&m.name) {
            Some(i) => i,
            None => {
                self.materials.push(m);
                self.materials.len() - 1
            }
        }
    }
}
