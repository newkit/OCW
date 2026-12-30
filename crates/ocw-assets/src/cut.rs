//! Parts of a primitive: cut along a plane, chosen triangles, the back of a
//! shell (the workshop's small pictures, spec 14 Phase 4, 4T stage 5).

use std::collections::HashMap;

use glam::Vec3;

use crate::model::Primitive;

/// A part of a primitive: the vertices its triangles use, each once.
struct Taken<'a> {
    from: &'a Primitive,
    out: Primitive,
    at: HashMap<[u32; 2], u32>,
}

impl Taken<'_> {
    /// The vertex `t` of the way from `a` to `b` (one per edge).
    fn vertex(&mut self, a: u32, b: u32, t: f32) -> u32 {
        fn mix<const N: usize>(v: &[[f32; N]], a: u32, b: u32, t: f32) -> Option<[f32; N]> {
            let (a, b) = (v.get(a as usize)?, v.get(b as usize)?);
            Some(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
        }
        if let Some(i) = self.at.get(&[a, b]) {
            return *i;
        }
        let (p, out) = (self.from, &mut self.out);
        let i = out.positions.len() as u32;
        out.positions.extend(mix(&p.positions, a, b, t));
        out.normals.extend(
            mix(&p.normals, a, b, t).map(|n| Vec3::from(n).normalize_or(Vec3::Y).to_array()),
        );
        out.colors.extend(mix(&p.colors, a, b, t));
        out.uvs.extend(mix(&p.uvs, a, b, t));
        out.uvs_b.extend(mix(&p.uvs_b, a, b, t));
        self.at.insert([a, b], i);
        i
    }

    fn own(&mut self, v: u32) -> u32 {
        self.vertex(v, v, 0.0)
    }
}

impl Primitive {
    /// What of it lies behind the plane through `at` that faces `out`, cut
    /// clean along the plane, with only the vertices it uses. (No morph
    /// targets.)
    pub fn cut(&self, at: Vec3, out: Vec3) -> Primitive {
        let far = |i: u32| (Vec3::from(self.positions[i as usize]) - at).dot(out);
        let mut t = Taken {
            from: self,
            out: Primitive {
                material: self.material,
                positions: Vec::new(),
                normals: Vec::new(),
                indices: Vec::new(),
                colors: Vec::new(),
                uvs: Vec::new(),
                uvs_b: Vec::new(),
                targets: Vec::new(),
            },
            at: HashMap::new(),
        };
        for q in self.indices.as_chunks::<3>().0 {
            let distances = q.map(far);
            if distances.iter().all(|d| *d >= 0.0) && distances.iter().any(|d| *d > 0.0) {
                continue;
            }
            // A triangle cut by one plane has at most four corners.
            let mut ring = [0; 4];
            let mut n = 0;
            for k in 0..3 {
                let (a, b) = (q[k], q[(k + 1) % 3]);
                let (fa, fb) = (distances[k], distances[(k + 1) % 3]);
                if fa <= 0.0 {
                    ring[n] = t.own(a);
                    n += 1;
                }
                // A corner on the plane is already included by own().
                if (fa < 0.0 && fb > 0.0) || (fa > 0.0 && fb < 0.0) {
                    // (The same point from both of the edge's triangles.)
                    let (a, b, fa, fb) = if a < b {
                        (a, b, fa, fb)
                    } else {
                        (b, a, fb, fa)
                    };
                    ring[n] = t.vertex(a, b, fa / (fa - fb));
                    n += 1;
                }
            }
            for k in 2..n {
                t.out.indices.extend([ring[0], ring[k - 1], ring[k]]);
            }
        }
        t.out
    }

    /// Its triangles once more from behind: a shell that was cut open.
    pub fn both_sides(&self) -> Primitive {
        let mut p = self.clone();
        let n = p.positions.len() as u32;
        p.positions.extend(self.positions.iter());
        p.normals.extend(self.normals.iter().map(|n| n.map(|c| -c)));
        p.colors.extend(self.colors.iter());
        p.uvs.extend(self.uvs.iter());
        p.uvs_b.extend(self.uvs_b.iter());
        for t in self.indices.as_chunks::<3>().0 {
            p.indices.extend([t[0] + n, t[2] + n, t[1] + n]);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cut goes clean through the triangles, keeps every vertex's data
    /// and no vertex too many; a shell has two sides.
    #[test]
    fn a_primitive_is_cut_open() {
        let square = Primitive {
            material: 3,
            positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            colors: Vec::new(),
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            uvs_b: Vec::new(),
            targets: Vec::new(),
        };
        let area = |p: &Primitive| -> f32 {
            let at = |i: u32| Vec3::from(p.positions[i as usize]);
            (p.indices.as_chunks::<3>().0.iter())
                .map(|t| (at(t[1]) - at(t[0])).cross(at(t[2]) - at(t[0])).z * 0.5)
                .sum()
        };
        let left = square.cut(Vec3::X * 0.25, Vec3::X);
        assert!((area(&left) - 0.25).abs() < 1e-6);
        assert_eq!((left.positions.len(), left.material), (5, 3));
        for (p, uv) in left.positions.iter().zip(&left.uvs) {
            assert!(p[0] <= 0.25 + 1e-6);
            assert!((p[0] - uv[0]).abs() < 1e-6 && (p[1] - uv[1]).abs() < 1e-6);
        }
        let whole = square.cut(Vec3::X * 2.0, Vec3::X);
        assert_eq!((whole.positions.len(), whole.indices.len()), (4, 6));
        assert!(square.cut(Vec3::NEG_X, Vec3::X).positions.is_empty());
        // A cut along an existing edge cannot turn a point or a line into
        // triangles, or leave unused vertices affecting the camera's fit.
        let edge = square.cut(Vec3::ZERO, Vec3::X);
        assert!(edge.positions.is_empty() && edge.indices.is_empty());
        let diagonal = square.cut(Vec3::ZERO, (Vec3::X - Vec3::Y).normalize());
        assert_eq!((diagonal.positions.len(), diagonal.indices.len()), (3, 3));
        assert!((area(&diagonal) - 0.5).abs() < 1e-6);
        let both = square.both_sides();
        assert_eq!((both.positions.len(), both.indices.len()), (8, 12));
        assert!(area(&both).abs() < 1e-6, "one side faces each way");
    }
}
