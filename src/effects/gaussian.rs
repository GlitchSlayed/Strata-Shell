//! A separable 25-tap Gaussian reconstructed with the texture's linear filter.
use smithay::backend::renderer::gles::{
    GlesError, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType,
};
use std::sync::LazyLock;

const PAIR_NAMES: [&str; 6] = ["pair01", "pair23", "pair45", "pair67", "pair89", "pair1011"];
static WEIGHTS: LazyLock<[f32; 13]> = LazyLock::new(|| {
    let weights: [f32; 13] = std::array::from_fn(|i| (-(i as f32).powi(2) / 72.).exp());
    let total = weights[0] + 2. * weights[1..].iter().sum::<f32>();
    weights.map(|weight| weight / total)
});

pub(super) fn compile(renderer: &mut GlesRenderer) -> Result<GlesTexProgram, GlesError> {
    let mut names = vec![
        UniformName::new("direction", UniformType::_2f),
        UniformName::new("center", UniformType::_1f),
    ];
    names.extend(PAIR_NAMES.map(|name| UniformName::new(name, UniformType::_4f)));
    renderer.compile_offscreen_texture_shader(include_str!("../../assets/shaders/blur.frag"), &names)
}

pub(super) struct Kernel {
    center: f32,
    // Each uniform holds two symmetric (offset in texels, normalized weight) pairs.
    pairs: [[f32; 4]; 6],
}

impl Kernel {
    pub(super) fn new(radius: f32) -> Self {
        let mut kernel = Self {
            center: WEIGHTS[0],
            pairs: [[0.; 4]; 6],
        };
        if radius > 24. {
            // At this spacing folding onto texel centers could require more fetches
            // than the original kernel. Sample the original positions directly.
            for (i, &weight) in WEIGHTS.iter().enumerate().skip(1) {
                kernel.set_pair(i - 1, i as f32 * radius / 12., weight);
            }
            return kernel;
        }
        // Distribute each original linear sample over its two neighboring texels.
        let mut coefficients = [0.; 26];
        coefficients[0] = kernel.center;
        for (i, &weight) in WEIGHTS.iter().enumerate().skip(1) {
            let offset = i as f32 * radius / 12.;
            let lower = offset.floor() as usize;
            let fraction = offset.fract();
            coefficients[lower] += weight * (1. - fraction) * if lower == 0 { 2. } else { 1. };
            coefficients[lower + 1] += weight * fraction;
        }
        kernel.center = coefficients[0];
        for (i, pair) in coefficients[1..25].chunks_exact(2).enumerate() {
            let weight = pair[0] + pair[1];
            if weight > 0. {
                kernel.set_pair(i, (1 + i * 2) as f32 + pair[1] / weight, weight);
            }
        }
        kernel
    }

    fn set_pair(&mut self, index: usize, offset: f32, weight: f32) {
        let pair = &mut self.pairs[index / 2];
        let slot = (index % 2) * 2;
        pair[slot] = offset;
        pair[slot + 1] = weight;
    }

