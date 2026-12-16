//! Dispatch owns window geometry, popup placement and the applied Wayland trees.
//! The render thread may position the same captured window in several shell views.
use crate::frame_callbacks::{FrameCallbacks, visibility::SnapshotCallbacks};
use smithay::{
    backend::renderer::{
        element::{
            Element, Kind,
            surface::{SurfaceTreeSnapshot, WaylandSurfaceRenderElement},
        },
        gles::GlesRenderer,
    },
    desktop::{PopupManager, Window},
    utils::{Logical, Physical, Point, Rectangle, Size},
};
use std::{collections::HashMap, ops::Range};

// Use the accumulated logical origin and round each edge just as Smithay does
// for the immutable GLES surface tree. Rounding each ancestor changes the result.
pub(crate) fn physical_bounds(
    origin: Point<i32, Logical>,
    size: Size<i32, Logical>,
    scale: f64,
) -> Rectangle<i32, Physical> {
    let start = origin.to_f64().to_physical(scale);
    let end = start + size.to_f64().to_physical(scale).to_point();
    let start = start.to_i32_round();
    Rectangle::new(start, (end.to_i32_round::<i32>() - start).to_size())
}

#[cfg(feature = "vulkan")]
pub(crate) struct ShmLayer {
    pub buffer: smithay::backend::renderer::utils::Buffer,
    pub surface: smithay::backend::renderer::element::Id,
    pub damage: smithay::backend::renderer::utils::DamageSnapshot<i32, smithay::utils::Buffer>,
    pub opaque: bool,
    pub raster: Size<i32, smithay::utils::Buffer>,
    pub source: Rectangle<i32, smithay::utils::Buffer>,
    pub transform: smithay::utils::Transform,
    pub opacity: f32,
    pub bounds: Rectangle<i32, Physical>,
}

/// A presented layer's footprint and timeline, without an attachment or SHM
/// pointer. Holding this across frames must not postpone wl_buffer.release.
#[cfg(feature = "vulkan")]
#[derive(Clone)]
pub(crate) struct ShmStamp {
    surface: smithay::backend::renderer::element::Id,
    attachment: smithay::backend::renderer::element::Id,
    commit: smithay::backend::renderer::utils::CommitCounter,
    raster: Size<i32, smithay::utils::Buffer>,
    source: Rectangle<i32, smithay::utils::Buffer>,
    transform: smithay::utils::Transform,
    opacity: f32,
    opaque: bool,
    bounds: Rectangle<i32, Physical>,
}

#[cfg(feature = "vulkan")]
impl ShmStamp {
    /// Changing only the destination, viewport, orientation or opacity does
    /// not alter texels. An attachment identity alone is insufficient because
    /// a client may damage and recommit the same SHM buffer.
    pub(crate) fn same_pixels(&self, layer: &ShmLayer) -> bool {
        self.surface == layer.surface
            && self.attachment
                == smithay::backend::renderer::element::Id::from_wayland_resource(&*layer.buffer)
            && self.commit == layer.damage.current_commit()
            && self.raster == layer.raster
            && self.opaque == layer.opaque
    }

