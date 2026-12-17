mod damage;
use damage::join_buffer_damage;

#[cfg(feature = "backend_drm")]
use crate::wayland::drm_syncobj::{DrmSyncPoint, DrmSyncobjCachedState};
use crate::{
    backend::renderer::{
        ContextId, ErasedContextId, ImportAll, Renderer, Texture, buffer_dimensions, buffer_has_alpha,
        element::RenderElement,
    },
    utils::{Buffer as BufferCoord, Coordinate, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
    wayland::{
        alpha_modifier::AlphaModifierSurfaceCachedState,
        compositor::{
            self, BufferAssignment, Damage, RectangleKind, SUBSURFACE_ROLE, SubsurfaceCachedState,
            SurfaceAttributes, SurfaceData, TraversalAction, add_destruction_hook, is_sync_subsurface,
            with_surface_tree_downward, with_surface_tree_upward,
        },
        viewporter,
    },
};

use std::{
    any::Any,
    collections::HashMap,
    sync::{Arc, Mutex},
};

use super::{CommitCounter, DamageBag, DamageSet, DamageSnapshot, SurfaceView};
use tracing::{error, instrument, warn};
use wayland_server::protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface};

/// Type stored in WlSurface states data_map
///
/// ```rs
/// compositor::with_states(surface, |states| {
///     let data = states.data_map.get::<RendererSurfaceStateUserData>();
/// });
/// ```
pub type RendererSurfaceStateUserData = Mutex<RendererSurfaceState>;

/// Surface state for rendering related data
#[derive(Debug)]
pub struct RendererSurfaceState {
    pub(crate) buffer_dimensions: Option<Size<i32, BufferCoord>>,
    pub(crate) buffer_scale: i32,
    pub(crate) buffer_transform: Transform,
    pub(crate) alpha_multiplier: f32,
    pub(crate) buffer_has_alpha: Option<bool>,
    pub(crate) buffer: Option<Buffer>,
    pub(crate) damage: DamageBag<i32, BufferCoord>,
    pub(crate) renderer_seen: HashMap<ErasedContextId, CommitCounter>,
    pub(crate) textures: HashMap<ErasedContextId, Box<dyn Any>>,
    pub(crate) surface_view: Option<SurfaceView>,
    pub(crate) opaque_regions: Vec<Rectangle<i32, Logical>>,
}

impl Default for RendererSurfaceState {
    fn default() -> Self {
        Self {
            buffer_dimensions: None,
            buffer_scale: 0,
            buffer_transform: Transform::default(),
            alpha_multiplier: 1.0,
            buffer_has_alpha: None,
            buffer: None,
            // Client commits can advance several times while a rendered frame is in flight.
            damage: DamageBag::new(16),
            renderer_seen: HashMap::new(),
            textures: HashMap::new(),
            surface_view: None,
            opaque_regions: Vec::new(),
        }
    }
}

/// SAFETY: Only thing unsafe here is the `Box<dyn Any>`, which are the textures.
/// Those are guarded by our Renderers handling thread-safety and the `ContextId`.
/// Theoretically a renderer could be thread-safe, but its texture type isn't, but that is **very** theoretical.
unsafe impl Send for RendererSurfaceState {}
unsafe impl Sync for RendererSurfaceState {}

#[derive(Debug)]
struct InnerBuffer {
    buffer: WlBuffer,
    #[cfg(feature = "backend_drm")]
    acquire_point: Option<DrmSyncPoint>,
    #[cfg(feature = "backend_drm")]
    release: Option<Box<ExplicitRelease>>,
}

impl Drop for InnerBuffer {
    #[inline]
    fn drop(&mut self) {
        #[cfg(feature = "backend_drm")]
        if let Some(release) = &mut self.release {
            if let Err(err) = release.reads.get_mut().unwrap().release(
                |fd| release.point.import_sync_file(fd),
                || release.point.signal(),
            ) {
                tracing::error!("Could not complete client buffer release: {err}");
            }
            return;
        }
        self.buffer.release();
    }
}

#[cfg(feature = "backend_drm")]
#[derive(Debug)]
struct ExplicitRelease {
    point: DrmSyncPoint,
    reads: Mutex<super::super::sync::BufferReadFences>,
}

