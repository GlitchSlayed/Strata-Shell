//! Element to render a wayland surface
//!
//! # Why use this implementation
//!
//! The [`WaylandSurfaceRenderElement`] provides an easy way to
//! integrate a [`WlSurface`](wayland_server::protocol::wl_surface::WlSurface) in the smithay rendering pipeline
//!
//! # How to use it
//!
//! [`WaylandSurfaceRenderElement::from_surface`] allows you to obtain a [`WaylandSurfaceRenderElement`] for a single [`WlSurface`](wayland_server::protocol::wl_surface::WlSurface).
//! To retrieve [`WaylandSurfaceRenderElement`]s for a whole surface tree you can use [`render_elements_from_surface_tree`].
//!
//! ```no_run
//! # #[cfg(all(
//! #     feature = "wayland_frontend",
//! #     feature = "backend_egl",
//! #     feature = "use_system_lib"
//! # ))]
//! # use smithay::backend::{
//! #     egl::{self, display::EGLBufferReader},
//! #     renderer::ImportEgl,
//! # };
//! # use smithay::{
//! #     backend::allocator::{Fourcc, dmabuf::Dmabuf},
//! #     backend::renderer::{
//! #         Color32F, DebugFlags, Frame, ImportDma, ImportDmaWl, ImportMem, ImportMemWl, Renderer, Texture,
//! #         TextureFilter, sync::SyncPoint, test::{DummyRenderer, DummyFramebuffer},
//! #     },
//! #     utils::{Buffer, Physical},
//! #     wayland::compositor::SurfaceData,
//! # };
//! use smithay::{
//!     backend::renderer::{
//!         damage::OutputDamageTracker,
//!         element::{
//!             Kind,
//!             surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
//!         },
//!     },
//!     utils::{Point, Rectangle, Size, Transform},
//! };
//! # use wayland_server::{backend::ObjectId, protocol::wl_surface::WlSurface, Resource};
//! # let display = wayland_server::Display::<()>::new().unwrap();
//! # let dh = display.handle();
//! # let surface = WlSurface::from_id(&dh, ObjectId::null()).unwrap();
//!
//! // Initialize a static damage tracked renderer
//! let mut damage_tracker = OutputDamageTracker::new((800, 600), 1.0, Transform::Normal);
//! # let mut renderer = DummyRenderer::default();
//! # let mut framebuffer = DummyFramebuffer;
//!
//! loop {
//!     // Create the render elements from the surface
//!     let location = Point::from((100, 100));
//!     let render_elements: Vec<WaylandSurfaceRenderElement<DummyRenderer>> =
//!         render_elements_from_surface_tree(&mut renderer, &surface, location, 1.0, 1.0, Kind::Unspecified);
//!
//!     // Render the element(s)
//!     damage_tracker
//!         .render_output(&mut renderer, &mut framebuffer, 0, &*render_elements, [0.8, 0.8, 0.9, 1.0])
//!         .expect("failed to render output");
//! }
//! ```

mod snapshot;
pub use snapshot::{SurfaceBufferView, SurfaceTreeSnapshot};
use snapshot::SurfaceContent;

use std::fmt;

use tracing::{instrument, warn};
use wayland_server::protocol::wl_surface;

use crate::{
    backend::renderer::{
        Color32F, Frame, ImportAll, Renderer, Texture,
        utils::{
            Buffer, DamageSet, DamageSnapshot, OpaqueRegions, RendererSurfaceState,
            RendererSurfaceStateUserData, SurfaceView,
        },
    },
    utils::{
        Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Scale, Size, Transform,
        user_data::UserDataMap,
    },
    wayland::{
        compositor::{self, SurfaceData, TraversalAction},
    },
};

use super::{CommitCounter, Element, Id, Kind, RenderElement, UnderlyingStorage};

/// Ways to evaluation the [`Kind`] of a surface.
pub enum KindEvaluation {
    /// Static evaluation, which will always return the same [`Kind`]
    Static(Kind),
    /// Dynamic evaluation, which will return a [`Kind`] based on the [`SurfaceData`]
    Dynamic(fn(&SurfaceData) -> Kind),
    /// Dynamic evaluation, which will return a [`Kind`] based on the [`SurfaceData`] and potentially additional captured context.
    Closure(Box<dyn Fn(&SurfaceData) -> Kind>),
}

impl fmt::Debug for KindEvaluation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KindEvaluation::Static(kind) => kind.fmt(f),
            _ => f.write_str("Kind::<dynamic>"),
        }
    }
}