    /// Preserve unchanged raster texels, including areas not currently
    /// selected by the viewport. Destination damage and raw image damage
    /// occupy different coordinate spaces and must not be interchanged.
    pub(crate) fn upload_region(
        &self,
        layer: &ShmLayer,
    ) -> Option<Rectangle<i32, smithay::utils::Buffer>> {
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

#[cfg(feature = "vulkan")]
impl ShmScene {
    pub(crate) fn changes(
        &self,
        previous: &[ShmStamp],
        output: Rectangle<i32, Physical>,
    ) -> (crate::output_damage::DamageSet, Vec<ShmStamp>) {
        use smithay::backend::renderer::element::{Id, surface::aligned_damage};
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
#[cfg(feature = "vulkan")]
pub(crate) struct ShmScene {
    pub layers: Vec<ShmLayer>,
}

#[cfg(feature = "vulkan")]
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

#[cfg(feature = "vulkan")]
impl ShmScene {
    pub(crate) fn capture(
        root: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        tree: &SurfaceTreeSnapshot,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Self> {
        use smithay::{
            reexports::wayland_server::protocol::wl_shm::Format, wayland::shm::with_buffer_contents,
        };
        if logical != pixels.to_f64().to_logical(scale).to_i32_ceil() {
            return None;
        }
        let output = Rectangle::from_size(pixels);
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
            } else if bounds.is_empty() || !bounds.overlaps(output) {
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
            layers.push(ShmLayer {
                buffer: view.buffer.clone(),
                surface: smithay::backend::renderer::element::Id::from_wayland_resource(surface),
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

struct WindowContent {
    geometry_origin: Point<i32, Logical>,
    root: SurfaceTreeSnapshot,
    popups: Vec<(Point<i32, Logical>, SurfaceTreeSnapshot)>,
}

#[derive(Default)]
pub(crate) struct ClientScene(HashMap<Window, WindowContent>);

impl ClientScene {
    pub(crate) fn capture(&mut self, window: &Window, callbacks: &mut SnapshotCallbacks) {
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        self.0.entry(window.clone()).or_insert_with(|| {
            let geometry_origin = window.geometry().loc;
            let root = toplevel.wl_surface();
            let mut markers = FrameCallbacks::default();
            let tree = markers.capture(root);
            let popups: Vec<_> = PopupManager::popups_for_surface(root)
                .map(|(popup, offset)| {
                    (
                        geometry_origin + offset - popup.geometry().loc,
                        markers.capture(popup.wl_surface()),
                    )
                })
                .collect();
            let members = tree
                .element_ids()
                .chain(popups.iter().flat_map(|(_, popup)| popup.element_ids()));
            callbacks.window(window, markers, members);
            WindowContent {
                geometry_origin,
                root: tree,
                popups,
            }
        });
    }

    pub(crate) fn prepare(
        mut self,
        renderer: &mut GlesRenderer,
        scale: f64,
        desktop: Option<(&[crate::window_switcher::SavedWindow], Size<i32, Physical>)>,
        prepared: &mut PreparedClients,
    ) {
        debug_assert!(prepared.windows.is_empty() && prepared.elements.is_empty());
        if let Some((stack, size)) = desktop {
            let mut coverage = Coverage::new(size);
            for (window, position) in stack {
                let Some((window, content)) = self.0.remove_entry(window) else {
                    continue;
                };
                let origin = (*position - content.geometry_origin).to_physical_precise_round(scale);
                let visible = content.trees(scale).any(|(offset, tree)| {
                    tree.destinations().any(|destination| {
                        let mut rect = destination.to_f64().to_physical(scale);
                        rect.loc += offset.to_f64() + origin.to_f64();
                        coverage.visible(rect)
                    })
                });
                if visible {
                    let entry = content.prepare(renderer, scale, &mut prepared.elements);
                    if !self.0.is_empty() {
                        for element in &prepared.elements[entry.elements.clone()] {
                            let placed = element.translated(origin);
                            let location = placed.geometry(scale.into()).loc;
                            for mut region in placed.opaque_regions(scale.into()) {
                                region.loc += location;
                                coverage.add(region);
                            }
                        }
                    }
                    prepared.windows.insert(window, entry);
                }
            }
        }
        for (window, content) in self.0 {
            let entry = content.prepare(renderer, scale, &mut prepared.elements);
            prepared.windows.insert(window, entry);
        }
        // Release excess capacity when windows close or opaque coverage hides a large tree.
        if prepared.elements.capacity() / 2 > prepared.elements.len() {
            prepared.elements.shrink_to_fit();
        }
        if prepared.windows.capacity() / 2 > prepared.windows.len() {
            prepared.windows.shrink_to_fit();
        }
    }
}

impl WindowContent {
    fn trees(
        &self,
        scale: f64,
    ) -> impl Iterator<Item = (Point<i32, Physical>, &SurfaceTreeSnapshot)> {
        self.popups
            .iter()
            .map(move |(position, tree)| (position.to_physical_precise_round(scale), tree))
            .chain(std::iter::once(((0, 0).into(), &self.root)))
    }

    fn prepare(
        self,
        renderer: &mut GlesRenderer,
        scale: f64,
        elements: &mut Vec<WaylandSurfaceRenderElement<GlesRenderer>>,
    ) -> PreparedWindow {
        let start = elements.len();
        for (position, tree) in self.trees(scale) {
            tree.append_elements(
                renderer,
                position,
                scale.into(),
                1.,
                Kind::Unspecified,
                elements,
            );
        }
        PreparedWindow {
            geometry_origin: self.geometry_origin,
            elements: start..elements.len(),
        }
    }
}

/// A bounded set of confirmed, whole-pixel opaque regions from imported windows.
/// A region budget miss only leaves more work for Smithay’s damage tracker.
struct Coverage {
    output: Rectangle<i32, Physical>,
    opaque: arrayvec::ArrayVec<Rectangle<i32, Physical>, 8>,
    remaining: Vec<Rectangle<i32, Physical>>,
}

impl Coverage {
    fn new(size: Size<i32, Physical>) -> Self {
        Self {
            output: Rectangle::from_size(size),
            opaque: Default::default(),
            remaining: Vec::new(),
        }
    }

    fn add(&mut self, region: Rectangle<i32, Physical>) {
        if let Some(region) = self.output.intersection(region) {
            if self.opaque.iter().any(|r| r.contains_rect(region)) {
                return;
            }
            self.opaque.retain(|r| !region.contains_rect(*r));
            let _ = self.opaque.try_push(region);
        }
    }

    fn visible(&mut self, destination: Rectangle<f64, Physical>) -> bool {
        let Some(clipped) = self.output.to_f64().intersection(destination) else {
            return false;
        };
        // Include both edge pixels before testing against the inward-rounded opaque hints.
        let candidate = clipped.to_i32_up();
        if self.opaque.iter().any(|r| r.contains_rect(candidate)) {
            return false;
        }
        if self
            .opaque
            .iter()
            .filter(|r| r.overlaps(candidate))
            .nth(1)
            .is_none()
        {
            return true;
        }
        self.remaining.clear();
        self.remaining.push(candidate);
        self.remaining = Rectangle::subtract_rects_many_in_place(
            std::mem::take(&mut self.remaining),
            self.opaque.iter().copied(),
        );
        !self.remaining.is_empty()
    }
}

struct PreparedWindow {
    geometry_origin: Point<i32, Logical>,
    elements: Range<usize>,
}

/// Each window's imported elements are contiguous in the output worker's draw list.
#[derive(Default)]
pub(crate) struct PreparedClients {
    windows: HashMap<Window, PreparedWindow>,
    elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>>,
}

impl PreparedClients {
    /// Drop the previous scene's textures and window handles before importing any replacements.
    pub(crate) fn clear(&mut self) {
        self.elements.clear();
        self.windows.clear();
    }

    pub(crate) fn elements(
        &self,
        window: &Window,
        position: Point<i32, Logical>,
        offset: Point<i32, Physical>,
        scale: f64,
    ) -> impl Iterator<Item = WaylandSurfaceRenderElement<GlesRenderer>> + '_ {
        self.windows
            .get(window)
            .into_iter()
            .flat_map(move |content| {
                // Round window and popup translations independently before adding an integer output offset.
                let origin =
                    offset + (position - content.geometry_origin).to_physical_precise_round(scale);
                self.elements[content.elements.clone()]
                    .iter()
                    .map(move |element| element.translated(origin))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_combines_regions_without_filling_gaps_or_losing_fractional_edges() {
        let mut coverage = Coverage::new((100, 60).into());
        coverage.add(Rectangle::new((0, 0).into(), (40, 60).into()));
        coverage.add(Rectangle::new((41, 0).into(), (59, 60).into()));
        assert!(coverage.visible(Rectangle::new((39.9, 20.).into(), (1.2, 4.).into())));
        assert!(!coverage.visible(Rectangle::new((-15., 0.).into(), (55., 50.).into())));
        coverage.add(Rectangle::new((40, 0).into(), (1, 60).into()));
        assert!(!coverage.visible(Rectangle::new((-5., -10.).into(), (120., 90.).into())));
    }

    #[test]
    fn dropping_hints_at_the_region_budget_preserves_visibility() {
        let mut coverage = Coverage::new((100, 60).into());
        for x in (0..90).step_by(10) {
            coverage.add(Rectangle::new((x, 0).into(), (4, 60).into()));
        }
        let ignored = Rectangle::new((80., 0.).into(), (4., 60.).into());
        assert!(coverage.visible(ignored));
        coverage.add(Rectangle::from_size((100, 60).into()));
        assert!(!coverage.visible(ignored));
    }
}