/// A wayland buffer
#[derive(Debug, Clone)]
pub struct Buffer {
    inner: Arc<InnerBuffer>,
}

impl Buffer {
    /// Whether two snapshots retain the exact same committed attachment and release point.
    pub fn same_attachment(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Create a buffer with implicit sync
    pub fn with_implicit(buffer: WlBuffer) -> Self {
        Self {
            inner: Arc::new(InnerBuffer {
                buffer,
                #[cfg(feature = "backend_drm")]
                acquire_point: None,
                #[cfg(feature = "backend_drm")]
                release: None,
            }),
        }
    }

    /// Create a buffer with explicit acquire and release sync points
    #[cfg(feature = "backend_drm")]
    pub fn with_explicit(buffer: WlBuffer, acquire_point: DrmSyncPoint, release_point: DrmSyncPoint) -> Self {
        Self {
            inner: Arc::new(InnerBuffer {
                buffer,
                acquire_point: Some(acquire_point),
                release: Some(Box::new(ExplicitRelease {
                    point: release_point,
                    reads: Mutex::default(),
                })),
            }),
        }
    }

    #[cfg(feature = "backend_drm")]
    pub(crate) fn has_explicit_release(&self) -> bool {
        self.inner.release.is_some()
    }

    /// Associate a submitted GPU read with this attachment's explicit release.
    /// Reuse a stream identity only for ordered work whose newest completion
    /// also covers all earlier reads. Implicit attachments are unaffected.
    #[cfg(feature = "backend_drm")]
    pub fn record_read(&self, stream: &Arc<()>, fence: &super::super::sync::SyncPoint) {
        if let Some(release) = &self.inner.release {
            release.reads.lock().unwrap().record(stream, fence);
        }
    }

    /// Export the attachment's explicit acquire as a sync_file, if present.
    /// A failed export must not be interpreted as an implicit attachment.
    #[cfg(feature = "backend_drm")]
    pub fn export_acquire_sync_file(&self) -> std::io::Result<Option<std::os::fd::OwnedFd>> {
        self.acquire_point()
            .map(DrmSyncPoint::export_sync_file)
            .transpose()
    }

    #[cfg(feature = "backend_drm")]
    pub(crate) fn acquire_point(&self) -> Option<&DrmSyncPoint> {
        self.inner.acquire_point.as_ref()
    }
}

impl std::ops::Deref for Buffer {
    type Target = WlBuffer;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.inner.buffer
    }
}

impl PartialEq<WlBuffer> for Buffer {
    #[inline]
    fn eq(&self, other: &WlBuffer) -> bool {
        self.inner.buffer == *other
    }
}

impl PartialEq<WlBuffer> for &Buffer {
    #[inline]
    fn eq(&self, other: &WlBuffer) -> bool {
        self.inner.buffer == *other
    }
}

