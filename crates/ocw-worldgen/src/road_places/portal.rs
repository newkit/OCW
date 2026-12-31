//! At a common portal the separate approaches can touch briefly before
//! their heights diverge. Drawing them as one junction holds the strips
//! at full width and blocks the ledge between them.
use super::{Ctx, HEIGHT_M, Member, Partner, Place, STEP_M};
use crate::junction_heights::{LEVEL_MIN_M, SharedPortals, alongside};
use ocw_world::graph::{Oneway, VertexId};

struct Approach {
    edge: usize,
    mouth: VertexId,
    from: bool,
    end: f64,
    outgoing: bool,
    height: f64,
}

impl Approach {
    fn new(cx: &Ctx<'_>, adj: &[Vec<usize>], m: &Member) -> Option<Self> {
        let edge = m.edge as usize;
        let e = &cx.g.edges[edge];
        if m.inner || m.open != [true, true] || e.bridge || e.tunnel || e.oneway == Oneway::No {
            return None;
        }
        let length = cx.len(edge);
        let (from, mouth, end) = match (m.s0 <= 1e-6, length - m.s1 <= 1e-6) {
            (true, false) => (true, e.from, m.s1),
            (false, true) => (false, e.to, length - m.s0),
            _ => return None,
        };
        if end < STEP_M || end > 2.0 * e.width_m {
            return None;
        }
        let [a, b] = *adj[mouth.0 as usize].as_slice() else {
            return None;
        };
        let tunnel = if a == edge { b } else { a };
        let t = &cx.g.edges[tunnel];
        let outgoing = e.oneway.allows(from);
        if !t.tunnel
            || t.bridge
            || t.class != e.class
            || t.oneway == Oneway::No
            || outgoing != t.oneway.allows(t.to == mouth)
        {
            return None;
        }
        let height = t.height_at(if t.from == mouth { 0.0 } else { cx.len(tunnel) })?;
        Some(Self {
            edge,
            mouth,
            from,
            end,
            outgoing,
            height,
        })
    }

    fn station(&self, cx: &Ctx<'_>, d: f64) -> f64 {
        if self.from { d } else { cx.len(self.edge) - d }
    }
}

/// Keep each strip's own ledge only where the two roads have no other
/// meeting, their tunnel shared a deck in the height solve, and the step
/// crosses the place threshold within the short run outside the portal.
pub(super) fn separate(
    cx: &Ctx<'_>,
    adj: &[Vec<usize>],
    p: &Place,
    portals: &SharedPortals,
    touches: &[Vec<(Partner, f64, f64)>],
) -> Option<(u32, u32)> {
    let [ma, mb] = p.members.as_slice() else {
        return None;
    };
    if !p.surfaces.is_empty() || p.cut || p.stretch_cut || p.arms != 4 {
        return None;
    }
    let a = Approach::new(cx, adj, ma)?;
    let b = Approach::new(cx, adj, mb)?;
    let (ea, eb) = (&cx.g.edges[a.edge], &cx.g.edges[b.edge]);
    if !portals.contains(a.mouth, b.mouth)
        || a.outgoing == b.outgoing
        || ea.class != eb.class
        || [ea.from, ea.to].iter().any(|&v| v == eb.from || v == eb.to)
        || (a.height - b.height).abs() > LEVEL_MIN_M
    {
        return None;
    }
    for (m, other) in [(ma, b.edge), (mb, a.edge)] {
        if touches[m.edge as usize]
            .iter()
            .any(|&(p, s, _)| p == Partner::Edge(other) && (s < m.s0 || s > m.s1))
        {
            return None;
        }
    }
    let d = a.end.min(b.end);
    let dh = |s| (cx.height(a.edge, a.station(cx, s)) - cx.height(b.edge, b.station(cx, s))).abs();
    if dh(0.0) > LEVEL_MIN_M || dh(d) <= HEIGHT_M {
        return None;
    }
    let lanes = [a, b].map(|l| (l.edge, l.station(cx, 0.0), l.station(cx, d)));
    alongside(cx.g, &cx.cum, lanes, 0.5 * (ea.width_m + eb.width_m))
        .then_some((ma.edge.min(mb.edge), ma.edge.max(mb.edge)))
}
