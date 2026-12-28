//! The light grid's numbers as the graphics card reads them: three colours
//! in 32 bits with one shared exponent (RGB9E5: `rgb9e5ufloat`,
//! `Rgb9e5Ufloat` in wgpu; filtered in hardware on every platform,
//! WebGL 2 too), and where a probe's six directions lie in the 3D texture.

/// Largest value of a colour.
pub const MOST: f32 = 65408.0;

fn power(e: i32) -> f32 {
    f32::from_bits(((e + 127) as u32) << 23)
}

/// Linear light as RGB9E5 (steps of 0.2 – 0.4 % of the brightest colour).
#[inline]
pub fn pack(c: [f32; 3]) -> u32 {
    // Not a number and negative become 0.
    let c = c.map(|v| if v > 0.0 { v.min(MOST) } else { 0.0 });
    let m = c[0].max(c[1]).max(c[2]);
    let log = ((m.to_bits() >> 23) as i32 - 127).max(-16);
    let mut e = log + 16;
    let mut k = power(24 - e);
    if (m * k + 0.5) as u32 == 512 {
        e += 1;
        k *= 0.5;
    }
    let q = c.map(|v| (v * k + 0.5) as u32);
    q[0] | q[1] << 9 | q[2] << 18 | (e as u32) << 27
}

/// [`pack`]'s light.
#[inline(always)]
pub fn unpack(v: u32) -> [f32; 3] {
    let k = power((v >> 27) as i32 - 24);
    [
        (v & 511) as f32 * k,
        (v >> 9 & 511) as f32 * k,
        (v >> 18 & 511) as f32 * k,
    ]
}

/// Where the probes' light lies in the one 3D texture of the grid.
///
/// Width: the probes along x. Depth: the probes along z. Both wrap round
/// (`repeat`): the probe with the number `i` (counted over the world) is at
/// texel `i mod n`, so a move writes only the probes that are new. Height:
/// per level the six directions ([`super::trace::SIX`]'s order), each the
/// probes along y – wrapped too – with one texel more at both ends that
/// repeats the other end, so the filter may run over the seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Probes along x, y, z.
    pub probes: [u32; 3],
    pub levels: u32,
}

impl Layout {
    /// Texels per direction along the texture's height.
    pub fn band(&self) -> u32 {
        self.probes[1] + 2
    }

    /// Width, height, depth of the texture.
    pub fn size(&self) -> [u32; 3] {
        [
            self.probes[0],
            self.levels * 6 * self.band(),
            self.probes[2],
        ]
    }

    pub fn texels(&self) -> usize {
        self.size().iter().map(|&v| v as usize).product()
    }

    /// The texel of the probe at `cell` (its number mod the probes) of
    /// `level` in direction `face`.
    #[inline(always)]
    pub fn texel(&self, level: u32, face: u32, cell: [u32; 3]) -> usize {
        let row = (level * 6 + face) * self.band() + 1 + cell[1];
        self.at(cell[0], row, cell[2])
    }

    #[inline(always)]
    fn at(&self, x: u32, row: u32, z: u32) -> usize {
        let [w, h, _] = self.size();
        ((z * h + row) * w + x) as usize
    }

    /// Writes a probe's light in one direction, the repeated texel at the
    /// seam too.
    #[inline(always)]
    pub fn put(&self, out: &mut [u32], level: u32, face: u32, cell: [u32; 3], v: u32) {
        let at = self.texel(level, face, cell);
        out[at] = v;
        let (w, n) = (self.probes[0] as usize, self.probes[1] as usize);
        if cell[1] == 0 {
            out[at + n * w] = v;
        }
        if cell[1] as usize == n - 1 {
            out[at - n * w] = v;
        }
    }
}

/// A box of the texture that changed, to be written as it is: texels and
/// the place of the first one, along x, height, z.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub at: [u32; 3],
    pub size: [u32; 3],
    pub texels: Vec<u32>,
}

/// What changed since it was last asked: per level and pane (a piece of the
/// level over its whole height) the box of the changed probes.
#[derive(Debug, Clone)]
pub(crate) struct Dirty {
    /// Probes of a pane along x and z.
    side: [u32; 2],
    /// Panes along x and z.
    panes: [u32; 2],
    /// By level, z, x.
    boxes: Vec<Span>,
}