impl RendererSurfaceState {
    #[profiling::function]
    pub(crate) fn update_buffer(&mut self, states: &SurfaceData) -> bool {
        let mut guard = states.cached_state.get::<SurfaceAttributes>();
        let attrs = guard.current();

        let new_buffer = matches!(attrs.buffer, Some(BufferAssignment::NewBuffer(_)));
        match attrs.buffer.take() {
            Some(BufferAssignment::NewBuffer(buffer)) => {
                self.buffer_dimensions = buffer_dimensions(&buffer);
                if self.buffer_dimensions.is_none() {
                    // This results in us rendering nothing (can happen e.g. for failed egl-buffer-calls),
                    // but it is better than crashing the compositor for a bad buffer
                    attrs.damage.clear();
                    let was_mapped = self.surface_view.is_some();
                    self.reset();
                    return was_mapped;
                }
                self.buffer_has_alpha = buffer_has_alpha(&buffer);

                // Explicit points belong to an attachment, including a second
                // commit of the same wl_buffer. Keep the previous read alive
                // independently until its render elements and GPU use retire.
                #[cfg(feature = "backend_drm")]
                let explicit = states.cached_state.get_if_present::<DrmSyncobjCachedState>().and_then(|mut cache| {
                    let points = cache.current();
                    points.acquire_point.take().zip(points.release_point.take())
                });
                #[cfg(feature = "backend_drm")]
                let keep = explicit.is_none() && self.buffer.as_ref()
                    .is_some_and(|b| b == buffer && !b.has_explicit_release());
                #[cfg(not(feature = "backend_drm"))]
                let keep = self.buffer.as_ref().is_some_and(|b| b == buffer);
                if !keep {
                    #[cfg(feature = "backend_drm")]
                    let attachment = match explicit {
                        Some((acquire, release)) => Buffer::with_explicit(buffer, acquire, release),
                        None => Buffer::with_implicit(buffer),
                    };
                    #[cfg(not(feature = "backend_drm"))]
                    let attachment = Buffer::with_implicit(buffer);
                    self.buffer = Some(attachment);
                }

                self.textures.clear();
            }
            Some(BufferAssignment::Removed) => {
                attrs.damage.clear();
                let was_mapped = self.surface_view.is_some();
                self.reset();
                return was_mapped;
            }
            None => {}
        };

        let Some(buffer_dimensions) = self.buffer_dimensions else {
            attrs.damage.clear();
            return false;
        };

        // These double-buffered surface properties also apply to the current attachment.
        self.buffer_scale = attrs.buffer_scale;
        self.buffer_transform = attrs.buffer_transform.into();
        let previous_alpha = self.alpha_multiplier;
        self.alpha_multiplier = states.cached_state.get_if_present::<AlphaModifierSurfaceCachedState>()
            .and_then(|mut cache| cache.current().multiplier())
            .map(|factor| {
                // Only the exact protocol maximum is proof of opacity for
                // scanout, occlusion and skipping a lock background clear.
                if factor == u32::MAX {
                    1.0
                } else {
                    (factor as f32 / u32::MAX as f32).min(1.0_f32.next_down())
                }
            })
            .unwrap_or(1.0);

        let surface_size = buffer_dimensions.to_logical(self.buffer_scale, self.buffer_transform);
        let surface_view = SurfaceView::from_states(states, surface_size, attrs.client_scale);
        let surface_view_changed = self.surface_view.replace(surface_view) != Some(surface_view);

        if !attrs.damage.is_empty() {
            let previous = self.damage.current_commit();
            let buffer_damage = attrs.damage.drain(..).flat_map(|dmg| {
                match dmg {
                    Damage::Buffer(rect) => rect,
                    // As for viewport crops, return from the oriented surface
                    // to raw buffer texels before storing this damage.
                    Damage::Surface(rect) => surface_view.rect_to_local(rect).to_i32_up().to_buffer(
                        self.buffer_scale,
                        self.buffer_transform.invert(),
                        &surface_size,
                    ),
                }
                .intersection(Rectangle::from_size(buffer_dimensions))
            });
            self.damage.add(join_buffer_damage(buffer_damage));
            if !new_buffer && self.damage.current_commit() != previous {
                self.textures.clear();
            }
        }

        // A region-only commit also changes what the compositor may occlude.
        let region_changed = std::mem::take(&mut attrs.opaque_region_changed);
        if new_buffer || surface_view_changed || region_changed {
            self.opaque_regions.clear();
            if !self.buffer_has_alpha.unwrap_or(true) {
                self.opaque_regions.push(Rectangle::from_size(surface_view.dst))
            } else if let Some(region_attributes) = &attrs.opaque_region {
                let opaque_regions = region_attributes
                    .rects
                    .iter()
                    .filter_map(|(kind, rect)| {
                        rect.intersection(Rectangle::from_size(surface_view.dst)).map(|r| (kind, r))
                    })
                    .fold(
                        std::mem::take(&mut self.opaque_regions),
                        |mut new_regions, (kind, rect)| {
                            match kind {
                                RectangleKind::Add => {
                                    let added_regions = rect.subtract_rects(
                                        new_regions
                                            .iter()
                                            .filter(|region| region.overlaps_or_touches(rect))
                                            .copied(),
                                    );
                                    new_regions.extend(added_regions);
                                }
                                RectangleKind::Subtract => {
                                    new_regions =
                                        Rectangle::subtract_rects_many_in_place(new_regions, [rect]);
                                }
                            }

                            new_regions
                        },
                    );

                self.opaque_regions = opaque_regions;
            }
        }
        // Changing the blend factor repaints the composition, not the texels.
        surface_view_changed || previous_alpha != self.alpha_multiplier
    }

