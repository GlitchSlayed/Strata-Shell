//! Display-only adjustments applied after screenshot capture.
use crate::output_damage::Region;
use smithay::backend::renderer::gles::{GlesError, GlesFrame, ffi};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OutputColor {
    brightness: u8,
    kelvin: Option<u16>,
}

impl OutputColor {
    pub fn new(brightness: u8, kelvin: Option<u16>) -> Self {
        Self {
            brightness: brightness.min(100),
            kelvin: kelvin.filter(|&k| k < 6500),
        }
    }

    pub fn active(self) -> bool {
        self.kelvin.is_some() || self.brightness < 100
    }

    pub(crate) fn gains(self) -> Option<[f32; 4]> {
        self.kelvin.map(strata_shell::night_light::gains)
    }

    pub(crate) fn dim(self) -> Option<[f32; 4]> {
        (self.brightness < 100).then(|| [0., 0., 0., 1. - f32::from(self.brightness) / 100.])
    }

    /// Every pixel in repair was freshly drawn from the unadjusted scene.
    /// Untouched pixels in a recycled output buffer already carry the adjustment.
    pub fn draw(
        self,
        frame: &mut GlesFrame<'_, '_>,
        output: Region,
        repair: &[Region],
    ) -> Result<(), GlesError> {
        if let Some(gains) = self.gains() {
            // The inherent solid draw keeps blending enabled even for opaque colors.
            frame.with_context(|gl| unsafe { gl.BlendFunc(ffi::ZERO, ffi::SRC_COLOR) })?;
            let drawn = frame.draw_solid(output, repair, gains.into());
            frame.with_context(|gl| unsafe { gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA) })?;
            drawn?;
        }
        if let Some(dim) = self.dim() {
            frame.draw_solid(output, repair, dim.into())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_white_points_and_brightness_share_the_same_view() {
        let neutral = OutputColor::new(100, None);
        assert!(!neutral.active());
        assert_eq!(neutral, OutputColor::new(100, Some(6500)));
        assert_eq!(neutral, OutputColor::new(110, Some(7000)));
        assert_ne!(neutral, OutputColor::new(95, None));
        assert_ne!(neutral, OutputColor::new(100, Some(4000)));
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn recycled_color_buffers_match_full_redraw_during_level_changes() {
        use crate::output_damage::{DamageHistory, DamageSet};
        use smithay::{
            backend::{
                allocator::Fourcc,
                egl::{EGLContext, EGLDevice, EGLDisplay},
                renderer::{
                    Bind, ExportMem, Frame, Offscreen, Renderer,
                    gles::{GlesRenderer, GlesTexture},
                },
            },
            utils::{Rectangle, Transform},
        };
        let mut gpu = EGLDevice::enumerate()
            .unwrap()
            .find_map(|device| {
                let display = unsafe { EGLDisplay::new(device) }.ok()?;
                let context = EGLContext::new(&display).ok()?;
                unsafe { GlesRenderer::new(context) }.ok()
            })
            .expect("GLES device");

        let whole = Region::from_size((37, 19).into());
        let patches = [
            Region::new((2, 5).into(), (7, 9).into()),
            Region::new((25, 2).into(), (8, 7).into()),
        ];
        let texture = |gpu: &mut GlesRenderer| -> GlesTexture {
            gpu.create_buffer(Fourcc::Abgr8888, (37, 19).into())
                .unwrap()
        };
        let paint = |gpu: &mut GlesRenderer,
                     target: &mut GlesTexture,
                     color: OutputColor,
                     repair: &DamageSet,
                     visible: [bool; 2]| {
            let mut fb = gpu.bind(target).unwrap();
            let mut frame = gpu
                .render(&mut fb, whole.size, Transform::Flipped180)
                .unwrap();
            frame
                .draw_solid(whole, repair.as_slice(), [0.23, 0.51, 0.82, 1.].into())
                .unwrap();
            for (index, patch) in patches.iter().enumerate() {
                if visible[index] {
                    for r in repair
                        .as_slice()
                        .iter()
                        .filter_map(|r| r.intersection(*patch))
                    {
                        frame
                            .draw_solid(whole, &[r], [0.73, 0.11, 0.36, 1.].into())
                            .unwrap();
                    }
                }
            }
            color.draw(&mut frame, whole, repair.as_slice()).unwrap();
            drop(frame.finish().unwrap());
        };
        let pixels = |gpu: &mut GlesRenderer, texture: &GlesTexture| {
            let map = gpu
                .copy_texture(
                    texture,
                    Rectangle::from_size((37, 19).into()),
                    Fourcc::Abgr8888,
                )
                .unwrap();
            gpu.map_texture(&map).unwrap().to_vec()
        };
        let mut reference = texture(&mut gpu);
        for buffers in 1..=5 {
            let mut swapchain: Vec<_> = (0..buffers).map(|_| texture(&mut gpu)).collect();
            let mut history = DamageHistory::default();
            let mut previous = None;
            let mut visible = [false; 2];
            for i in 0..30 {
                let color = match i / 6 {
                    0 => OutputColor::new(100, Some(3000)),
                    1 => OutputColor::new(55, Some(3000)),
                    2 => OutputColor::new(55, Some(4500)),
                    3 => OutputColor::new(55, None),
                    _ => OutputColor::new(100, None),
                };
                let patch = i % patches.len();
                visible[patch] = !visible[patch];
                let changed = if previous == Some(color) {
                    patches[patch]
                } else {
                    whole
                }
                .into();
                let age = (i >= buffers && i != 17).then_some(buffers);
                let repair = history.repair(&changed, age, whole);
                let buffer = &mut swapchain[i % buffers];
                paint(&mut gpu, buffer, color, &repair, visible);
                paint(&mut gpu, &mut reference, color, &whole.into(), visible);
                assert!(
                    pixels(&mut gpu, buffer) == pixels(&mut gpu, &reference),
                    "frame {i}, {buffers} buffers"
                );
                history.presented(changed);
                previous = Some(color);
            }
        }
    }
}
