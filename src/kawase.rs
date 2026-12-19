//! Blur my Shell dual-Kawase sampling on a reusable GLES texture pyramid.
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, Frame, Offscreen, Renderer, Texture,
            gles::{
                GlesError, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName,
                UniformType, ffi,
            },
        },
    },
    utils::{Rectangle, Transform},
};
pub struct Kawase {
    program: GlesTexProgram,
    levels: Vec<GlesTexture>,
    output: Option<GlesTexProgram>,
    // One spare per fractional level, reused across components with different radii.
    fractional: Vec<Option<GlesTexture>>,
}

pub(crate) fn configuration(radius: f32) -> (usize, f32) {
    let variance = (radius / 4.).powi(2);
    if variance <= 1.5 {
        return (1, variance / 1.5);
    }
    let mut passes = 2;
    let mut accumulated = 1.5;
    let mut level = 10.;
    while accumulated + level < variance {
        accumulated += level;
        level *= 4.;
        passes += 1;
    }
    (passes, (variance - accumulated) / level)
}

impl Kawase {
    pub fn clear_targets(&mut self) {
        self.levels.clear();
        self.fractional.clear();
    }

    pub fn get<'a>(slot: &'a mut Option<Self>, renderer: &mut GlesRenderer) -> Result<&'a mut Self, GlesError> {
        match slot {
            Some(kawase) => Ok(kawase),
            None => Ok(slot.insert(Self::new(renderer)?)),
        }
    }
    pub fn new(renderer: &mut GlesRenderer) -> Result<Self, GlesError> {
        Ok(Self {
            program: renderer.compile_offscreen_texture_shader(
                include_str!("../assets/shaders/bms/kawase.frag"),
                &[
                    UniformName::new("original", UniformType::_1i),
                    UniformName::new("original_opaque", UniformType::_1i),
                    UniformName::new("fraction", UniformType::_1f),
                    UniformName::new("texel", UniformType::_2f),
                    UniformName::new("pass_kind", UniformType::_1i),
                ],
            )?,
            output: None,
            levels: Vec::new(),
            fractional: Vec::new(),
        })
    }

    fn compile_output(renderer: &mut GlesRenderer) -> Result<GlesTexProgram, GlesError> {
        renderer.compile_offscreen_texture_shader(
            concat!(
                include_str!("../assets/shaders/bms/blend-header.glsl"),
                include_str!("../assets/shaders/bms/corner-mask.glsl"),
                include_str!("../assets/shaders/bms/kawase-output.frag")
            ),
            &[
                "original",
                "original_opaque",
                "corners_top",
                "corners_bottom",
                "straight_corners",
            ]
            .map(|n| UniformName::new(n, UniformType::_1i))
            .into_iter()
            .chain([UniformName::new("texel", UniformType::_2f)])
            .chain(
                [
                    "level_blend",
                    "brightness",
                    "opacity_factor",
                    "radius",
                    "width",
                    "height",
                    "clip_x0",
                    "clip_y0",
                    "clip_width",
                    "clip_height",
                ]
                .map(|n| UniformName::new(n, UniformType::_1f)),
            )
            .collect::<Vec<_>>(),
        )
    }

    pub fn render(
        &mut self,
        renderer: &mut GlesRenderer,
        source: &GlesTexture,
        target: &mut GlesTexture,
        radius: f32,
    ) -> Result<(), GlesError> {
        let (input, blend) = self.pyramid(renderer, source, radius)?;
        if blend < 1. {
            bind_original(renderer, source)?;
            draw_pass(
                renderer,
                &self.program,
                &input,
                target,
                &[
                    Uniform::new("pass_kind", 4i32),
                    Uniform::new(
                        "texel",
                        [1. / input.width() as f32, 1. / input.height() as f32],
                    ),
                    Uniform::new("original", 1i32),
                    original_opacity(source),
                    Uniform::new("fraction", blend),
                ],
            )
        } else {
            draw(renderer, &self.program, &input, target, 2)
        }
    }

    pub fn render_stage(
        &mut self,
        renderer: &mut GlesRenderer,
        source: &GlesTexture,
        target: &mut GlesTexture,
        p: &crate::pipeline::DualKawaseBlur,
        bounds: (i32, i32, i32, i32),
        output_scale: f32,
    ) -> Result<(), GlesError> {
        let radius = if p.opacity_factor == 0. {
            0.
        } else {
            p.unscaled_radius * output_scale
        };
        let (input, blend) = self.pyramid(renderer, source, radius)?;
        // Only an ordered Dual Kawase stage applies brightness, opacity and corners.
        let output = match &mut self.output {
            Some(program) => program,
            slot @ None => slot.insert(Self::compile_output(renderer)?),
        };
        bind_original(renderer, source)?;
        draw_pass(
            renderer,
            output,
            &input,
            target,
            &[
                Uniform::new("original", 1i32),
                original_opacity(source),
                Uniform::new("level_blend", blend),
                Uniform::new("texel", [1. / input.width() as f32, 1. / input.height() as f32]),
                Uniform::new("brightness", p.brightness),
                Uniform::new("opacity_factor", p.opacity_factor),
                Uniform::new("width", target.width() as f32),
                Uniform::new("height", target.height() as f32),
                Uniform::new("clip_x0", bounds.0 as f32),
                Uniform::new("clip_y0", bounds.1 as f32),
                Uniform::new("clip_width", bounds.2 as f32),
                Uniform::new("clip_height", bounds.3 as f32),
                Uniform::new("radius", if p.rounded() { p.corner_radius * output_scale } else { 0. }),
                Uniform::new("corners_top", i32::from(p.corners_top)),
                Uniform::new("corners_bottom", i32::from(p.corners_bottom)),
                Uniform::new("straight_corners", i32::from(p.straight_corners)),
            ],
        )
    }
    fn pyramid(
        &mut self,
        renderer: &mut GlesRenderer,
        source: &GlesTexture,
        radius: f32,
    ) -> Result<(GlesTexture, f32), GlesError> {
        if radius == 0. {
            return Ok((source.clone(), 1.));
        }
        let (count, blend) = configuration(radius);
        let mut input = source.clone();
        for i in 0..count {
            if i == self.levels.len() {
                let size = input.size();
                self.levels.push(renderer.create_buffer(
                    Fourcc::Abgr8888,
                    ((size.w + 1) / 2, (size.h + 1) / 2).into(),
                )?);
                self.fractional.push(None);
            }
            draw(renderer, &self.program, &input, &mut self.levels[i], 0)?;
            input = self.levels[i].clone();
        }
        for i in (0..count - 1).rev() {
            // The existing destination holds the unblurred parent for the deepest fractional level.
            let alpha = if i == count - 2 { blend } else { 1. };
            if alpha < 1. {
                // Read the unfiltered parent separately; linear interpolation also preserves translucent pixels.
                let parent = &self.levels[i];
                let target = match &mut self.fractional[i] {
                    Some(texture) => texture,
                    slot => slot.insert(renderer.create_buffer(Fourcc::Abgr8888, parent.size())?),
                };
                bind_original(renderer, parent)?;
                draw_pass(
                    renderer,
                    &self.program,
                    &input,
                    target,
                    &[
                        Uniform::new(
                            "texel",
                            [1. / input.width() as f32, 1. / input.height() as f32],
                        ),
                        Uniform::new("pass_kind", 3i32),
                        Uniform::new("original", 1i32),
                        original_opacity(parent),
                        Uniform::new("fraction", alpha),
                    ],
                )?;
                std::mem::swap(&mut self.levels[i], target);
            } else {
                draw(renderer, &self.program, &input, &mut self.levels[i], 1)?;
            }
            input = self.levels[i].clone();
        }
        Ok((input, if count == 1 { blend } else { 1. }))
    }
}