    /// Get the current commit position of this surface
    ///
    /// The position should be saved after calling [`damage_since`](RendererSurfaceState::damage_since) and
    /// provided as the commit in the next call.
    pub fn current_commit(&self) -> CommitCounter {
        self.damage.current_commit()
    }

    /// Gets the damage since the last commit
    ///
    /// If either the commit is `None` or the commit is too old
    /// the whole buffer will be returned as damage.
    pub fn damage_since(&self, commit: Option<CommitCounter>) -> DamageSet<i32, BufferCoord> {
        self.damage.damage_since(commit).unwrap_or_else(|| {
            self.buffer_dimensions
                .as_ref()
                .map(|size| DamageSet::from_slice(&[Rectangle::from_size(*size)]))
                .unwrap_or_default()
        })
    }

    /// Gets the current damage of this surface
    pub fn damage(&self) -> DamageSnapshot<i32, BufferCoord> {
        self.damage.snapshot()
    }

    /// Returns the logical size of the current attached buffer
    pub fn buffer_size(&self) -> Option<Size<i32, Logical>> {
        self.buffer_dimensions
            .as_ref()
            .map(|dim| dim.to_logical(self.buffer_scale, self.buffer_transform))
    }

    /// Returns the scale of the current attached buffer
    pub fn buffer_scale(&self) -> i32 {
        self.buffer_scale
    }

    /// Returns the transform of the current attached buffer
    pub fn buffer_transform(&self) -> Transform {
        self.buffer_transform
    }

    /// Returns the committed wp_alpha_modifier multiplier, or 1 for an unmodified surface.
    pub fn alpha_multiplier(&self) -> f32 {
        self.alpha_multiplier
    }

    /// Returns the logical size of the surface.
    ///
    /// Note: The surface size may not be equal to the buffer size in case
    /// a viewport has been attached to the surface.
    pub fn surface_size(&self) -> Option<Size<i32, Logical>> {
        self.surface_view.map(|view| view.dst)
    }

    /// Get the attached buffer.
    /// Can be used to check if surface is mapped
    pub fn buffer(&self) -> Option<&Buffer> {
        self.buffer.as_ref()
    }

    /// Gets a reference to the texture for the specified renderer context
    pub fn texture<T>(&self, id: ContextId<T>) -> Option<&T>
    where
        T: Texture + 'static,
    {
        self.textures.get(&id.erased()).and_then(|e| e.downcast_ref())
    }

    /// Gets the opaque regions of this surface
    pub fn opaque_regions(&self) -> Option<&[Rectangle<i32, Logical>]> {
        // If the surface is unmapped there can be no opaque regions
        self.surface_size()?;

        // To make it easier for upstream, but to no re-allocate a
        // new vec if the opaque regions change for return None
        // on empty regions
        if self.opaque_regions.is_empty() {
            return None;
        }

        Some(&self.opaque_regions[..])
    }

    /// Gets the [`SurfaceView`] of this surface
    pub fn view(&self) -> Option<SurfaceView> {
        self.surface_view
    }

    fn reset(&mut self) {
        self.buffer_dimensions = None;
        self.buffer = None;
        self.textures.clear();
        self.damage.reset();
        self.surface_view = None;
        self.buffer_has_alpha = None;
        self.opaque_regions.clear();
    }
}

/// Handler to let smithay take over buffer management.
///
/// Needs to be called first on the commit-callback of
/// [`crate::wayland::compositor::CompositorHandler::commit`].
///
/// Consumes the buffer of [`SurfaceAttributes`], the buffer will
/// not be accessible anymore, but [`draw_render_elements`] and other
/// `draw_*` helpers of the [desktop module](`crate::desktop`) will
/// become usable for surfaces handled this way.
pub fn on_commit_buffer_handler<D: 'static>(surface: &WlSurface) {
    update_buffer_tree::<D>(surface);
}

