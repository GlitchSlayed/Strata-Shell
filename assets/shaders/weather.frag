// SPDX-License-Identifier: GPL-3.0-only
// Native GLES adaptation of Sanket WeatherArt.js (NarkAgni, 2026).
precision highp float;
varying vec2 v_coords;
uniform float alpha, phase;
uniform int kind, night;
uniform vec2 size;
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
vec4 scene=vec4(0.);
float disc(vec2 p,vec2 c,float r){return 1.-smoothstep(r-.011,r+.011,length(p-c));}
float line(vec2 p,vec2 a,vec2 b,float r){
    vec2 v=b-a;
    return disc(p,a+v*clamp(dot(p-a,v)/max(dot(v,v),.00001),0.,1.),r);
}
void add(vec3 color,float a){scene=vec4(color*a,a)+scene*(1.-a);}
void cloud(vec2 p,vec2 c,float r,vec3 color){
    vec2 d=(p-c)/r;
    float mask=max(disc(d,vec2(-.55,0.),.42),max(disc(d,vec2(-.05,-.28),.55),disc(d,vec2(.5,-.02),.4)));
    add(color,max(mask,line(d,vec2(-.53,.16),vec2(.49,.16),.26)));
}
void light(vec2 p,vec2 c,float r){
    if(night==1){
        for(int i=0;i<5;i++){
            vec2 star=i==0?vec2(.18,.22):i==1?vec2(.32,.7):i==2?vec2(.82,.18):i==3?vec2(.88,.62):vec2(.62,.86);
            add(vec3(.95,.93,.82),disc(p,star,.018)*(.25+.75*abs(sin(phase*1.4+float(i)))));
        }
        add(vec3(.95,.93,.82),disc(p,c,r)*(1.-disc(p,c+vec2(.55,-.35)*r,r*.85)));
    }else{
        for(int i=0;i<8;i++){
            float a=phase*.5+float(i)*.785398;
            vec2 d=vec2(cos(a),sin(a))*r;
            add(vec3(1.,.69,.13),line(p,c+d*1.2,c+d*(1.42+.08*sin(phase*3.+float(i))),r*.11));
        }
        add(vec3(1.,.8,.29),disc(p,c,r));
    }
}
void main(){
    vec2 p=v_coords;
    float drift=sin(phase*.7)*.04;
    vec3 white=vec3(.93,.95,.98);
    vec3 dark=vec3(.55,.58,.66);
    if(kind==0) light(p,vec2(.5),.26);
    else if(kind==1){light(p,vec2(.62,.36),.2);cloud(p,vec2(.45+drift,.66),.48,white);}
    else if(kind==2){cloud(p,vec2(.62-drift,.44),.4,dark);cloud(p,vec2(.42+drift,.64),.48,white);}
    else if(kind==3){
        for(int i=0;i<3;i++){float f=float(i),shift=.08*sin(phase*.8+f*1.7);
            add(white,line(p,vec2(.18+.05*f+shift,.3+f*.2),vec2(.82-.04*f+shift,.3+f*.2),.045)*(.45+f*.15));}
    }else{
        for(int i=0;i<7;i++){
            float f=float(i);
            if(kind==5 && i<6){
                float v=fract(phase*.45+f*.29)*.42;
                add(white,disc(p,vec2(.24+(f+.5)*.52/6.+sin(phase*2.+f)*.02,.58+v),.025));
            }else if(kind!=5 && (kind==6 || i<5)){
                float v=fract(phase*1.6+f*.37)*.42;
                vec2 drop=vec2(.27+(f+.5)*.52/(kind==6?7.:5.)-.18*v,.58+v);
                add(vec3(.55,.78,1.),line(p,drop,drop+vec2(-.033,.118),.014));
            }
        }
        if(kind==6 && mod(phase,3.2)<.35){
            add(vec3(1.,.9,.35),max(line(p,vec2(.61,.52),vec2(.49,.73),.034),line(p,vec2(.55,.70),vec2(.43,.94),.029)));
        }
        cloud(p,vec2(.5+drift,.46),.44,kind==6?dark:white);
    }
    gl_FragColor=scene*alpha;
}
