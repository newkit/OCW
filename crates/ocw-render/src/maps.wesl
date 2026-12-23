// The material library's textures (`materials.rs`), shared by the ground,
// the roads, the houses and the gear.

// A normal map's x and y (-1 ... 1) from its sample `s`. BC5 and EAC store
// them in red and green and read as alpha 1; ASTC has no two-channel format
// and stores x in red, green and blue, y in alpha (never 1: that would be a
// normal lying flat in the surface). On the desktop this is `s.xy`.
fn normal_xy(s: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(s.x, select(s.w, s.y, s.w > 0.998)) * 2.0 - 1.0;
}
