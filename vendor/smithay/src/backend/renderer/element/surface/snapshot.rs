//! Capture applied client attachments on the Wayland thread and import them on the renderer.
use super::*;
use std::cell::Cell;
use wayland_server::Resource;

#[derive(Clone)]
pub(super) struct SurfaceContent {
    pub(super) view: SurfaceView,
    pub(super) buffer: Buffer,
    pub(super) buffer_scale: i32,
    pub(super) buffer_has_alpha: bool,
    pub(super) buffer_transform: Transform,
    pub(super) buffer_dimensions: Size<i32, BufferCoords>,
    pub(super) damage: DamageSnapshot<i32, BufferCoords>,
    pub(super) opaque_regions: OpaqueRegions<i32, Logical>,
    pub(super) alpha_multiplier: f32,
}

impl SurfaceContent {
    /// wp_viewport specifies its source *after* applying the buffer
    /// transform and scale. Map those oriented edges back to raw texels.
    pub(super) fn source(&self) -> Rectangle<f64, BufferCoords> {
        let logical = self.buffer_dimensions
            .to_logical(self.buffer_scale, self.buffer_transform);
        self.view.src.to_buffer(
            f64::from(self.buffer_scale),
            self.buffer_transform.invert(),
            &logical.to_f64(),
        )
    }

    pub(super) fn capture(data: &RendererSurfaceState) -> Option<Self> {
        Some(Self {
            view: data.view()?,
            buffer: data.buffer()?.clone(),
            buffer_scale: data.buffer_scale(),
            buffer_has_alpha: data.buffer_has_alpha.unwrap_or(true),
            buffer_transform: data.buffer_transform(),
            buffer_dimensions: data.buffer_dimensions?,
            damage: data.damage(),
            opaque_regions: data
                .opaque_regions()
                .map(OpaqueRegions::from_slice)
                .unwrap_or_default(),
            alpha_multiplier: data.alpha_multiplier,
        })
    }

    pub(super) fn same_source(&self, other: &Self) -> bool {
        self.buffer.same_attachment(&other.buffer)
            && self.view == other.view
            && self.buffer_scale == other.buffer_scale
            && self.buffer_transform == other.buffer_transform
            && self.buffer_dimensions == other.buffer_dimensions
            && self.buffer_has_alpha == other.buffer_has_alpha
            && self.alpha_multiplier == other.alpha_multiplier
            && self.opaque_regions[..] == other.opaque_regions[..]
    }

    fn solid_color(&self) -> Option<Color32F> {
        crate::wayland::single_pixel_buffer::get_single_pixel_buffer(&self.buffer)
            .ok()
            .map(|pixel| Color32F::from(pixel.rgba32f()))
    }

    pub(super) fn cached_texture<R: Renderer>(
        &self,
        renderer: &R,
        data: &RendererSurfaceState,
    ) -> Option<WaylandSurfaceTexture<R>>
    where
        R::TextureId: Clone + 'static,
    {
        if let Some(color) = self.solid_color() {
            Some(WaylandSurfaceTexture::SolidColor(color))
        } else {
            data.texture(renderer.context_id())
                .cloned()
                .map(WaylandSurfaceTexture::Texture)
        }
    }

