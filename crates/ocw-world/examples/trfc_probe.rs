//! What road traffic data (`TRFC`) a grid's graph blocks carry (spec 4.7.5
//! *Road traffic on a lean network*): per version folder (`blocks/**`) the
//! motor roads with and without a record, the roads cut at block lines,
//! signals and signs, stops, bus routes and car parks and in how many
//! blocks they lie. `cargo run --release -p ocw-world --example trfc_probe
//! -- DIR…`. With `OCW_PROBE_NEAR=X,Z,R` it also lists the streets of 120 m
//! and more within R metres with kerb parking mapped, and the residential
//! and main ones (where to stand for pictures).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ocw_world::grid::GridBlock;
use ocw_world::package::StreamedPackage;
use ocw_world::traffic::{BlockTraffic, Country, EdgeRules};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn near() -> Option<[f64; 3]> {
    let v = std::env::var("OCW_PROBE_NEAR").ok()?;
    let p: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
    p.try_into().ok()
}

fn main() {
    for dir in std::env::args().skip(1) {
        let mut list = Vec::new();
        files(&Path::new(&dir).join("blocks"), &mut list);
        list.sort();
        let (mut blocks, mut keyed, mut with_trfc) = (0, 0, 0);
        let (mut edges, mut motor, mut motor_none, mut cut) = (0, 0, 0, 0);
        let (mut elsewhere, mut parked_roads) = (0, 0);
        let mut in_block: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        let mut records = BTreeSet::new();
        let mut roads: Vec<u64> = Vec::new();
        let (mut own_stops, mut own_parks) = (0, 0);
        let mut bus_blocks: Vec<GridBlock> = Vec::new();
        let mut worst_ms = 0f64;
        for p in &list {
            let bytes = std::fs::read(p).unwrap();
            let t0 = std::time::Instant::now();
            let f = match ocw_world::grid::files::read_block(&bytes) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("{}: {e}", p.display());
                    continue;
                }
            };
            blocks += 1;
            let sp = StreamedPackage::from_parts(f.header, f.sections).unwrap();
            let g = sp.base().graph.as_deref().cloned().unwrap_or_default();
            let frame = match sp.base().projection {
                Some(ocw_world::geo::Projection::Utm(f)) => f,
                _ => panic!("a UTM block"),
            };
            edges += g.edges.len();
            let Some(k) = f.cut.keyed.as_ref() else {
                continue;
            };
            keyed += 1;
            cut += k.pieces.iter().filter(|p| p.2 > 1).count();
            let Some(t) = sp.traffic() else {
                continue;
            };
            with_trfc += 1;
            let ms0 = t0.elapsed().as_secs_f64() * 1e3;
            let own = BlockTraffic::of(f.block.rect_in(&frame), &g, &k.pieces, t);
            worst_ms = worst_ms.max(t0.elapsed().as_secs_f64() * 1e3 - ms0);
            records.extend(t.edges.keys().map(|e| e.0));
            for e in &g.edges {
                let r = own.data.get(e.id);
                if EdgeRules::implied(e.class, Country::Other, false).has_traffic() {
                    motor += 1;
                    if r.is_none() {
                        motor_none += 1;
                        roads.push(e.id.0);
                    }
                }
                parked_roads +=
                    usize::from(r.is_some_and(|r| r.parking.iter().any(|p| p.has_cars())));
            }
            if let Some(near) = near() {
                for e in g.edges.iter().filter(|e| e.length_m() > 120.0) {
                    let m = e.points[e.points.len() / 2];
                    let d = (m[0] - near[0]).hypot(m[1] - near[1]);
                    let cars = own
                        .data
                        .get(e.id)
                        .is_some_and(|r| r.parking.iter().any(|p| p.has_cars()));
                    let class = format!("{:?}", e.class);
                    if d < near[2]
                        && (cars
                            || ["Residential", "Secondary", "Primary", "Tertiary"]
                                .contains(&class.as_str()))
                    {
                        println!(
                            "  near {d:.0} m: {class} {:?} {:.0} m, parking mapped {cars}, middle {:.1},{:.1}",
                            e.name.as_deref().unwrap_or("-"),
                            e.length_m(),
                            m[0],
                            m[1]
                        );
                    }
                }
            }
            for (name, n) in [
                ("signals and signs", t.controls.len()),
                ("stops", t.stops.len()),
                ("bus routes", t.bus_routes.len()),
                ("car parks", t.parking.len()),
            ] {
                let e = in_block.entry(name).or_default();
                e.0 += n;
                e.1 += usize::from(n > 0);
            }
            if !t.stops.is_empty() || !t.parking.is_empty() {
                bus_blocks.push(f.block);
            }
            let td = ocw_world::traffic::TrafficData {
                blocks: ocw_world::traffic::TrafficBlocks::one(f.block, own),
                ..Default::default()
            };
            own_parks += td.car_parks().len();
            own_stops += g
                .edges
                .iter()
                .map(|e| td.stops_of(e).count())
                .sum::<usize>();
        }
        elsewhere += roads.iter().filter(|r| records.contains(r)).count();
        println!("{dir}");
        println!(
            "  {blocks} blocks, {keyed} keyed, {with_trfc} with TRFC; {edges} roads ({cut} pieces of roads cut by the grid's cut), {motor} for motor traffic"
        );
        println!(
            "  {motor_none} motor roads without a record in their own block ({elsewhere} of them have it in the neighbouring block); {parked_roads} roads with mapped kerb parking; the block's part made in at most {worst_ms:.1} ms"
        );
        for (n, (c, b)) in in_block {
            println!("  {c} {n} in {b} blocks");
        }
        println!(
            "  used on a lean ride: {own_stops} stops, {own_parks} car parks; stops / parks in {}",
            bus_blocks
                .iter()
                .map(GridBlock::name)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}
