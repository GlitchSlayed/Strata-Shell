//! Quantize to the units used by wp_fractional_scale_v1. Shared rectangle edges
//! must round to the same device pixel (including at negative coordinates).
mod pool;
mod preferences;
pub(crate) use preferences::Preferences;
pub use pool::{RasterPool, RetainedHeight};

use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Transform,
    wayland::{
        compositor::{send_surface_state, with_states},
        fractional_scale::{FractionalScaleHandler, FractionalScaleStateUserData, with_fractional_scale},
    },
};

pub fn resolve(setting: Option<f64>, host: f64) -> f64 {
    use strata_shell::native_display::scale;
    scale::factor(scale::resolve(setting, host))
}
pub fn px(n: i32, scale: f64) -> i32 {
    (n as f64 * scale).round() as i32
}
pub fn rect((x, y, w, h): (i32, i32, i32, i32), scale: f64) -> (i32, i32, i32, i32) {
    let (left, top) = (px(x, scale), px(y, scale));
    (left, top, px(x + w, scale) - left, px(y + h, scale) - top)
}
pub fn notify(surface: &WlSurface, scale: f64) {
    with_states(surface, |states| notify_state(surface, states, scale));
}
pub(crate) fn notify_tree(surface: &WlSurface, scale: f64) {
    smithay::desktop::utils::with_surfaces_surface_tree(surface, |s, states| notify_state(s, states, scale));
}
pub(crate) fn notify_state(surface: &WlSurface, states: &smithay::wayland::compositor::SurfaceData, scale: f64) {
    if let Some(fractional) = states.data_map.get::<FractionalScaleStateUserData>() {
        fractional.borrow_mut().set_preferred_scale(scale);
    }
    send_surface_state(surface, states, scale.ceil() as i32, Transform::Normal);
}

impl crate::Smallvil {
    pub(crate) fn sole_output_scale(&self) -> Option<f64> {
        let mut outputs = self.space.outputs();
        let first = outputs.next()?;
        outputs.next().is_none().then(|| first.current_scale().fractional_scale())
    }

    pub(crate) fn surface_output_scale(&self, surface: &WlSurface) -> Option<f64> {
        if let Some(scale) = self.lock.scale_for(surface) { return Some(scale); }
        if let Some(scale) = self.sole_output_scale() { return Some(scale); }
        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) { root = parent; }
        if let Some(popup) = self.popups.find_popup(&root) {
            root = smithay::desktop::find_popup_root_surface(&popup).ok()?;
        }
        let window = self.window_with_root(&root)?;
        Some(self.window_output(&window)?.current_scale().fractional_scale())
    }

}
impl FractionalScaleHandler for crate::Smallvil {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.surface_output_scale(&surface).unwrap_or(self.output_scale);
        with_states(&surface, |states| {
            with_fractional_scale(states, |s| s.set_preferred_scale(scale));
        });
    }
}

pub struct Raster {
    bytes: Vec<u8>,
    pub size: (i32, i32),
    pub scale: f64,
}
/// Clean top rows of a painted layer, before adding popovers or other content.
/// Restores into a cleared raster. A taller target can reveal previously clipped
/// drawing, so it requires a fresh paint even when the output scale is identical.
pub struct RasterPrefix {
    extent: (i32, i32),
    scale: f64,
    bytes: Box<[u8]>,
}

impl RasterPrefix {
    pub fn capture(source: &Raster, logical_rows: i32) -> Option<Self> {
        let rows = px(logical_rows, source.scale).clamp(0, source.size.1) as usize;
        let len = rows * source.size.0 as usize * 4;
        let (prefix, tail) = source.split_at(len);
        // An unusual font or icon can paint beyond the nominal component bounds.
        // Bulk comparison keeps first capture proportional to memory bandwidth.
        const ZEROES: [u8; 4096] = [0; 4096];
        if tail.chunks(ZEROES.len()).any(|part| part != &ZEROES[..part.len()]) {
            return None;
        }
        Some(Self { extent: source.size, scale: source.scale, bytes: prefix.into() })
    }

    pub fn storage_bytes(&self) -> usize {
        self.bytes.len()
    }

    pub fn restore(&self, target: &mut Raster) -> bool {
        if target.size.0 != self.extent.0 || target.size.1 > self.extent.1 || target.scale != self.scale {
            return false;
        }
        let len = self.bytes.len().min(target.len());
        target[..len].copy_from_slice(&self.bytes[..len]);
        true
    }
}

impl Raster {
    fn physical_size(logical: (i32, i32), scale: f64) -> (i32, i32) {
        (px(logical.0, scale).max(1), px(logical.1, scale).max(1))
    }

    pub fn new(logical: (i32, i32), scale: f64) -> Self {
        let size = Self::physical_size(logical, scale);
        Self {
            bytes: vec![0; size.0 as usize * size.1 as usize * 4],
            size,
            scale,
        }
    }

    /// Transfer the pixel allocation to the render thread without a frame-sized copy.
    pub fn into_buffer(self) -> smithay::backend::renderer::element::memory::MemoryRenderBuffer {
        use smithay::backend::{
            allocator::Fourcc,
            renderer::element::memory::{MemoryBuffer, MemoryRenderBuffer},
        };
        MemoryRenderBuffer::from_memory(
            MemoryBuffer::from_vec(self.bytes, Fourcc::Abgr8888, self.size),
            1,
            Transform::Normal,
            None,
        )
    }