/// Apply buffer state as in [`on_commit_buffer_handler`] and report whether a mapped
/// surface changed its view (source, destination or position), opacity or mapped state.
#[profiling::function]
pub fn update_buffer_tree<D: 'static>(surface: &WlSurface) -> bool {
    let mut view_changed = false;
    if !is_sync_subsurface(surface) {
        let mut new_surfaces = Vec::new();
        with_surface_tree_upward(
            surface,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |surf, states, _| {
                if states
                    .data_map
                    .insert_if_missing_threadsafe(|| Mutex::new(RendererSurfaceState::default()))
                {
                    new_surfaces.push(surf.clone());
                }
                let mut data = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()
                    .unwrap()
                    .lock()
                    .unwrap();
                view_changed |= data.update_buffer(states);
            },
            |_, _, _| true,
        );
        for surf in &new_surfaces {
            add_destruction_hook(surf, |_: &mut D, surface| {
                // We reset the state on destruction before the user_data is dropped
                // to prevent a deadlock which can happen if we try to send a buffer
                // release during drop. This also enables us to free resources earlier
                // like the stored textures
                compositor::with_states(surface, |data| {
                    if let Some(mut state) = data
                        .data_map
                        .get::<RendererSurfaceStateUserData>()
                        .map(|s| s.lock().unwrap())
                    {
                        state.reset();
                    }
                    #[cfg(feature = "renderer_multi")]
                    crate::backend::renderer::multigpu::clear_surface_textures(data);
                });
            });
        }
    }
    view_changed
}

impl SurfaceView {
    fn from_states(states: &SurfaceData, surface_size: Size<i32, Logical>, client_scale: f64) -> SurfaceView {
        viewporter::ensure_viewport_valid(states, surface_size);
        let mut viewport_state = states.cached_state.get::<viewporter::ViewportCachedState>();
        let viewport = viewport_state.current();

        let src = viewport
            .src
            .unwrap_or_else(|| Rectangle::from_size(surface_size.to_f64()));
        let dst = viewport.size().unwrap_or(
            surface_size
                .to_f64()
                .to_client(1.)
                .to_logical(client_scale)
                .to_i32_round(),
        );
        let offset = if states.role == Some(SUBSURFACE_ROLE) {
            states
                .cached_state
                .get::<SubsurfaceCachedState>()
                .current()
                .location
        } else {
            Default::default()
        };
        SurfaceView { src, dst, offset }
    }

    pub(crate) fn rect_to_global<N>(&self, rect: Rectangle<N, Logical>) -> Rectangle<f64, Logical>
    where
        N: Coordinate,
    {
        let scale = self.scale();
        let mut rect = rect.to_f64();
        rect.loc -= self.src.loc;
        rect.upscale(scale)
    }

    pub(crate) fn rect_to_local<N>(&self, rect: Rectangle<N, Logical>) -> Rectangle<f64, Logical>
    where
        N: Coordinate,
    {
        let scale = self.scale();
        let mut rect = rect.to_f64().downscale(scale);
        rect.loc += self.src.loc;
        rect
    }

    fn scale(&self) -> Scale<f64> {
        Scale::from((
            self.dst.w as f64 / self.src.size.w,
            self.dst.h as f64 / self.src.size.h,
        ))
    }
}

/// Access the buffer related states associated to this surface
///
/// Calls [`compositor::with_states`] internally.
///
/// Returns `None`, if there never was a commit processed through `on_commit_buffer_handler`.
pub fn with_renderer_surface_state<F, T>(surface: &WlSurface, cb: F) -> Option<T>
where
    F: FnOnce(&mut RendererSurfaceState) -> T,
{
    compositor::with_states(surface, |states| {
        let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
        Some(cb(&mut data.lock().unwrap()))
    })
}

