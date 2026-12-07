//! GLES programs and ordered passes for native Blur my Shell processing stages.
//! SPDX-License-Identifier: GPL-3.0-only
use crate::pipeline::Stage;
use smithay::backend::renderer::gles::{
    GlesError, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shader {
    Luminosity,
    Noise,
    Wave,
    Corner,
    Refraction,
    Downscale,
    Upscale,
    Derivative,
    Image,
    Color,
    Rgb,
    Hsl,
}

#[derive(Default)]
pub struct Programs(std::collections::HashMap<Shader, GlesTexProgram>);
fn names(values: &[&'static str]) -> Vec<UniformName<'static>> {
    values
        .iter()
        .map(|name| UniformName::new(*name, UniformType::_1f))
        .collect()
}
macro_rules! blend_shader {
    ($parameters:literal, $body:literal) => {
        concat!(
            include_str!("../assets/shaders/bms/blend-header.glsl"),
            $parameters,
            include_str!("../assets/shaders/bms/blend.glsl"),
            include_str!($body)
        )
    };
}
impl Shader {
    fn compile(self, renderer: &mut GlesRenderer) -> Result<GlesTexProgram, GlesError> {
        match self {
            Self::Luminosity => renderer.compile_offscreen_texture_shader(
                include_str!("../assets/shaders/bms/luminosity.frag"),
                &names(&[
                    "brightness_shift",
                    "brightness_multiplicator",
                    "contrast",
                    "contrast_center",
                    "saturation_multiplicator",
                    "opacity_factor",
                ]),
            ),
            Self::Noise => renderer.compile_offscreen_texture_shader(
                include_str!("../assets/shaders/bms/noise.frag"),
                &names(&["noise", "lightness", "opacity_factor"]),
            ),
            Self::Wave => {
                let mut wave_names = names(&[
                    "width",
                    "height",
                    "surface_max_size",
                    "clip_x0",
                    "clip_y0",
                    "clip_width",
                    "clip_height",
                    "frequency",
                    "amplitude",
                    "vapor_speed",
                    "grain",
                    "zoom",
                    "dispersion",
                    "saturation",
                    "brightness",
                    "time",
                ]);
                wave_names.extend(
                    ["octaves", "vapor_octaves"]
                        .map(|name| UniformName::new(name, UniformType::_1i)),
                );
                renderer.compile_offscreen_texture_shader(
                    include_str!("../assets/shaders/bms/wave.frag"),
                    &wave_names,
                )
            }
            Self::Corner => {
                let mut corner = names(&[
                    "width",
                    "height",
                    "clip_x0",
                    "clip_y0",
                    "clip_width",
                    "clip_height",
                    "radius",
                ]);
                corner.extend(
                    ["corners_top", "corners_bottom", "straight_corners"]
                        .map(|name| UniformName::new(name, UniformType::_1i)),
                );
                renderer.compile_offscreen_texture_shader(
                    concat!(
                        include_str!("../assets/shaders/bms/blend-header.glsl"),
                        include_str!("../assets/shaders/bms/corner-mask.glsl"),
                        include_str!("../assets/shaders/bms/corner.frag")
                    ),
                    &corner,
                )
            }
            Self::Refraction => {
                let mut glass = names(&[
                    "width",
                    "height",
                    "strength",
                    "edge_size",
                    "falloff",
                    "refraction_style",
                    "corner_radius",
                    "rim_width",
                    "reach",
                    "rgb_fringing",
                    "gloss",
                    "fresnel_angle",
                    "fresnel_width",
                    "specular_strength",
                    "edge_shadow",
                    "edge_glow",
                    "glass_tint",
                    "tint_r",
                    "tint_g",
                    "tint_b",
                    "tint_a",
                    "backdrop_zoom",
                    "shadow",
                    "opacity_factor",
                    "clip_x0",
                    "clip_y0",
                    "clip_width",
                    "clip_height",
                    "scale_factor",
                ]);
                glass.extend(
                    [
                        "corners_top",
                        "corners_bottom",
                        "fresnel_two_sided",
                        "texture_repeat",
                    ]
                    .map(|name| UniformName::new(name, UniformType::_1i)),
                );
                renderer.compile_offscreen_texture_shader(
                    include_str!("../assets/shaders/bms/refraction.frag"),
                    &glass,
                )
            }
            Self::Downscale => {
                let mut scale_names = vec![
                    UniformName::new("size", UniformType::_2f),
                    UniformName::new("factor", UniformType::_1i),
                    UniformName::new("opacity_factor", UniformType::_1f),
                ];
                scale_names.push(UniformName::new("mode", UniformType::_1i));
                renderer.compile_offscreen_texture_shader(
                    include_str!("../assets/shaders/bms/downscale.frag"),
                    &scale_names,
                )
            }
            Self::Upscale => {
                let scale_names = vec![
                    UniformName::new("size", UniformType::_2f),
                    UniformName::new("factor", UniformType::_1i),
                    UniformName::new("opacity_factor", UniformType::_1f),
                ];
                renderer.compile_offscreen_texture_shader(
                    include_str!("../assets/shaders/bms/upscale.frag"),
                    &scale_names,
                )
            }
            Self::Derivative => renderer.compile_offscreen_texture_shader(
                include_str!("../assets/shaders/bms/derivative.frag"),
                &[
                    UniformName::new("operation", UniformType::_1i),
                    UniformName::new("width", UniformType::_1f),
                    UniformName::new("height", UniformType::_1f),
                    UniformName::new("opacity_factor", UniformType::_1f),
                ],
            ),
            Self::Image => renderer.compile_offscreen_texture_shader(
                blend_shader!("uniform int mode;\n", "../assets/shaders/bms/image.frag"),
                &[
                    UniformName::new("overlay_image", UniformType::_1i),
                    UniformName::new("mode", UniformType::_1i),
                    UniformName::new("image_mode", UniformType::_1i),
                    UniformName::new("amount", UniformType::_1f),
                    UniformName::new("output_size", UniformType::_2f),
                    UniformName::new("image_size", UniformType::_2f),
                    UniformName::new("texture_size", UniformType::_2f),
                ],
            ),
            Self::Color => {
                let mut color_names = names(&["red", "green", "blue", "blend", "opacity_factor"]);
                color_names.push(UniformName::new("mode", UniformType::_1i));
                renderer.compile_offscreen_texture_shader(
                    blend_shader!("uniform int mode;\n", "../assets/shaders/bms/color.frag"),
                    &color_names,
                )
            }
            Self::Rgb => renderer.compile_offscreen_texture_shader(
                include_str!("../assets/shaders/bms/rgb_to_hsl.frag"),
                &names(&["opacity_factor"]),
            ),
            Self::Hsl => renderer.compile_offscreen_texture_shader(
                include_str!("../assets/shaders/bms/hsl_to_rgb.frag"),
                &names(&["opacity_factor"]),
            ),
        }
    }
}
impl Programs {
    pub fn get(
        &mut self,
        renderer: &mut GlesRenderer,
        shader: Shader,
    ) -> Result<&GlesTexProgram, GlesError> {
        use std::collections::hash_map::Entry;
        Ok(match self.0.entry(shader) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => slot.insert(shader.compile(renderer)?),
        })
    }
    pub fn passes(
        stage: &Stage,
        size: (i32, i32),
        bounds: (i32, i32, i32, i32),
        output_scale: f32,
        motion: (f32, f32),
        image: Option<&crate::image_effect::Overlay>,
    ) -> impl Iterator<Item = (Shader, Vec<Uniform<'static>>)> {
        let scale = |factor: i32, opacity: f32, mode: Option<i32>| {
            let mut uniforms = vec![
                Uniform::new("size", [size.0 as f32, size.1 as f32]),
                Uniform::new("factor", factor),
                Uniform::new("opacity_factor", opacity),
            ];
            if let Some(mode) = mode {
                uniforms.push(Uniform::new("mode", mode));
                (Shader::Downscale, uniforms)
            } else {
                (Shader::Upscale, uniforms)
            }
        };
        let mut second = None;
        let first = match stage {
            Stage::DualKawaseBlur(_) => return None.into_iter().chain(None),
            Stage::Corner(p) => (
                Shader::Corner,
                vec![
                    Uniform::new("width", size.0 as f32),
                    Uniform::new("height", size.1 as f32),
                    Uniform::new("clip_x0", bounds.0 as f32),
                    Uniform::new("clip_y0", bounds.1 as f32),
                    Uniform::new("clip_width", bounds.2 as f32),
                    Uniform::new("clip_height", bounds.3 as f32),
                    Uniform::new("radius", p.radius * output_scale),
                    Uniform::new("corners_top", i32::from(p.corners_top)),
                    Uniform::new("corners_bottom", i32::from(p.corners_bottom)),
                    Uniform::new("straight_corners", i32::from(p.straight_corners)),
                ],
            ),
            Stage::Refraction(p) => {
                let max_edge = (bounds.2.min(bounds.3) as f32 * 0.5).max(1.);
                (
                    Shader::Refraction,
                    vec![
                        Uniform::new("width", size.0 as f32),
                        Uniform::new("height", size.1 as f32),
                        Uniform::new("strength", p.strength),
                        Uniform::new("edge_size", (p.edge_size * output_scale).min(max_edge)),
                        Uniform::new("falloff", p.falloff),
                        Uniform::new("refraction_style", p.refraction_style),
                        Uniform::new("corner_radius", (p.corner_radius * output_scale).min(max_edge)),
                        Uniform::new("rim_width", p.rim_width),
                        Uniform::new("reach", (p.reach * output_scale).min(max_edge)),
                        Uniform::new("rgb_fringing", p.rgb_fringing),
                        Uniform::new("gloss", p.gloss),
                        Uniform::new("fresnel_angle", (p.fresnel_angle + 90.).to_radians()),
                        Uniform::new("fresnel_width", p.fresnel_width),
                        Uniform::new("specular_strength", p.specular_strength),
                        Uniform::new("edge_shadow", p.edge_shadow),
                        Uniform::new("edge_glow", p.edge_glow),
                        Uniform::new("glass_tint", p.tint),
                        Uniform::new("tint_r", p.tint_color[0]),
                        Uniform::new("tint_g", p.tint_color[1]),
                        Uniform::new("tint_b", p.tint_color[2]),
                        Uniform::new("tint_a", p.tint_color[3]),
                        Uniform::new("backdrop_zoom", p.backdrop_zoom),
                        Uniform::new("shadow", p.shadow),
                        Uniform::new("opacity_factor", p.opacity_factor),
                        Uniform::new("clip_x0", bounds.0 as f32),
                        Uniform::new("clip_y0", bounds.1 as f32),
                        Uniform::new("clip_width", bounds.2 as f32),
                        Uniform::new("clip_height", bounds.3 as f32),
                        Uniform::new("scale_factor", output_scale),
                        Uniform::new("corners_top", i32::from(p.corners_top)),
                        Uniform::new("corners_bottom", i32::from(p.corners_bottom)),
                        Uniform::new("fresnel_two_sided", i32::from(p.fresnel_two_sided)),
                        Uniform::new("texture_repeat", p.texture_repeat),
                    ],
                )
            }
            Stage::Wave(p) => (
                Shader::Wave,
                vec![
                    Uniform::new("width", size.0 as f32),
                    Uniform::new("height", size.1 as f32),
                    Uniform::new("clip_x0", bounds.0 as f32),
                    Uniform::new("clip_y0", bounds.1 as f32),
                    Uniform::new("clip_width", bounds.2 as f32),
                    Uniform::new("clip_height", bounds.3 as f32),
                    Uniform::new("time", motion.0),
                    Uniform::new("surface_max_size", motion.1),
                    Uniform::new("frequency", p.frequency / 100.),
                    Uniform::new("amplitude", p.amplitude / 100.),
                    Uniform::new("octaves", p.octaves),
                    Uniform::new("vapor_octaves", p.vapor_octaves),
                    Uniform::new("vapor_speed", p.vapor_speed),
                    Uniform::new("zoom", p.zoom),
                    Uniform::new("grain", p.grain / 100.),
                    Uniform::new("dispersion", p.dispersion / 100.),
                    Uniform::new("saturation", p.saturation),
                    Uniform::new("brightness", p.brightness),
                ],
            ),
            Stage::Pixelize(p) => {
                second = Some(scale(p.factor, p.opacity_factor, None));
                scale(p.factor, p.opacity_factor, Some(p.downsampling_mode))
            }
            Stage::Downscale(p) => scale(p.divider, p.opacity_factor, Some(p.downsampling_mode)),
            Stage::Upscale(p) => scale(p.factor, p.opacity_factor, None),
            Stage::Luminosity(p) => (
                Shader::Luminosity,
                vec![
                    Uniform::new("brightness_shift", p.brightness_shift),
                    Uniform::new("brightness_multiplicator", p.brightness_multiplicator),
                    Uniform::new("contrast", p.contrast),
                    Uniform::new("contrast_center", p.contrast_center),
                    Uniform::new("saturation_multiplicator", p.saturation_multiplicator),
                    Uniform::new("opacity_factor", p.opacity_factor),
                ],
            ),
            Stage::Derivative(p) => (
                Shader::Derivative,
                vec![
                    Uniform::new("operation", p.operation),
                    Uniform::new("width", size.0 as f32),
                    Uniform::new("height", size.1 as f32),
                    Uniform::new("opacity_factor", p.opacity_factor),
                ],
            ),
            Stage::Noise(p) => (
                Shader::Noise,
                vec![
                    Uniform::new("noise", p.noise),
                    Uniform::new("lightness", p.lightness),
                    Uniform::new("opacity_factor", p.opacity_factor),
                ],
            ),
            Stage::Image(p) => {
                let image = image.expect("image pass requires a loaded overlay");
                use smithay::backend::renderer::Texture;
                (
                    Shader::Image,
                    vec![
                        Uniform::new("overlay_image", 1i32),
                        Uniform::new("mode", p.blend_mode),
                        Uniform::new("image_mode", p.image_mode),
                        Uniform::new("amount", p.opacity_factor * p.blend),
                        // Upstream maps image tiles in stage coordinates, independent of framebuffer density.
                        Uniform::new("output_size", [size.0 as f32 / output_scale, size.1 as f32 / output_scale]),
                        Uniform::new("image_size", image.original),
                        Uniform::new(
                            "texture_size",
                            [image.texture.width() as f32, image.texture.height() as f32],
                        ),
                    ],
                )
            }
            Stage::Color(p) => (
                Shader::Color,
                vec![
                    Uniform::new("red", p.color[0]),
                    Uniform::new("green", p.color[1]),
                    Uniform::new("blue", p.color[2]),
                    Uniform::new("blend", p.color[3]),
                    Uniform::new("mode", p.blend_mode),
                    Uniform::new("opacity_factor", p.opacity_factor),
                ],
            ),
            Stage::RgbToHsl(p) => (
                Shader::Rgb,
                vec![Uniform::new("opacity_factor", p.opacity_factor)],
            ),
            Stage::HslToRgb(p) => (
                Shader::Hsl,
                vec![Uniform::new("opacity_factor", p.opacity_factor)],
            ),
        };
        Some(first).into_iter().chain(second)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn shaders_compile_individually_and_reuse_cached_programs() {
        use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
        let mut renderer = EGLDevice::enumerate()
            .unwrap()
            .find_map(|device| {
                let display = unsafe { EGLDisplay::new(device) }.ok()?;
                let context = EGLContext::new(&display).ok()?;
                unsafe { GlesRenderer::new(context) }.ok()
            })
            .expect("GLES device");
        let mut programs = Programs::default();
        for (i, shader) in [
            Shader::Noise,
            Shader::Wave,
            Shader::Corner,
            Shader::Refraction,
            Shader::Downscale,
            Shader::Upscale,
            Shader::Luminosity,
            Shader::Derivative,
            Shader::Image,
            Shader::Color,
            Shader::Rgb,
            Shader::Hsl,
        ]
        .into_iter()
        .enumerate()
        {
            programs.get(&mut renderer, shader).unwrap();
            programs.get(&mut renderer, shader).unwrap();
            assert_eq!(programs.0.len(), i + 1);
        }
    }
}