    /// Composite a tightly packed, premultiplied RGBA image in device pixels.
    pub fn blend_rgba(&mut self, (x, y): (i32, i32), (width, height): (i32, i32), image: &[u8]) {
        let left = x.max(0);
        let right = x.saturating_add(width).min(self.size.0);
        let top = y.max(0);
        let bottom = y.saturating_add(height).min(self.size.1);
        if left >= right || top >= bottom {
            return;
        }
        let row_bytes = (right - left) as usize * 4;
        for row in top..bottom {
            let dst = (row as usize * self.size.0 as usize + left as usize) * 4;
            let src = ((row - y) as usize * width as usize + (left - x) as usize) * 4;
            let dest = &mut self.bytes[dst..dst + row_bytes];
            let source = &image[src..src + row_bytes];
            for (background, foreground) in dest.as_chunks_mut::<4>().0.iter_mut()
                .zip(source.as_chunks::<4>().0)
            {
                if foreground[3] == 255 {
                    *background = *foreground;
                    continue;
                }
                if *foreground == [0; 4] {
                    continue;
                }
                let remaining = 255 - u32::from(foreground[3]);
                for channel in 0..4 {
                    background[channel] = foreground[channel]
                        .saturating_add((u32::from(background[channel]) * remaining / 255) as u8);
                }
            }
        }
    }
}
impl std::ops::Deref for Raster {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}
impl std::ops::DerefMut for Raster {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_retained_prefix_restores_exact_fractional_rows_before_foreground_paint() {
        let mut base = Raster::new((37, 77), 1.25);
        let row = base.size.0 as usize * 4;
        let len = row * px(32, base.scale) as usize;
        for (i, byte) in base[..len].iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        let saved = RasterPrefix::capture(&base, 32).unwrap();
        let last = base.len() - 1;
        base[last] = 1;
        assert!(RasterPrefix::capture(&base, 32).is_none());
        base[len..].fill(57);
        assert!(RasterPrefix::capture(&base, 32).is_none());
        for height in [12, 32, 76, 77] {
            let mut target = Raster::new((37, height), 1.25);
            assert!(saved.restore(&mut target));
            let end = len.min(target.len());
            assert_eq!(&target[..end], &base[..end]);
            assert!(target[end..].iter().all(|&p| p == 0));
        }
        for mut different in [
            Raster::new((37, 78), 1.25),
            Raster::new((36, 77), 1.25),
            Raster::new((46, 77), 1.0),
        ] {
            assert!(!saved.restore(&mut different));
            assert!(different.iter().all(|&p| p == 0));
        }
    }

    #[test]
    fn icon_fast_paths_match_scalar_source_over_for_mixed_alpha_and_clipping() {
        let alphas = [0, 1, 127, 128, 253, 254, 255];
        let image: Vec<u8> = (0..49usize).flat_map(|i| {
            let a: u8 = alphas[(i + i / 7) % alphas.len()];
            [a.min((i * 13) as u8), a / 2, a, a]
        }).collect();
        for (x, y) in [(1, 1), (-3, -2), (5, 4), (10, 0)] {
            let mut actual = Raster::new((10, 8), 1.);
            for (i, b) in actual.iter_mut().enumerate() { *b = (i * 37) as u8; }
            let mut expected = actual.to_vec();
            for (i, fg) in image.chunks_exact(4).enumerate() {
                let (col, row) = (x + i as i32 % 7, y + i as i32 / 7);
                if !(0..10).contains(&col) || !(0..8).contains(&row) { continue; }
                let start = ((row * 10 + col) * 4) as usize;
                for c in 0..4 {
                    expected[start + c] = fg[c].saturating_add(
                        (u32::from(expected[start + c]) * (255 - u32::from(fg[3])) / 255) as u8);
                }
            }
            actual.blend_rgba((x, y), (7, 7), &image);
            assert_eq!(&actual[..], expected);
        }
    }

    #[test]
    fn clipped_blit_uses_source_stride_and_premultiplied_alpha() {
        let mut raster = Raster::new((2, 2), 1.);
        raster.fill(100);
        let mut source = [0; 36];
        source[16..20].copy_from_slice(&[64, 0, 32, 128]);
        source[32..36].copy_from_slice(&[1, 2, 3, 255]);
        raster.blend_rgba((-1, -1), (3, 3), &source);
        assert_eq!(&raster[..4], &[113, 49, 81, 177]);
        assert_eq!(&raster[4..12], &[100; 8]);
        assert_eq!(&raster[12..], &[1, 2, 3, 255]);
    }
    #[test]
    fn fractional_edges_match_at_adjacent_rectangles() {
        for s in [1.25, 1.5, 1.75, 2.5] {
            let a = rect((-3, 0, 14, 17), s);
            let b = rect((11, 0, 15, 17), s);
            assert_eq!(a.0 + a.2, b.0);
            assert_eq!(a.2 + b.2, rect((-3, 0, 29, 17), s).2);
        }
        assert_eq!(resolve(None, 1.25), 1.25);
        assert_eq!(resolve(Some(1.501), 1.), 1.5);
    }
}
