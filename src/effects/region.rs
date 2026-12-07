//! A filtered backdrop sampled through the shell's rounded rectangle shader.
use super::{
    Fourcc, GlesTexProgram, GlesTexture, Physical, Rectangle, Texture, Transform, Uniform,
};
use smithay::backend::renderer::gles::{GlesError, GlesFrame};

pub(super) struct RegionLayer<'a> {
    pub texture: &'a GlesTexture,
    pub area: Rectangle<i32, Physical>,
    pub radius: f32,
}

impl RegionLayer<'_> {
    pub fn covers(&self, clip: Rectangle<i32, Physical>) -> bool {
        self.texture.format() == Some(Fourcc::Xbgr8888) && inside_mask(self.area, self.radius, clip)
    }

    pub fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        rounded: &GlesTexProgram,
        output_height: i32,
        clip: Rectangle<i32, Physical>,
    ) -> Result<(), GlesError> {
        let area = self.area;
        if area.is_empty() || !area.overlaps(clip) {
            return Ok(());
        }
        let (x, y, w, h) = (area.loc.x, area.loc.y, area.size.w, area.size.h);
        let crop = Rectangle::new(
            (f64::from(x), f64::from(output_height - y - h)).into(),
            (f64::from(w), f64::from(h)).into(),
        );
        frame.render_texture_from_to(
            self.texture,
            crop,
            area,
            &[Rectangle::from_size(area.size)],
            &[],
            Transform::Flipped180,
            1.,
            Some(rounded),
            &[
                Uniform::new("output_height", output_height as f32),
                Uniform::new("region", [x as f32, y as f32, w as f32, h as f32]),
                Uniform::new("radius", self.radius),
            ],
        )
    }
}

fn inside_mask(
    area: Rectangle<i32, Physical>,
    radius: f32,
    clip: Rectangle<i32, Physical>,
) -> bool {
    if clip.is_empty() || !area.contains_rect(clip) || !radius.is_finite() {
        return false;
    }
    // Each central strip is inside the rounded mask on one axis. Leave one
    // whole pixel at the outside edges for the shader's antialiasing fringe.
    let left = clip.loc.x - area.loc.x;
    let top = clip.loc.y - area.loc.y;
    let right = area.size.w - left - clip.size.w;
    let bottom = area.size.h - top - clip.size.h;
    let horizontal = left.min(right);
    let vertical = top.min(bottom);
    let radius = radius.clamp(0., area.size.w.min(area.size.h) as f32 * 0.5);
    horizontal.min(vertical) >= 1 && horizontal.max(vertical) > radius.ceil() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires EGL/GLES for retained-stage pixel comparisons"]
    fn opaque_interior_and_translucent_edges_match_a_full_backdrop() {
        use smithay::backend::{
            egl::{EGLContext, EGLDevice, EGLDisplay},
            renderer::{Bind, ExportMem, Frame, Offscreen, Renderer, gles::GlesRenderer},
        };

        let device = EGLDevice::enumerate().unwrap().next().unwrap();
        let display = unsafe { EGLDisplay::new(device) }.unwrap();
        let context = EGLContext::new(&display).unwrap();
        let mut gpu = unsafe { GlesRenderer::new(context) }.unwrap();
        let rounded = crate::effects::rounded_program(&mut gpu).unwrap();
        let size = (32, 24).into();
        let output = Rectangle::from_size(size);
        let area = Rectangle::new((2, 3).into(), (28, 18).into());
        let interior = Rectangle::new((10, 8).into(), (12, 5).into());
        let corner = Rectangle::new((2, 3).into(), (5, 5).into());
        for format in [Fourcc::Xbgr8888, Fourcc::Abgr8888] {
            let mut source = gpu.create_buffer(format, (32, 24).into()).unwrap();
            {
                let mut fb = gpu.bind(&mut source).unwrap();
                let mut frame = gpu.render(&mut fb, size, Transform::Flipped180).unwrap();
                frame.clear([0.2, 0.1, 0.4, 0.5].into(), &[output]).unwrap();
                drop(frame.finish().unwrap());
            }
            let layer = RegionLayer {
                texture: &source,
                area,
                radius: 5.5,
            };
            assert_eq!(layer.covers(interior), format == Fourcc::Xbgr8888);
            assert!(!layer.covers(corner));
            let mut render = |skip_hidden: bool| {
                let mut stage = gpu
                    .create_buffer(Fourcc::Abgr8888, (32, 24).into())
                    .unwrap();
                {
                    let mut fb = gpu.bind(&mut stage).unwrap();
                    let mut frame = gpu.render(&mut fb, size, Transform::Flipped180).unwrap();
                    frame.clear([0.8, 0., 0., 1.].into(), &[output]).unwrap();
                    for clip in [interior, corner] {
                        frame
                            .with_context(|gl| unsafe {
                                gl.Scissor(
                                    clip.loc.x,
                                    24 - clip.loc.y - clip.size.h,
                                    clip.size.w,
                                    clip.size.h,
                                );
                            })
                            .unwrap();
                        if !skip_hidden || !layer.covers(clip) {
                            frame
                                .draw_solid(output, &[output], [0., 0.75, 0., 1.].into())
                                .unwrap();
                        }
                        layer.draw(&mut frame, &rounded, 24, clip).unwrap();
                    }
                    drop(frame.finish().unwrap());
                }
                let map = gpu
                    .copy_texture(
                        &stage,
                        Rectangle::from_size((32, 24).into()),
                        Fourcc::Abgr8888,
                    )
                    .unwrap();
                gpu.map_texture(&map).unwrap().to_vec()
            };
            let reference = render(false);
            assert_eq!(reference, render(true));
            assert!(reference.chunks_exact(4).any(|px| px[1] > 150));
            assert!(reference.chunks_exact(4).any(|px| px[2] > 90));
        }
    }

    #[test]
    fn occluding_clips_have_full_coverage_at_every_pixel_center() {
        let area = Rectangle::new((-3, 7).into(), (18, 11).into());
        assert!(inside_mask(
            area,
            3.5,
            Rectangle::new((2, 8).into(), (8, 7).into())
        ));
        assert!(!inside_mask(
            area,
            3.5,
            Rectangle::new((-3, 7).into(), (6, 2).into())
        ));
        assert!(!inside_mask(area, 3.5, area));
        assert!(!inside_mask(area, f32::NAN, area));
        for radius in [0.0_f32, 1.25, 3.5, 25.] {
            let r = radius.min(5.5_f32);
            for y in 6..20 {
                for x in -4..16 {
                    for (w, h) in [(1, 1), (4, 2), (1, 8)] {
                        let clip = Rectangle::new((x, y).into(), (w, h).into());
                        if inside_mask(area, radius, clip) {
                            for py in y..y + h {
                                for px in x..x + w {
                                    let qx = ((px + 3) as f32 + 0.5 - 9.).abs() - (9. - r);
                                    let qy = ((py - 7) as f32 + 0.5 - 5.5).abs() - (5.5 - r);
                                    let distance =
                                        qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - r;
                                    assert!(distance <= -0.5);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
