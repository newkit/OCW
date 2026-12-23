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
