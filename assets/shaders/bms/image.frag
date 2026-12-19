// SPDX-License-Identifier: GPL-3.0-only
uniform sampler2D overlay_image;
uniform int image_mode;
uniform float amount;
uniform vec2 output_size;
uniform vec2 image_size;
uniform vec2 texture_size;

vec4 tile_sample(vec2 uv) {
    // Wrap the four neighbors explicitly so non-power-of-two tiles work on GLES 2.
    vec2 pixel = uv * texture_size - 0.5;
    // Wrap texel centers. A rounded reciprocal in mod(index, size) can
    // otherwise send an exact multiple to the far edge of the tile.
    vec2 a = fract((floor(pixel) + 0.5) / texture_size);
    vec2 b = fract((floor(pixel) + 1.5) / texture_size);
    vec2 weight = fract(pixel);
    return mix(mix(texture2D(overlay_image, a), texture2D(overlay_image, vec2(b.x, a.y)), weight.x),
               mix(texture2D(overlay_image, vec2(a.x, b.y)), texture2D(overlay_image, b), weight.x), weight.y);
}
void main() {
    vec4 base = texture2D(tex, v_coords);
    vec2 uv = vec2(v_coords.x, 1.0 - v_coords.y);
    vec4 overlay;
    if (image_mode == 0) {
        overlay = tile_sample(uv * output_size / image_size);
    } else {
        if (image_mode == 2) {
            float fitted_height = output_size.x * image_size.y / image_size.x;
            uv.y = (uv.y - 0.5) * output_size.y / fitted_height + 0.5;
            if (uv.y < 0.0 || uv.y > 1.0) {
                gl_FragColor = base * alpha;
                return;
            }
        }
        overlay = texture2D(overlay_image, uv);
    }
    if (base.a > 0.0 && overlay.a > 0.0) {
        vec3 rgb = base.rgb / base.a;
        base.rgb = mix(rgb, get_blend(rgb, overlay.rgb / overlay.a, mode), amount * overlay.a) * base.a;
    }
    gl_FragColor = base * alpha;
}
