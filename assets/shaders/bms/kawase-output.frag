// SPDX-License-Identifier: GPL-3.0-only
uniform sampler2D original;
uniform int original_opaque;
uniform float level_blend;
uniform vec2 texel;
uniform float brightness;
uniform float opacity_factor;
void main() {
    vec4 source = texture2D(original, v_coords);
    // Clamp to texel centers during the final upsample, as in the base blur.
    vec2 uv = clamp(v_coords, 0.5 * texel, 1.0 - 0.5 * texel);
    if (original_opaque != 0) source.a = 1.0;
    vec4 blurred = texture2D(tex, uv);
#ifdef NO_ALPHA
    blurred.a = 1.0;
#endif
    vec4 filtered = mix(source, blurred, level_blend);
    filtered.rgb *= brightness;
    vec4 color = mix(source, filtered, opacity_factor);
    vec2 pixel = vec2(v_coords.x, 1.0 - v_coords.y) * vec2(width, height) - vec2(clip_x0, clip_y0);
    float noise = fract(52.9829189 * fract(dot(pixel, vec2(0.06711056, 0.00583715)))) - 0.5;
    color.rgb += noise * (2.0 / 255.0) * color.a;
    gl_FragColor = color * alpha * (radius > 0.0 ? cornerCoverage() : 1.0);
}
