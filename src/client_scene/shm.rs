//! Eligibility, damage and upload lifetime for a captured fullscreen tree.
//! Only metadata from successful presentations survives on the output worker.
use super::{ClientScene, Coverage, SurfaceTreeSnapshot, Window, physical_bounds};
use smithay::backend::allocator::{Buffer as _, Fourcc, Modifier, dmabuf::Dmabuf};
use smithay::{
    backend::renderer::{
        element::Id,
        utils::{Buffer, CommitCounter, DamageSnapshot},
    },
    reexports::wayland_server::protocol::{wl_shm::Format, wl_surface::WlSurface},
    utils::{Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents,
};

pub(crate) struct SampledLayer {
    pub buffer: Buffer,
    pub surface: Id,
    pub damage: DamageSnapshot<i32, BufferCoords>,
    pub opaque: bool,
    pub raster: Size<i32, BufferCoords>,
    pub source: Rectangle<i32, BufferCoords>,
    pub transform: Transform,
    pub opacity: f32,
    pub bounds: Rectangle<i32, Physical>,
}

/// A presented layer's footprint and timeline, without an attachment or SHM
/// pointer. Holding this across frames must not postpone wl_buffer.release.
#[derive(Clone)]
pub(crate) struct LayerStamp {
    surface: Id,
    attachment: Id,
    commit: CommitCounter,
    raster: Size<i32, BufferCoords>,
    source: Rectangle<i32, BufferCoords>,
    transform: Transform,
    opacity: f32,
    opaque: bool,
    bounds: Rectangle<i32, Physical>,
}

impl LayerStamp {
    /// Changing only the destination, viewport, orientation or opacity does
    /// not alter texels. An attachment identity alone is insufficient because
    /// a client may damage and recommit the same SHM buffer.
    pub(crate) fn same_pixels(&self, layer: &SampledLayer) -> bool {
        self.surface == layer.surface
            && self.attachment == Id::from_wayland_resource(&*layer.buffer)
            && self.commit == layer.damage.current_commit()
            && self.raster == layer.raster
            && self.opaque == layer.opaque
    }

    /// Preserve unchanged raster texels, including areas not currently
    /// selected by the viewport. Destination damage and raw image damage
    /// occupy different coordinate spaces and must not be interchanged.
    pub(crate) fn upload_region(
        &self,
        layer: &SampledLayer,
    ) -> Option<Rectangle<i32, BufferCoords>> {
        if self.same_pixels(layer) {
            return None;
        }
        let full = Rectangle::from_size(layer.raster);
        if self.surface == layer.surface
            && self.raster == layer.raster
            && self.opaque == layer.opaque
            && let Some(damage) = layer.damage.damage_since(Some(self.commit))
            && let Some(bounds) = damage.iter().copied().reduce(Rectangle::merge)
            && let Some(clipped) = full.intersection(bounds)
        {
            return Some(clipped);
        }
        Some(full)
    }

    fn same_mapping(&self, old: &Self) -> bool {
        self.surface == old.surface
            && self.raster == old.raster
            && self.source == old.source
            && self.transform == old.transform
            && self.opacity == old.opacity
            && self.opaque == old.opaque
            && self.bounds == old.bounds
    }
}

mod damage;

/// An optional PRIME root followed by the SHM stack in paint order.
/// Without PRIME, the first SHM layer is the opaque root.
/// The original scene remains intact in case the worker must fall back.
pub(crate) struct SampledScene {
    pub output_size: Size<i32, Physical>,
    pub prime_root: Option<(SampledLayer, Dmabuf)>,
    pub layers: Vec<SampledLayer>,
}

/// Full device- and plane-specific checks remain on the rendering worker.
fn sampleable_layout(layout: &Dmabuf) -> bool {
    layout.flags().is_empty()
        && matches!(layout.format().code, Fourcc::Xrgb8888 | Fourcc::Xbgr8888)
        && layout.format().modifier != Modifier::Invalid
        && (1..=4).contains(&layout.num_planes())
        && layout.offsets().next() == Some(0)
}

impl ClientScene {
    pub(crate) fn fullscreen_sampled(
        &self,
        window: &Window,
        location: Point<i32, Logical>,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<SampledScene> {
        let content = self.0.get(window)?;
        if location != content.geometry_origin || !content.popups.is_empty() {
            return None;
        }
        SampledScene::capture(
            window.toplevel()?.wl_surface(),
            &content.root,
            logical,
            pixels,
            scale,
        )
    }
}

impl SampledScene {
    pub(crate) fn capture(
        root: &WlSurface,
        tree: &SurfaceTreeSnapshot,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Self> {
        if logical != pixels.to_f64().to_logical(scale).to_i32_ceil() {
            return None;
        }
        let output = Rectangle::from_size(pixels);
        let mut coverage = Coverage::new(pixels);
        let mut layers = Vec::new();
        // These iterators share the very same applied attachment snapshot used
        // by the GLES fallback. No live surface state is queried on the worker.
        for ((surface, rect), view) in tree
            .surfaces()
            .zip(tree.destinations())
            .zip(tree.buffer_views())
        {
            let primary = surface == root;
            let bounds = physical_bounds(rect.loc, rect.size, scale);
            if primary {
                if rect.size != logical || bounds.loc != output.loc || !bounds.contains_rect(output)
                {
                    return None;
                }
            } else if bounds.is_empty() || !coverage.visible(bounds.to_f64()) {
                continue;
            }
            // Bound descriptors independently of the total upload byte budget.
            if layers.len() >= 16 {
                return None;
            }
            // NEAREST is exact only for a texel-aligned 1:1 mapping. A
            // fractional source or actual resize stays with GLES filtering.
            let source = view.source.to_i32_round::<i32>();
            let oriented = view.transform.transform_size(source.size);
            if source.to_f64() != view.source
                || source.is_empty()
                || !Rectangle::from_size(view.dimensions).contains_rect(source)
                || (oriented.w, oriented.h) != (bounds.size.w, bounds.size.h)
                || !(0.0..=1.0).contains(&view.opacity)
                || (primary && view.opacity != 1.)
            {
                return None;
            }
            let prime = if primary {
                smithay::wayland::dmabuf::get_dmabuf(view.buffer).ok()
            } else {
                None
            };
            let opaque = if let Some(layout) = prime {
                // PRIME uses the same validated, integer-aligned source and
                // destination mapping as SHM. Check the full import extent.
                if !sampleable_layout(layout) || layout.size() != view.dimensions {
                    return None;
                }
                true
            } else {
                with_buffer_contents(view.buffer, |_, _, info| {
                    let xrgb = info.format == Format::Xrgb8888;
                    ((xrgb || (!primary && info.format == Format::Argb8888))
                        && (info.width, info.height) == view.dimensions.into())
                    .then_some(xrgb)
                })
                .ok()??
            };
            // Only an unattenuated XRGB layer proves coverage. Unknown or
            // translucent regions, even a one-pixel gap, preserve the layer
            // below. Always retain the opaque root as the replacement pass.
            if !primary && opaque && view.opacity == 1.0 {
                coverage.add(bounds);
            }
            let layer = SampledLayer {
                buffer: view.buffer.clone(),
                surface: Id::from_wayland_resource(surface),
                damage: view.damage.clone(),
                opaque,
                raster: view.dimensions,
                source,
                transform: view.transform,
                opacity: view.opacity,
                bounds,
            };
            if let Some(layout) = prime {
                layers.reverse();
                return Some(Self {
                    output_size: pixels,
                    prime_root: Some((layer, layout.clone())),
                    layers,
                });
            }
            layers.push(layer);
            if primary {
                // The opaque root completely occludes all lower siblings.
                layers.reverse();
                return Some(Self {
                    output_size: pixels,
                    prime_root: None,
                    layers,
                });
            }
        }
        None
    }
}