impl From<Kind> for KindEvaluation {
    fn from(value: Kind) -> Self {
        KindEvaluation::Static(value)
    }
}

impl<F: Fn(&SurfaceData) -> Kind + 'static> From<F> for KindEvaluation {
    fn from(value: F) -> Self {
        KindEvaluation::Closure(Box::new(value))
    }
}

// TODO: specialization
/*
impl From<fn(&SurfaceData) -> Kind> for KindEvaluation {
    fn from(value: fn(&SurfaceData) -> Kind) -> Self {
        KindEvaluation::Dynamic(value)
    }
}
*/

impl KindEvaluation {
    /// Create a `KindEvaluation` from a pure function.
    ///
    /// Using this instead of the `From`-implementation skips boxing
    /// and thus can provide better performance as it is not relying on dynamic dispatching.
    pub fn from_fn(func: fn(&SurfaceData) -> Kind) -> Self {
        KindEvaluation::Dynamic(func)
    }

    /// Evaluates the `Kind` for a given `SurfaceData` struct.
    pub fn eval(&self, data: &SurfaceData) -> Kind {
        match self {
            KindEvaluation::Static(res) => *res,
            KindEvaluation::Dynamic(func) => func(data),
            KindEvaluation::Closure(func) => func(data),
        }
    }
}

/// Retrieve the [`WaylandSurfaceRenderElement`]s for a surface tree
#[instrument(level = "trace", skip(renderer, location, scale, kind))]
#[profiling::function]
pub fn render_elements_from_surface_tree<R, E>(
    renderer: &mut R,
    surface: &wl_surface::WlSurface,
    location: impl Into<Point<i32, Physical>>,
    scale: impl Into<Scale<f64>>,
    alpha: f32,
    kind: impl Into<KindEvaluation>,
) -> Vec<E>
where
    R: Renderer + ImportAll,
    R::TextureId: Clone + 'static,
    E: From<WaylandSurfaceRenderElement<R>>,
{
    let location = location.into().to_f64();
    let scale = scale.into();
    let kind = kind.into();
    let mut surfaces: Vec<E> = Vec::new();

    compositor::with_surface_tree_downward(
        surface,
        location,
        |_, states, location| {
            let mut location = *location;
            let data = states.data_map.get::<RendererSurfaceStateUserData>();

            if let Some(data) = data {
                if let Some(view) = data.lock().unwrap().view() {
                    location += view.offset.to_f64().to_physical(scale);
                    TraversalAction::DoChildren(location)
                } else {
                    TraversalAction::SkipChildren
                }
            } else {
                TraversalAction::SkipChildren
            }
        },
        |surface, states, location| {
            let mut location = *location;
            let kind = kind.eval(states);
            let data = states.data_map.get::<RendererSurfaceStateUserData>();

            if let Some(data) = data {
                let has_view = if let Some(view) = data.lock().unwrap().view() {
                    location += view.offset.to_f64().to_physical(scale);
                    true
                } else {
                    false
                };

                if has_view {
                    match WaylandSurfaceRenderElement::from_surface(
                        renderer, surface, states, location, alpha, kind,
                    ) {
                        Ok(Some(surface)) => surfaces.push(surface.into()),
                        Ok(None) => {} // surface is not mapped
                        Err(err) => {
                            warn!("Failed to import surface: {}", err);
                        }
                    };
                }
            }
        },
        |_, _, _| true,
    );

    surfaces
}

/// Texture used for the [`WaylandSurfaceRenderElement`]
#[derive(Debug)]
pub enum WaylandSurfaceTexture<R: Renderer> {
    /// A renderer texture
    Texture(R::TextureId),
    /// A solid color
    SolidColor(Color32F),
}

/// A single surface render element
pub struct WaylandSurfaceRenderElement<R: Renderer> {
    id: Id,
    location: Point<f64, Physical>,
    alpha: f32,
    kind: Kind,

    content: SurfaceContent,
    linear_filter_damage: bool,
    texture: WaylandSurfaceTexture<R>,
}

impl<R: Renderer> fmt::Debug for WaylandSurfaceRenderElement<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaylandSurfaceRenderElement")
            .field("id", &self.id)
            .field("location", &self.location)
            .finish()
    }
}