    fn texture<R: Renderer + ImportAll>(
        &self,
        renderer: &mut R,
        surface: &wl_surface::WlSurface,
    ) -> Result<Option<WaylandSurfaceTexture<R>>, R::Error>
    where
        R::TextureId: Clone + 'static,
    {
        if let Some(color) = self.solid_color() {
            return Ok(Some(WaylandSurfaceTexture::SolidColor(color)));
        }
        // A current attachment can reuse the ordinary per-surface partial upload.
        // Only the cache is live. The element always uses its captured geometry and damage.
        if surface.is_alive() {
            let cached = compositor::with_states(surface, |states| {
                let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                    return Ok(None);
                };
                let mut data = data.lock().unwrap();
                if data.buffer().is_some_and(|b| b.same_attachment(&self.buffer))
                    && data.current_commit() == self.damage.current_commit()
                {
                    tracing::trace!(
                        target: "client_snapshot",
                        route = "current",
                        cached = data.texture(renderer.context_id()).is_some(),
                        width = self.buffer_dimensions.w,
                        height = self.buffer_dimensions.h,
                        "prepare client texture"
                    );
                    data.import(renderer, states)?;
                    return Ok(data.texture(renderer.context_id()).cloned());
                }
                Ok(None)
            })?;
            if let Some(texture) = cached {
                return Ok(Some(WaylandSurfaceTexture::Texture(texture)));
            }
        }
        // A replacement or destroyed surface no longer owns this attachment's SHM
        // texture. Import the retained buffer independently of that mutable cache.
        tracing::trace!(
            target: "client_snapshot",
            route = "retained",
            surface_alive = surface.is_alive(),
            width = self.buffer_dimensions.w,
            height = self.buffer_dimensions.h,
            "prepare client texture"
        );
        let full = [Rectangle::from_size(self.buffer_dimensions)];
        Ok(renderer
            .import_buffer(&self.buffer, None, &full)
            .transpose()?
            .map(WaylandSurfaceTexture::Texture))
    }
}

// A dispatch-thread hint on the root. It owns no surfaces or buffer references.
struct LastMappedCount(Cell<usize>);

/// Sampling metadata from a retained attachment before texture import.
#[derive(Debug)]
pub struct SurfaceBufferView<'a> {
    /// Attachment at snapshot time.
    pub buffer: &'a Buffer,
    /// Full raster size before any crop or rotation.
    pub dimensions: Size<i32, BufferCoords>,
    /// Viewport source rectangle in the original raster's coordinates.
    pub source: Rectangle<f64, BufferCoords>,
    /// Transformation applied when mapping the raster to the destination.
    pub transform: Transform,
    /// Multiplier applied to the premultiplied color and alpha channels.
    pub opacity: f32,
    /// Applied surface-local opaque regions in destination coordinates.
    /// A separate alpha multiplier may still attenuate the whole surface.
    pub opaque_regions: &'a [Rectangle<i32, Logical>],
    /// Damage of the committed raster, independent of later attachments.
    pub damage: &'a DamageSnapshot<i32, BufferCoords>,
}

struct SurfaceNode {
    surface: wl_surface::WlSurface,
    offset: Point<i32, Logical>,
    content: SurfaceContent,
}

/// An ordered tree of mapped attachments with their applied view, alpha and damage.
/// Capture on the dispatch thread after applying synchronized subsurface commits.
#[derive(Default)]
pub struct SurfaceTreeSnapshot(Vec<SurfaceNode>);

impl fmt::Debug for SurfaceTreeSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SurfaceTreeSnapshot")
            .field("surfaces", &self.0.len())
            .finish()
    }
}

impl SurfaceTreeSnapshot {
    /// Retain the contents of the root and mapped descendants, in stacking order.
    pub fn capture(root: &wl_surface::WlSurface) -> Self {
        let previous = compositor::with_states(root, |states| {
            states.data_map.get::<LastMappedCount>().map_or(0, |count| count.0.get())
        });
        let mut nodes = Vec::new();
        compositor::with_surface_tree_downward(
            root,
            Point::from((0, 0)),
            |_, states, offset| {
                let view = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()
                    .and_then(|data| data.lock().unwrap().view());
                match view {
                    Some(view) => TraversalAction::DoChildren(*offset + view.offset),
                    None => TraversalAction::SkipChildren,
                }
            },
            |surface, states, offset| {
                if let Some(content) = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()
                    .and_then(|data| SurfaceContent::capture(&data.lock().unwrap()))
                {
                    if nodes.is_empty() {
                        nodes.reserve_exact(previous);
                    }
                    nodes.push(SurfaceNode {
                        surface: surface.clone(),
                        offset: *offset + content.view.offset,
                        content,
                    });
                }
            },
            |_, _, _| true,
        );
        if nodes.len() != previous {
            compositor::with_states(root, |states| {
                states.data_map.get_or_insert(|| LastMappedCount(Cell::new(0))).0.set(nodes.len());
            });
            if nodes.len() < previous / 2 {
                nodes.shrink_to_fit();
            }
        }
        Self(nodes)
    }

