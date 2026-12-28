//! The stored junction records on roads cut at an 8 km block line (spec
//! 4.8.10 R3 *One road surface*, v-next).
//!
//! A block's junction records come from the zone's uncut roads: a place
//! says "this road is mine from metre 647 to 657" and names the road by its
//! first piece ([`super::keyed::KeyedCut::edge_id`]). The part's graph
//! holds the pieces, each with metres of its own – read as they are stored,
//! the place lay past the end of a 446 m long piece, so the road was not
//! cut back at it and ran on under or over its surface (12,666 places,
//! 278,000 m² in the published Black Forest north grid).
//!
//! [`CutEdges`] puts them right where the blocks are joined
//! ([`super::part::GraphPart::junctions`], the one place the server, the
//! prediction and the drawing take them from), so published grids need no
//! new cut:
//!
//! - a **place's member** goes to the piece (or pieces) its run lies on, in
//!   that piece's metres. Where each piece starts on the whole road comes
//!   from the pieces before it; where one of those is in a block not loaded,
//!   from the place's own mouth rows (they are stored as points);
//! - an **arm** of a junction surface goes to the piece at its end of the
//!   road (the first one if the road leaves the junction there, else the
//!   last), an edge inside a surface to all its pieces.
//!
//! A record that already names the right piece in its metres stays as it
//! is.

use std::collections::HashMap;

use super::cut::piece_id;
use crate::graph::{EdgeId, RoadGraph};
use crate::junction::place::{PlaceMember, StoredPlace};
use crate::junction::placed::station;
use crate::junction::section::StoredRule;
use crate::junction::{cumulative_lengths, frame_at};

/// Run ends this close are one (m; they are stored as `f32`).
const EPS_M: f64 = 0.01;
/// A piece's share of a run shorter than this is left out (m).
const RUN_MIN_M: f64 = 0.05;
/// A mouth row's middle lies this close to its road's centre line (m) …
const MOUTH_OFF_M: f64 = 1.0;
/// … and its outward direction this close to the road's (cosine).
const MOUTH_COS: f64 = 0.5;

/// The cut roads of a part of the blocks (see the module).
pub(crate) struct CutEdges<'a> {
    g: &'a RoadGraph,
    /// The part's edges by id.
    ids: &'a HashMap<u64, u32>,
    /// Piece id → the whole road's id and the piece's number.
    by_id: HashMap<u64, (u64, u16)>,
    /// Whole road's id → its pieces (`None`: in a block not loaded).
    pieces: HashMap<u64, Vec<Option<u32>>>,
}

impl<'a> CutEdges<'a> {
    /// The roads `cut` – (whole road's id, piece, number of pieces) of the
    /// loaded edges – names as cut.
    pub fn new(
        g: &'a RoadGraph,
        ids: &'a HashMap<u64, u32>,
        cut: impl Iterator<Item = (u64, u16, u16)>,
    ) -> Self {
        let mut out = Self {
            g,
            ids,
            by_id: HashMap::new(),
            pieces: HashMap::new(),
        };
        for (whole, _, n) in cut {
            if n < 2 || out.pieces.contains_key(&whole) {
                continue;
            }
            let list: Vec<Option<u32>> = (0..n)
                .map(|k| {
                    let id = piece_id(EdgeId(whole), k).0;
                    out.by_id.insert(id, (whole, k));
                    ids.get(&id).copied()
                })
                .collect();
            out.pieces.insert(whole, list);
        }
        out
    }

    /// Whether edge `id` is a piece of a road cut at a block line.
    pub fn is_cut(&self, id: u64) -> bool {
        self.by_id.contains_key(&id)
    }

    fn piece(&self, id: u64) -> Option<(&[Option<u32>], u16)> {
        let &(whole, k) = self.by_id.get(&id)?;
        Some((self.pieces.get(&whole)?, k))
    }

    /// The part's edge of an arm stored as edge `id`, leaving its junction
    /// at the road's `from` end (`at_from`) or its `to` end.
    pub fn arm(&self, id: u64, at_from: bool) -> Option<u32> {
        match self.piece(id) {
            Some((list, _)) if at_from => list[0],
            Some((list, _)) => list[list.len() - 1],
            None => self.ids.get(&id).copied(),
        }
    }

    /// The part's edges of a road inside a junction surface stored as edge
    /// `id`: every piece of it.
    pub fn inner(&self, id: u64) -> Option<Vec<u32>> {
        match self.piece(id) {
            Some((list, _)) => list.iter().copied().collect(),
            None => self.ids.get(&id).map(|&e| vec![e]),
        }
    }

