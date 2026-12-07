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
uniform vec2 texel;
uniform int pass_kind;
uniform sampler2D original;
uniform int original_opaque;
uniform float fraction;
vec4 sample_at(vec2 delta) {
    return texture2D(tex, clamp(v_coords + delta, 0.5*texel, 1.0-0.5*texel));
}
void main() {
    vec4 c;
    if (pass_kind == 2 || pass_kind == 4) {
        c = sample_at(vec2(0.0));
    } else {
        vec2 d = pass_kind == 0 ? texel : 0.5 * texel;
        c = sample_at(d) + sample_at(-d) + sample_at(vec2(d.x,-d.y)) + sample_at(vec2(-d.x,d.y));
        c = pass_kind == 0 ? (c + 4.0 * sample_at(vec2(0.0))) / 8.0 : c / 4.0;
    }
#ifdef NO_ALPHA
    c.a = 1.0;
#endif
    if (pass_kind >= 3) {
        vec4 parent = texture2D(original, v_coords);
        if (original_opaque != 0) parent.a = 1.0;
        c = mix(parent, c, fraction);
    }
    gl_FragColor = c * alpha;
}
