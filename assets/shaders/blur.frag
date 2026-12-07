//_DEFINES_
#ifdef EXTERNAL
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
varying vec2 v_coords;
#ifdef EXTERNAL
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
uniform float alpha;
uniform vec2 direction;
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
uniform float center;
// Each vec4 packs two (offset in texels, normalized weight) pairs.
uniform vec4 pair01;
uniform vec4 pair23;
uniform vec4 pair45;
uniform vec4 pair67;
uniform vec4 pair89;
uniform vec4 pair1011;
vec4 symmetricPair(vec2 pair) {
    vec2 delta = direction * pair.x;
    // Offscreen attachments can have repeat wrapping. Keep the linear filter
    // footprint inside the first and last texel centers.
    vec2 edge = 0.5 * direction;
    return pair.y * (texture2D(tex, clamp(v_coords - delta, edge, 1.0 - edge))
                   + texture2D(tex, clamp(v_coords + delta, edge, 1.0 - edge)));
}
void main() {
    vec4 c = center * texture2D(tex, v_coords)
        + symmetricPair(pair01.xy) + symmetricPair(pair01.zw)
        + symmetricPair(pair23.xy) + symmetricPair(pair23.zw)
        + symmetricPair(pair45.xy) + symmetricPair(pair45.zw);
    if (pair67.y > 0.0) c += symmetricPair(pair67.xy);
    if (pair67.w > 0.0) c += symmetricPair(pair67.zw);
    if (pair89.y > 0.0) c += symmetricPair(pair89.xy);
    if (pair89.w > 0.0) c += symmetricPair(pair89.zw);
    if (pair1011.y > 0.0) c += symmetricPair(pair1011.xy);
    if (pair1011.w > 0.0) c += symmetricPair(pair1011.zw);
#ifdef NO_ALPHA
    c.a = 1.0;
#endif
    gl_FragColor = c * alpha;
}
