//! Sparse LDLᵀ factorisation for the height solve (spec 4.8.10 B3, W3).
//!
//! - **Ordering:** minimum degree on the matrix graph, ties broken by the
//!   lower index; the elimination graph's neighbours of each eliminated
//!   node are the pattern of its column of L (the symbolic factor comes
//!   free with the ordering).
//! - **Numeric factor:** left-looking, one column at a time, every update
//!   in a fixed order.
//!
//! Determinism (the same bits on Linux, macOS and Windows): integer work
//! for the ordering; only `+ - * /` in the numbers (no fused multiply-add –
//! Rust never contracts `a * b + c` on its own –, no transcendental
//! function, no threads), so the IEEE results are the same everywhere.

// Index loops over several parallel arrays read clearest as they are.
#![allow(clippy::needless_range_loop)]

use std::collections::BTreeSet;

/// The ordering and the pattern of L (permuted indices).
#[derive(Debug, Clone)]
pub struct Symbolic {
    n: usize,
    /// `perm[k]`: the original index eliminated k-th.
    perm: Vec<u32>,
    /// `inv[i]`: the position of original index `i`.
    inv: Vec<u32>,
    /// L's strictly lower columns (permuted indices, rows ascending).
    col_ptr: Vec<usize>,
    row_idx: Vec<u32>,
    /// L by rows: for row `j` the columns `k < j` with `L[j, k] != 0`
    /// (ascending) and the position of that entry in `row_idx`.
    row_ptr: Vec<usize>,
    row_col: Vec<u32>,
    row_pos: Vec<usize>,
}

impl Symbolic {
    /// Orders the symmetric pattern `adj` (neighbours of each index, no
    /// self loops needed; duplicates allowed) by minimum degree.
    pub fn analyse(n: usize, adj: &[Vec<u32>]) -> Self {
        let mut g: Vec<Vec<u32>> = adj
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let mut v: Vec<u32> = a.iter().copied().filter(|&j| j as usize != i).collect();
                v.sort_unstable();
                v.dedup();
                v
            })
            .collect();
        g.resize(n, Vec::new());
        let mut heap: BTreeSet<(u32, u32)> =
            (0..n).map(|i| (g[i].len() as u32, i as u32)).collect();
        let mut perm = Vec::with_capacity(n);
        let mut cols: Vec<Vec<u32>> = Vec::with_capacity(n);
        let mut merged: Vec<u32> = Vec::new();
        while let Some((_, p)) = heap.pop_first() {
            let nb = std::mem::take(&mut g[p as usize]);
            for &a in &nb {
                let ga = &g[a as usize];
                heap.remove(&(ga.len() as u32, a));
                // (adj[a] ∪ nb) \ {a, p}, both sorted.
                merged.clear();
                let (mut i, mut j) = (0, 0);
                while i < ga.len() || j < nb.len() {
                    let x = match (ga.get(i), nb.get(j)) {
                        (Some(&x), Some(&y)) if x < y => {
                            i += 1;
                            x
                        }
                        (Some(&x), Some(&y)) if y < x => {
                            j += 1;
                            y
                        }
                        (Some(&x), Some(_)) => {
                            i += 1;
                            j += 1;
                            x
                        }
                        (Some(&x), None) => {
                            i += 1;
                            x
                        }
                        (None, Some(&y)) => {
                            j += 1;
                            y
                        }
                        (None, None) => unreachable!(),
                    };
                    if x != a && x != p {
                        merged.push(x);
                    }
                }
                let ga = &mut g[a as usize];
                ga.clear();
                ga.extend_from_slice(&merged);
                heap.insert((ga.len() as u32, a));
            }
            perm.push(p);
            cols.push(nb);
        }
        let mut inv = vec![0u32; n];
        for (k, &p) in perm.iter().enumerate() {
            inv[p as usize] = k as u32;
        }
        let mut col_ptr = Vec::with_capacity(n + 1);
        col_ptr.push(0);
        let mut row_idx = Vec::new();
        for c in &cols {
            let start = row_idx.len();
            row_idx.extend(c.iter().map(|&i| inv[i as usize]));
            row_idx[start..].sort_unstable();
            col_ptr.push(row_idx.len());
        }
        // By rows (columns ascending, as they are visited in order).
        let mut count = vec![0usize; n + 1];
        for &r in &row_idx {
            count[r as usize + 1] += 1;
        }
        for i in 0..n {
            count[i + 1] += count[i];
        }
        let row_ptr = count.clone();
        let mut fill = count;
        let mut row_col = vec![0u32; row_idx.len()];
        let mut row_pos = vec![0usize; row_idx.len()];
        for k in 0..n {
            for q in col_ptr[k]..col_ptr[k + 1] {
                let r = row_idx[q] as usize;
                row_col[fill[r]] = k as u32;
                row_pos[fill[r]] = q;
                fill[r] += 1;
            }
        }
        Self {
            n,
            perm,
            inv,
            col_ptr,
            row_idx,
            row_ptr,
            row_col,
            row_pos,
        }
    }

    pub fn n(&self) -> usize {
        self.n
    }

    /// Non-zeros of L (strictly lower).
    pub fn nnz(&self) -> usize {
        self.row_idx.len()
    }
}

