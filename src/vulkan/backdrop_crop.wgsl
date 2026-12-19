// The panel and popup read the same output-aligned, unmasked backdrop.
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) rect: vec4f,
    @location(1) @interpolate(flat) radii: vec2f,
}
@group(0) @binding(0) var image: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) bounds: vec4f,
          @location(1) rect: vec4f, @location(2) radii: vec4f) -> Vertex {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4f(mix(bounds.xy, bounds.zw, corner), 0.0, 1.0), rect, radii.xy);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4f {
    let half_size = input.rect.zw * 0.5;
    let local = input.position.xy - input.rect.xy - half_size;
    let radius = clamp(select(input.radii.y, input.radii.x, local.y < 0.0), 0.0, min(half_size.x, half_size.y));
    let q = abs(local) - half_size + radius;
    let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    return textureLoad(image, vec2i(input.position.xy), 0) * saturate(0.5 - d);
}
