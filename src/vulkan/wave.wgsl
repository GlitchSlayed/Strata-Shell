// SPDX-License-Identifier: GPL-3.0-only
// Adapted from aunetx/blur-my-shell, revision 418a2b157c8f9ed19a894e905268a7b47b20321c.
// Simplex noise implementation from webgl-noise:
// https://github.com/ashima/webgl-noise/blob/master/src/noise2D.glsl
//
// Copyright (C) 2011 by Ashima Arts (Simplex noise)
// Copyright (C) 2011-2016 by Stefan Gustavson (Classic noise and others)
//
// MIT LICENSE:
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//
//    - https://github.com/ashima/webgl-noise/blob/master/LICENSE
//    - https://github.com/stegu/webgl-noise/blob/master/LICENSE

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) shape: vec4<f32>,
    @location(1) @interpolate(flat) noise: vec4<f32>,
    @location(2) @interpolate(flat) optics: vec4<f32>,
    @location(3) @interpolate(flat) state: vec4<f32>,
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) shape: vec4<f32>,
          @location(1) noise: vec4<f32>, @location(2) optics: vec4<f32>,
          @location(3) state: vec4<f32>) -> Vertex {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0), shape, noise, optics, state);
}

fn permute(x: vec3<f32>) -> vec3<f32> {
    let v = (x * 34.0 + 10.0) * x;
    return v - floor(v * (1.0 / 289.0)) * 289.0;
}

fn simplex(v: vec2<f32>) -> f32 {
    let k = vec4<f32>(0.211324865405187, 0.366025403784439, -0.577350269189626, 0.024390243902439);
    var i = floor(v + dot(v, k.yy));
    let x0 = v - i + dot(i, k.xx);
    let i1 = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), x0.x > x0.y);
    let x1 = x0 + k.xx - i1;
    let x2 = x0 + k.zz;
    i -= floor(i * (1.0 / 289.0)) * 289.0;
    let p = permute(permute(i.y + vec3<f32>(0.0, i1.y, 1.0)) + i.x + vec3<f32>(0.0, i1.x, 1.0));
    var m = max(0.5 - vec3<f32>(dot(x0,x0), dot(x1,x1), dot(x2,x2)), vec3<f32>(0.0));
    m *= m;
    m *= m;
    let x = 2.0 * fract(p * k.www) - 1.0;
    let h = abs(x) - 0.5;
    let a = x - floor(x + 0.5);
    m *= 1.79284291400159 - 0.85373472095314 * (a * a + h * h);
    let g = a * vec3<f32>(x0.x,x1.x,x2.x) + h * vec3<f32>(x0.y,x1.y,x2.y);
    return 130.0 * dot(m, g);
}

fn fbm(coord: vec2<f32>, amplitude: f32, frequency: f32, octaves: f32, ridged: bool) -> f32 {
    var a = 2.0 * amplitude;
    var f = 0.01 * frequency;
    var value = 0.0;
    for (var i = 0; i < i32(octaves); i++) {
        let n = simplex(coord * f);
        value += a * select(n, sqrt(n * n + 2.25) - 1.5, ridged);
        f *= 2.0;
        a *= 0.5;
    }
    return value;
}

fn tap(pos: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(image));
    let coord = min(max(pos, vec2<f32>(2.0)), size - 3.0);
    return textureSampleLevel(image, linear_sampler, coord / size, 0.0);
}

fn orbit(angle: f32) -> vec2<f32> {
    return vec2<f32>(cos(angle), sin(angle));
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    let pos = input.position.xy;
    let half_size = input.shape.xy * 0.5;
    let local = pos - half_size;
    if pos.y > input.shape.y {
        return textureLoad(image, vec2<i32>(pos), 0);
    }
    let scale = max(0.15, 300.0 / input.state.w);
    let space = local * scale;
    let freq = input.noise.x * min(1.0, scale);
    let amp = input.noise.y * min(1.0, scale);
    let time = input.state.z;
    let displacement = vec2<f32>(
        fbm(space + 150.0 * orbit(time), amp, freq, input.noise.z, false),
        fbm(space + (150.0 * orbit(time + 2.1) + vec2<f32>(37.0, 91.0)), amp, freq, input.noise.z, false));
    var offset = 1.0 - displacement * 0.5;
    if input.optics.z > 0.0 {
        offset += vec2<f32>(simplex(pos) * input.optics.z * 0.05);
    }
    let vapor = local + 60.0 * input.optics.x * orbit(-time);
    let fog = 1.0 - fbm(vapor, amp * 1.5, freq * 3.0, input.noise.w, true);
    let coord = half_size + (local / max(input.optics.y, 0.001)) * fog * offset;
    let base = tap(coord);
    var rgb = base.rgb;
    if input.optics.w > 0.0 {
        let shift = (local / half_size) * (3.0 * input.optics.w);
        rgb = vec3<f32>(tap(coord - shift).r, base.g, tap(coord + shift).b);
    }
    let luma = dot(rgb, vec3<f32>(0.2125, 0.7154, 0.0721));
    rgb = mix(vec3<f32>(luma), rgb, input.state.x) * input.state.y;
    let radius = select(input.shape.w, input.shape.z, local.y < 0.0);
    let q = abs(local) - half_size + radius;
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x,q.y), 0.0) - radius;
    return vec4<f32>(saturate(rgb), base.a) * saturate(0.5 - d);
}
