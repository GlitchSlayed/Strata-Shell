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

uniform float opacity_factor;

vec3 hsl_to_rgb(vec3 c) {
    vec4 K = vec4(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    vec3 p = abs(fract(c.xxx + K.xyz) * 6.0 - K.www);
    return c.z * mix(K.xxx, clamp(p - K.xxx, 0.0, 1.0), c.y);
}

void apply_effect() {
    vec2 uv = v_coords;
    vec4 hsla = bms_texture2D(tex, uv);
    if (hsla.a <= 0.0) {
        effect_output = hsla;
        return;
    }

    vec4 rgba = vec4(hsl_to_rgb(hsla.rgb / hsla.a) * hsla.a, hsla.a);
    effect_output = mix(hsla, rgba, opacity_factor);
}

void main() {
    apply_effect();
#ifdef NO_ALPHA
    effect_output.a = 1.0;
#endif
    gl_FragColor = effect_output * alpha;
}
