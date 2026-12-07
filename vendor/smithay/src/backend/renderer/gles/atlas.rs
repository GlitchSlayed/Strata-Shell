//! Drawing unscaled sprite batches through the regular texture and fence path.
use super::*;

/// An unscaled image in a texture atlas and its destination in the current framebuffer.
#[derive(Clone, Copy, Debug)]
pub struct AtlasRegion {
    /// Top-left texel in the atlas.
    pub source: crate::utils::Point<i32, BufferCoord>,
    /// Position and extent in physical output pixels.
    pub destination: Rectangle<i32, Physical>,
}

impl GlesFrame<'_, '_> {
    /// Composite packed RGBA images in painter order with one texture binding.
    /// Images use integer texel coordinates and share the framebuffer's pixel scale.
    /// A custom texture override or unsupported program uses ordinary textured quads.
    pub fn render_texture_atlas(
        &mut self,
        tex: &GlesTexture,
        regions: &[AtlasRegion],
    ) -> Result<(), GlesError> {
        self.render_texture_atlas_regions(tex, regions)
    }

    /// Draw a selection of atlas regions in iterator order in the same batch.
    pub fn render_texture_atlas_regions<'a>(
        &mut self,
        tex: &GlesTexture,
        regions: impl IntoIterator<Item = &'a AtlasRegion>,
    ) -> Result<(), GlesError> {
        let mut regions = regions.into_iter().peekable();
        if regions.peek().is_none() {
            return Ok(());
        }
        let rgba = !tex.0.is_external
            && tex.0.has_alpha
            && matches!(tex.0.format, Some(ffi::RGBA | ffi::RGBA8 | ffi::BGRA_EXT));
        let batch = rgba
            && self.tex_program_override.is_none()
            && self
                .renderer
                .tex_program
                .active(self.renderer.debug_flags)
                .variant_for_format(tex.0.format, true)?
                .normal
                .attrib_atlas_offset
                >= 0;
        if !batch {
            for region in regions {
                let dst = region.destination;
                let source = Rectangle::new(
                    region.source.to_f64(),
                    (dst.size.w as f64, dst.size.h as f64).into(),
                );
                self.render_texture_from_to(
                    tex,
                    source,
                    dst,
                    &[Rectangle::from_size(dst.size)],
                    &[],
                    Transform::Normal,
                    1.0,
                    None,
                    &[],
                )?;
            }
            return Ok(());
        };
        let size = tex.size();
        let mut uv = Mat3::from_scale(Vec2::new(1.0 / size.w as f32, 1.0 / size.h as f32));
        if tex.0.y_inverted {
            uv = Mat3::from_cols_array(&[1., 0., 0., 0., -1., 0., 0., 1., 1.]) * uv;
        }
        let copies = if self.renderer.capabilities.contains(&Capability::Instancing) {
            1
        } else {
            6
        };
        self.renderer.vertices.clear();
        let mut count = 0;
        for region in regions {
            count += 1;
            let dst = region.destination;
            let instance = [
                region.source.x as f32,
                region.source.y as f32,
                dst.size.w as f32,
                dst.size.h as f32,
                dst.loc.x as f32 - region.source.x as f32,
                dst.loc.y as f32 - region.source.y as f32,
            ];
            for _ in 0..copies {
                self.renderer.vertices.extend_from_slice(&instance);
            }
        }
        self.draw_texture_vertices(tex, uv, Mat3::IDENTITY, count, true, 1.0, None, &[])
    }
}
