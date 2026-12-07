// SPDX-License-Identifier: GPL-3.0-only
// Adapted from aunetx/blur-my-shell, revision 418a2b157c8f9ed19a894e905268a7b47b20321c.
// Original shader math retained; Cogl interfaces translated to Smithay GLES.
//_DEFINES_
#ifdef EXTERNAL
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
varying vec2 v_coords;
uniform float alpha;
#ifdef EXTERNAL
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
uniform vec2 size;
uniform int factor;
uniform float opacity_factor;
vec4 sample_pixel(vec2 pos) {
    return texture2D(tex, (clamp(pos, vec2(0.0), size - 1.0) + 0.5) / size);
}
uniform int mode;
vec4 scaled(vec2 pixel) {
    vec2 origin = pixel * float(factor);
    if (any(greaterThanEqual(origin, size))) return vec4(0.0);
    if (mode == 2) return sample_pixel(origin + floor(vec2(float(factor) * 0.5)));
    vec4 sum = vec4(0.0);
    float weights = 0.0;
    for (int y = 0; y < 50; ++y) {
        if (y >= factor || origin.y + float(y) >= size.y) break;
        for (int x = 0; x < 50; ++x) {
            if (x >= factor || origin.x + float(x) >= size.x) break;
            float weight = mode == 0 ? 1.0 : 1.0 + float(factor) - abs(float(factor-x-y));
            sum += sample_pixel(origin + vec2(float(x), float(y))) * weight;
            weights += weight;
        }
    }
    return sum / weights;
}
void main() {
    vec2 pixel = clamp(floor(v_coords * size), vec2(0.0), size - 1.0);
    gl_FragColor = mix(sample_pixel(pixel), scaled(pixel), opacity_factor) * alpha;
}
