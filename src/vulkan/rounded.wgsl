// Rounded fills and inset outlines use a separate pipeline from opaque rectangles.
// All color inputs are premultiplied. Radii and stroke widths are in device pixels.
struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) shape: vec4<f32>,
    @location(2) @interpolate(flat) fill: vec4<f32>,
    @location(3) @interpolate(flat) border: vec4<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) bounds: vec4<f32>,
          @location(1) shape: vec4<f32>, @location(2) fill: vec4<f32>,
          @location(3) border: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let position = vec4<f32>(mix(bounds.xy, bounds.zw, corner), 0.0, 1.0);
    return Vertex(position, (corner * 2.0 - 1.0) * shape.xy, shape, fill, border);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    let q = abs(input.local) - input.shape.xy + input.shape.z;
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - input.shape.z;
    // Differentiate the local coordinate, not a corner's Manhattan distance.
    // This keeps the raster fallback's one-device-pixel antialiasing band.
    let pixel = max(0.0001, max(length(dpdx(input.local)), length(dpdy(input.local))));
    let outer = clamp(0.5 - d / pixel, 0.0, 1.0);
    let inner = clamp(0.5 - (d + input.shape.w) / pixel, 0.0, 1.0);
    return input.fill * inner + input.border * (outer - inner);
}
