//! A route ride's graph blocks (spec 10G *Where a phone's memory goes*):
//! those the route runs through and those around its start, found by
//! following the route from the block it starts in – not the whole zone
//! (Tenerife: 64 blocks, 136 MB of files, for a climb through a few). The
//! others come as the rider nears them, as on a free ride.

use std::collections::BTreeSet;

use ocw_world::graph::EdgeId;
use ocw_world::grid::assemble::LeanBase;
use ocw_world::grid::files::ZoneEntry;
use ocw_world::grid::part::GraphPart;
use ocw_world::{GraphRoute, RouteStep};

use super::*;

/// What [`open_route`] opened.
pub struct RouteOpened {
    pub grid: GridOpened,
    /// The route's blocks ([`LeanZone`], its part and the route's name in
    /// the zone; no name: no route was asked for and the zone has none, the
    /// blocks are those around its start); `None`: the whole zone (the
    /// route is not in the zone's list, or its blocks are of an older
    /// format).
    pub lean: Option<(LeanZone, GraphPart, Option<String>)>,
}

/// The name of the zone's route `asked` names (by name or slug, any case);
/// without one the first by name, as a whole zone lists them.
pub fn listed_route(zone: &ZoneEntry, asked: Option<&str>) -> Option<usize> {
    let slug = ocw_world::grid::routes::slug;
    let mut by_name: Vec<usize> = (0..zone.routes.len()).collect();
    by_name.sort_by(|a, b| zone.routes[*a].name.cmp(&zone.routes[*b].name));
    by_name.into_iter().find(|&i| {
        let r = &zone.routes[i];
        asked.is_none_or(|a| r.name.eq_ignore_ascii_case(a) || slug(&r.name) == slug(a))
    })
}

/// Opens grid version `spec` for a ride on the zone's route `route`
/// (`None`: its first, and in a zone without a route a free ride from the
/// earth's start or the zone's origin): the blocks along the route and
/// within `reach_m` of its start.
#[allow(clippy::too_many_arguments)]
pub async fn open_route<F: RangeFetch, S: crate::stream::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<ocw_world::manifest::Sha256Hash>,
    route: Option<&str>,
    reach_m: f64,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<RouteOpened, String> {
    let src = source_of(spec).ok_or_else(|| format!("{spec}: not a grid version"))?;
    let version = open_index_expecting(fetch, spec, params, keep, expect).await?;
    let zone = pick_zone(&version.index, src.zone.as_deref())?.clone();
    let lean = LeanZone {
        zone: zone.clone(),
        base_url: version.base_url.clone(),
        signed: version.root_sha256.is_some(),
    };
    let listed = listed_route(&zone, route);
    if route.is_none() && listed.is_none() {
        let at = match version.earth {
            Some(_) => LeanAt::Middle,
            None => LeanAt::Local([0.0, 0.0]),
        };
        let (grid, lean, part) =
            open_zone_around(fetch, version, zone, keep, &[at], reach_m, on_block).await?;
        return Ok(RouteOpened {
            grid,
            lean: Some((lean, part, None)),
        });
    }
    if let Some(r) = listed
        && let Some((roads, name)) =
            route_blocks(fetch, &lean, &zone, r, keep, reach_m, on_block).await?
    {
        let (grid, lean, part) = lean_opened(version, lean, roads)?;
        return Ok(RouteOpened {
            grid,
            lean: Some((lean, part, Some(name))),
        });
    }
    let (grid, _) = open_whole(fetch, version, zone, keep, on_block, false).await?;
    Ok(RouteOpened { grid, lean: None })
}

/// The blocks of route `r` of the zone's list, joined (`None`: not a zone
/// this can follow a route in).
async fn route_blocks<'z, F: RangeFetch, S: crate::stream::ChunkStore>(
    fetch: &F,
    lean: &LeanZone,
    zone: &'z ZoneEntry,
    r: usize,
    keep: Option<&S>,
    reach_m: f64,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<Option<(LeanBase<'z>, String)>, String> {
    let listed = &zone.routes[r];
    let start = zone.frame()?.project(listed.start.0, listed.start.1);
    let Some(first) = zone
        .blocks
        .iter()
        .position(|b| b.name == listed.start_block)
    else {
        return Ok(None);
    };
    let mut order = vec![first];
    for i in blocks_near(zone, start, reach_m)? {
        if !order.contains(&i) {
            order.push(i);
        }
    }
    let mut roads = LeanBase::new(zone);
    let mut have = BTreeSet::new();
    let mut done = BlockProgress::of(zone, order.clone());
    on_block(&done);
    let mut route: Option<GraphRoute> = None;
    let mut next = 0;
    loop {
        while next < order.len() {
            let i = order[next];
            next += 1;
            let entry = &zone.blocks[i];
            let (b, cached) = fetch_block(fetch, &lean.base_url, entry, keep, lean.signed).await?;
            done.count(b.len() as u64, cached);
            on_block(&done);
            roads.push(lean.read_one(&b)?)?;
            have.insert(i);
            if !roads.part().is_keyed() {
                return Ok(None);
            }
            if route.is_none() {
                route = roads
                    .routes()
                    .iter()
                    .find(|x| x.name == listed.name)
                    .cloned();
                if route.is_none() {
                    return Ok(None);
                }
            }
        }
        let Some(at) = route
            .as_ref()
            .and_then(|r| first_missing(roads.part(), r, start))
        else {
            return Ok(Some((roads, listed.name.clone())));
        };
        // The road goes on in the block it ends in; else the nearest one
        // not here yet.
        let Some(i) = blocks_near(zone, at, f64::INFINITY)?
            .into_iter()
            .find(|i| !have.contains(i))
        else {
            // Every block is here: the ride says why the route does not fit.
            return Ok(Some((roads, listed.name.clone())));
        };
        order.push(i);
        done.wanted.push(i);
        done.wanted_bytes += zone.blocks[i].size;
    }
}

/// Where route `r` leaves the roads of `part` (`None`: all of it is
/// there): the end of its last road before the first missing one, else
/// `start`.
fn first_missing(part: &GraphPart, r: &GraphRoute, start: [f64; 2]) -> Option<[f64; 2]> {
    let mut at = start;
    let missing = |id: EdgeId| part.edge_ends(id).is_none();
    for s in &r.steps {
        match s {
            RouteStep::Edge { id, from_m, to_m } => match part.edge_ends(*id) {
                Some([a, b]) => at = if to_m >= from_m { b } else { a },
                None => return Some(at),
            },
            RouteStep::Turnaround => {}
            RouteStep::Track(t) => {
                if t.from_edge.is_some_and(|(id, _)| missing(id)) {
                    return Some(at);
                }
                if let Some(p) = t.points.last() {
                    at = [p.x, p.z];
                }
                if t.to_edge.is_some_and(|(id, _)| missing(id)) {
                    return Some(at);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
