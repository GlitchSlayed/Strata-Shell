//! Native, serializable Blur my Shell effect parameters (GPL-3.0-only).
//! Parameter names/defaults follow the pinned upstream shaders.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "params", rename_all = "snake_case")]
pub enum Stage {
    DualKawaseBlur(DualKawaseBlur),
    Luminosity(Luminosity),
    Noise(Noise),
    Derivative(Derivative),
    Pixelize(Pixelize),
    Wave(Wave),
    Refraction(Refraction),
    Corner(Corner),
    Downscale(Downscale),
    Upscale(Upscale),
    Image(Image),
    Color(Color),
    RgbToHsl(Opacity),
    HslToRgb(Opacity),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DualKawaseBlur {
    pub unscaled_radius: f32,
    pub brightness: f32,
    pub opacity_factor: f32,
    pub corner_radius: f32,
    pub corners_top: bool,
    pub corners_bottom: bool,
    pub straight_corners: bool,
}
impl Default for DualKawaseBlur {
    fn default() -> Self {
        Self {
            unscaled_radius: 30.,
            brightness: 0.6,
            opacity_factor: 1.,
            corner_radius: 0.,
            corners_top: true,
            corners_bottom: true,
            straight_corners: false,
        }
    }
}
impl DualKawaseBlur {
    pub fn rounded(&self) -> bool {
        self.corner_radius > 0.
            && !self.straight_corners
            && (self.corners_top || self.corners_bottom)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Corner {
    pub radius: f32,
    pub corners_top: bool,
    pub corners_bottom: bool,
    pub straight_corners: bool,
}
impl Default for Corner {
    fn default() -> Self {
        Self {
            radius: 12.,
            corners_top: true,
            corners_bottom: true,
            straight_corners: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Refraction {
    pub strength: f32,
    pub blur_radius: f32,
    pub edge_size: f32,
    pub falloff: f32,
    pub refraction_style: f32,
    pub corner_radius: f32,
    pub corners_top: bool,
    pub corners_bottom: bool,
    pub rim_width: f32,
    pub reach: f32,
    pub rgb_fringing: f32,
    pub gloss: f32,
    pub fresnel_angle: f32,
    pub fresnel_width: f32,
    pub fresnel_two_sided: bool,
    pub specular_strength: f32,
    pub edge_shadow: f32,
    pub edge_glow: f32,
    pub tint: f32,
    pub tint_color: [f32; 4],
    pub backdrop_zoom: f32,
    pub shadow: f32,
    pub opacity_factor: f32,
    pub texture_repeat: i32,
}
impl Default for Refraction {
    fn default() -> Self {
        Self {
            strength: 1.,
            blur_radius: 3.,
            edge_size: 32.,
            falloff: 1.25,
            refraction_style: 0.,
            corner_radius: 0.,
            corners_top: true,
            corners_bottom: true,
            rim_width: 4.8,
            reach: 0.,
            rgb_fringing: 0.13,
            gloss: 1.,
            fresnel_angle: 0.,
            fresnel_width: 1.50,
            fresnel_two_sided: true,
            specular_strength: 0.10,
            edge_shadow: 0.7,
            edge_glow: 0.5,
            tint: 0.1,
            tint_color: [0.71373, 0.71373, 0.71373, 1.],
            backdrop_zoom: 1.,
            shadow: 0.3,
            opacity_factor: 1.,
            texture_repeat: 0,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wave {
    pub frequency: f32,
    pub amplitude: f32,
    pub octaves: i32,
    pub vapor_octaves: i32,
    pub vapor_speed: f32,
    pub zoom: f32,
    pub grain: f32,
    pub dispersion: f32,
    pub saturation: f32,
    pub brightness: f32,
    pub flow_animation_enabled: bool,
    pub flow_speed_factor: f32,
    pub resize_duration: u32,
}
impl Default for Wave {
    fn default() -> Self {
        Self {
            frequency: 50.,
            amplitude: 10.,
            octaves: 2,
            vapor_octaves: 4,
            vapor_speed: 1.5,
            zoom: 1.,
            grain: 15.,
            dispersion: 20.,
            saturation: 1.,
            brightness: 1.,
            flow_animation_enabled: true,
            flow_speed_factor: 0.5,
            resize_duration: 1000,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pixelize {
    pub factor: i32,
    pub downsampling_mode: i32,
    pub opacity_factor: f32,
}
impl Default for Pixelize {
    fn default() -> Self {
        Self {
            factor: 8,
            downsampling_mode: 0,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Downscale {
    pub divider: i32,
    pub downsampling_mode: i32,
    pub opacity_factor: f32,
}
impl Default for Downscale {
    fn default() -> Self {
        Self {
            divider: 8,
            downsampling_mode: 0,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Upscale {
    pub factor: i32,
    pub opacity_factor: f32,
}
impl Default for Upscale {
    fn default() -> Self {
        Self {
            factor: 8,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Luminosity {
    pub brightness_shift: f32,
    pub brightness_multiplicator: f32,
    pub contrast: f32,
    pub contrast_center: f32,
    pub saturation_multiplicator: f32,
    pub opacity_factor: f32,
}
impl Default for Luminosity {
    fn default() -> Self {
        Self {
            brightness_shift: 0.,
            brightness_multiplicator: 1.,
            contrast: 1.,
            contrast_center: 0.5,
            saturation_multiplicator: 1.,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Derivative {
    pub operation: i32,
    pub opacity_factor: f32,
}
impl Default for Derivative {
    fn default() -> Self {
        Self {
            operation: 0,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Noise {
    pub noise: f32,
    pub lightness: f32,
    pub opacity_factor: f32,
}
impl Default for Noise {
    fn default() -> Self {
        Self {
            noise: 0.4,
            lightness: 0.4,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Image {
    pub image_path: String,
    pub blend: f32,
    pub blend_mode: i32,
    pub image_mode: i32,
    pub opacity_factor: f32,
}
impl Default for Image {
    fn default() -> Self {
        Self {
            image_path: String::new(),
            blend: 1.,
            blend_mode: 0,
            image_mode: 0,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Color {
    pub color: [f32; 4],
    pub blend_mode: i32,
    pub opacity_factor: f32,
}
impl Default for Color {
    fn default() -> Self {
        Self {
            color: [0., 0., 0., 0.],
            blend_mode: 0,
            opacity_factor: 1.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opacity {
    pub opacity_factor: f32,
}
impl Default for Opacity {
    fn default() -> Self {
        Self { opacity_factor: 1. }
    }
}
impl Stage {
    /// Whether the normalized parameters require a compositor pass.
    pub fn is_active(&self) -> bool {
        match self {
            Self::DualKawaseBlur(p) => p.rounded()
                || (p.opacity_factor > 0. && (p.unscaled_radius > 0. || p.brightness < 1.)),
            Self::Luminosity(p) => p.opacity_factor > 0.,
            Self::Noise(p) => p.opacity_factor > 0. && p.noise > 0. && p.lightness != 1.,
            Self::Derivative(p) => p.opacity_factor > 0.,
            Self::Pixelize(p) => p.opacity_factor > 0. && p.factor > 1,
            Self::Downscale(p) => p.opacity_factor > 0. && p.divider > 1,
            Self::Upscale(p) => p.opacity_factor > 0. && p.factor > 1,
            Self::Image(p) => !p.image_path.is_empty() && p.blend * p.opacity_factor > 0.,
            Self::Color(p) => p.color[3] * p.opacity_factor > 0.,
            Self::RgbToHsl(p) | Self::HslToRgb(p) => p.opacity_factor > 0.,
            // Refraction can still preblur and mask at zero displacement opacity.
            Self::Wave(_) | Self::Corner(_) | Self::Refraction(_) => true,
        }
    }


    pub fn normalize(&mut self) {
        match self {
            Self::Luminosity(p) => {
                p.brightness_shift = p.brightness_shift.clamp(-1., 1.);
                p.brightness_multiplicator = p.brightness_multiplicator.clamp(0., 2.);
                p.contrast = p.contrast.clamp(0., 2.);
                p.contrast_center = p.contrast_center.clamp(0., 1.);
                p.saturation_multiplicator = p.saturation_multiplicator.clamp(0., 2.);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
            }
            Self::Image(p) => {
                p.blend = p.blend.clamp(0., 1.);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
                p.blend_mode = p.blend_mode.clamp(0, 17);
                p.image_mode = p.image_mode.clamp(0, 2);
            }
            Self::DualKawaseBlur(p) => {
                p.unscaled_radius = p.unscaled_radius.clamp(0., 200.);
                p.brightness = p.brightness.clamp(0., 1.);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
                p.corner_radius = p.corner_radius.max(0.);
            }
            Self::Corner(p) => p.radius = p.radius.max(0.),
            Self::Refraction(p) => {
                p.strength = p.strength.clamp(0., 1.);
                p.blur_radius = p.blur_radius.clamp(0., 48.);
                p.edge_size = p.edge_size.clamp(1., 500.);
                p.falloff = p.falloff.clamp(0.25, 20.);
                p.refraction_style = p.refraction_style.clamp(0., 1.);
                p.corner_radius = p.corner_radius.clamp(0., 200.);
                p.rim_width = p.rim_width.clamp(1., 6.5);
                p.reach = p.reach.clamp(0., 500.);
                p.rgb_fringing = p.rgb_fringing.clamp(0., 1.);
                p.gloss = p.gloss.clamp(0., 1.);
                p.fresnel_angle = p.fresnel_angle.clamp(-180., 180.);
                p.fresnel_width = p.fresnel_width.clamp(0.5, 6.);
                p.specular_strength = p.specular_strength.clamp(0., 1.);
                p.edge_shadow = p.edge_shadow.clamp(0., 1.);
                p.edge_glow = p.edge_glow.clamp(0., 1.);
                p.tint = p.tint.clamp(0., 1.);
                p.backdrop_zoom = p.backdrop_zoom.clamp(0.1, 4.);
                p.shadow = p.shadow.clamp(0., 1.);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
                p.texture_repeat = p.texture_repeat.clamp(0, 1);
                for channel in &mut p.tint_color {
                    *channel = channel.clamp(0., 1.);
                }
            }
            Self::Wave(p) => {
                p.frequency = p.frequency.clamp(0., 100.);
                p.amplitude = p.amplitude.clamp(0., 100.);
                p.octaves = p.octaves.clamp(0, 6);
                p.vapor_octaves = p.vapor_octaves.clamp(0, 6);
                p.vapor_speed = p.vapor_speed.clamp(0., 5.);
                p.zoom = p.zoom.clamp(0.5, 2.);
                p.grain = p.grain.clamp(0., 100.);
                p.dispersion = p.dispersion.clamp(0., 100.);
                p.saturation = p.saturation.clamp(0., 2.);
                p.brightness = p.brightness.clamp(0., 2.);
                p.flow_speed_factor = p.flow_speed_factor.clamp(0., 5.);
                p.resize_duration = p.resize_duration.clamp(0, 10000);
            }
            Self::Derivative(p) => {
                p.operation = p.operation.clamp(0, 2);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
            }
            Self::Pixelize(p) => {
                p.factor = p.factor.clamp(1, 50);
                p.downsampling_mode = p.downsampling_mode.clamp(0, 2);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
            }
            Self::Downscale(p) => {
                p.divider = p.divider.clamp(1, 50);
                p.downsampling_mode = p.downsampling_mode.clamp(0, 2);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
            }
            Self::Upscale(p) => {
                p.factor = p.factor.clamp(1, 50);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
            }
            Self::Noise(p) => {
                p.noise = p.noise.clamp(0., 1.);
                p.lightness = p.lightness.clamp(0., 2.);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
            }
            Self::Color(p) => {
                for c in &mut p.color {
                    *c = c.clamp(0., 1.);
                }
                p.blend_mode = p.blend_mode.clamp(0, 17);
                p.opacity_factor = p.opacity_factor.clamp(0., 1.);
            }
            Self::RgbToHsl(p) | Self::HslToRgb(p) => {
                p.opacity_factor = p.opacity_factor.clamp(0., 1.)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_upstream_parameter_names() {
        let mut stage: Stage =
            serde_json::from_str(r#"{"type":"luminosity","params":{"contrast":99}}"#).unwrap();
        stage.normalize();
        if let Stage::Luminosity(p) = stage {
            assert_eq!(p.contrast, 2.);
            assert_eq!(p.brightness_multiplicator, 1.);
        } else {
            panic!();
        }
    }
}
