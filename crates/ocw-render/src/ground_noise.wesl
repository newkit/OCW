// Session-space ground noise. The terrain and the shallow margin of
// an uncarved stream must sample the same stones on either side of a join.
fn hash2(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(0.1031, 0.1030));
    q = q + dot(q, q.yx + 33.33);
    return fract((q.x + q.y) * q.x);
}

// Value noise, 0 … 1.
fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i);
    let b = hash2(i + vec2<f32>(1.0, 0.0));
    let c = hash2(i + vec2<f32>(0.0, 1.0));
    let d = hash2(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// The same snow patches in session coordinates on the ground
// and over the shallow parts of a stream.
fn snow_patch(p: vec2<f32>, amount: f32) -> f32 {
    let patchy = vnoise(p / 6.0) * 0.6 + vnoise(p / 1.7) * 0.4;
    let lo = 1.0 - amount * 1.15;
    return smoothstep(lo, lo + 0.25, patchy + 0.1);
}

struct Bank {
    colour: vec3<f32>,
    variation: f32,
    gravel: f32,
}

fn bank(pw: vec2<f32>, footprint: f32) -> Bank {
    let variation = vnoise(pw * 1.25);
    let rotated = vec2<f32>(pw.x * 0.8 - pw.y * 0.6, pw.x * 0.6 + pw.y * 0.8);
    let grain = 1.0 - smoothstep(0.015, 0.065, footprint);
    var gravel = 0.5;
    if grain > 0.0 {
        let marks = vnoise(rotated * 9.0);
        let fine = 1.0 - smoothstep(0.008, 0.030, footprint);
        let fleck = mix(marks, vnoise(pw * 28.0), 0.52 * fine);
        gravel = mix(gravel, smoothstep(0.14, 0.88, fleck), grain);
    }
    let stones = mix(vec3<f32>(0.026, 0.020, 0.017), vec3<f32>(0.143, 0.126, 0.098), gravel);
    let earth = mix(vec3<f32>(0.040, 0.042, 0.015), stones, smoothstep(0.15, 0.75, variation));
    return Bank(earth, variation, gravel);
}
