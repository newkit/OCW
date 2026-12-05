//! A convex quadratic programme solved by ADMM (the operator splitting of
//! OSQP: Stellato et al. 2020, written here from the paper), for the
//! joint height solve (spec 4.8.10 B3, W3):
//!
//! ```text
//! minimise ½ xᵀ P x + qᵀ x   subject to   l ≤ A x ≤ u
//! ```
//!
//! Ruiz equilibration of the problem, one sparse LDLᵀ of
//! `P + σI + Aᵀ R A` ([`super::ldl`]) reused by every iteration and made
//! again only when the step size ρ adapts, residuals checked every
//! [`Settings::check_every`] iterations.
//!
//! Deterministic: the same bits on every machine – sequential, sums in a
//! fixed order, only `+ - * /` and `sqrt` (exactly rounded by IEEE 754),
//! no fused multiply-add, no other library function.

// Index loops over several parallel arrays read clearest as they are.
#![allow(clippy::needless_range_loop)]

use super::ldl::{Factor, Lower, Symbolic};

/// A sparse matrix by rows.
#[derive(Debug, Clone, Default)]
pub struct Rows {
    pub ptr: Vec<usize>,
    pub cols: Vec<u32>,
    pub vals: Vec<f64>,
}

impl Rows {
    pub fn new() -> Self {
        Self {
            ptr: vec![0],
            cols: Vec::new(),
            vals: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.ptr.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Appends a row (`(column, value)`, duplicates allowed – summed by the
    /// products).
    pub fn push(&mut self, terms: impl IntoIterator<Item = (u32, f64)>) {
        for (c, v) in terms {
            self.cols.push(c);
            self.vals.push(v);
        }
        self.ptr.push(self.cols.len());
    }

    fn row(&self, r: usize) -> std::ops::Range<usize> {
        self.ptr[r]..self.ptr[r + 1]
    }

    /// `out = A x`.
    fn mul(&self, x: &[f64], out: &mut [f64]) {
        for (r, o) in out.iter_mut().enumerate() {
            let mut s = 0.0;
            for k in self.row(r) {
                s += self.vals[k] * x[self.cols[k] as usize];
            }
            *o = s;
        }
    }

    /// `out = Aᵀ y` (rows in order: a fixed summation order).
    fn mul_t(&self, y: &[f64], out: &mut [f64]) {
        out.iter_mut().for_each(|o| *o = 0.0);
        for (r, &yr) in y.iter().enumerate() {
            if yr == 0.0 {
                continue;
            }
            for k in self.row(r) {
                out[self.cols[k] as usize] += self.vals[k] * yr;
            }
        }
    }
}

/// The problem.
#[derive(Debug, Clone, Default)]
pub struct Problem {
    pub n: usize,
    /// P's entries: (i, j, v) adds `v` at `P[i][j]` and `P[j][i]` (once on
    /// the diagonal).
    pub p: Vec<(u32, u32, f64)>,
    pub q: Vec<f64>,
    pub a: Rows,
    pub l: Vec<f64>,
    pub u: Vec<f64>,
}

impl Problem {
    pub fn m(&self) -> usize {
        self.a.len()
    }

    fn p_mul(&self, x: &[f64], out: &mut [f64]) {
        out.iter_mut().for_each(|o| *o = 0.0);
        for &(i, j, v) in &self.p {
            let (i, j) = (i as usize, j as usize);
            out[i] += v * x[j];
            if i != j {
                out[j] += v * x[i];
            }
        }
    }
}

/// The solver's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub rho: f64,
    pub sigma: f64,
    pub alpha: f64,
    /// Absolute and relative tolerances of the residuals: the primal's in
    /// the rows' units (metres for the height rows), the dual's in the
    /// objective's (weights of 1 – 100 per metre: 0.01 is a tenth of a
    /// millimetre on a main road).
    pub eps_abs: f64,
    pub eps_dual: f64,
    pub eps_rel: f64,
    pub max_iter: usize,
    pub check_every: usize,
    /// Ruiz equilibration passes (0: none).
    pub scaling: usize,
    /// Re-factor when the adapted ρ differs by more than this factor.
    pub adapt_factor: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            rho: 0.1,
            sigma: 1e-6,
            alpha: 1.6,
            eps_abs: 1e-4,
            eps_dual: 1e-2,
            eps_rel: 1e-4,
            max_iter: 8000,
            check_every: 25,
            scaling: 10,
            adapt_factor: 5.0,
        }
    }
}