/// The lower triangle of a symmetric matrix in the factor's order, made
/// from triplets.
#[derive(Debug, Clone)]
pub struct Lower {
    /// Per permuted column: (permuted row ≥ column, value), rows ascending,
    /// duplicates summed in the order given.
    col_ptr: Vec<usize>,
    rows: Vec<u32>,
    vals: Vec<f64>,
}

impl Lower {
    /// `entries`: (i, j, v) in original indices, each meaning `M[i][j] =
    /// M[j][i] += v` (once for `i != j`).
    pub fn from_triplets(sym: &Symbolic, entries: &[(u32, u32, f64)]) -> Self {
        let n = sym.n;
        let mut t: Vec<(u32, u32, usize)> = entries
            .iter()
            .enumerate()
            .map(|(k, &(i, j, _))| {
                let (a, b) = (sym.inv[i as usize], sym.inv[j as usize]);
                (a.min(b), a.max(b), k)
            })
            .collect();
        // Stable by (column, row), then by the order given: sums are made
        // in a fixed order.
        t.sort_unstable();
        let mut col_ptr = vec![0usize; n + 1];
        let mut rows = Vec::with_capacity(t.len());
        let mut vals: Vec<f64> = Vec::with_capacity(t.len());
        let mut last: Option<(u32, u32)> = None;
        for &(c, r, k) in &t {
            if last == Some((c, r)) {
                *vals.last_mut().expect("entry") += entries[k].2;
            } else {
                rows.push(r);
                vals.push(entries[k].2);
                col_ptr[c as usize + 1] += 1;
                last = Some((c, r));
            }
        }
        for i in 0..n {
            col_ptr[i + 1] += col_ptr[i];
        }
        Self {
            col_ptr,
            rows,
            vals,
        }
    }
}

/// The numeric factor `P M Pᵀ = L D Lᵀ`.
#[derive(Debug, Clone)]
pub struct Factor {
    l: Vec<f64>,
    d: Vec<f64>,
}

/// Pivots below this are raised to it (the matrix is positive definite by
/// construction; this only guards against round-off).
const MIN_PIVOT: f64 = 1e-12;

