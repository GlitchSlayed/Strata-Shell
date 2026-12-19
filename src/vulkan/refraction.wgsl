// SPDX-License-Identifier: GPL-3.0-only
// Adapted from aunetx/blur-my-shell, revision 418a2b157c8f9ed19a894e905268a7b47b20321c.
// WGSL port of assets/shaders/bms/refraction.frag.
// GLSL port of liquidass 0.1.1b (Tweak.mm kShaderSrc) from Liquid (Gl)ass by
// winaviation (https://github.com/winaviation-tweaks/liquid-ass), blended on
// Blur my Shell's clutter pipeline.
//
// The copyright holder explicitly granted, in email and in pull request #987
// (2026-09-10), that this ported shader file may be re-licensed and
// redistributed under the GNU GPL v3 for Blur my Shell, with the same rights
// extending to anyone who reuses it from this repository. The original
// upstream project remains licensed under CC BY-NC 4.0
// (https://creativecommons.org/licenses/by-nc/4.0/).
//
// specular glare, fresnel glare with symmetric tapering edge pair, dark edge border
// and the colored edge glow are not part of the original shader.

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) shape: vec4f,
    @location(1) @interpolate(flat) corners: vec4f,
    @location(2) @interpolate(flat) bezel: vec4f,
    @location(3) @interpolate(flat) lens: vec4f,
    @location(4) @interpolate(flat) glare: vec4f,
    @location(5) @interpolate(flat) lighting: vec4f,
    @location(6) @interpolate(flat) tint: vec4f,
    @location(7) @interpolate(flat) control: vec4f,
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) index: u32,
          @location(0) shape: vec4f, @location(1) corners: vec4f,
          @location(2) bezel: vec4f, @location(3) lens: vec4f,
          @location(4) glare: vec4f, @location(5) lighting: vec4f,
          @location(6) tint: vec4f, @location(7) control: vec4f) -> Vertex {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4f(corner * 2.0 - 1.0, 0.0, 1.0), shape, corners, bezel,
                  lens, glare, lighting, tint, control);
}

fn squircle(x: f32) -> f32 {
    return pow(1.0 - pow(1.0 - x, 4.0), 0.25);
}

fn snell(ratio: f32, thickness: f32, band: f32) -> f32 {
    let x = clamp(ratio, 0.05, 0.95);
    let y = squircle(x);
    let slope = (squircle(x + 0.001) - y) / 0.001;
    let n = vec2f(-slope, -1.0) / sqrt(slope * slope + 1.0);
    let eta = 1.0 / 1.5;
    let k = 1.0 - eta * eta * (1.0 - n.y * n.y);
    let ray = vec2f(0.0, eta) - (sqrt(k) - eta * n.y) * n;
    if abs(ray.y) < 0.0001 { return 0.0; }
    return ray.x * (y * band + thickness) / ray.y;
}

fn bend(distance: f32, band: f32, thickness: f32, style: f32) -> f32 {
    if distance >= band { return 0.0; }
    let t = saturate(distance / thickness);
    let quartz = pow(max(1.0 - sqrt(t * (2.0 - t)), 0.0), 0.7);
    if style <= 0.001 { return quartz; }
    let ratio = saturate(distance / band);
    let peak = snell(0.05, thickness, max(1.0, band));
    var displacement = 0.0;
    if abs(peak) >= 0.0001 {
        displacement = snell(ratio, thickness, max(1.0, band)) / peak * (1.0 - smoothstep(0.0, 1.0, ratio));
    }
    return mix(quartz, displacement, style);
}

// Work in top-left output coordinates. Mirror before clamping the tap footprint.
fn premultiplied(uv: vec2f, mirror: bool) -> vec4f {
    var coord = uv;
    if mirror { coord = 1.0 - abs(fract(uv * 0.5) * 2.0 - 1.0); }
    let margin = 1.5 / vec2f(textureDimensions(image));
    return textureSampleLevel(image, linear_sampler, clamp(coord, margin, 1.0 - margin), 0.0);
}

fn tap(uv: vec2f, mirror: bool) -> vec4f {
    let c = premultiplied(uv, mirror);
    return vec4f(select(vec3f(0.0), c.rgb / max(c.a, 0.0001), c.a > 0.0001), c.a);
}

fn zoomed(uv: vec2f, offset: vec2f, zoom: f32) -> vec2f {
    return 0.5 + (uv + offset / vec2f(textureDimensions(image)) - 0.5) / max(zoom, 0.01);
}