    /// Junction rule `rule` on the part's edges and vertices (`id_of`: a
    /// stored edge index's id, `vertex`: a stored vertex index's vertex);
    /// `None` where something it names is not in the part.
    pub fn rule(
        &self,
        rule: &StoredRule,
        id_of: impl Fn(u32) -> Option<u64>,
        vertex: impl Fn(u32) -> Option<u32>,
    ) -> Option<StoredRule> {
        let vertices = |l: &[u32]| l.iter().map(|&v| vertex(v)).collect::<Option<Vec<u32>>>();
        Some(match rule {
            StoredRule::Mitre => StoredRule::Mitre,
            StoredRule::Member(m) => StoredRule::Member(vertex(*m)?),
            StoredRule::Patch(p) => {
                let mut p = p.clone();
                for a in &mut p.arms {
                    a.edge = self.arm(id_of(a.edge)?, a.at_from)?;
                }
                p.members = vertices(&p.members)?;
                let mut inner = Vec::with_capacity(p.inner.len());
                for &e in &p.inner {
                    inner.extend(self.inner(id_of(e)?)?);
                }
                p.inner = inner;
                p.run_on = vertices(&p.run_on)?;
                p.run_on.sort_unstable();
                StoredRule::Patch(p)
            }
        })
    }

    /// `place` on the part's edges (`id_of`: a stored edge index's id;
    /// its surfaces' vertices are the caller's); `None` where a road of it
    /// is not in the part.
    pub fn place(
        &self,
        place: &StoredPlace,
        id_of: impl Fn(u32) -> Option<u64>,
    ) -> Option<StoredPlace> {
        let mut p = place.clone();
        p.members.clear();
        // Per stored edge index: the members it became.
        let mut became: HashMap<u32, Vec<PlaceMember>> = HashMap::new();
        for m in &place.members {
            let id = id_of(m.edge)?;
            let got = match self.piece(id) {
                None => vec![PlaceMember {
                    edge: *self.ids.get(&id)?,
                    ..*m
                }],
                Some((list, k)) => self.member(place, m, list, k)?,
            };
            p.members.extend(&got);
            became.entry(m.edge).or_default().extend(got);
        }
        for m in &mut p.mouths {
            let c = {
                let (a, b) = (place.at(m.row[0]), place.at(m.row[1]));
                [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]
            };
            m.edges = m
                .edges
                .iter()
                .map(|e| match became.get(e) {
                    Some(l) => self.at_mouth(l, c),
                    None => self.any(id_of(*e)?),
                })
                .collect::<Option<Vec<u32>>>()?;
        }
        for s in &mut p.sides {
            s.edge = match became.get(&s.edge).and_then(|l| l.first()) {
                Some(m) => m.edge,
                None => self.any(id_of(s.edge)?)?,
            };
        }
        Some(p)
    }

    /// Some loaded edge of the road stored as edge `id`.
    fn any(&self, id: u64) -> Option<u32> {
        match self.piece(id) {
            Some((list, _)) => list.iter().flatten().next().copied(),
            None => self.ids.get(&id).copied(),
        }
    }