    /// Mapped surfaces in the stacking order of the captured attachments.
    pub fn surfaces(&self) -> impl ExactSizeIterator<Item = &wl_surface::WlSurface> {
        self.0.iter().map(|node| &node.surface)
    }

    /// Retained buffers in the same stacking order as [Self::surfaces].
    /// Imports must use these attachments even if the client has since committed another buffer.
    pub fn buffers(&self) -> impl ExactSizeIterator<Item = &Buffer> {
        self.0.iter().map(|node| &node.content.buffer)
    }

    /// Geometry and sampling metadata for the captured buffers, in the same
    /// order as [Self::surfaces]. No texture import or live state is required.
    pub fn buffer_views(&self) -> impl ExactSizeIterator<Item = SurfaceBufferView<'_>> {
        self.0.iter().map(|node| {
            let content = &node.content;
            SurfaceBufferView {
                buffer: &content.buffer,
                dimensions: content.buffer_dimensions,
                source: content.source(),
                transform: content.buffer_transform,
                opacity: content.alpha_multiplier,
                opaque_regions: &content.opaque_regions,
                damage: &content.damage,
            }
        })
    }

    /// Identities used by render elements produced from the captured attachments.
    pub fn element_ids(&self) -> impl ExactSizeIterator<Item = Id> + '_ {
        self.surfaces().map(Id::from_wayland_resource)
    }

    /// Number of mapped attachments an importing renderer should materialize.
    pub fn mapped_count(&self) -> usize {
        self.0.len()
    }

    /// Whether both snapshots produce the same ordered elements, including damage.
    pub fn same_contents(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().zip(&other.0).all(|(a, b)| {
            let (left, right) = (&a.content, &b.content);
            a.surface == b.surface && a.offset == b.offset
                && left.same_source(right)
                && left.damage.current_commit() == right.damage.current_commit()
        })
    }

    /// Logical destinations of all mapped attachments relative to the root.
    /// Includes synchronized subsurface positions and applied viewport destinations.
    pub fn destinations(&self) -> impl Iterator<Item = Rectangle<i32, Logical>> + '_ {
        self.0.iter().map(|node| Rectangle::new(node.offset, node.content.view.dst))
    }

    /// Whether the mapped tree contained this surface at capture time.
    pub fn contains(&self, surface: &wl_surface::WlSurface) -> bool {
        self.0.iter().any(|node| &node.surface == surface)
    }

    /// Materialize the captured tree on the GLES or other importing renderer.
    pub fn render_elements<R: Renderer + ImportAll>(
        &self,
        renderer: &mut R,
        location: Point<i32, Physical>,
        scale: Scale<f64>,
        alpha: f32,
        kind: Kind,
    ) -> Vec<WaylandSurfaceRenderElement<R>>
    where
        R::TextureId: Clone + 'static,
    {
        let mut elements = Vec::with_capacity(self.0.len());
        self.append_elements(renderer, location, scale, alpha, kind, &mut elements);
        elements
    }

    /// Append this tree to an existing stack without allocating an intermediate vector.
    pub fn append_elements<R: Renderer + ImportAll>(
        &self,
        renderer: &mut R,
        location: Point<i32, Physical>,
        scale: Scale<f64>,
        alpha: f32,
        kind: Kind,
        elements: &mut Vec<WaylandSurfaceRenderElement<R>>,
    ) where
        R::TextureId: Clone + 'static,
    {
        elements.reserve(self.0.len());
        for node in &self.0 {
            match node.content.texture(renderer, &node.surface) {
                Ok(Some(texture)) => elements.push(WaylandSurfaceRenderElement {
                    id: Id::from_wayland_resource(&node.surface),
                    location: location.to_f64() + node.offset.to_f64().to_physical(scale),
                    alpha: alpha * node.content.alpha_multiplier,
                    kind,
                    content: node.content.clone(),
                    linear_filter_damage: false,
                    texture,
                }),
                Ok(None) => {}
                Err(error) => warn!("Failed to import captured attachment: {}", error),
            }
        }
    }
}