fn dispersed(uv: vec2f, shift: vec2f, amount: f32, dispersion: f32, zoom: f32, mirror: bool) -> vec4f {
    var base = tap(zoomed(uv, shift, zoom), mirror);
    var fallback = vec4f(0.0);
    if base.a < 0.01 {
        fallback = tap(uv, mirror);
        if fallback.a < 0.01 { return vec4f(0.0); }
        base = fallback;
    }
    if dispersion <= 0.001 || dot(shift, shift) <= 0.0001 { return base; }
    let spread = shift * saturate(amount) * dispersion;
    // Integrate premultiplied channels before dividing by coverage. A
    // nearly transparent tap must not carry a full color sample's weight.
    var total = vec4f(0.0);
    var coverage_sum = vec3f(0.0);
    for (var i = 3; i >= -3; i--) {
        let w = f32(i) / 3.0;
        let weights = vec3f(max(w, 0.0), 1.0 - abs(w), max(-w, 0.0));
        var c = premultiplied(zoomed(uv, shift + spread * w, zoom), mirror);
        if c.a < 0.01 && fallback.a > 0.0 {
            c = vec4f(fallback.rgb * fallback.a, fallback.a);
        }
        total += c * vec4f(weights, 1.0);
        coverage_sum += weights * c.a;
    }
    let rgb = total.rgb / max(coverage_sum, vec3f(0.0001));
    return vec4f(select(base.rgb, rgb, coverage_sum > vec3f(0.0001)), total.a / 7.0);
}

fn glow(uv: vec2f, dir: vec2f, rim: f32, zoom: f32, mirror: bool) -> vec4f {
    var rgb = vec3f(0.0);
    for (var i = 1; i <= 3; i++) {
        rgb += tap(zoomed(uv, -dir * rim * f32(i) * 0.6, zoom), mirror).rgb;
    }
    rgb /= 3.0;
    let hi = max(rgb.x, max(rgb.y, rgb.z));
    let lo = min(rgb.x, min(rgb.y, rgb.z));
    let chroma = hi - lo;
    if chroma > 0.001 { rgb = (rgb - lo) / chroma * hi; }
    return vec4f(rgb, smoothstep(0.06, 0.4, chroma));
}

fn sharp(p: vec2f, half_size: vec2f, band: f32) -> vec2f {
    let v = sign(p) * (1.0 - smoothstep(vec2f(0.0), vec2f(band), half_size - abs(p)));
    return v / max(length(v), 0.0001);
}

// Trace from the inset core to the first straight side or corner arc.
fn band_edge(p: vec2f, half_size: vec2f, radius: f32, band: f32, fallback: vec3f) -> vec3f {
    let core = max(half_size - band, vec2f(0.0));
    let delta = max(abs(p) - core, vec2f(0.0));
    let r = length(delta);
    if r < 0.001 { return fallback; }
    let ray = delta / r;
    let hits = (half_size - core) / max(ray, vec2f(0.0001));
    var hit = min(hits.x, hits.y);
    let center = half_size - radius;
    if all(core + ray * hit > center) {
        let offset = core - center;
        let b = dot(offset, ray);
        hit = -b + sqrt(max(b * b - dot(offset, offset) + radius * radius, 0.0));
    }
    return vec3f(max(hit - r, 0.0), sign(p) * ray);
}

fn coverage(d: f32, dir: vec2f) -> f32 {
    let w = 0.5 * max(abs(dir.x) + abs(dir.y), 0.0001);
    return 1.0 - smoothstep(-w, w, d);
}

fn lighting(v: Vertex, rgb: vec3f, p: vec2f, radius: f32, dir: vec2f,
            rim: f32, dist: f32, alpha: f32, uv: vec2f) -> vec3f {
    let axis = vec2f(cos(v.glare.y), sin(v.glare.y));
    let facing = dot(axis, dir);
    let vertical = abs(axis.y) >= abs(axis.x);
    let straight = max(v.shape.xy * 0.5 - radius, vec2f(0.0));
    let side = select(straight.yx, straight, vertical);
    let pos = abs(select(p.yx, p, vertical));
    let normal = abs(select(dir.yx, dir, vertical));
    let along = radius * atan2(normal.x, max(normal.y, 0.0001))
              + min(pos.x - side.x, 0.0) + max(side.y - pos.y, 0.0);
    let lead = min(0.6 * max(radius, 4.0), side.x);
    let tail = min(max(radius, 4.0), side.y);
    let arc = 1.0 - smoothstep(-lead, radius * 1.5707963 + tail + 0.001, along);
    let diagonal = saturate((1.0 - max(abs(axis.x), abs(axis.y))) / 0.2928932);
    var taper = mix(arc, abs(facing), diagonal);
    if v.glare.w == 0.0 { taper *= 1.0 - smoothstep(-0.2, 0.1, facing); }

    var color = rgb;
    let luma = vec3f(0.2126, 0.7152, 0.0722);
    if v.lighting.y > 0.001 {
        let scale = max(v.corners.w, 1.0);
        let border = step(0.5, normal.x) * smoothstep(tail - 45.0 * scale, tail + 8.0 * scale, side.y - pos.y);
        let width = clamp(rim * 0.02, 0.5 * scale, scale) * border;
        let line = 1.0 - smoothstep(width - 0.5, width + 0.5, dist);
        color *= 1.0 - v.lighting.y * line * border * mix(0.5, 1.0, dot(color, luma));
    }
    let width = max(1.5, rim * 0.6);
    if v.lighting.z > 0.001 && dist < width {
        let band = 1.0 - smoothstep(0.0, width, dist);
        let light = glow(uv, dir, rim, v.lens.w, v.control.z == 1.0);
        color = mix(color, saturate(light.rgb * 1.15), band * band * light.a * v.lighting.z * 0.85);
    }
    let ring = min(max(rim * 0.24 * v.glare.z, 1.0), 2.5 * v.glare.z) * taper;
    var core = 0.0;
    if ring > 0.001 {
        core = saturate(dist + 0.5) * saturate(ring - dist + 0.5) * (1.0 - saturate(dist / ring)) * sqrt(taper);
    }
    let shine = core / max(1.0 + (1.0 - core) * 1.35, 0.0001) * v.glare.x * alpha;
    color = 1.0 - (1.0 - color) * (1.0 - min(shine * mix(0.32, 1.0, dot(color, luma)), 0.35));
    color *= 1.0 - smoothstep(0.25, 1.0, v.position.y / v.shape.y) * v.lighting.w * 0.20;
    if v.lighting.x > 0.001 {
        let bloom = exp(-dist / max(1.5, rim * 0.25)) * 0.35 * taper * taper;
        let spec = (core + bloom) * select(0.6, 1.0, facing < 0.0) * alpha * v.lighting.x;
        color = 1.0 - (1.0 - saturate(color)) * (1.0 - clamp(spec, 0.0, 0.85));
    }
    return color;
}

