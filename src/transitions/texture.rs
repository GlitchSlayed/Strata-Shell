//! Texture preparation and drawing for compositor-owned popup transitions.
use super::{DeviceRect, Frame, Layer, Source};
use smithay::{
    backend::renderer::{
        Frame as _,
        element::memory::MemoryRenderBuffer,
        gles::{GlesError, GlesFrame, GlesTexProgram, GlesTexture, Uniform},
    },
    utils::{Rectangle, Transform},
};

/// Textures for the outgoing and incoming snapshots sampled by one composed frame.
pub struct PreparedSources<T>([Option<T>; 2]);

impl<T> PreparedSources<T> {
    fn get(&self, source: Source<'_>) -> &T {
        self.0[source.index()]
            .as_ref()
            .expect("each visible layer has a prepared source")
    }

    pub fn count(&self) -> usize {
        self.0.iter().flatten().count()
    }
}

impl Frame<'_> {
    /// Resolve only the snapshots sampled at this animation time. A failed
    /// preparation is discarded so a later frame can retry both sources.
    pub fn prepare_sources<T, E>(
        &self,
        mut import: impl FnMut(&MemoryRenderBuffer) -> Result<T, E>,
    ) -> Result<PreparedSources<T>, E> {
        let mut sources = PreparedSources([None, None]);
        for layer in &self.layers {
            let slot = &mut sources.0[layer.source.index()];
            if slot.is_none() {
                *slot = Some(import(layer.source.buffer())?);
            }
        }
        Ok(sources)
    }
}

impl Layer<'_> {
    pub fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        sources: &PreparedSources<GlesTexture>,
        scale: f64,
        rounded: &GlesTexProgram,
        radius: f32,
    ) -> Result<(), GlesError> {
        // Shell rasters store device pixels with buffer scale one and normal transform.
        let (x, y, w, h) = crate::output_scale::rect(self.src, scale);
        let src = Rectangle::new(
            (f64::from(x), f64::from(y)).into(),
            (f64::from(w), f64::from(h)).into(),
        );
        let (x, y, w, h) = crate::output_scale::rect(self.dest, scale);
        let dest = DeviceRect::new((x, y).into(), (w, h).into());
        let whole = DeviceRect::from_size(dest.size);
        let uniforms = self.clip.map(|rect| {
            let (x, y, w, h) = crate::output_scale::rect(rect, scale);
            [
                Uniform::new("output_height", frame.output_size().h as f32),
                Uniform::new("region", [x as f32, y as f32, w as f32, h as f32]),
                Uniform::new("radius", radius * scale as f32),
            ]
        });
        frame.render_texture_from_to(
            sources.get(self.source),
            src,
            dest,
            self.damage
                .as_deref()
                .unwrap_or(std::slice::from_ref(&whole)),
            &[],
            Transform::Normal,
            self.alpha,
            uniforms.as_ref().map(|_| rounded),
            uniforms.as_ref().map_or(&[], |values| values.as_slice()),
        )
    }
}

#[cfg(test)]
mod tests;
