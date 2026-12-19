struct Quad {
    @location(0) rect: vec4<f32>,  // left, top, right, bottom in clip space
    @location(1) uv: vec4<f32>,    // the same corners in the atlas, 0 to 1
    @location(2) color: vec4<f32>,
    @location(3) kind: u32,        // 0 solid, 1 tinted glyph, 2 colored glyph, 3 dust, 4 outline, 5 picture, 16 pack
    // px. solid: w, h, radius, soft edge. glyph: w, h, blur, split. picture: w, h, level
    @location(4) shape: vec4<f32>,
};

struct Pixel {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
    @location(3) @interpolate(flat) shape: vec4<f32>,
    @location(4) from_center: vec2<f32>,
    @location(5) @interpolate(flat) bounds: vec4<f32>,
};

@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) i: u32, quad: Quad) -> Pixel {
    let corner = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    var out: Pixel;
    out.position = vec4<f32>(mix(quad.rect.xy, quad.rect.zw, corner), 0.0, 1.0);
    out.uv = mix(quad.uv.xy, quad.uv.zw, corner);
    out.bounds = quad.uv;
    out.color = quad.color;
    out.kind = quad.kind;
    out.shape = quad.shape;
    out.from_center = (corner - 0.5) * (quad.shape.xy + 2.0 * quad.shape.w);
    if quad.kind == 1u || quad.kind == 2u {
        let spread = glyph_spread(quad.shape);
        out.uv = mix(quad.uv.xy, quad.uv.zw, (corner * (quad.shape.xy + 2.0 * spread) - spread) / quad.shape.xy);
    } else if (quad.kind & 255u) == 16u {
        let spread = f32((quad.kind >> 8u) & 255u);
        out.uv = mix(quad.uv.xy, quad.uv.zw, (corner * (quad.shape.xy + 2.0 * spread) - spread) / quad.shape.xy);
    } else if quad.kind == 3u {
        out.from_center = (corner - 0.5) * quad.shape.xy;
    }
    return out;
}

fn glyph_spread(shape: vec4<f32>) -> f32 {
    return select(0.0, shape.z * 1.4 + shape.w + 1.0, shape.z + shape.w > 0.0);
}

fn ink(uv: vec2<f32>, bounds: vec4<f32>) -> vec4<f32> {
    let inside = all(uv >= bounds.xy) && all(uv <= bounds.zw);
    return textureSampleLevel(atlas, atlas_sampler, uv, 0.0) * select(0.0, 1.0, inside);
}

fn soft_glyph(in: Pixel) -> vec4<f32> {
    let pixel = (in.bounds.zw - in.bounds.xy) / in.shape.xy;
    let split = vec2<f32>(in.shape.w * pixel.x, 0.0);
    var sum = vec4<f32>(0.0);
    var red = 0.0;
    var blue = 0.0;
    var total = 0.0;
    for (var k = 0; k < 40; k++) {
        let ring = sqrt((f32(k) + 0.5) / 40.0);
        let turn = f32(k) * 2.399963;
        let weight = exp(-ring * ring * 2.5);
        let at = in.uv + vec2<f32>(cos(turn), sin(turn)) * ring * in.shape.z * 1.4 * pixel;
        let texel = ink(at, in.bounds);
        sum += vec4<f32>(texel.rgb * texel.a, texel.a) * weight;
        if in.shape.w > 0.0 {
            red += ink(at - split, in.bounds).a * weight;
            blue += ink(at + split, in.bounds).a * weight;
        }
        total += weight;
    }
    let gain = (1.0 + min(in.shape.z / 6.0, 1.0) * 0.8) / total;
    let a = min(sum.a * gain, 1.0);
    var rgb = in.color.rgb;
    if in.kind == 2u {
        rgb = sum.rgb / max(sum.a, 0.001);
    }
    let r = max(red * gain - a, 0.0) * 0.8;
    let b = max(blue * gain - a, 0.0) * 0.8;
    let all = a + r + b;
    let mixed = (rgb * a + vec3<f32>(0.95, 0.2, 0.35) * r + vec3<f32>(0.15, 0.6, 0.95) * b) / max(all, 0.001);
    return vec4<f32>(mixed, min(all, 1.0) * in.color.a);
}

fn coverage(p: vec2<f32>, shape: vec4<f32>) -> f32 {
    let q = abs(p) - shape.xy / 2.0 + shape.z;
    let outside = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - shape.z;
    if shape.w > 0.0 {
        return 1.0 - smoothstep(-shape.w, shape.w, outside);
    }
    return clamp(0.5 - outside, 0.0, 1.0);
}

@fragment
fn fragment(in: Pixel) -> @location(0) vec4<f32> {
    if (in.kind == 1u || in.kind == 2u) && in.shape.z + in.shape.w > 0.0 {
        return soft_glyph(in);
    }
    let level = select(0.0, in.shape.z, (in.kind & 255u) == 5u);
    let texel = textureSampleLevel(atlas, atlas_sampler, in.uv, level);
    switch in.kind {
        case 0u: { return vec4<f32>(in.color.rgb, in.color.a * coverage(in.from_center, in.shape)); }
        case 1u: { return vec4<f32>(in.color.rgb, in.color.a * texel.a); }
        case 3u: {
            let far = length(in.from_center) / in.shape.z;
            return vec4<f32>(in.color.rgb, in.color.a * min(texel.a * 1.5, 1.0) * exp(-far * far));
        }
        case 4u: {
            let outer = coverage(in.from_center, vec4<f32>(in.shape.xyz, 0.0));
            let inside = vec4<f32>(in.shape.xy - 2.0 * in.shape.w, max(in.shape.z - in.shape.w, 0.0), 0.0);
            return vec4<f32>(in.color.rgb, in.color.a * (outer - coverage(in.from_center, inside)));
        }
        default: { return vec4<f32>(texel.rgb, texel.a * in.color.a); }
    }
}

@fragment
fn base(in: Pixel) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb * in.color.a, in.color.a);
}

struct Letter {
    at: vec2<f32>,        // 0..1 inside the glyph, outside of that around it
    size: vec2<f32>,      // px
    progress: f32,        // 0 gone, 1 settled
    seed: f32,            // 0..1 per letter
    color: vec3<f32>,
    place: vec4<f32>,     // atlas rect
};

fn glyph(letter: Letter, at: vec2<f32>) -> f32 {
    return ink(mix(letter.place.xy, letter.place.zw, at), letter.place).a;
}

fn noise(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.547);
}
