// Coordinates describe the source edges before clipping. The viewport and
// scissor clip the result without changing the texture coordinate mapping.
struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) opacity: f32,
}

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var layer_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) bounds: vec4<f32>,
          @location(1) origin_dx: vec4<f32>, @location(2) dy_opacity: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let uv = origin_dx.xy + corner.x * origin_dx.zw + corner.y * dy_opacity.xy;
    return Vertex(vec4<f32>(mix(bounds.xy, bounds.zw, corner), 0.0, 1.0), uv, dy_opacity.z);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    // Client colors are already premultiplied. Scale color and alpha together.
    return textureSample(image, layer_sampler, input.uv) * input.opacity;
}
