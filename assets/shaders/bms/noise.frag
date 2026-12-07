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
vec4 effect_output;
#define bms_texture2D(s, uv) texture2D(s, clamp(uv, 0.0, 1.0))

uniform float noise;
uniform float lightness;
uniform float opacity_factor;

const float PHI = 1.61803398874989484820459;
const float SEED = 24.0;

float noise_gen(in vec2 xy) {
    float r = fract(tan(distance(xy * PHI, xy) * SEED) * xy.x);
    r = r != r ? 0.0 : r;
    return r;
}

vec4 bms_noise(vec4 c, vec2 position, float amount, float lightness) {
    if (c.a <= 0.0)
        return c;

    float blend = amount * (1. - noise_gen(position));
    vec3 pix_color = c.rgb / c.a;
    return vec4(mix(pix_color, vec3(lightness), blend) * c.a, c.a);
}

void apply_effect() {
    effect_output = bms_noise(bms_texture2D(tex, v_coords), gl_FragCoord.xy,
        noise * opacity_factor, lightness);
}

void main() {
    apply_effect();
#ifdef NO_ALPHA
    effect_output.a = 1.0;
#endif
    gl_FragColor = effect_output * alpha;
}
