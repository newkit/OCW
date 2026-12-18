//! The same `f32` inverse trigonometry on every machine (CI fix,
//! 2026-12-18). The generators' `f32::atan2`, `acos`, `asin`, `atan`,
//! `tan` and `hypot` call the system's C library, and glibc 2.41 made
//! these `float` functions correctly rounded: Ubuntu 24.04 (glibc 2.39,
//! GitHub's runners) returns a value one bit off for some inputs. Most
//! vertices then move by far less than the files' grid, but a discrete
//! choice – a hair vertex under a helmet pressed one round more when an
//! edge grazes the shell – turns that bit into a millimetre, and
//! `wear/hair-boxer-braids.glb` failed the generator test on CI only.
//!
//! These compute in `f64` (accurate to well under an `f32` ulp in every
//! C library) and round once to `f32`: the correctly rounded value, so
//! every machine agrees and the files exported with glibc ≥ 2.41 stay
//! as they are. Use them, never the plain methods, in the generators
//! (a test scans the sources).

/// `f32` maths through `f64` (see the module); for `f64` the plain
/// functions (already accurate to well under an `f32` ulp).
pub trait Stable: Sized {
    fn atan2_st(self, x: Self) -> Self;
    fn acos_st(self) -> Self;
    fn asin_st(self) -> Self;
    fn atan_st(self) -> Self;
    fn tan_st(self) -> Self;
    fn hypot_st(self, other: Self) -> Self;
}

impl Stable for f32 {
    fn atan2_st(self, x: f32) -> f32 {
        f64::from(self).atan2(f64::from(x)) as f32
    }
    fn acos_st(self) -> f32 {
        f64::from(self).acos() as f32
    }
    fn asin_st(self) -> f32 {
        f64::from(self).asin() as f32
    }
    fn atan_st(self) -> f32 {
        f64::from(self).atan() as f32
    }
    fn tan_st(self) -> f32 {
        f64::from(self).tan() as f32
    }
    fn hypot_st(self, other: f32) -> f32 {
        f64::from(self).hypot(f64::from(other)) as f32
    }
}

impl Stable for f64 {
    fn atan2_st(self, x: f64) -> f64 {
        self.atan2(x)
    }
    fn acos_st(self) -> f64 {
        self.acos()
    }
    fn asin_st(self) -> f64 {
        self.asin()
    }
    fn atan_st(self) -> f64 {
        self.atan()
    }
    fn tan_st(self) -> f64 {
        self.tan()
    }
    fn hypot_st(self, other: f64) -> f64 {
        self.hypot(other)
    }
}

#[cfg(test)]
mod tests {
    use super::Stable;

    #[test]
    fn stable_maths_agrees_with_the_plain_functions_within_an_ulp() {
        let ulp = |a: f32, b: f32| (a.to_bits() as i64 - b.to_bits() as i64).abs();
        for k in -400..=400 {
            let x = k as f32 * 0.0025;
            let y = 0.37 - k as f32 * 0.0011;
            assert!(ulp(y.atan2_st(x), y.atan2(x)) <= 1, "atan2 {y} {x}");
            assert!(ulp(x.acos_st(), x.acos()) <= 1, "acos {x}");
            assert!(ulp(x.asin_st(), x.asin()) <= 1, "asin {x}");
            assert!(ulp(x.atan_st(), x.atan()) <= 1, "atan {x}");
            assert!(ulp(x.tan_st(), x.tan()) <= 1, "tan {x}");
            assert!(ulp(x.hypot_st(y), x.hypot(y)) <= 1, "hypot {x} {y}");
        }
    }

    /// The regression test of the CI failure: no generator calls the
    /// C library's `f32` inverse trigonometry directly (its last bit
    /// differs between glibc 2.39 and 2.41, and the shipped models were
    /// stale on GitHub's runner only).
    #[test]
    fn generators_use_the_stable_maths() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![dir];
        let mut found = Vec::new();
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") || p.ends_with("stable.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                for (n, line) in text.lines().enumerate() {
                    let code = line.split("//").next().unwrap_or("");
                    for f in [".atan2(", ".acos(", ".asin(", ".atan(", ".tan(", ".hypot("] {
                        if code.contains(f) {
                            found.push(format!("{}:{}: {f}", p.display(), n + 1));
                        }
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "use ocw_assets::stable::Stable (`atan2_st`, …): {found:#?}"
        );
    }
}
