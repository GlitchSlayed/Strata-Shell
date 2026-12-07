precision highp float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
uniform vec4 color;
uniform float radius;
uniform float border;
void main() {
    vec2 q = abs((v_coords - 0.5) * size) - size * 0.5 + radius;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    float coverage = clamp(0.5 - d, 0.0, 1.0);
    if (border > 0.0) coverage *= clamp(d + border + 0.5, 0.0, 1.0);
    float opacity = alpha * color.a * coverage;
    gl_FragColor = vec4(color.rgb * opacity, opacity);
}
