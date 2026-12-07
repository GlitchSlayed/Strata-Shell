#version 100

uniform mat3 matrix;
uniform mat3 tex_matrix;
attribute vec2 vert;
attribute vec4 vert_position;
attribute vec2 atlas_offset;
varying vec2 v_coords;

void main() {
    vec2 source = vert * vert_position.zw + vert_position.xy;
    v_coords = (tex_matrix * vec3(source, 1.0)).xy;
    gl_Position = vec4(matrix * vec3(source + atlas_offset, 1.0), 1.0);
}
