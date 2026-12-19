// SPDX-License-Identifier: GPL-3.0-only
// WGSL port of assets/shaders/bms/{blend,color,luminosity,rgb_to_hsl,hsl_to_rgb,downscale,upscale,derivative,corner-mask,noise,image}.
// Match the existing effect names and value-based saturation convention.
struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) shape: vec4<f32>,
    @location(1) @interpolate(flat) params: vec4<f32>,
    @location(2) @interpolate(flat) control: vec4<f32>,
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(0) var overlay: texture_2d<f32>;
@group(1) @binding(1) var overlay_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) shape: vec4<f32>,
          @location(1) params: vec4<f32>, @location(2) control: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0), shape, params, control);
}

fn to_hsl(c: vec3<f32>) -> vec3<f32> {
    let p = select(vec4<f32>(c.bg, -1.0, 2.0/3.0), vec4<f32>(c.gb, 0.0, -1.0/3.0), c.g >= c.b);
    let q = select(vec4<f32>(p.xyw, c.r), vec4<f32>(c.r, p.yzx), c.r >= p.x);
    let d = q.x - min(q.w, q.y);
    return vec3<f32>(abs(q.z + (q.w - q.y) / (6.0 * d + 1e-10)), d / (q.x + 1e-10), q.x);
}

fn to_rgb(c: vec3<f32>) -> vec3<f32> {
    let p = abs(fract(c.xxx + vec3<f32>(1.0, 2.0/3.0, 1.0/3.0)) * 6.0 - 3.0);
    return c.z * mix(vec3<f32>(1.0), saturate(p - 1.0), c.y);
}

fn blend(a: vec3<f32>, b: vec3<f32>, mode: i32) -> vec3<f32> {
    let product = a * b;
    let inverse = (1.0 - a) * (1.0 - b);
    switch mode {
        case 1: { return product; }
        case 2: { return 1.0 - inverse; }
        case 3, 10: {
            let key = select(a, b, mode == 10);
            return select(1.0 - 2.0 * inverse, 2.0 * product, key < vec3<f32>(0.5));
        }
        case 4: { return min(a, b); }
        case 5: { return max(a, b); }
        case 6: { return a + b - 1.0; }
        case 7: { return a + b; }
        case 8: { return a / max(vec3<f32>(1e-6), 1.0 - b); }
        case 9: { return 1.0 - (1.0 - a) / max(vec3<f32>(1e-6), b); }
        case 11: {
            let d = select(sqrt(a), ((16.0 * a - 12.0) * a + 4.0) * a, a < vec3<f32>(0.25));
            return a + (2.0 * b - 1.0) * select(d - a, a * (1.0 - a), b < vec3<f32>(0.5));
        }
        case 12: { return abs(a - b); }
        case 13: { return 0.5 - 2.0 * (a - 0.5) * (b - 0.5); }
        case 14, 15, 16, 17: {
            let replace = vec3<bool>(mode == 14 || mode == 16, mode == 15 || mode == 16, mode == 17);
            return to_rgb(select(to_hsl(a), to_hsl(b), replace));
        }
        default: { return b; }
    }
}

// The original shaders anchor blocks at the lower left. Compact reductions
// store the highest block row at y=0, including a partial block at the top.
fn scaled(pixel: vec2<i32>, p: vec4<f32>, down: bool) -> vec4<f32> {
    let factor = i32(p.x);
    let mode = i32(p.y);
    let height = i32(p.z);
    let top = height - 1;
    let reduced_top = select(top, top / factor, p.w > 0.0);
    if !down {
        let at = vec2<i32>(pixel.x / factor, reduced_top - (top - pixel.y) / factor);
        return textureLoad(image, at, 0);
    }
    let origin = vec2<i32>(pixel.x, reduced_top - pixel.y) * factor;
    let size = vec2<i32>(i32(textureDimensions(image).x), height);
    if any(origin >= size) { return vec4<f32>(0.0); }
    if mode == 2 {
        let at = min(origin + factor / 2, size - 1);
        return textureLoad(image, vec2<i32>(at.x, top - at.y), 0);
    }
    let span = min(vec2<i32>(factor), size - origin);
    var sum = vec4<f32>(0.0);
    var total = 0.0;
    for (var y = 0; y < span.y; y++) {
        for (var x = 0; x < span.x; x++) {
            let weight = select(1.0, f32(1 + factor - abs(factor - x - y)), mode == 1);
            let at = vec2<i32>(origin.x + x, top - origin.y - y);
            sum += textureLoad(image, at, 0) * weight;
            total += weight;
        }
    }
    return sum / total;
}

