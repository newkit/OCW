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

// Crowns in groups in a stand. Rotate and offset successive scales
// so the grid disappears. The mean is neutral as a crown, then a group
// becomes smaller than a pixel. Both sides of the terrain blend sample
// the same sites in session metres.
fn forest_pattern(p: vec2<f32>, pixel: f32, sun: vec2<f32>) -> vec2<f32> {
    // Once even stands are smaller than a pixel, both ramps are zero.
    if pixel >= 110.0 {
        return vec2<f32>(0.0);
    }
    let q = vec2<f32>(0.8 * p.x + 0.6 * p.y, 0.8 * p.y - 0.6 * p.x);
    var clump = 0.5;
    if pixel < 29.0 {
        clump = vnoise(q / 26.0 + vec2<f32>(17.0, 3.0));
    }
    let coarse = vnoise(p / 96.0) * 0.62 + vnoise(q / 225.0) * 0.38;
    let groups = (clump - 0.5) * (1.0 - smoothstep(10.0, 29.0, pixel));
    let stands = (coarse - 0.5) * (1.0 - smoothstep(32.0, 110.0, pixel));
    var crowns = 0.0;
    if pixel < 7.5 {
        let site = q / 6.5 + vec2<f32>(1.16, -0.92) * clump;
        let light = vnoise(site);
        let light_dir = vec2<f32>(0.8 * sun.x + 0.6 * sun.y, 0.8 * sun.y - 0.6 * sun.x);
        let shadow = vnoise(site - 0.67 * light_dir);
        let relief = smoothstep(0.23, 0.77, light) - 0.5 + 0.68 * (light - shadow);
        crowns = relief * (1.0 - smoothstep(1.7, 7.5, pixel));
    }
    return vec2<f32>(2.1 * crowns + 1.42 * groups, 2.6 * stands);
}

// The same lift for sunlit distant crowns on both terrain levels.
// Preserve the seasonal colour and leave snow, ice and bare rock alone.
fn canopy_tone(c: vec3<f32>, cover: f32, snow: f32) -> vec3<f32> {
    let light = max(max(c.x, c.y), c.z);
    let wood = cover * (1.0 - smoothstep(0.14, 0.43, light)) * (1.0 - snow);
    return c * (vec3<f32>(1.0) + vec3<f32>(0.95, 0.88, 0.32) * wood);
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
