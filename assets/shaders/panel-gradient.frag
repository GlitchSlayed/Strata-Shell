precision highp float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
uniform float bottom;
uniform vec2 radii;
uniform vec4 underlay;
uniform vec4 gradient_color;
void main() {
    float radius = v_coords.y < 0.5 ? radii.x : radii.y;
    vec2 q = abs((v_coords - 0.5) * size) - size * 0.5 + radius;
    float distance = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    float coverage = clamp(0.5 - distance, 0.0, 1.0);
    float shade = gradient_color.a * mix(1.0 - v_coords.y, v_coords.y, bottom) * coverage;
    float base = underlay.a * (1.0 - shade);
    gl_FragColor = alpha * vec4(gradient_color.rgb * shade + underlay.rgb * base, shade + base);
}