/// Half-open ranges along x and z, then the affected rows in this level.
type Span = [[u32; 2]; 3];

const CLEAN: Span = [[u32::MAX, 0]; 3];

fn include(a: &mut [u32; 2], b: [u32; 2]) {
    *a = [a[0].min(b[0]), a[1].max(b[1])];
}

impl Dirty {
    /// Everything: the texture on the card may hold anything.
    pub fn all(l: &Layout, side: [i32; 2]) -> Self {
        let side = side.map(|v| v as u32);
        let n = [l.probes[0], l.probes[2]];
        let panes = [0, 1].map(|a| n[a].div_ceil(side[a]));
        let span = |a: usize, i: u32| [i * side[a], ((i + 1) * side[a]).min(n[a])];
        let boxes = (0..l.levels)
            .flat_map(|_| (0..panes[1]).flat_map(move |z| (0..panes[0]).map(move |x| (x, z))))
            .map(|(x, z)| [span(0, x), span(1, z), [0, 6 * l.band()]])
            .collect();
        Self { side, panes, boxes }
    }

    #[inline(always)]
    pub fn add(&mut self, l: &Layout, level: usize, cell: [u32; 3], faces: u8) {
        debug_assert!((1..64).contains(&faces));
        let (x, z) = (cell[0] / self.side[0], cell[2] / self.side[1]);
        let at = (level as u32 * self.panes[1] + z) * self.panes[0] + x;
        let b = &mut self.boxes[at as usize];
        include(&mut b[0], [cell[0], cell[0] + 1]);
        include(&mut b[1], [cell[2], cell[2] + 1]);
        // Layout::put repeats the top row below and the bottom row above.
        let y = cell[1] + 1;
        let first = if y == l.probes[1] { 0 } else { y };
        let end = if y == 1 { l.band() } else { y + 1 };
        let lo = faces.trailing_zeros() * l.band() + first;
        let hi = (7 - faces.leading_zeros()) * l.band() + end;
        include(&mut b[2], [lo, hi]);
    }

    pub fn is_clean(&self) -> bool {
        self.boxes.iter().all(|b| *b == CLEAN)
    }

