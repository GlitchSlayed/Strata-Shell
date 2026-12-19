// SPDX-License-Identifier: GPL-3.0-only
// Dual Kawase taps from assets/shaders/bms/kawase.frag. Coordinates stay in
// full-level pixels even when only a strip of the level is allocated.
struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) mapping: vec4<f32>,
    @location(1) @interpolate(flat) shape: vec4<f32>,
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(1) @binding(0) var parent: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) bounds: vec4<f32>,
          @location(1) mapping: vec4<f32>, @location(2) shape: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4<f32>(mix(bounds.xy, bounds.zw, corner), 0.0, 1.0), mapping, shape);
}

fn tap(pos: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(image, linear_sampler, pos / vec2<f32>(textureDimensions(image)), 0.0);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    let p = input.position.xy * input.mapping.xy;
    let d = input.mapping.z;
    var color = tap(p);
    if d > 0.0 {
        let delta = vec2<f32>(d, -d);
        let diagonal = tap(p + d) + tap(p - d) + tap(p + delta) + tap(p - delta);
        color = select(diagonal * 0.25, (diagonal + 4.0 * color) * 0.125, d == 1.0);
    }
    if input.mapping.w < 1.0 {
        color = mix(textureLoad(parent, vec2<i32>(input.position.xy), 0), color, input.mapping.w);
    }
    let half_size = 0.5 * input.shape.xy;
    let radius = select(input.shape.w, input.shape.z, input.position.y < half_size.y);
    let q = abs(input.position.xy - half_size) - half_size + radius;
    let dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    return color * saturate(0.5 - dist);
}