fn draw(
    renderer: &mut GlesRenderer,
    program: &GlesTexProgram,
    source: &GlesTexture,
    target: &mut GlesTexture,
    kind: i32,
) -> Result<(), GlesError> {
    draw_pass(
        renderer,
        program,
        source,
        target,
        &[
            Uniform::new("pass_kind", kind),
            Uniform::new("original", 0i32),
            Uniform::new(
                "texel",
                [1. / source.width() as f32, 1. / source.height() as f32],
            ),
        ],
    )
}
fn original_opacity(texture: &GlesTexture) -> Uniform<'static> {
    let opaque = texture.format().is_some_and(|f| !smithay::backend::allocator::format::has_alpha(f));
    Uniform::new("original_opaque", i32::from(opaque))
}

fn bind_original(renderer: &mut GlesRenderer, source: &GlesTexture) -> Result<(), GlesError> {
    renderer.with_context(|gl| unsafe {
        gl.ActiveTexture(ffi::TEXTURE1);
        gl.BindTexture(ffi::TEXTURE_2D, source.tex_id());
        gl.ActiveTexture(ffi::TEXTURE0);
    })
}
fn draw_pass(
    renderer: &mut GlesRenderer,
    program: &GlesTexProgram,
    source: &GlesTexture,
    target: &mut GlesTexture,
    uniforms: &[Uniform<'_>],
) -> Result<(), GlesError> {
    let size = target.size();
    let dim = (size.w, size.h).into();
    let rect = Rectangle::from_size(dim);
    let src = Rectangle::from_size(source.size().to_f64());
    let mut fb = renderer.bind(target)?;
    let mut frame = renderer.render(&mut fb, dim, Transform::Normal)?;
    frame.render_texture_from_to(
        source,
        src,
        rect,
        &[rect],
        std::slice::from_ref(&rect),
        Transform::Normal,
        1.,
        Some(program),
        uniforms,
    )?;
    drop(frame.finish()?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_level_reconstructs_requested_variance() {
        for radius in 0..=200 {
            let (passes, blend) = configuration(radius as f32);
            let variance = if passes == 1 {
                1.5 * blend
            } else {
                let previous: f32 = (0..passes - 2).map(|n| 10. * 4f32.powi(n as i32)).sum();
                1.5 + previous + 10. * 4f32.powi(passes as i32 - 2) * blend
            };
            assert!((0. ..=1.).contains(&blend));
            assert!((variance - (radius as f32 / 4.).powi(2)).abs() < 0.001);
        }
    }
    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn odd_sized_pyramid_preserves_orientation_and_dc_gain() {
        use smithay::backend::{
            egl::{EGLContext, EGLDevice, EGLDisplay},
            renderer::{ExportMem, ImportMem},
        };
        let mut gpu = EGLDevice::enumerate()
            .unwrap()
            .find_map(|device| {
                let display = unsafe { EGLDisplay::new(device) }.ok()?;
                let context = EGLContext::new(&display).ok()?;
                unsafe { GlesRenderer::new(context) }.ok()
            })
            .expect("an EGL device");
        let (w, h) = (73, 51);
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&[
                    if (x + y) % 2 == 0 { 0 } else { 255 },
                    if y < h / 2 { 20 } else { 180 },
                    98,
                    255,
                ]);
            }
        }
        let input = gpu
            .import_memory(&pixels, Fourcc::Abgr8888, (w, h).into(), false)
            .unwrap();
        let mut output = gpu.create_buffer(Fourcc::Abgr8888, (w, h).into()).unwrap();
        let mut kernel = Kawase::new(&mut gpu).unwrap();
        let mut snapshots = Vec::new();
        for radius in [0., 1., 20., 200., 20.] {
            kernel
                .render(&mut gpu, &input, &mut output, radius)
                .unwrap();
            let mapping = gpu
                .copy_texture(
                    &output,
                    Rectangle::from_size((w, h).into()),
                    Fourcc::Abgr8888,
                )
                .unwrap();
            let rgba = gpu.map_texture(&mapping).unwrap().to_vec();
            assert!(rgba.chunks_exact(4).all(|p| p[2] == 98 && p[3] == 255));
            snapshots.push(rgba);
        }
        assert!(kernel.output.is_none());
        assert_eq!(snapshots[0], pixels);
        assert_ne!(snapshots[0], snapshots[1]);
        assert_ne!(snapshots[2], snapshots[3]);
        assert_eq!(snapshots[2], snapshots[4]);
        for (radius, rgba) in [0., 1., 20., 200., 20.].into_iter().zip(snapshots) {
            let expected = reference_red((w as usize, h as usize), &pixels, radius);
            let error = expected
                .iter()
                .zip(rgba.chunks_exact(4))
                .map(|(a, p)| (*a - p[0] as f32).abs())
                .fold(0., f32::max);
            assert!(
                error <= 3.,
                "radius {radius}: maximum channel error {error}"
            );
        }
        // XRGB retains four bytes of storage. Both samplers must ignore its X byte.
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 63;
        }
        let opaque = gpu.import_memory(&pixels, Fourcc::Xbgr8888, (w, h).into(), false).unwrap();
        for radius in [0., 2., 20.] {
            kernel.render(&mut gpu, &opaque, &mut output, radius).unwrap();
            let region = Rectangle::from_size((w, h).into());
            let read = gpu.copy_texture(&output, region, Fourcc::Abgr8888).unwrap();
            assert!(gpu.map_texture(&read).unwrap().chunks_exact(4).all(|p| p[3] == 255));
            let options = crate::pipeline::DualKawaseBlur {
                unscaled_radius: radius, corner_radius: 0., opacity_factor: 0.65, ..Default::default()
            };
            kernel.render_stage(&mut gpu, &opaque, &mut output, &options, (0, 0, w, h), 1.).unwrap();
            let read = gpu.copy_texture(&output, region, Fourcc::Abgr8888).unwrap();
            assert!(gpu.map_texture(&read).unwrap().chunks_exact(4).all(|p| p[3] == 255));
        }
        kernel.clear_targets();
        assert!(kernel.output.is_some());
        // Broad translucent bands distinguish the sampling footprint at each
        // output scale and expose source-over in place of premultiplied interpolation.
        for (index, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let (x, y) = (index % w as usize, index / w as usize);
            let a = if (x / 11 + y / 17) % 2 == 0 { 36 } else { 182 };
            pixel.copy_from_slice(&[a, 0, 0, a]);
        }
        let input = gpu
            .import_memory(&pixels, Fourcc::Abgr8888, (w, h).into(), false)
            .unwrap();
        for (radius, scale) in [(2., 1.), (17., 1.25), (80., 0.75), (17., 2.)] {
            let p = crate::pipeline::DualKawaseBlur {
                unscaled_radius: radius,
                brightness: 0.37,
                opacity_factor: 0.65,
                ..Default::default()
            };
            kernel
                .render_stage(&mut gpu, &input, &mut output, &p, (0, 0, w, h), scale)
                .unwrap();
            let mapping = gpu
                .copy_texture(
                    &output,
                    Rectangle::from_size((w, h).into()),
                    Fourcc::Abgr8888,
                )
                .unwrap();
            let result = gpu.map_texture(&mapping).unwrap();
            let expected = reference_red((w as usize, h as usize), &pixels, radius * scale);
            let mut error = [0_f32; 2];
            for ((out, source), blurred) in result.chunks_exact(4).zip(pixels.chunks_exact(4)).zip(expected) {
                let mix = |filtered: f32| source[0] as f32 * (1. - p.opacity_factor) + filtered * p.opacity_factor;
                error[0] = error[0].max((out[0] as f32 - mix(blurred * p.brightness)).abs());
                error[1] = error[1].max((out[3] as f32 - mix(blurred)).abs());
            }
            assert!(error.into_iter().all(|e| e <= 3.),
                "radius {radius} at scale {scale}: maximum red/alpha errors {error:?}");
        }
    }

    // Independent, texel-centered bilinear reference. Intermediate RGBA8 targets quantize each pass.
    fn reference_red(size: (usize, usize), rgba: &[u8], radius: f32) -> Vec<f32> {
        type Image = (usize, usize, Vec<f32>);
        fn resample(source: &Image, size: (usize, usize), taps: &[(f32, f32, f32)]) -> Image {
            let (w, h, ref pixels) = *source;
            let mut output = Vec::new();
            for y in 0..size.1 {
                for x in 0..size.0 {
                    let u = (x as f32 + 0.5) * w as f32 / size.0 as f32 - 0.5;
                    let v = (y as f32 + 0.5) * h as f32 / size.1 as f32 - 0.5;
                    let mut sum = 0.;
                    for &(dx, dy, weight) in taps {
                        let (sx, sy) = (
                            (u + dx).clamp(0., (w - 1) as f32),
                            (v + dy).clamp(0., (h - 1) as f32),
                        );
                        let (a, b) = (sx.floor() as usize, sy.floor() as usize);
                        let (c, d) = ((a + 1).min(w - 1), (b + 1).min(h - 1));
                        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
                        sum += weight
                            * mix(
                                mix(pixels[b * w + a], pixels[b * w + c], sx.fract()),
                                mix(pixels[d * w + a], pixels[d * w + c], sx.fract()),
                                sy.fract(),
                            );
                    }
                    output.push(sum);
                }
            }
            (size.0, size.1, output)
        }
        let (count, blend) = configuration(radius);
        let mut pyramid = vec![(
            size.0,
            size.1,
            rgba.chunks_exact(4).map(|p| p[0] as f32).collect(),
        )];
        let down = [
            (0., 0., 0.5),
            (-1., -1., 0.125),
            (1., 1., 0.125),
            (-1., 1., 0.125),
            (1., -1., 0.125),
        ];
        let up = [
            (-0.5, -0.5, 0.25),
            (0.5, 0.5, 0.25),
            (-0.5, 0.5, 0.25),
            (0.5, -0.5, 0.25),
        ];
        for _ in 0..count {
            let parent = pyramid.last().unwrap();
            let mut next = resample(parent, (parent.0.div_ceil(2), parent.1.div_ceil(2)), &down);
            next.2.iter_mut().for_each(|p| *p = p.round());
            pyramid.push(next);
        }
        let mut filtered = pyramid.pop().unwrap();
        for (i, parent) in pyramid.into_iter().rev().enumerate() {
            let taps: &[_] = if i + 1 == count { &[(0., 0., 1.)] } else { &up };
            filtered = resample(&filtered, (parent.0, parent.1), taps);
            let weight = if i == 0 { blend } else { 1. };
            for (val, original) in filtered.2.iter_mut().zip(parent.2) {
                *val = (original + (*val - original) * weight).round();
            }
        }
        filtered.2
    }
}
