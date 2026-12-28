// The material library's textures (`materials.rs`) and the relief they give,
// shared by the ground, the roads, the houses, the bark and the gear.
//
// One rule (spec 4.6 *Which way a relief goes*): a normal map's red leans to
// the picture's right, its green up the picture (OpenGL; `ocw_assets` turns
// away any other). A texture's v runs down the picture, so nobody but `lean`
// deals with the green's sign: everything else works along the coordinates
// the picture is read with. The Rust twin with the tests: `relief.rs`.

// A normal map's x and y (-1 ... 1) from its sample `s`. BC5 and EAC store
// them in red and green and read as alpha 1; ASTC has no two-channel format
// and stores x in red, green and blue, y in alpha (never 1: that would be a
// normal lying flat in the surface). On the desktop this is `s.xy`.
fn normal_xy(s: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(s.x, select(s.w, s.y, s.w > 0.998)) * 2.0 - 1.0;
}

// How a normal map's sample leans along the coordinates it was read with: x
// towards a growing u, y towards a growing v.
fn lean(s: vec4<f32>) -> vec2<f32> {
    return normal_xy(s) * vec2<f32>(1.0, -1.0);
}

// The directions on a surface with the normal `n` in which u and v grow; the
// longer of the two has the length 1 (nothing where the coordinates stand
// still). `dp1`, `dp2`: the place's derivatives (dpdx, dpdy), `duv1`, `duv2`
// those of the coordinates. dpdy goes down the screen, a mirrored view turns
// it round: the sign of the determinant makes up for either.
fn along(n: vec3<f32>, dp1: vec3<f32>, dp2: vec3<f32>, duv1: vec2<f32>, duv2: vec2<f32>) -> mat2x3<f32> {
    let a = cross(dp2, n);
    let b = cross(n, dp1);
    let t = a * duv1.x + b * duv2.x;
    let s = a * duv1.y + b * duv2.y;
    let k = sign(dot(dp1, a)) * inverseSqrt(max(max(dot(t, t), dot(s, s)), 1e-20));
    return mat2x3<f32>(t * k, s * k);
}
