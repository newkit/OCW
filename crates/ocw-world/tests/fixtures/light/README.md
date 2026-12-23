# Test places of the light geometry

`NAME.map` is the light's column map (`ocw_world::light::LightMap::pack`)
round a test place, cut from the streamed worlds of 2026-12-20/21; 1 m cells
within 40 m of the place, 8 m cells within 200 m. `reference.csv` is the
light the path tracer finds there (`ocw_world::light::places`), `places.toml`
says where and when. Made with `world-builder light-places` (specification
4.6.6), read by `tests/light_reference.rs`.

The maps are cut from data under these licences:

- Roads, buildings, land use, trees: © OpenStreetMap contributors, ODbL 1.0
  (these files are offered under the ODbL).
- Heights: DGM1 © LGL, www.lgl-bw.de (dl-de/by-2.0); swissALTI3D ©
  swisstopo; MDT05 © Instituto Geográfico Nacional (CC BY 4.0); SRTM (NASA /
  USGS); all resampled.
- Ground and roof colours near the roads: means of the regions' open
  orthophotos, with the sources and licences the world packages' manifests
  list (specification 13).