impl<R: Renderer + ImportAll> WaylandSurfaceRenderElement<R> {
    /// Create a render element from a surface
    #[profiling::function]
    pub fn from_surface(
        renderer: &mut R,
        surface: &wl_surface::WlSurface,
        states: &SurfaceData,
        location: Point<f64, Physical>,
        alpha: f32,
        kind: Kind,
    ) -> Result<Option<Self>, R::Error>
    where
        R::TextureId: Clone + 'static,
    {
        let id = Id::from_wayland_resource(surface);
        let Some(data_ref) = states.data_map.get::<RendererSurfaceStateUserData>() else {
            return Ok(None);
        };
        let mut data = data_ref.lock().unwrap();
        data.import(renderer, states)?;
        let Some(content) = SurfaceContent::capture(&data) else { return Ok(None) };
        let Some(texture) = content.cached_texture(renderer, &data) else { return Ok(None) };
        Ok(Some(Self {
            id,
            location,
            alpha: alpha * content.alpha_multiplier,
            kind,
            content,
            linear_filter_damage: false,
            texture,
        }))
    }

    fn size(&self, scale: impl Into<Scale<f64>>) -> Size<i32, Physical> {
        ((self.content.view.dst.to_f64().to_physical(scale).to_point() + self.location).to_i32_round()
            - self.location.to_i32_round())
        .to_size()
    }

    /// Whether buffer damage alone describes differences from an earlier element
    /// at the same output scale. A replacement attachment needs its full bounds.
    pub fn same_mapping(&self, previous: &Self) -> bool {
        self.id == previous.id
            && self.location == previous.location
            && self.alpha == previous.alpha
            && self.linear_filter_damage == previous.linear_filter_damage
            && self.content.same_source(&previous.content)
    }

    /// Place an already imported surface at another integer output offset.
    /// The attachment, sampling coordinates and damage history stay shared.
    pub fn translated(&self, offset: Point<i32, Physical>) -> Self
    where
        R::TextureId: Clone,
    {
        let texture = match &self.texture {
            WaylandSurfaceTexture::Texture(texture) => WaylandSurfaceTexture::Texture(texture.clone()),
            WaylandSurfaceTexture::SolidColor(color) => WaylandSurfaceTexture::SolidColor(*color),
        };
        Self {
            id: self.id.clone(),
            location: self.location + offset.to_f64(),
            alpha: self.alpha,
            kind: self.kind,
            content: self.content.clone(),
            linear_filter_damage: self.linear_filter_damage,
            texture,
        }
    }

    /// Include neighboring samples in damage when drawing a scaled, linearly filtered surface.
    /// The footprint is expanded in buffer texels before the viewport is applied.
    pub fn with_linear_filter_damage(mut self) -> Self {
        self.linear_filter_damage = true;
        self
    }

    /// Get the buffer dimensions in logical coordinates
    pub fn buffer_size(&self) -> Size<i32, Logical> {
        self.content.buffer_dimensions
            .to_logical(self.content.buffer_scale, self.content.buffer_transform)
    }

    /// Get the view into the surface
    pub fn view(&self) -> SurfaceView {
        self.content.view
    }

    /// Get the buffer texture
    pub fn texture(&self) -> &WaylandSurfaceTexture<R> {
        &self.texture
    }

    /// Get the buffer
    pub fn buffer(&self) -> &Buffer {
        &self.content.buffer
    }
}

// GTK can round a viewport's ARGB allocation up while its painter only
// fills the requested fractional extent. Keep the last partially painted
// texel and every destination pixel that samples it out of the opacity hint.
fn opaque_viewport_extent(logical: i32, scale: f64, texels: i32, raster: i32) -> i32 {
    let extent = f64::from(logical) * scale;
    // A protocol scale such as 132/120 can put a mathematically integral
    // extent a few floating-point ulps on either side of its pixel boundary.
    let padding = f64::from(texels) - extent;
    let tolerance = 4.0 * f64::EPSILON * extent.abs();
    if texels <= 0 || padding <= tolerance || padding >= 1.0 - tolerance {
        return raster;
    }
    let (texels, raster) = (i64::from(texels), i64::from(raster));
    // The last fully painted center is texels - 1.5. Project it exactly.
    (((2 * texels - 3) * raster + texels) / (2 * texels)).clamp(0, raster) as i32
}

// First and last output pixels whose bilinear samples stay inside the hinted
// source texels. At the actual buffer edge GLES clamps the texture coordinate.
fn opaque_sample_range(
    bounds: (i32, i32),
    logical: i32,
    raster: i32,
    src: (f64, f64),
    buffer: f64,
) -> (i32, i32) {
    let (from, to) = bounds;
    let (offset, span) = src;
    let buffer_per_logical = span / logical as f64;
    let output_per_texel = raster as f64 / span;
    let first_center = (offset + from as f64 * buffer_per_logical - 0.5).ceil() + 0.5;
    let last_center = (offset + to as f64 * buffer_per_logical - 0.5).ceil() - 0.5;
    let first = if from == 0 && offset == 0.0 {
        0
    } else {
        ((first_center - offset) * output_per_texel - 0.5).ceil() as i32
    };
    let end = if to == logical && offset + span >= buffer {
        raster
    } else {
        (((last_center - offset) * output_per_texel - 0.5).floor() as i32).saturating_add(1)
    };
    (first, end)
}