/// Imports buffers of a surface using a given [`Renderer`]
///
/// This (or `import_surface_tree`) need to be called before`draw_render_elements`, if used later.
///
/// Note: This will do nothing, if you are not using
/// [`crate::backend::renderer::utils::on_commit_buffer_handler`]
/// to let smithay handle buffer management.
#[instrument(level = "trace", skip_all)]
#[profiling::function]
pub fn import_surface<R>(renderer: &mut R, states: &SurfaceData) -> Result<(), R::Error>
where
    R: Renderer + ImportAll,
    R::TextureId: 'static,
{
    if let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() {
        data.lock().unwrap().import(renderer, states)?;
    }

    Ok(())
}

impl RendererSurfaceState {
    /// Keep the attachment and its metadata under the same guard during element creation.
    pub(crate) fn import<R>(&mut self, renderer: &mut R, states: &SurfaceData) -> Result<(), R::Error>
    where
        R: Renderer + ImportAll,
        R::TextureId: 'static,
    {
        let context = renderer.context_id().erased();
        if self.textures.contains_key(&context) {
            return Ok(());
        }
        let Some(buffer) = self.buffer.as_ref() else { return Ok(()) };
        if matches!(crate::backend::renderer::buffer_type(buffer), Some(crate::backend::renderer::BufferType::SinglePixel)) {
            return Ok(());
        }
        let seen = self.renderer_seen.get(&context).copied();
        let mut damage = self.damage_since(seen);
        // Import reads all rectangles from the latest buffer. Repeated damage
        // to the same texels across intervening commits only needs one upload.
        if damage.len() > 1 && self.current_commit().distance(seen).is_some_and(|age| age > 1) {
            damage.damage.sort_unstable_by_key(|r| (r.loc.y, r.loc.x, r.size.h, r.size.w));
            damage.damage.dedup();
        }
        match renderer.import_buffer(buffer, Some(states), &damage) {
            Some(Ok(texture)) => {
                self.textures.insert(context.clone(), Box::new(texture));
                self.renderer_seen.insert(context, self.current_commit());
            }
            Some(Err(err)) => {
                warn!("Error loading buffer: {}", err);
                return Err(err);
            }
            None => error!("Unknown buffer format for: {:?}", buffer),
        }
        Ok(())
    }
}

/// Imports buffers of a surface and its subsurfaces using a given [`Renderer`].
///
/// This (or `import_surface`) need to be called before `draw_render_elements`, if used later.
///
/// Note: This will do nothing, if you are not using
/// [`crate::backend::renderer::utils::on_commit_buffer_handler`]
/// to let smithay handle buffer management.
#[instrument(level = "trace", skip_all)]
#[profiling::function]
pub fn import_surface_tree<R>(renderer: &mut R, surface: &WlSurface) -> Result<(), R::Error>
where
    R: Renderer + ImportAll,
    R::TextureId: 'static,
{
    let scale = 1.0;
    let location: Point<f64, Physical> = (0.0, 0.0).into();

    let mut result = Ok(());
    with_surface_tree_downward(
        surface,
        location,
        |_surface, states, location| {
            let mut location = *location;
            // Import a new buffer if necessary
            if let Err(err) = import_surface(renderer, states) {
                result = Err(err);
            }

            if let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() {
                let mut data_ref = data.lock().unwrap();
                let data = &mut *data_ref;
                // Now, should we be drawn ?
                if data.textures.contains_key(&renderer.context_id().erased()) {
                    // if yes, also process the children
                    let surface_view = data.surface_view.unwrap();
                    location += surface_view.offset.to_f64().to_physical(scale);
                    TraversalAction::DoChildren(location)
                } else {
                    // we are not displayed, so our children are neither
                    TraversalAction::SkipChildren
                }
            } else {
                // we are not displayed, so our children are neither
                TraversalAction::SkipChildren
            }
        },
        |_, _, _| {},
        |_, _, _| true,
    );
    result
}

