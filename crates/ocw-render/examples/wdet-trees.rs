//! Plants standing in streams and detailed water.
use ocw_world::package::WorldPackage;
use ocw_world::road_clear::tile_all;

fn main() {
    let p = std::env::args().nth(1).unwrap();
    let pkg = WorldPackage::from_bytes(&std::fs::read(&p).unwrap()).unwrap();
    let proj = pkg.projection();
    let (mut all, mut det, mut plain) = (0, 0, 0);
    let mut by = std::collections::BTreeMap::<String, [usize; 2]>::new();
    for &key in pkg.tiles.keys() {
        let lines = pkg
            .look
            .water_lines
            .as_ref()
            .and_then(|w| w.tiles.get(&key));
        let d = pkg.look.water_detail.get(&key);
        if lines.is_none() && d.is_none() {
            continue;
        }
        let o = key.origin(f64::from(pkg.tile_size_m));
        for (pl, _) in tile_all(&pkg, key) {
            all += 1;
            let [x, _, z] = pl.foot;
            let e = by.entry(format!("{:?}", pl.source)).or_default();
            if d.is_some_and(|d| {
                d.sample(pkg.samples as usize, (x - o[0]) as f32, (z - o[1]) as f32)
                    .is_some_and(|s| s.level.is_some())
            }) {
                det += 1;
                e[0] += 1;
                let ll = proj.unproject([x, z]);
                println!(
                    "detail {:?} {x:.0},{z:.0} {:.5},{:.5} trunk {:.2} m",
                    pl.source, ll.0, ll.1, pl.shape.trunk_m
                );
            } else if lines.is_some_and(|l| {
                l.iter()
                    .any(|l| l.nearest(x as f32, z as f32).is_some_and(|(d, _, h)| d < h))
            }) {
                plain += 1;
                e[1] += 1;
            }
        }
    }
    println!(
        "{all} plants on wet tiles: {det} in detailed water, {plain} in plain streams\n{by:?}"
    );
}
