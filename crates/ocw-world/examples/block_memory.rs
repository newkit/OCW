//! What a grid zone's graph blocks take in memory by part (spec 10G
//! *Where a phone's memory goes*): counts and bytes of the road graph and
//! of the stored junction rules and places of each `.ocwblock` given.
//!
//! `cargo run --release -p ocw-world --example block_memory -- FILE …`

use ocw_world::junction::section::StoredRule;

#[derive(Default, Debug)]
struct Sum {
    file: usize,
    jnct: usize,
    graph: usize,
    verts: usize,
    edges: usize,
    pts: usize,
    prof: usize,
    mitre: usize,
    member: usize,
    patch: usize,
    arms: usize,
    outline: usize,
    holes: usize,
    ids: usize,
    places: usize,
    pmembers: usize,
    pmouths: usize,
    psides: usize,
    prings: usize,
    pring_pts: usize,
    pinner: usize,
}

fn main() {
    let mut all = Sum::default();
    for f in std::env::args().skip(1) {
        let bytes = std::fs::read(&f).expect("block");
        let b = ocw_world::grid::files::read_block(&bytes).expect("block file");
        let mut s = Sum {
            file: bytes.len(),
            ..Default::default()
        };
        let mut p =
            ocw_world::package::StreamedPackage::from_parts(b.header, b.sections).expect("decoded");
        if let Some(g) = p.base().graph.as_deref() {
            s.verts = g.vertices.len();
            s.edges = g.edges.len();
            s.pts = g.edges.iter().map(|e| e.points.len()).sum();
            s.prof = g.edges.iter().map(|e| e.profile.len()).sum();
            s.graph = s.edges * std::mem::size_of::<ocw_world::graph::Edge>()
                + 16 * s.pts
                + 8 * s.prof
                + 16 * s.verts;
        }
        if let Some(ix) = p.take_road_parts().and_then(|j| j.index.clone()) {
            let mut w = Vec::new();
            ocw_world::junction::section::write_junctions(&ix, &mut w);
            s.jnct = w.len();
            for r in ix.rules.iter() {
                let r = &r.1;
                match r {
                    StoredRule::Mitre => s.mitre += 1,
                    StoredRule::Member(_) => s.member += 1,
                    StoredRule::Patch(p) => {
                        s.patch += 1;
                        s.arms += p.arms.len();
                        s.outline += p.outline.len();
                        s.holes += p
                            .holes
                            .iter()
                            .chain(&p.painted)
                            .map(Vec::len)
                            .sum::<usize>();
                        s.ids += p.members.len() + p.inner.len() + p.run_on.len();
                    }
                }
            }
            for p in ix.places.iter() {
                s.places += 1;
                s.pmembers += p.members.len();
                s.pmouths += p.mouths.len();
                s.psides += p.sides.len();
                for r in p.outer.iter().chain(&p.holes).chain(&p.painted) {
                    s.prings += 1;
                    s.pring_pts += r.pts.len();
                }
                s.pinner += p.inner.len();
            }
        }
        println!("{f}\n  {s:?}");
        macro_rules! add { ($($x:ident),*) => { $(all.$x += s.$x;)* } }
        add!(
            file, jnct, graph, verts, edges, pts, prof, mitre, member, patch, arms, outline, holes,
            ids, places, pmembers, pmouths, psides, prings, pring_pts, pinner
        );
    }
    println!("all\n  {all:#?}");
}