    /// Of the members `l` a road became, the edge with the open end nearest
    /// to a mouth row's middle `c`.
    fn at_mouth(&self, l: &[PlaceMember], c: [f64; 2]) -> Option<u32> {
        let mut best: Option<(f64, u32)> = None;
        for m in l {
            let e = &self.g.edges[m.edge as usize];
            let cum = cumulative_lengths(&e.points);
            for (k, s) in [m.s0, m.s1].into_iter().enumerate() {
                let q = frame_at(&e.points, &cum, f64::from(s)).0;
                let d = (q[0] - c[0]).hypot(q[1] - c[1]) + if m.open[k] { 0.0 } else { 1e3 };
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, m.edge));
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Member `m` (its road stored as piece `k` of `list`) as the runs on
    /// the pieces it lies on.
    fn member(
        &self,
        place: &StoredPlace,
        m: &PlaceMember,
        list: &[Option<u32>],
        k: u16,
    ) -> Option<Vec<PlaceMember>> {
        let len = |e: u32| self.g.edges[e as usize].length_m();
        let (s0, s1) = (f64::from(m.s0), f64::from(m.s1));
        // Named by its own piece, in that piece's metres.
        if k > 0 {
            return Some(vec![PlaceMember {
                edge: list[usize::from(k)]?,
                ..*m
            }]);
        }
        // Where each piece starts on the whole road, as far as the pieces
        // from the road's start on are loaded …
        let mut start: Vec<Option<f64>> = vec![None; list.len()];
        let mut at = Some(0.0);
        for (j, e) in list.iter().enumerate() {
            start[j] = at;
            at = at.and_then(|a| e.map(|e| a + len(e)));
        }
        // … (`at`: the whole road's length, if all are), else from the
        // place's points.
        if at.is_none()
            && !self.holds(list, &start, s0, s1)
            && let Some((j, a)) = self.start_by_points(place, m, list)
        {
            start = vec![None; list.len()];
            start[j] = Some(a);
            for i in j + 1..list.len() {
                start[i] = start[i - 1].and_then(|x| list[i - 1].map(|e| x + len(e)));
            }
            for i in (0..j).rev() {
                start[i] = start[i + 1].and_then(|x| list[i].map(|e| x - len(e)));
            }
        }
        let mut out: Vec<PlaceMember> = Vec::new();
        for (e, a) in list.iter().zip(&start) {
            let (Some(e), Some(a)) = (*e, *a) else {
                continue;
            };
            let l = len(e);
            let (x, y) = ((s0 - a).max(0.0), (s1 - a).min(l));
            if y - x < RUN_MIN_M {
                continue;
            }
            out.push(PlaceMember {
                edge: e,
                s0: x as f32,
                s1: y as f32,
                inner: m.inner,
                open: [
                    m.open[0] && s0 - a > -RUN_MIN_M,
                    m.open[1] && s1 - a < l + RUN_MIN_M,
                ],
            });
        }
        (!out.is_empty()).then_some(out)
    }

    /// Whether the run `s0` – `s1` lies on loaded pieces with known starts.
    fn holds(&self, list: &[Option<u32>], start: &[Option<f64>], s0: f64, s1: f64) -> bool {
        let mut reach = 0.0;
        for (e, a) in list.iter().zip(start) {
            let (Some(e), Some(a)) = (e, a) else { break };
            reach = a + self.g.edges[*e as usize].length_m();
        }
        s0 >= -EPS_M && s1 <= reach + EPS_M
    }

    /// A piece of `list` and where it starts on the whole road, from the
    /// points of `place`: a mouth row of the run lies on it, or (a run
    /// without a mouth) the road's last piece ends inside the outline.
    fn start_by_points(
        &self,
        place: &StoredPlace,
        m: &PlaceMember,
        list: &[Option<u32>],
    ) -> Option<(usize, f64)> {
        let mut best: Option<(f64, usize, f64)> = None;
        for mo in place.mouths.iter().filter(|x| x.edges.contains(&m.edge)) {
            let (a, b) = (place.at(mo.row[0]), place.at(mo.row[1]));
            let c = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            let out = mo.out.map(f64::from);
            for (j, e) in list.iter().enumerate() {
                let Some(e) = *e else { continue };
                let e = &self.g.edges[e as usize];
                if e.points.len() < 2 {
                    continue;
                }
                let cum = cumulative_lengths(&e.points);
                let (s, off) = station(e, &cum, c);
                let (q, f) = frame_at(&e.points, &cum, s);
                let along = (c[0] - q[0]) * f[0] + (c[1] - q[1]) * f[1];
                let d = off.abs().max(along.abs());
                let cos = out[0] * f[0] + out[1] * f[1];
                if d > MOUTH_OFF_M || cos.abs() < MOUTH_COS {
                    continue;
                }
                // Out of the place against the road: the run's start.
                let end = if cos < 0.0 && m.open[0] {
                    f64::from(m.s0)
                } else if cos > 0.0 && m.open[1] {
                    f64::from(m.s1)
                } else {
                    continue;
                };
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, j, end - s));
                }
            }
        }
        if let Some((_, j, a)) = best {
            return Some((j, a));
        }
        // No mouth: a road wholly inside the place; its last piece ends
        // where the run does.
        let j = list.len() - 1;
        let e = &self.g.edges[list[j]? as usize];
        let end = *e.points.last()?;
        let inside = place.outer.iter().any(|r| {
            let ring: Vec<[f64; 2]> = r.pts.iter().map(|&q| place.at(q)).collect();
            crate::junction::place::ring_holds(&ring, end)
        });
        inside.then(|| (j, f64::from(m.s1) - e.length_m()))
    }
}