/// Draws the render elements using a given [`Renderer`] and [`Frame`](crate::backend::renderer::Frame)
///
/// - `scale` needs to be equivalent to the fractional scale the rendered result should have.
/// - `location` is the position the surface should be drawn at.
/// - `damage` is the set of regions that should be drawn relative to the same origin as the location.
///
/// Note: This element will render nothing, if you are not using
/// [`crate::backend::renderer::utils::on_commit_buffer_handler`]
/// to let smithay handle buffer management.
#[instrument(level = "trace", skip(frame, scale, elements))]
#[profiling::function]
pub fn draw_render_elements<R, S, E>(
    frame: &mut R::Frame<'_, '_>,
    scale: S,
    elements: &[E],
    damage: &[Rectangle<i32, Physical>],
) -> Result<Option<Vec<Rectangle<i32, Physical>>>, R::Error>
where
    R: Renderer,
    R::TextureId: 'static,
    S: Into<Scale<f64>>,
    E: RenderElement<R>,
{
    let mut render_damage = Vec::new();
    let visible = draw_visible_elements::<R, E>(
        frame, scale.into(), elements, damage, |opaque_regions| {
            if damage.len() > 1 {
                render_damage.extend(Rectangle::subtract_rects_many(
                    damage.iter().copied(),
                    opaque_regions.iter().copied(),
                ));
            }
        },
    )?;
    if !visible {
        return Ok(None);
    }
    if let [rect] = damage {
        // The frontmost visible element contributes the entire rect. Every subsequent
        // contribution is contained in it, including when the rect misses all elements.
        return Ok(Some(vec![*rect]));
    }
    render_damage.dedup();
    render_damage.retain(|rect| !rect.is_empty());
    render_damage = render_damage.into_iter().fold(Vec::new(), |new_damage, mut rect| {
        let (overlapping, mut new_damage): (Vec<_>, Vec<_>) = new_damage
            .into_iter()
            .partition(|other| other.overlaps_or_touches(rect));

        for overlap in overlapping {
            rect = rect.merge(overlap);
        }
        new_damage.push(rect);
        new_damage
    });
    Ok(Some(render_damage))
}

/// Draw elements into the supplied output-local damage in painter order.
/// Use this when the caller already owns the output's damage and repair history.
#[instrument(level = "trace", skip(frame, scale, elements))]
#[profiling::function]
pub fn draw_render_elements_in_damage<R, S, E>(
    frame: &mut R::Frame<'_, '_>,
    scale: S,
    elements: &[E],
    damage: &[Rectangle<i32, Physical>],
) -> Result<(), R::Error>
where
    R: Renderer,
    R::TextureId: 'static,
    S: Into<Scale<f64>>,
    E: RenderElement<R>,
{
    draw_visible_elements::<R, E>(frame, scale.into(), elements, damage, |_| ())?;
    Ok(())
}

fn draw_visible_elements<R, E>(
    frame: &mut R::Frame<'_, '_>,
    scale: Scale<f64>,
    elements: &[E],
    damage: &[Rectangle<i32, Physical>],
    mut observe_visible: impl FnMut(&[Rectangle<i32, Physical>]),
) -> Result<bool, R::Error>
where
    R: Renderer,
    R::TextureId: 'static,
    E: RenderElement<R>,
{
    if damage.iter().all(Rectangle::is_empty) {
        return Ok(false);
    }

    let mut render_elements = Vec::with_capacity(elements.len());
    let mut opaque_regions: Vec<Rectangle<i32, Physical>> = Vec::new();
    let mut remaining = Vec::new();

    for element in elements {
        let geometry = element.geometry(scale);
        remaining.clear();
        remaining.push(geometry);
        remaining = Rectangle::subtract_rects_many_in_place(
            remaining,
            opaque_regions.iter().copied().filter(|r| r.overlaps(geometry)),
        );
        if remaining.is_empty() {
            continue;
        }

        observe_visible(&opaque_regions);
        opaque_regions.extend(element.opaque_regions(scale).into_iter().map(|mut region| {
            region.loc += geometry.loc;
            region
        }));
        render_elements.push((element, geometry));
    }

    if render_elements.is_empty() {
        return Ok(false);
    }
    let mut element_damage = Vec::with_capacity(damage.len());
    for (element, geometry) in render_elements.into_iter().rev() {
        element_damage.clear();
        element_damage.extend(damage.iter().filter_map(|d| d.intersection(geometry)).map(|mut d| {
            d.loc -= geometry.loc;
            d
        }));
        if !element_damage.is_empty() {
            element.draw(frame, element.src(), geometry, &element_damage, &[], None)?;
        }
    }

    Ok(true)
}
