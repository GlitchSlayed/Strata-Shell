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

uniform int operation;
uniform float width;
uniform float height;
uniform float opacity_factor;

vec4 get_texture_at_position(vec2 pixel) {
    // Keep Laplacian neighbors on texel centers even when the intermediate
    // sampler wraps at normalized coordinates 0 and 1.
    vec2 size = vec2(width, height);
    vec2 at = clamp(pixel, vec2(0.0), size - 1.0);
    return bms_texture2D(tex, (at + vec2(0.5)) / size);
}

vec4 try_get_texture_at_position(vec2 position, inout int count) {
    if (any(greaterThanEqual(position, vec2(width, height))) ||
        any(lessThan(position, vec2(0.0, 0.0)))) {
        return vec4(0.0);
    } else {
        count++;
        return get_texture_at_position(position);
    }
}

void apply_effect() {
    ivec2 corrected_position = ivec2(clamp(floor(v_coords * vec2(width,height)), vec2(0.0), vec2(width-1.0,height-1.0)));
    vec4 source_color = get_texture_at_position(vec2(corrected_position));
    vec4 effect_color = source_color;

    // 1-step derivative
    if (operation == 0) {
        vec4 color = vec4(0.0);
        int c = 0;
        color += try_get_texture_at_position(vec2(corrected_position) + vec2(0.0, 1.0), c);
        color -= try_get_texture_at_position(vec2(corrected_position) + vec2(0.0, 0.0), c);
        color += try_get_texture_at_position(vec2(corrected_position) + vec2(1.0, 0.0), c);
        color -= try_get_texture_at_position(vec2(corrected_position) + vec2(0.0, 0.0), c);
        if (c < 4) {
            color = vec4(0.0);
        }
        effect_color = vec4(color.xyz, source_color.a);
    } else
    // 2-step derivative
    if (operation == 1) {
        vec4 color = vec4(0.0);
        int c = 0;
        color += try_get_texture_at_position(vec2(corrected_position) + vec2(0.0, 1.0), c);
        color -= try_get_texture_at_position(vec2(corrected_position) + vec2(0.0, -1.0), c);
        color += try_get_texture_at_position(vec2(corrected_position) + vec2(1.0, 0.0), c);
        color -= try_get_texture_at_position(vec2(corrected_position) + vec2(-1.0, 0.0), c);
        if (c < 4) {
            color = vec4(0.0);
        }
        effect_color = vec4(color.xyz / 2.0, source_color.a);
    } else
    // laplacian
    if (operation == 2) {
        vec4 color = vec4(0.0);
        color = -4.0 * get_texture_at_position(vec2(corrected_position));
        color += get_texture_at_position(vec2(corrected_position) + vec2(0.0, 1.0));
        color += get_texture_at_position(vec2(corrected_position) + vec2(0.0, -1.0));
        color += get_texture_at_position(vec2(corrected_position) + vec2(1.0, 0.0));
        color += get_texture_at_position(vec2(corrected_position) + vec2(-1.0, 0.0));
        effect_color = vec4(color.xyz, source_color.a);
    }

    effect_output = mix(source_color, effect_color, opacity_factor);
}
void main() {
    apply_effect();
#ifdef NO_ALPHA
    effect_output.a = 1.0;
#endif
    gl_FragColor = effect_output * alpha;
}
