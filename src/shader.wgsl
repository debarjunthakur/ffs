struct Quad {
    @location(0) rect: vec4<f32>,  // left, top, right, bottom in clip space
    @location(1) uv: vec4<f32>,    // the same corners in the atlas, 0 to 1
    @location(2) color: vec4<f32>,
    @location(3) kind: u32,        // 0 solid, 1 tinted glyph, 2 colored glyph
};

struct Pixel {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
};

@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) i: u32, quad: Quad) -> Pixel {
    let corner = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    var out: Pixel;
    out.position = vec4<f32>(mix(quad.rect.xy, quad.rect.zw, corner), 0.0, 1.0);
    out.uv = mix(quad.uv.xy, quad.uv.zw, corner);
    out.color = quad.color;
    out.kind = quad.kind;
    return out;
}

@fragment
fn fragment(in: Pixel) -> @location(0) vec4<f32> {
    let texel = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0);
    switch in.kind {
        case 0u: { return in.color; }
        case 1u: { return vec4<f32>(in.color.rgb, in.color.a * texel.a); }
        default: { return vec4<f32>(texel.rgb, texel.a * in.color.a); }
    }
}
