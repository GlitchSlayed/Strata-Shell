// Both passes use device pixel coordinates, including during partial repair.
struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) shape: vec4<f32>,
    @location(1) @interpolate(flat) axis: vec4<f32>,
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var layer_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) bounds: vec4<f32>,
          @location(1) shape: vec4<f32>, @location(2) axis: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4<f32>(mix(bounds.xy, bounds.zw, corner), 0.0, 1.0), shape, axis);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(image));
    let p = input.position.xy;
    var sum = textureSampleLevel(image, layer_sampler, p / size, 0.0);
    var total = 1.0;
    for (var i = 1; i <= 12; i++) {
        let delta = f32(i) * input.axis.xy;
        let weight = exp(-f32(i * i) / 72.0);
        sum += weight * (textureSampleLevel(image, layer_sampler, (p + delta) / size, 0.0)
                       + textureSampleLevel(image, layer_sampler, (p - delta) / size, 0.0));
        total += 2.0 * weight;
    }
    let half_size = 0.5 * input.shape.xy;
    let radius = select(input.shape.w, input.shape.z, p.y < half_size.y);
    let q = abs(p - half_size) - half_size + radius;
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    return sum * (clamp(0.5 - d, 0.0, 1.0) / total);
}
