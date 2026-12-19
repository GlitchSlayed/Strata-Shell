// A desktop panel starts at the output origin. Compute coverage in device
// coordinates so partial repairs never restart the gradient at a scissor.
struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) shape: vec4<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) bottom: f32,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) placement: vec4<f32>,
          @location(1) shape: vec4<f32>, @location(2) color: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let pos = mix(vec2<f32>(-1.0), placement.xy, corner);
    return Vertex(vec4<f32>(pos, 0.0, 1.0), shape, color, placement.z);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    let y = input.position.y / input.shape.y;
    let radius = select(input.shape.w, input.shape.z, y < 0.5);
    let half_size = 0.5 * input.shape.xy;
    let q = abs(input.position.xy - half_size) - half_size + radius;
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    let alpha = input.color.a * mix(1.0 - y, y, input.bottom) * coverage;
    return vec4<f32>(input.color.rgb * alpha, alpha);
}
