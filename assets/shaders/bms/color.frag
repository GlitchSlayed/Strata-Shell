uniform float red;
uniform float green;
uniform float blue;
uniform float blend;
uniform float opacity_factor;


vec4 bms_color(vec4 c, vec3 color, float amount, int mode) {
    if (c.a <= 0.0)
        return c;

    vec3 pix_color = c.rgb / c.a;
    return vec4(mix(pix_color, get_blend(pix_color, color, mode), amount) * c.a, c.a);
}

void apply_effect() {
    effect_output = bms_color(bms_texture2D(tex, v_coords),
        vec3(red, green, blue), blend * opacity_factor, mode);
}

void main() {
    apply_effect();
#ifdef NO_ALPHA
    effect_output.a = 1.0;
#endif
    gl_FragColor = effect_output * alpha;
}