    /// The boxes, some `most` texels at most, and nothing of them is dirty
    /// any more. Join adjacent panes as before, covering their combined
    /// row range so trimming a patch never adds another texture write.
    pub fn take(&mut self, l: &Layout, texels: &[u32], most: usize) -> Vec<Patch> {
        let [w, h, _] = l.size();
        let rows = 6 * l.band();
        let mut out = Vec::new();
        let mut sent = 0;
        let [nx, nz] = self.panes;
        for (level, boxes) in self.boxes.chunks_mut((nx * nz) as usize).enumerate() {
            // Along z, then beside each other along x.
            let mut found: Vec<Span> = Vec::new();
            for x in 0..nx as usize {
                let first = found.len();
                for z in 0..nz as usize {
                    let b = std::mem::replace(&mut boxes[z * nx as usize + x], CLEAN);
                    if b == CLEAN {
                        continue;
                    }
                    match found[first..].last_mut() {
                        Some(p) if p[0] == b[0] && p[1][1] == b[1][0] => {
                            p[1][1] = b[1][1];
                            include(&mut p[2], b[2]);
                        }
                        _ => found.push(b),
                    }
                }
            }
            let mut wide: Vec<Span> = Vec::new();
            for b in found {
                let beside = |p: &&mut Span| p[1] == b[1] && p[0][1] == b[0][0];
                match wide.iter_mut().find(beside) {
                    // (A little at a time: small ones.)
                    Some(p) if most == usize::MAX => {
                        p[0][1] = b[0][1];
                        include(&mut p[2], b[2]);
                    }
                    _ => wide.push(b),
                }
            }
            for [[x0, x1], [z0, z1], [y0, y1]] in wide {
                let row = level as u32 * rows + y0;
                let size = [x1 - x0, y1 - y0, z1 - z0];
                let n = size.iter().product::<u32>() as usize;
                if sent > 0 && sent + n > most {
                    // Next time.
                    for pane in z0 / self.side[1]..z1.div_ceil(self.side[1]) {
                        let at = pane * nx + x0 / self.side[0];
                        let z = pane * self.side[1];
                        boxes[at as usize] =
                            [[x0, x1], [z.max(z0), (z + self.side[1]).min(z1)], [y0, y1]];
                    }
                    continue;
                }
                sent += n;
                let mut cut = Vec::with_capacity(n);
                for z in z0..z1 {
                    for y in row..row + size[1] {
                        let line = ((z * h + y) * w) as usize;
                        cut.extend_from_slice(&texels[line + x0 as usize..line + x1 as usize]);
                    }
                }
                out.push(Patch {
                    at: [x0, row, z0],
                    size,
                    texels: cut,
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_survives_its_bits() {
        for v in [0.0f32, 1e-3, 0.2, 0.9999, 1.0, 3.7, 511.9, 512.0, 6e4, 9e9] {
            for c in [[v, v * 0.5, v * 0.01], [0.0, v, 0.0], [v * 0.3, 0.1 * v, v]] {
                let back = unpack(pack(c));
                let m = c[0].max(c[1]).max(c[2]).min(MOST);
                for (a, b) in c.iter().zip(back) {
                    assert!(
                        (a.min(MOST) - b).abs() <= m / 511.0 + 1e-7,
                        "{c:?} {back:?}"
                    );
                }
            }
        }
        assert_eq!(pack([f32::NAN, -1.0, 0.0]) & 0x7ff_ffff, 0);
        assert_eq!(unpack(pack([1.0, 0.5, 0.0])), [1.0, 0.5, 0.0]);
    }

    #[test]
    fn a_single_direction_only_uploads_its_rows_including_the_seam() {
        let l = Layout {
            probes: [8, 8, 8],
            levels: 2,
        };
        let mut texels = vec![0; l.texels()];
        let mut dirty = Dirty::all(&l, [4, 4]);
        dirty.take(&l, &texels, usize::MAX);
        for (y, start, rows) in [(3, 4, 1), (0, 1, 9), (7, 0, 9)] {
            let cell = [4, y, 5];
            l.put(&mut texels, 1, 2, cell, y + 1);
            dirty.add(&l, 1, cell, 1 << 2);
            let patches = dirty.take(&l, &texels, usize::MAX);
            assert_eq!(patches.len(), 1);
            assert_eq!(patches[0].at, [4, 8 * l.band() + start, 5]);
            assert_eq!(patches[0].size, [1, rows, 1]);
            assert_eq!(patches[0].texels[0], y + 1);
            assert_eq!(patches[0].texels.last(), Some(&(y + 1)));
        }
    }

    #[test]
    fn a_deferred_patch_remembers_the_rows_across_a_partial_pane() {
        let l = Layout {
            probes: [8, 8, 8],
            levels: 1,
        };
        let mut texels = vec![0; l.texels()];
        let mut dirty = Dirty::all(&l, [4, 4]);
        dirty.take(&l, &texels, usize::MAX);
        // A first write exhausts the budget. The other two cells are
        // adjacent in z, on opposite sides of a pane boundary.
        for (n, cell) in [[0, 2, 0], [5, 2, 3], [5, 4, 4]].into_iter().enumerate() {
            l.put(&mut texels, 0, n as u32, cell, 7);
            dirty.add(&l, 0, cell, 1 << n);
        }
        assert_eq!(dirty.take(&l, &texels, 1)[0].texels, [7]);
        assert!(!dirty.is_clean());
        let patches = dirty.take(&l, &texels, usize::MAX);
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].at, [5, 13, 3]);
        assert_eq!(patches[0].size, [1, 13, 2]);
        assert_eq!(patches[0].texels.iter().filter(|v| **v == 7).count(), 2);
        assert!(dirty.is_clean());
    }

    #[test]
    fn the_seam_is_repeated() {
        let l = Layout {
            probes: [4, 3, 5],
            levels: 2,
        };
        assert_eq!(l.size(), [4, 60, 5]);
        let mut t = vec![0; l.texels()];
        l.put(&mut t, 1, 2, [3, 0, 4], 7);
        l.put(&mut t, 1, 2, [3, 2, 4], 9);
        let row = |r: u32| t[((4 * 60 + (6 + 2) * 5 + r) * 4 + 3) as usize];
        assert_eq!([0, 1, 2, 3, 4].map(row), [9, 7, 0, 9, 7]);
        assert_eq!(t.iter().filter(|&&v| v != 0).count(), 4);
    }
}
