//_DEFINES_
#ifdef EXTERNAL
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
varying vec2 v_coords;
uniform float alpha;
uniform float output_height;
uniform vec4 region;
uniform float radius;
#ifdef EXTERNAL
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
void main() {
    vec2 p=vec2(gl_FragCoord.x,output_height-gl_FragCoord.y)-region.xy;
    float r=clamp(radius,0.0,min(region.z,region.w)*0.5);
    vec2 q=abs(p-region.zw*0.5)-(region.zw*0.5-vec2(r));
    float distance=length(max(q,0.0))+min(max(q.x,q.y),0.0)-r;
    float coverage=clamp(0.5-distance,0.0,1.0);
    vec4 color=texture2D(tex,v_coords);
#ifdef NO_ALPHA
    color.a=1.0;
#endif
    gl_FragColor=color*(alpha*coverage);
}
