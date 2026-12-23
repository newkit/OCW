//! Colour arithmetic of the looks: sRGB and linear light, mixing.

/// One sRGB channel (0 – 1) in linear light.
pub fn to_linear(c: f32) -> f32 {
    if c <= 0.0 {
        c
    } else if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// One linear channel (0 – 1) in sRGB.
pub fn to_srgb(c: f32) -> f32 {
    if c <= 0.0 {
        c
    } else if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB (0–1) to linear.
pub fn linear(c: [f32; 3]) -> [f32; 3] {
    c.map(to_linear)
}

/// Linear to sRGB (0–1).
pub fn srgb(c: [f32; 3]) -> [f32; 3] {
    c.map(to_srgb)
}

/// An sRGB colour given by its channels, in linear light.
pub fn lin3(r: f32, g: f32, b: f32) -> [f32; 3] {
    linear([r, g, b])
}

/// From `a` to `b` by `t` (0 – 1).
pub fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// `c` times `k`.
pub fn shade3(c: [f32; 3], k: f32) -> [f32; 3] {
    c.map(|v| v * k)
}

/// Luminance of a linear colour (Rec. 709).
pub fn lum(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The smooth step from `a` to `b`.
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