impl Factor {
    pub fn new(sym: &Symbolic, m: &Lower) -> Self {
        let n = sym.n;
        let mut l = vec![0.0; sym.row_idx.len()];
        let mut d = vec![0.0; n];
        let mut w = vec![0.0; n];
        for j in 0..n {
            for q in m.col_ptr[j]..m.col_ptr[j + 1] {
                w[m.rows[q] as usize] += m.vals[q];
            }
            for r in sym.row_ptr[j]..sym.row_ptr[j + 1] {
                let k = sym.row_col[r] as usize;
                let pos = sym.row_pos[r];
                let f = l[pos] * d[k];
                for q in pos..sym.col_ptr[k + 1] {
                    w[sym.row_idx[q] as usize] -= l[q] * f;
                }
            }
            let mut dj = w[j];
            if dj.is_nan() || dj < MIN_PIVOT {
                dj = MIN_PIVOT;
            }
            d[j] = dj;
            w[j] = 0.0;
            for q in sym.col_ptr[j]..sym.col_ptr[j + 1] {
                let i = sym.row_idx[q] as usize;
                l[q] = w[i] / dj;
                w[i] = 0.0;
            }
        }
        Self { l, d }
    }

    /// Solves `M x = b` in place (original order).
    pub fn solve(&self, sym: &Symbolic, b: &mut [f64], y: &mut Vec<f64>) {
        let n = sym.n;
        y.clear();
        y.extend(sym.perm.iter().map(|&p| b[p as usize]));
        for k in 0..n {
            let yk = y[k];
            if yk != 0.0 {
                for q in sym.col_ptr[k]..sym.col_ptr[k + 1] {
                    y[sym.row_idx[q] as usize] -= self.l[q] * yk;
                }
            }
        }
        for k in 0..n {
            y[k] /= self.d[k];
        }
        for k in (0..n).rev() {
            let mut s = y[k];
            for q in sym.col_ptr[k]..sym.col_ptr[k + 1] {
                s -= self.l[q] * y[sym.row_idx[q] as usize];
            }
            y[k] = s;
        }
        for (k, &p) in sym.perm.iter().enumerate() {
            b[p as usize] = y[k];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dense_mul(n: usize, e: &[(u32, u32, f64)], x: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0; n];
        for &(i, j, v) in e {
            let (i, j) = (i as usize, j as usize);
            out[i] += v * x[j];
            if i != j {
                out[j] += v * x[i];
            }
        }
        out
    }

    #[test]
    fn solves_a_chain_with_a_hub() {
        // A path 0 – 1 – … – 49 plus a hub 50 joined to every tenth node.
        let n = 51;
        let mut e = Vec::new();
        let mut adj = vec![Vec::new(); n];
        for i in 0..n as u32 {
            e.push((i, i, 4.0 + f64::from(i % 3)));
        }
        for i in 0..49u32 {
            e.push((i, i + 1, -1.0));
            adj[i as usize].push(i + 1);
            adj[i as usize + 1].push(i);
        }
        for i in (0..50u32).step_by(10) {
            e.push((i, 50, -0.5));
            adj[i as usize].push(50);
            adj[50].push(i);
        }
        // A duplicate entry adds up.
        e.push((3, 3, 1.0));
        let sym = Symbolic::analyse(n, &adj);
        let f = Factor::new(&sym, &Lower::from_triplets(&sym, &e));
        let want: Vec<f64> = (0..n).map(|i| (i as f64 * 0.37).sin()).collect();
        let mut b = dense_mul(n, &e, &want);
        let mut y = Vec::new();
        f.solve(&sym, &mut b, &mut y);
        for (a, w) in b.iter().zip(&want) {
            assert!((a - w).abs() < 1e-10, "{a} vs {w}");
        }
    }

    #[test]
    fn a_chain_has_no_fill() {
        let n = 1000;
        let adj: Vec<Vec<u32>> = (0..n as u32)
            .map(|i| {
                let mut v = Vec::new();
                if i > 0 {
                    v.push(i - 1);
                }
                if i + 1 < n as u32 {
                    v.push(i + 1);
                }
                v
            })
            .collect();
        let sym = Symbolic::analyse(n, &adj);
        assert_eq!(sym.nnz(), n - 1);
    }
}