/// How the solve ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Solved,
    /// The iteration limit was reached (the last iterate is returned).
    MaxIter,
}

/// The result.
#[derive(Debug, Clone)]
pub struct Solution {
    pub x: Vec<f64>,
    /// The constraint values `A x`.
    pub ax: Vec<f64>,
    pub status: Status,
    pub iterations: usize,
    pub factorisations: usize,
    /// The unscaled residuals at the end: max |A x − z| and the dual's.
    pub prim_res: f64,
    pub dual_res: f64,
    /// Non-zeros of the factor.
    pub nnz_l: usize,
}

fn norm_inf(v: &[f64]) -> f64 {
    v.iter()
        .fold(0.0, |m, &x| if x.abs() > m { x.abs() } else { m })
}

/// Rows with equal bounds take a larger step size.
const EQ_RHO_FACTOR: f64 = 1e3;
const RHO_MIN: f64 = 1e-6;
const RHO_MAX: f64 = 1e6;

fn clamp_rho(r: f64) -> f64 {
    r.clamp(RHO_MIN, RHO_MAX)
}

/// Solves `prob` from `x = 0`.
pub fn solve(prob: &Problem, s: &Settings) -> Solution {
    let (n, m) = (prob.n, prob.m());
    // --- Ruiz equilibration: D (columns), E (rows), c (cost) ----------------
    let mut d = vec![1.0; n];
    let mut e = vec![1.0; m];
    let mut p = prob.p.clone();
    let mut q = prob.q.clone();
    let mut a = prob.a.clone();
    let mut col_norm = vec![0.0f64; n];
    let mut row_norm = vec![0.0f64; m];
    for _ in 0..s.scaling {
        col_norm.iter_mut().for_each(|v| *v = 0.0);
        row_norm.iter_mut().for_each(|v| *v = 0.0);
        for &(i, j, v) in &p {
            let v = v.abs();
            let (i, j) = (i as usize, j as usize);
            if v > col_norm[i] {
                col_norm[i] = v;
            }
            if v > col_norm[j] {
                col_norm[j] = v;
            }
        }
        for r in 0..m {
            for k in a.row(r) {
                let v = a.vals[k].abs();
                let c = a.cols[k] as usize;
                if v > col_norm[c] {
                    col_norm[c] = v;
                }
                if v > row_norm[r] {
                    row_norm[r] = v;
                }
            }
        }
        let fix = |v: f64| {
            if v < 1e-4 {
                1.0
            } else if v > 1e4 {
                1e-2
            } else {
                1.0 / v.sqrt()
            }
        };
        let dd: Vec<f64> = col_norm.iter().map(|&v| fix(v)).collect();
        let ee: Vec<f64> = row_norm.iter().map(|&v| fix(v)).collect();
        for t in &mut p {
            t.2 *= dd[t.0 as usize] * dd[t.1 as usize];
        }
        for (qi, di) in q.iter_mut().zip(&dd) {
            *qi *= di;
        }
        for r in 0..m {
            for k in a.row(r) {
                a.vals[k] *= ee[r] * dd[a.cols[k] as usize];
            }
        }
        for (di, ddi) in d.iter_mut().zip(&dd) {
            *di *= ddi;
        }
        for (ei, eei) in e.iter_mut().zip(&ee) {
            *ei *= eei;
        }
    }
    // Cost scaling.
    let mut cost = 1.0;
    if s.scaling > 0 {
        col_norm.iter_mut().for_each(|v| *v = 0.0);
        for &(i, j, v) in &p {
            let v = v.abs();
            let (i, j) = (i as usize, j as usize);
            if v > col_norm[i] {
                col_norm[i] = v;
            }
            if v > col_norm[j] {
                col_norm[j] = v;
            }
        }
        let mean = if n > 0 {
            col_norm.iter().sum::<f64>() / n as f64
        } else {
            1.0
        };
        let scale = mean.max(norm_inf(&q));
        if scale > 1e-4 {
            cost = (1.0 / scale).clamp(1e-4, 1e4);
        }
        for t in &mut p {
            t.2 *= cost;
        }
        for qi in &mut q {
            *qi *= cost;
        }
    }
    let l: Vec<f64> = prob.l.iter().zip(&e).map(|(v, ei)| v * ei).collect();
    let u: Vec<f64> = prob.u.iter().zip(&e).map(|(v, ei)| v * ei).collect();
    let scaled = Problem { n, p, q, a, l, u };
    // --- the pattern of K = P + σI + Aᵀ R A --------------------------------
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); n];
    for &(i, j, _) in &scaled.p {
        if i != j {
            adj[i as usize].push(j);
            adj[j as usize].push(i);
        }
    }
    for r in 0..m {
        let rg = scaled.a.row(r);
        for k1 in rg.clone() {
            for k2 in rg.clone() {
                let (c1, c2) = (scaled.a.cols[k1], scaled.a.cols[k2]);
                if c1 != c2 {
                    adj[c1 as usize].push(c2);
                }
            }
        }
    }
    let sym = Symbolic::analyse(n, &adj);
    drop(adj);
    let is_eq: Vec<bool> = (0..m).map(|r| scaled.l[r] == scaled.u[r]).collect();
    let mut rho = s.rho;
    let rho_vec = |rho: f64| -> Vec<f64> {
        is_eq
            .iter()
            .map(|&eq| clamp_rho(if eq { rho * EQ_RHO_FACTOR } else { rho }))
            .collect()
    };
    let kkt = |rv: &[f64]| -> Lower {
        let mut t: Vec<(u32, u32, f64)> = scaled.p.clone();
        for i in 0..n as u32 {
            t.push((i, i, s.sigma));
        }
        for (r, &rr) in rv.iter().enumerate() {
            // Every unordered pair of the row's entries once (a pair in one
            // column counts twice on the diagonal).
            let rg = scaled.a.row(r);
            for k1 in rg.clone() {
                for k2 in k1..rg.end {
                    let (c1, c2) = (scaled.a.cols[k1], scaled.a.cols[k2]);
                    let mut v = rr * scaled.a.vals[k1] * scaled.a.vals[k2];
                    if k1 != k2 && c1 == c2 {
                        v += v;
                    }
                    t.push((c1, c2, v));
                }
            }
        }
        Lower::from_triplets(&sym, &t)
    };
    let mut rv = rho_vec(rho);
    let mut factor = Factor::new(&sym, &kkt(&rv));
    let mut factorisations = 1;
    // --- iterations ---------------------------------------------------------
    let mut x = vec![0.0; n];
    let mut z = vec![0.0; m];
    let mut y = vec![0.0; m];
    scaled.a.mul(&x, &mut z);
    for r in 0..m {
        z[r] = z[r].clamp(scaled.l[r], scaled.u[r]);
    }
    let mut rhs = vec![0.0; n];
    let mut work = Vec::with_capacity(n);
    let mut tmp_m = vec![0.0; m];
    let mut ax = vec![0.0; m];
    let mut px = vec![0.0; n];
    let mut aty = vec![0.0; n];
    let mut status = Status::MaxIter;
    let (mut prim, mut dual) = (f64::INFINITY, f64::INFINITY);
    let mut it = 0;
    while it < s.max_iter {
        it += 1;
        // rhs = σ x − q + Aᵀ(R z − y)
        for r in 0..m {
            tmp_m[r] = rv[r] * z[r] - y[r];
        }
        scaled.a.mul_t(&tmp_m, &mut rhs);
        for i in 0..n {
            rhs[i] += s.sigma * x[i] - scaled.q[i];
        }
        factor.solve(&sym, &mut rhs, &mut work);
        // rhs is x̃ now.
        scaled.a.mul(&rhs, &mut tmp_m);
        for i in 0..n {
            x[i] = s.alpha * rhs[i] + (1.0 - s.alpha) * x[i];
        }
        for r in 0..m {
            let zh = s.alpha * tmp_m[r] + (1.0 - s.alpha) * z[r];
            let zn = (zh + y[r] / rv[r]).clamp(scaled.l[r], scaled.u[r]);
            y[r] += rv[r] * (zh - zn);
            z[r] = zn;
        }
        if it % s.check_every != 0 && it != s.max_iter {
            continue;
        }
        // Residuals, unscaled.
        scaled.a.mul(&x, &mut ax);
        scaled.p_mul(&x, &mut px);
        scaled.a.mul_t(&y, &mut aty);
        let (mut rp, mut nax, mut nz) = (0.0f64, 0.0f64, 0.0f64);
        for r in 0..m {
            let ie = 1.0 / e[r];
            rp = rp.max(((ax[r] - z[r]) * ie).abs());
            nax = nax.max((ax[r] * ie).abs());
            nz = nz.max((z[r] * ie).abs());
        }
        let (mut rd, mut npx, mut naty, mut nq) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for i in 0..n {
            let id = 1.0 / (d[i] * cost);
            rd = rd.max(((px[i] + scaled.q[i] + aty[i]) * id).abs());
            npx = npx.max((px[i] * id).abs());
            naty = naty.max((aty[i] * id).abs());
            nq = nq.max((scaled.q[i] * id).abs());
        }
        prim = rp;
        dual = rd;
        let eps_p = s.eps_abs + s.eps_rel * nax.max(nz);
        let eps_d = s.eps_dual + s.eps_rel * npx.max(naty).max(nq);
        if rp <= eps_p && rd <= eps_d {
            status = Status::Solved;
            break;
        }
        // Adapt ρ (OSQP's rule): balance the normalised residuals.
        let np = rp / nax.max(nz).max(1e-10);
        let nd = rd / npx.max(naty).max(nq).max(1e-10);
        if nd > 0.0 && np > 0.0 {
            let new = clamp_rho(rho * (np / nd).sqrt());
            if new > rho * s.adapt_factor || new < rho / s.adapt_factor {
                rho = new;
                rv = rho_vec(rho);
                factor = Factor::new(&sym, &kkt(&rv));
                factorisations += 1;
            }
        }
    }
    // Unscale: x = D x̄.
    let xs: Vec<f64> = x.iter().zip(&d).map(|(v, di)| v * di).collect();
    let mut axs = vec![0.0; m];
    prob.a.mul(&xs, &mut axs);
    Solution {
        x: xs,
        ax: axs,
        status,
        iterations: it,
        factorisations,
        prim_res: prim,
        dual_res: dual,
        nnz_l: sym.nnz(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// min (x0 − 3)² + (x1 − 1)² + (x0 − x1)²  s.t.  x0 − x1 ≤ 1, x1 ≥ 0.
    #[test]
    fn small_problem() {
        let mut a = Rows::new();
        a.push([(0, 1.0), (1, -1.0)]);
        a.push([(1, 1.0)]);
        let prob = Problem {
            n: 2,
            // ½xᵀPx: P = 2·[[2, -1], [-1, 2]].
            p: vec![(0, 0, 4.0), (1, 1, 4.0), (0, 1, -2.0)],
            q: vec![-6.0, -2.0],
            a,
            l: vec![f64::NEG_INFINITY, 0.0],
            u: vec![0.5, f64::INFINITY],
        };
        let sol = solve(&prob, &Settings::default());
        assert_eq!(sol.status, Status::Solved);
        // The unconstrained optimum (7/3, 5/3) breaks x0 − x1 ≤ 0.5: on the
        // line x0 = x1 + 0.5 the minimum of (x1 − 2.5)² + (x1 − 1)² is at
        // x1 = 1.75.
        assert!((sol.x[0] - 2.25).abs() < 1e-3, "{:?}", sol.x);
        assert!((sol.x[1] - 1.75).abs() < 1e-3, "{:?}", sol.x);
    }

    #[test]
    fn equality_rows() {
        // min Σ (x_i − i)² s.t. x0 = x4, x2 − x1 = 0.5.
        let n = 5;
        let mut a = Rows::new();
        a.push([(0, 1.0), (4, -1.0)]);
        a.push([(2, 1.0), (1, -1.0)]);
        let prob = Problem {
            n,
            p: (0..n as u32).map(|i| (i, i, 2.0)).collect(),
            q: (0..n).map(|i| -2.0 * i as f64).collect(),
            a,
            l: vec![0.0, 0.5],
            u: vec![0.0, 0.5],
        };
        let sol = solve(&prob, &Settings::default());
        assert_eq!(sol.status, Status::Solved);
        assert!((sol.x[0] - sol.x[4]).abs() < 1e-3);
        assert!((sol.x[0] - 2.0).abs() < 1e-3);
        assert!((sol.x[2] - sol.x[1] - 0.5).abs() < 1e-3);
        assert!((sol.x[1] - 1.25).abs() < 1e-3, "{:?}", sol.x);
    }
}