// The GLES texture's positive y points up. Test the real output boundary,
// since the intermediate strip can end just below the last required row.
fn edge_response(at: vec2<i32>, center: vec3<f32>, operation: i32, height: i32) -> vec3<f32> {
    let last = vec2<i32>(i32(textureDimensions(image).x) - 1, height - 1);
    let dx = vec2<i32>(1, 0);
    let dy = vec2<i32>(0, 1);
    let zero = vec2<i32>(0);
    let up = textureLoad(image, max(at - dy, zero), 0).rgb;
    let right = textureLoad(image, min(at + dx, last), 0).rgb;
    let missing = at.y == 0 || at.x == last.x;
    if operation == 0 {
        return select(up - center + right - center, vec3<f32>(0.0), missing);
    }
    let down = textureLoad(image, min(at + dy, last), 0).rgb;
    let left = textureLoad(image, max(at - dx, zero), 0).rgb;
    if operation == 1 {
        return select((up - down + right - left) * 0.5, vec3<f32>(0.0),
                      missing || at.y == last.y || at.x == 0);
    }
    return -4.0 * center + up + down + right + left;
}

// Repeat the four linear neighbors independently across non-power-of-two
// tile boundaries. Original dimensions set the logical tile period.
fn tiled(uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(overlay));
    let pixel = uv * vec2<f32>(size) - 0.5;
    let a = (vec2<i32>(floor(pixel)) + size) % size;
    let b = (a + 1) % size;
    let weight = fract(pixel);
    let top = mix(textureLoad(overlay, a, 0), textureLoad(overlay, vec2<i32>(b.x, a.y), 0), weight.x);
    let bottom = mix(textureLoad(overlay, vec2<i32>(a.x, b.y), 0), textureLoad(overlay, b, 0), weight.x);
    return mix(top, bottom, weight.y);
}

fn overlay_color(input: Vertex, base: vec4<f32>) -> vec4<f32> {
    let mode = i32(input.control.w);
    let output_size = vec2<f32>(input.shape.x, input.params.z);
    var uv = input.position.xy / output_size;
    var layer: vec4<f32>;
    if mode == 0 {
        layer = tiled(input.position.xy / input.params.w / input.params.xy);
    } else {
        if mode == 2 {
            let fitted = output_size.x * input.params.y / input.params.x;
            uv.y = (uv.y - 0.5) * output_size.y / fitted + 0.5;
            if uv.y < 0.0 || uv.y > 1.0 { return base; }
        }
        layer = textureSampleLevel(overlay, overlay_sampler, uv, 0.0);
    }
    if base.a <= 0.0 || layer.a <= 0.0 { return base; }
    let rgb = base.rgb / base.a;
    let result = blend(rgb, layer.rgb / layer.a, i32(input.control.z));
    return vec4<f32>(saturate(mix(rgb, result, input.control.y * layer.a) * base.a), base.a);
}

fn apply_effect(input: Vertex, c: vec4<f32>) -> vec4<f32> {
    let op = i32(input.control.x);
    if op == 10 { return c; }
    if op == 9 { return overlay_color(input, c); }
    if op == 8 {
        // BMS noise is anchored to the full bottom-origin framebuffer.
        let xy = vec2<f32>(input.position.x, input.params.y - input.position.y);
        let r = fract(tan(distance(xy * 1.618033988749895, xy) * 24.0) * xy.x);
        let weight = input.control.y * (1.0 - select(0.0, r, r == r));
        return vec4<f32>(mix(c.rgb, vec3<f32>(input.params.x * c.a), weight), c.a);
    }
    if op == 7 {
        return c * mask_coverage(input.position.xy, input.params);
    }
    if op == 6 {
        let response = edge_response(vec2<i32>(input.position.xy), c.rgb,
                                     i32(input.params.x), i32(input.params.y));
        return vec4<f32>(saturate(mix(c.rgb, response, input.control.y)), c.a);
    }
    if op == 4 || op == 5 {
        let value = scaled(vec2<i32>(input.position.xy), input.params, op == 4);
        return mix(c, value, input.control.y);
    }
    if c.a <= 0.0 { return c; }
    let rgb = c.rgb / c.a;
    let p = input.params;
    var result: vec3<f32>;
    switch i32(input.control.x) {
        case 1: {
            let hsl = to_hsl(rgb);
            let value = saturate((saturate(hsl.z * p.y) - p.w) * p.z + p.w + p.x);
            result = to_rgb(vec3<f32>(hsl.x, saturate(hsl.y * input.control.z), value));
        }
        case 2: { result = to_hsl(rgb); }
        case 3: { result = to_rgb(rgb); }
        default: { result = blend(rgb, p.rgb, i32(input.control.z)); }
    }
    return vec4<f32>(saturate(mix(rgb, result, input.control.y)) * c.a, c.a);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    let c = textureLoad(image, vec2<i32>(input.position.xy), 0);
    let value = apply_effect(input, c);
    let half_size = 0.5 * input.shape.xy;
    let radius = select(input.shape.w, input.shape.z, input.position.y < half_size.y);
    let q = abs(input.position.xy - half_size) - half_size + radius;
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    return value * saturate(0.5 - d);
}
