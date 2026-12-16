//! Texture eligibility, damage and upload lifetime for a captured SHM tree.
//! Only metadata from successful presentations survives on the output worker.
use super::{ClientScene, Coverage, SurfaceTreeSnapshot, Window, physical_bounds};
use smithay::{
    backend::renderer::{
        element::{Id, surface::aligned_damage},
        utils::{Buffer, CommitCounter, DamageSnapshot},
    },
    reexports::wayland_server::protocol::{wl_shm::Format, wl_surface::WlSurface},
    utils::{Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents,
};

pub(crate) struct ShmLayer {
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
pub(crate) struct ShmStamp {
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

impl ShmStamp {
    /// Changing only the destination, viewport, orientation or opacity does
    /// not alter texels. An attachment identity alone is insufficient because
    /// a client may damage and recommit the same SHM buffer.
    pub(crate) fn same_pixels(&self, layer: &ShmLayer) -> bool {
        self.surface == layer.surface
            && self.attachment == Id::from_wayland_resource(&*layer.buffer)
            && self.commit == layer.damage.current_commit()
            && self.raster == layer.raster
            && self.opaque == layer.opaque
    }

    /// Preserve unchanged raster texels, including areas not currently
    /// selected by the viewport. Destination damage and raw image damage
    /// occupy different coordinate spaces and must not be interchanged.
    pub(crate) fn upload_region(&self, layer: &ShmLayer) -> Option<Rectangle<i32, BufferCoords>> {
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

impl ShmScene {
    pub(crate) fn changes(
        &self,
        previous: &[ShmStamp],
        output: Rectangle<i32, Physical>,
    ) -> (crate::output_damage::DamageSet, Vec<ShmStamp>) {
        let mut next = Vec::with_capacity(self.layers.len());
        let mut damage = crate::output_damage::DamageSet::default();
        let mut mark = |bounds: Rectangle<i32, Physical>| {
            if let Some(clipped) = output.intersection(bounds) {
                damage.add(clipped);
            }
        };
        for (index, layer) in self.layers.iter().enumerate() {
            let stamp = ShmStamp {
                surface: layer.surface.clone(),
                attachment: Id::from_wayland_resource(&*layer.buffer),
                commit: layer.damage.current_commit(),
                raster: layer.raster,
                source: layer.source,
                transform: layer.transform,
                opacity: layer.opacity,
                opaque: layer.opaque,
                bounds: layer.bounds,
            };
            let prior = previous.get(index);
            if let Some(old) = prior.filter(|old| stamp.same_mapping(old)) {
                // A new attachment with no damage history is not evidence
                // that the old composite is valid. Fall back conservatively.
                if stamp.commit == old.commit {
                    if stamp.attachment != old.attachment {
                        mark(stamp.bounds);
                    }
                } else if let Some(changes) = layer.damage.damage_since(Some(old.commit)) {
                    for rect in changes.iter() {
                        if let Some(mut changed) =
                            aligned_damage(*rect, stamp.source, stamp.transform)
                        {
                            changed.loc += stamp.bounds.loc;
                            mark(changed);
                        }
                    }
                } else {
                    mark(stamp.bounds);
                }
            } else {
                // This also handles insertion, removal and restacking. A
                // layer that changes position damages both footprints.
                if let Some(old) = prior {
                    mark(old.bounds);
                }
                mark(stamp.bounds);
            }
            next.push(stamp);
        }
        for old in previous.iter().skip(next.len()) {
            mark(old.bounds);
        }
        (damage, next)
    }
}

/// A fullscreen SHM root followed by its visible children in paint order.
/// The original scene remains intact in case the worker must fall back.
pub(crate) struct ShmScene {
    pub layers: Vec<ShmLayer>,
}

impl ClientScene {
    pub(crate) fn fullscreen_shm(
        &self,
        window: &Window,
        location: Point<i32, Logical>,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<ShmScene> {
        let content = self.0.get(window)?;
        if location != content.geometry_origin || !content.popups.is_empty() {
            return None;
        }
        ShmScene::capture(
            window.toplevel()?.wl_surface(),
            &content.root,
            logical,
            pixels,
            scale,
        )
    }
}

impl ShmScene {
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
            let opaque = with_buffer_contents(view.buffer, |_, _, info| {
                let xrgb = info.format == Format::Xrgb8888;
                ((xrgb || (!primary && info.format == Format::Argb8888))
                    && (info.width, info.height) == view.dimensions.into())
                .then_some(xrgb)
            })
            .ok()??;
            // Only an unattenuated XRGB layer proves coverage. Unknown or
            // translucent regions, even a one-pixel gap, preserve the layer
            // below. Always retain the opaque root as the replacement pass.
            if !primary && opaque && view.opacity == 1.0 {
                coverage.add(bounds);
            }
            layers.push(ShmLayer {
                buffer: view.buffer.clone(),
                surface: Id::from_wayland_resource(surface),
                damage: view.damage.clone(),
                opaque,
                raster: view.dimensions,
                source,
                transform: view.transform,
                opacity: view.opacity,
                bounds,
            });
            if primary {
                // The opaque root completely occludes all lower siblings.
                layers.reverse();
                return Some(Self { layers });
            }
        }
        None
    }
}
