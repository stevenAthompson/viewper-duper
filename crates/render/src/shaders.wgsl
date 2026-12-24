struct VOut { @builtin(position) pos: vec4f, @location(0) uv: vec2f }
@vertex fn full(@builtin(vertex_index) i: u32) -> VOut {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return VOut(vec4f(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0), p);
}

// --- video ---------------------------------------------------------------
struct Video {
    luma: vec2f,      // multiply, then add
    chroma: vec2f,
    k: vec2f,         // Kr and Kb of the colour matrix
    size: vec2f,      // picture size in pixels; the texture may be larger
    transfer: u32,    // 0 SDR, 1 PQ, 2 HLG
    wide: u32,        // 1 when the colours are BT.2020
    pad: vec2u,
}
@group(0) @binding(0) var<uniform> v: Video;
@group(0) @binding(1) var y_tex: texture_2d<f32>;
@group(0) @binding(2) var c_tex: texture_2d<f32>;
@group(0) @binding(3) var smp: sampler;

fn to_srgb(c: vec3f) -> vec3f { return select(1.055 * pow(max(c, vec3f(0.0)), vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308)); }
fn to_linear(c: vec3f) -> vec3f { return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045)); }
fn gamut(c: vec3f) -> vec3f {
    return vec3f(dot(c, vec3f(1.6605, -0.5876, -0.0728)), dot(c, vec3f(-0.1246, 1.1329, -0.0083)), dot(c, vec3f(-0.0182, -0.1006, 1.1187)));
}
fn pq(e: vec3f) -> vec3f {
    let p = pow(max(e, vec3f(0.0)), vec3f(1.0 / 78.84375));
    return 10000.0 * pow(max(p - 0.8359375, vec3f(0.0)) / (18.8515625 - 18.6875 * p), vec3f(1.0 / 0.1593017578125));
}
fn hlg(e: vec3f) -> vec3f {
    let s = select((exp((e - 0.5599107) / 0.17883277) + 0.28466892) / 12.0, e * e / 3.0, e <= vec3f(0.5));
    return 1000.0 * pow(s, vec3f(1.2));
}
// Same steps as decode::tone_map_rgb.
fn tone_map(nits: vec3f) -> vec3f {
    let lin = gamut(nits / 203.0);
    let peak = max(max(lin.x, lin.y), max(lin.z, 1e-6));
    let t = min((peak - 0.75) / (1000.0 / 203.0 - 0.75), 1.0);
    let bent = select(0.75 + 0.25 * (1.0 - pow(1.0 - t, 4.0)), peak, peak <= 0.75);
    return to_srgb(clamp(lin * bent / peak, vec3f(0.0), vec3f(1.0)));
}
@fragment fn yuv(in: VOut) -> @location(0) vec4f {
    let y = textureLoad(y_tex, vec2i(in.pos.xy), 0).r * v.luma.x + v.luma.y;
    // Chroma sits on the left luma sample, halfway between two rows.
    let half_size = ceil(v.size * 0.5);
    let at = clamp(vec2f(in.pos.x * 0.5 + 0.25, in.pos.y * 0.5), vec2f(0.5), half_size - 0.5);
    let c = textureSampleLevel(c_tex, smp, at / vec2f(textureDimensions(c_tex)), 0.0).rg * v.chroma.x + v.chroma.y;
    let kg = 1.0 - v.k.x - v.k.y;
    let r = y + 2.0 * (1.0 - v.k.x) * c.y;
    let b = y + 2.0 * (1.0 - v.k.y) * c.x;
    var rgb = vec3f(r, (y - v.k.x * r - v.k.y * b) / kg, b);
    if v.transfer == 1u { rgb = tone_map(pq(rgb)); }
    else if v.transfer == 2u { rgb = tone_map(hlg(clamp(rgb, vec3f(0.0), vec3f(1.0)))); }
    else if v.wide == 1u { rgb = to_srgb(clamp(gamut(to_linear(clamp(rgb, vec3f(0.0), vec3f(1.0)))), vec3f(0.0), vec3f(1.0))); }
    return vec4f(clamp(rgb, vec3f(0.0), vec3f(1.0)), 1.0);
}

// --- mipmaps -------------------------------------------------------------
@group(0) @binding(0) var src: texture_2d<f32>;
// Averages in linear light, so fine detail keeps its brightness when it is scaled down.
@fragment fn half(in: VOut) -> @location(0) vec4f {
    let m = vec2i(textureDimensions(src)) - 1;
    let p = vec2i(in.pos.xy) * 2;
    var sum = vec4f(0.0);
    for (var i = 0; i < 4; i++) {
        let c = textureLoad(src, min(p + vec2i(i & 1, i >> 1), m), 0);
        sum += vec4f(to_linear(c.rgb), c.a);
    }
    return vec4f(to_srgb(sum.rgb * 0.25), sum.a * 0.25);
}

// --- clipping overlay ----------------------------------------------------
// Marks pixels that lost detail: blue for black, red for white.
@fragment fn clip(in: VOut) -> @location(0) vec4f {
    let c = textureLoad(src, vec2i(in.pos.xy), 0);
    if c.a > 0.99 && all(c.rgb <= vec3f(1.5 / 255.0)) { return vec4f(0.1, 0.3, 1.0, 1.0); }
    if any(c.rgb >= vec3f(254.5 / 255.0)) { return vec4f(1.0, 0.1, 0.1, 1.0); }
    return vec4f(0.0);
}