    pub(super) fn uniforms(&self, direction: [f32; 2]) -> [Uniform<'static>; 8] {
        let pairs: [_; 6] = std::array::from_fn(|i| Uniform::new(PAIR_NAMES[i], self.pairs[i]));
        let [p01, p23, p45, p67, p89, p1011] = pairs;
        [
            Uniform::new("direction", direction),
            Uniform::new("center", self.center),
            p01,
            p23,
            p45,
            p67,
            p89,
            p1011,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_gaussian_matches_reference_at_fractional_radii_and_clamped_edges() {
        let pixels = [0.8_f32, 0.02, 0.4, 1., 0., 0.3, 0.7, 0.14, 0.37];
        let sample = |x: f32| {
            let x = x.clamp(0., (pixels.len() - 1) as f32);
            let i = x.floor() as usize;
            pixels[i] + x.fract() * (pixels[(i + 1).min(pixels.len() - 1)] - pixels[i])
        };
        for radius in [
            0., 0.125, 0.9, 1., 3.5, 8., 9.75, 12., 12.001, 14., 16.25, 23.999, 24., 24.001, 48.,
            96.,
        ] {
            let Kernel { center, pairs } = Kernel::new(radius);
            for i in 0..pixels.len() {
                let x = i as f32;
                let mut total = 0.;
                let mut sum = 0.;
                for tap in -12..=12 {
                    let weight = (-(tap as f32).powi(2) / 72.).exp();
                    sum += sample(x + tap as f32 * radius / 12.) * weight;
                    total += weight;
                }
                let mut result = center * sample(x);
                for pair in pairs.iter().flat_map(|packed| packed.chunks_exact(2)) {
                    result += pair[1] * (sample(x - pair[0]) + sample(x + pair[0]));
                }
                assert!((result - sum / total).abs() < 1e-6);
            }
        }
    }

    #[test]
    #[ignore = "requires EGL/GLES with RGBA readback"]
    fn offscreen_program_keeps_opacity_and_debug_selection_independent() {
        use smithay::{
            backend::{
                allocator::Fourcc,
                egl::{EGLContext, EGLDevice, EGLDisplay},
                renderer::{Bind, DebugFlags, ExportMem, Frame, ImportMem, Offscreen, Renderer, gles::GlesTexture},
            },
            utils::{Rectangle, Transform},
        };
        let mut gpu = EGLDevice::enumerate().unwrap().find_map(|device| {
            let display = unsafe { EGLDisplay::new(device) }.ok()?;
            let context = EGLContext::new(&display).ok()?;
            unsafe { GlesRenderer::new(context) }.ok()
        }).expect("GLES device");

        const SHADER: &str = r#"//_DEFINES_
precision mediump float;
varying vec2 v_coords;
uniform sampler2D tex;
uniform float alpha;
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
void main() {
    vec4 c = texture2D(tex, v_coords);
#ifdef NO_ALPHA
    c.a = 1.0;
#endif
#ifdef DEBUG_FLAGS
    c.g = tint;
#endif
    gl_FragColor = c * alpha;
}"#;
        // A failure in a later specialization must leave the context usable.
        let fail_opaque = SHADER.replace("c.a = 1.0;", "#error invalid opaque variant");
        assert!(matches!(gpu.compile_offscreen_texture_shader(fail_opaque, &[]), Err(GlesError::ShaderCompileError)));
        let fail_external = SHADER.replace("precision mediump float;", "#ifdef EXTERNAL\n#error external unavailable\n#endif\nprecision mediump float;");
        assert!(matches!(gpu.compile_custom_texture_shader(&fail_external, &[]), Err(GlesError::ShaderCompileError)));
        let offscreen = gpu.compile_offscreen_texture_shader(fail_external, &[]).unwrap();
        let general = gpu.compile_custom_texture_shader(SHADER, &[]).unwrap();
        let rect = Rectangle::from_size((1, 1).into());
        let mut target: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, (1, 1).into()).unwrap();
        for (format, alpha) in [(Fourcc::Abgr8888, 128), (Fourcc::Xbgr8888, 255)] {
            let texture = gpu.import_memory(&[32, 64, 96, 128], format, (1, 1).into(), false).unwrap();
            for flags in [DebugFlags::empty(), DebugFlags::TINT] {
                gpu.set_debug_flags(flags);
                for (program, green) in [(&offscreen, 64), (&general, if flags.is_empty() { 64 } else { 255 })] {
                    let mut fb = gpu.bind(&mut target).unwrap();
                    let mut frame = gpu.render(&mut fb, rect.size, Transform::Normal).unwrap();
                    frame.render_texture_from_to(&texture, Rectangle::from_size((1., 1.).into()), rect,
                        &[rect], &[rect], Transform::Normal, 1., Some(program), &[]).unwrap();
                    drop(frame.finish().unwrap());
                    drop(fb);
                    let map = gpu.copy_texture(&target, Rectangle::from_size((1, 1).into()), Fourcc::Abgr8888).unwrap();
                    assert_eq!(gpu.map_texture(&map).unwrap(), &[32, green, 96, alpha]);
                }
            }
        }
        drop(general);
        drop(offscreen);
        gpu.cleanup_texture_cache().unwrap();
    }

    // Independent pixel oracle: evaluate the original bilinear 25-tap formula and
    // quantize the RGBA8 intermediate exactly once between the two passes.
    fn reference_pass(
        input: &[u8],
        width: usize,
        height: usize,
        radius: f32,
        vertical: bool,
    ) -> Vec<u8> {
        let mut result = Vec::with_capacity(input.len());
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0.; 4];
                let mut total = 0.;
                for i in -12..=12 {
                    let offset = i as f32 * radius / 12.;
                    let weight = (-(i as f32).powi(2) / 72.).exp();
                    let (pos, limit, stride, base) = if vertical {
                        (y, height, width * 4, x * 4)
                    } else {
                        (x, width, 4, y * width * 4)
                    };
                    let sample = (pos as f32 + offset).clamp(0., (limit - 1) as f32);
                    let lo = sample.floor() as usize;
                    let hi = (lo + 1).min(limit - 1);
                    for (c, sum) in sum.iter_mut().enumerate() {
                        let a = f32::from(input[base + lo * stride + c]);
                        let b = f32::from(input[base + hi * stride + c]);
                        *sum += (a + (b - a) * sample.fract()) * weight;
                    }
                    total += weight;
                }
                result.extend(sum.map(|value| (value / total).round() as u8));
            }
        }
        result
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn gles_matches_two_pass_rgba8_reference_across_output_scales() {
        use smithay::{
            backend::{
                allocator::Fourcc,
                egl::{EGLContext, EGLDevice, EGLDisplay},
                renderer::{
                    Bind, ExportMem, Frame, ImportMem, Offscreen, Renderer, gles::GlesTexture,
                },
            },
            utils::{Rectangle, Transform},
        };
        let mut renderer = EGLDevice::enumerate()
            .unwrap()
            .find_map(|device| {
                let display = unsafe { EGLDisplay::new(device) }.ok()?;
                let context = EGLContext::new(&display).ok()?;
                unsafe { GlesRenderer::new(context) }.ok()
            })
            .expect("GLES device");
        let program = compile(&mut renderer).unwrap();
        let (w, h) = (73, 51);
        let size = (w as i32, h as i32).into();
        let rect = Rectangle::from_size(size);
        let source = Rectangle::from_size((w as f64, h as f64).into());
        let pixels: Vec<_> = (0..h)
            .flat_map(|y| {
                (0..w).flat_map(move |x| {
                    let alpha = if (x + 3 * y) % 7 < 2 { 255 } else { 140 };
                    [
                        (x * 11 % 139) as u8,
                        if y < h / 2 { 130 } else { 4 },
                        ((x ^ y) * 5 % 137) as u8,
                        alpha,
                    ]
                })
            })
            .collect();
        let input = renderer
            .import_memory(
                &pixels,
                Fourcc::Abgr8888,
                (w as i32, h as i32).into(),
                false,
            )
            .unwrap();
        let mut scratch: GlesTexture = renderer
            .create_buffer(Fourcc::Abgr8888, (w as i32, h as i32).into())
            .unwrap();
        let mut output: GlesTexture = renderer
            .create_buffer(Fourcc::Abgr8888, (w as i32, h as i32).into())
            .unwrap();
        for radius in [0., 8., 10., 12., 12.01, 14., 16.25, 24., 24.01, 48., 96.] {
            let kernel = Kernel::new(radius);
            let scratch_input = scratch.clone();
            for (src, dst, direction) in [
                (&input, &mut scratch, [1. / w as f32, 0.]),
                (&scratch_input, &mut output, [0., 1. / h as f32]),
            ] {
                let mut fb = renderer.bind(dst).unwrap();
                let mut frame = renderer.render(&mut fb, size, Transform::Normal).unwrap();
                frame
                    .render_texture_from_to(
                        src,
                        source,
                        rect,
                        &[rect],
                        &[rect],
                        Transform::Normal,
                        1.,
                        Some(&program),
                        &kernel.uniforms(direction),
                    )
                    .unwrap();
                drop(frame.finish().unwrap());
            }
            let mapping = renderer
                .copy_texture(
                    &output,
                    Rectangle::from_size((w as i32, h as i32).into()),
                    Fourcc::Abgr8888,
                )
                .unwrap();
            let actual = renderer.map_texture(&mapping).unwrap();
            let horizontal = reference_pass(&pixels, w, h, radius, false);
            let expected = reference_pass(&horizontal, w, h, radius, true);
            let error = expected
                .iter()
                .zip(actual)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(error <= 2, "radius {radius}: maximum channel error {error}");
            eprintln!("radius {radius}: maximum RGBA8 channel error {error}");
        }
    }
}