/// At one texel per physical pixel the two transformed edges give the exact
/// destination footprint, including for reflected quarter turns. The result
/// is relative to the destination origin and excludes texels outside the crop.
pub fn aligned_damage(
    damage: Rectangle<i32, BufferCoords>,
    source: Rectangle<i32, BufferCoords>,
    transform: Transform,
) -> Option<Rectangle<i32, Physical>> {
    let clipped = damage.intersection(source)?;
    let start = clipped.loc - source.loc;
    let end = start + clipped.size;
    let bounds = Rectangle::bounding_box([
        transform.transform_point_in(start, &source.size),
        transform.transform_point_in(end, &source.size),
    ]);
    Some(Rectangle::new(
        (bounds.loc.x, bounds.loc.y).into(),
        (bounds.size.w, bounds.size.h).into(),
    ))
}

impl<R: Renderer + ImportAll> Element for WaylandSurfaceRenderElement<R> {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.content.damage.current_commit()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        Rectangle::new(self.location.to_i32_round(), self.size(scale))
    }

    fn src(&self) -> Rectangle<f64, BufferCoords> {
        self.content.view.src.to_buffer(
            self.content.buffer_scale as f64,
            self.content.buffer_transform,
            &self.buffer_size().to_f64(),
        )
    }

    fn transform(&self) -> Transform {
        self.content.buffer_transform
    }

    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        if commit == Some(self.current_commit()) {
            return DamageSet::default();
        }
        let dst_size = self.size(scale);
        let Some(history) = self.content.damage.commits_since(commit) else {
            return DamageSet::from_slice(&[Rectangle::from_size(dst_size)]);
        };
        let mut changes = history.flatten();
        let src = self.content.view.src.upscale(self.content.buffer_scale as f64);
        let fractional_crop = [src.loc.x, src.loc.y, src.size.w, src.size.h]
            .into_iter()
            .any(|v| v.fract() != 0.0);
        let same_grid = !fractional_crop
            && src.size.w == f64::from(dst_size.w)
            && src.size.h == f64::from(dst_size.h);
        if same_grid && !self.linear_filter_damage {
            // Use the raw source rectangle passed to draw(), including its offset.
            let source = self.src().to_i32_round();
            return changes
                .filter_map(|damage| aligned_damage(*damage, source, self.content.buffer_transform))
                .collect();
        }

        let rotated_axes = matches!(
            self.content.buffer_transform,
            Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
        );
        if fractional_crop
            || rotated_axes
            || (self.linear_filter_damage && self.content.buffer_transform != Transform::Normal)
        {
            let source = self.src();
            // A bilinear sample can reach the texel on either side of a crop edge.
            let footprint = Rectangle::new(
                (source.loc.x - 1.0, source.loc.y - 1.0).into(),
                (source.size.w + 2.0, source.size.h + 2.0).into(),
            );
            return if changes.any(|r| footprint.overlaps(r.to_f64())) {
                DamageSet::from_slice(&[Rectangle::from_size(dst_size)])
            } else {
                DamageSet::default()
            };
        }
        changes
            .filter_map(|rect| {
                let mut rect = rect.to_f64();
                rect.loc.x -= 1.0;
                rect.loc.y -= 1.0;
                rect.size.w += 2.0;
                rect.size.h += 2.0;
                rect
                    // first bring the damage into logical space
                    // Note: We use f64 for this as the damage could
                    // be not dividable by the buffer scale without
                    // a rest
                    .to_logical(
                        self.content.buffer_scale as f64,
                        self.content.buffer_transform,
                        &self.content.buffer_dimensions.to_f64(),
                    )
                    // then crop by the surface view (viewporter for example could define a src rect)
                    .intersection(self.content.view.src)
                    // move and scale the cropped rect (viewporter could define a dst size)
                    .map(|rect| self.content.view.rect_to_global(rect).to_i32_up::<i32>())
                    // now bring the damage to physical space
                    .map(|rect| {
                        // We calculate the scale between to rounded
                        // surface size and the scaled surface size
                        // and use it to scale the damage to the rounded
                        // surface size by multiplying the output scale
                        // with the result.
                        let surface_scale = dst_size.to_f64() / self.content.view.dst.to_f64().to_physical(scale);
                        rect.to_physical_precise_up(surface_scale * scale)
                    })
            })
            .collect::<DamageSet<_, _>>()
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        if self.alpha < 1.0 || self.content.opaque_regions.is_empty() || self.content.view.dst.is_empty() {
            return OpaqueRegions::default();
        }

        let logical = self.content.view.dst;
        let raster = self.size(scale);
        let factor = Scale::from((raster.w as f64 / logical.w as f64, raster.h as f64 / logical.h as f64));
        let src = self.content.view.src.upscale(self.content.buffer_scale as f64);
        let buffer = self.content.buffer_transform.transform_size(self.content.buffer_dimensions);
        let full_source = src.loc.x == 0.0 && src.loc.y == 0.0
            && src.size.w == f64::from(buffer.w) && src.size.h == f64::from(buffer.h);
        let opaque_extent = if full_source && self.content.buffer_has_alpha {
            Size::from((
                opaque_viewport_extent(logical.w, scale.x, buffer.w, raster.w),
                opaque_viewport_extent(logical.h, scale.y, buffer.h, raster.h),
            ))
        } else {
            raster
        };
        if opaque_extent.is_empty() {
            return OpaqueRegions::default();
        }
        self.content.opaque_regions
            .iter()
            .filter_map(|r| {
                // Only whole pixels inside the opaque region may hide the backdrop.
                // Use the actual destination after both surface edges are rounded.
                if *r == Rectangle::from_size(logical) && full_source {
                    return Some(Rectangle::from_size(opaque_extent));
                }
                // A toolkit can rasterize at the preferred scale and round up
                // its viewport buffer. Keep the interior common to that grid
                // and the drawn grid. A region reaching a surface edge has no
                // adjacent surface pixels on that side.
                let far = r.loc + r.size.to_point();
                let raster_start: Point<i32, Physical> = r.loc.to_physical_precise_ceil(factor);
                let logical_start: Point<i32, Physical> = r.loc.to_physical_precise_ceil(scale);
                let (first_x, end_x) = opaque_sample_range((r.loc.x, far.x), logical.w, raster.w,
                    (src.loc.x, src.size.w), buffer.w as f64);
                let (first_y, end_y) = opaque_sample_range((r.loc.y, far.y), logical.h, raster.h,
                    (src.loc.y, src.size.h), buffer.h as f64);
                let start = Point::from((raster_start.x.max(logical_start.x).max(first_x),
                    raster_start.y.max(logical_start.y).max(first_y)));
                let raster_end: Point<i32, Physical> = far.to_physical_precise_floor(factor);
                let logical_end: Point<i32, Physical> = far.to_physical_precise_floor(scale);
                let end = Point::from((
                    (if far.x == logical.w { raster.w } else { raster_end.x.min(logical_end.x) }).min(end_x).min(opaque_extent.w),
                    (if far.y == logical.h { raster.h } else { raster_end.y.min(logical_end.y) }).min(end_y).min(opaque_extent.h),
                ));
                (start.x < end.x && start.y < end.y).then(|| Rectangle::from_extremities(start, end))
            })
            .collect::<OpaqueRegions<_, _>>()
    }

    fn alpha(&self) -> f32 {
        self.alpha
    }

    fn kind(&self) -> Kind {
        self.kind
    }
}

impl<R> RenderElement<R> for WaylandSurfaceRenderElement<R>
where
    R: Renderer + ImportAll,
    R::TextureId: Texture + 'static,
{
    #[inline]
    fn underlying_storage(&self, _renderer: &mut R) -> Option<UnderlyingStorage<'_>> {
        Some(UnderlyingStorage::Wayland(&self.content.buffer))
    }

    #[instrument(level = "trace", skip(frame))]
    #[profiling::function]
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        _cache: Option<&UserDataMap>,
    ) -> Result<(), R::Error> {
        match self.texture {
            WaylandSurfaceTexture::Texture(ref texture) => {
                #[cfg(feature = "backend_drm")]
                if self.content.buffer.has_explicit_release() {
                    frame.track_client_read(&self.content.buffer);
                }
                frame.render_texture_from_to(
                    texture, src, dst, damage, opaque_regions, self.content.buffer_transform, self.alpha,
                )
            }
            WaylandSurfaceTexture::SolidColor(color) => frame.draw_solid(dst, damage, color * self.alpha),
        }
    }
}
