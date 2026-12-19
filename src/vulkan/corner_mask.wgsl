// SPDX-License-Identifier: GPL-3.0-only
// The profile mask is independent of the final panel silhouette. Preserve
// the original panel bounds even when a later pass needs additional rows.
fn mask_coverage(position: vec2<f32>, shape: vec4<f32>) -> f32 {
    let half_size = 0.5 * shape.xy;
    let point = position - half_size;
    let radius = min(select(shape.w, shape.z, point.y < 0.0), min(half_size.x, half_size.y));
    let q = abs(point) - half_size + radius;
    let outside = max(q, vec2<f32>(0.0));
    let len = length(outside);
    let distance = len + min(max(q.x, q.y), 0.0) - radius;
    let axis = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
    let normal = select(axis, outside / max(len, 0.0001), len > 0.0001);
    let width = max(dot(abs(normal * sign(point)), vec2<f32>(1.0)), 0.0001);
    return 1.0 - smoothstep(-0.5 * width, 0.5 * width, distance);
}
