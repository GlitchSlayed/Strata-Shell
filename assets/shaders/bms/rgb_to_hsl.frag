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

vec3 rgb_to_hsl(vec3 c) {
    vec4 K = vec4(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    vec4 p = mix(vec4(c.bg, K.wz), vec4(c.gb, K.xy), step(c.b, c.g));
    vec4 q = mix(vec4(p.xyw, c.r), vec4(c.r, p.yzx), step(p.x, c.r));

    float d = q.x - min(q.w, q.y);
    float e = 1.0e-10;
    return vec3(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}

void apply_effect() {
    vec2 uv = v_coords;
    vec4 rgba = bms_texture2D(tex, uv);
    if (rgba.a <= 0.0) {
        effect_output = rgba;
        return;
    }

    vec4 hsla = vec4(rgb_to_hsl(rgba.rgb / rgba.a) * rgba.a, rgba.a);
    effect_output = mix(rgba, hsla, opacity_factor);
}

void main() {
    apply_effect();
#ifdef NO_ALPHA
    effect_output.a = 1.0;
#endif
    gl_FragColor = effect_output * alpha;
}
