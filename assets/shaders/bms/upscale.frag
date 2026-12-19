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
vec4 scaled(vec2 pixel) {
    // Use pixel centers so reciprocal rounding cannot move an exact block
    // boundary into its left or lower neighbor on GLES drivers.
    return sample_pixel(floor((pixel + 0.5) / float(factor)));
}
void main() {
    vec2 pixel = clamp(floor(v_coords * size), vec2(0.0), size - 1.0);
    gl_FragColor = mix(sample_pixel(pixel), scaled(pixel), opacity_factor) * alpha;
}
