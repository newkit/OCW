//! The final plants stage (spec 4.6.1, *Plants are placed and checked once
//! at the end*, decision 2026-12-11, stage S1): the stored plants – the
//! tree cells and the planted trees of the section `OBST`, the server's
//! and the prediction's trunks beside the roads – are placed from the
//! finished package, after every section that defines road surface (the
//! junction sections `JNCT` above all), so they match the trees the apps
//! draw. `package` runs it as its last stage before the invariants; the
//! post-steps follow in stage S2.

use ocw_world::WorldPackage;

use crate::obstacles::ObstacleStats;

/// Places the stored plants of `pkg` from its finished sections
/// (replacing what `OBST` has of them; the OSM objects are kept). `None`:
/// the package has no section `OBST` (built without areas).
pub fn finish(pkg: &mut WorldPackage) -> Option<ObstacleStats> {
    crate::obstacles::refresh_trees(pkg)
}
