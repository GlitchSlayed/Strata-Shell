struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) bounds: vec4<f32>,
          @location(1) color: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4<f32>(mix(bounds.xy, bounds.zw, corner), 0.0, 1.0), color);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    return input.color;
}