@fragment
fn fragment(v: Vertex) -> @location(0) vec4f {
    let half_size = v.shape.xy * 0.5;
    let p = v.position.xy - half_size;
    let limit = min(half_size.x, half_size.y);
    let r = min(limit, v.corners.x);
    let radius = r * select(v.corners.z, v.corners.y, p.y < 0.0);
    let q = abs(p) - half_size + radius;
    let outside = max(q, vec2f(0.0));
    let len = length(outside);
    let d = len + min(max(q.x, q.y), 0.0) - radius;
    let nearest = max(q.x, q.y);
    var dir = select(vec2f(0.0), select(vec2f(-1.0), vec2f(1.0), p >= vec2f(0.0)), q == vec2f(nearest));
    if len > 0.001 { dir = sign(p) * outside / len; }
    var alpha = coverage(d, dir);
    if alpha <= 0.0 { return vec4f(0.0); }
    var dist = max(0.0, -d);
    let bezel = max(1.0, min(v.bezel.x, limit));
    let circular = all(v.corners.yz > vec2f(0.0)) && r >= limit - 0.5
                && abs(v.shape.x - v.shape.y) < max(4.0, limit * 0.07);
    var rim = max(1.0, bezel * 0.35);
    if circular {
        let radial = length(p);
        dist = max(0.0, limit - radial);
        dir = select(vec2f(0.0, -1.0), p / max(radial, 0.001), radial > 0.001);
        alpha = coverage(radial - limit, dir);
    } else {
        rim = min(limit, max(1.0, bezel * 0.35 * max(1.0, v.bezel.y)));
        if r > 0.0 && any(v.corners.yz > vec2f(0.0)) { rim = min(rim, max(1.0, r)); }
        if radius == 0.0 && dist < rim { dir = sharp(p, half_size, rim); }
    }
    let band = max(rim, min(v.bezel.z, limit));
    var lens = vec3f(dist, dir);
    if !circular && band > rim && dist < band {
        if radius == 0.0 {
            lens = vec3f(dist, sharp(p, half_size, band));
        } else {
            lens = band_edge(p, half_size, radius, max(radius, band), lens);
        }
    }
    let uv = v.position.xy / vec2f(textureDimensions(image));
    let mirror = v.control.z == 1.0;
    let source = tap(uv, mirror);
    let flat_area = !circular && (radius == 0.0 || r < limit * 0.9) && dist >= band;
    var bg: vec4f;
    if flat_area {
        bg = tap(zoomed(uv, vec2f(0.0), v.lens.w), mirror);
    } else {
        let thickness = max(0.5, v.bezel.x * 0.55 * v.bezel.w) * band / rim;
        // Keep displacement within the bound used for damage and allocation.
        let amount = clamp(bend(lens.x, band, max(thickness, 1.0), v.lens.y), 0.0, v.control.w);
        let shift = -lens.yz * amount * band * v.lens.x * saturate(1.0 - lens.x / band) * 1.4;
        bg = dispersed(uv, shift, amount, saturate(v.lens.z) * 0.9, v.lens.w, mirror);
    }
    var color = mix(bg.rgb, v.tint.rgb, v.control.x * v.tint.a);
    if flat_area {
        color = saturate(color * (1.0 - smoothstep(0.25, 1.0, v.position.y / v.shape.y) * v.lighting.w * 0.20));
    } else {
        color = lighting(v, color, p, radius, dir, rim, dist, alpha, uv);
    }
    let opacity = alpha * mix(source.a, bg.a, v.control.y);
    let mask = select(v.shape.w, v.shape.z, p.y < 0.0);
    let delta = abs(p) - half_size + mask;
    let sdf = length(max(delta, vec2f(0.0))) + min(max(delta.x, delta.y), 0.0) - mask;
    return vec4f(saturate(mix(source.rgb, color, v.control.y)), 1.0) * opacity * saturate(0.5 - sdf);
}
