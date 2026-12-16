//! Capture a fullscreen client attachment on dispatch and retain it across KMS flips.
use super::{Card, Connector};
use smithay::{
    backend::{
        allocator::{
            Buffer as _, Fourcc,
            dmabuf::{Dmabuf, WeakDmabuf},
        },
        renderer::utils::{
            Buffer, CommitCounter, RendererSurfaceState, RendererSurfaceStateUserData, SurfaceView,
        },
    },
    desktop::{PopupManager, Window},
    reexports::{
        drm::control::{Device as _, framebuffer},
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Size, Transform},
    wayland::{
        alpha_modifier::AlphaModifierSurfaceCachedState,
        compositor::{SurfaceData, TraversalAction, with_states, with_surface_tree_downward},
        dmabuf::get_dmabuf,
        seat::WaylandFocus,
    },
};
use std::{cell::Cell, collections::VecDeque, io, rc::Rc, sync::Arc};

#[derive(Clone)]
pub(crate) struct Candidate {
    #[cfg(feature = "vulkan")]
    output_size: Size<i32, Physical>,
    pub(super) primary: Layer,
    pub(super) overlay: Option<Layer>,
}

#[derive(Clone)]
pub(super) struct Layer {
    attachment: Buffer,
    pub(super) layout: Dmabuf,
    commit: CommitCounter,
    pub(super) geometry: PlaneGeometry,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct PlaneGeometry {
    pub(super) source: Rectangle<u32, BufferCoords>,
    pub(super) destination: Rectangle<i32, Physical>,
}

impl PlaneGeometry {
    fn crop_to(self, visible: Rectangle<i32, Physical>) -> Option<Self> {
        if self.destination == visible {
            return Some(self);
        }
        // Moving a one-to-one sample by whole pixels preserves GLES sampling at
        // the output edge. Scaled crops need a matching phase and filter.
        if self.source.size.w != self.destination.size.w as u32
            || self.source.size.h != self.destination.size.h as u32
        {
            return None;
        }
        let offset = visible.loc - self.destination.loc;
        let origin = (
            self.source.loc.x + offset.x as u32,
            self.source.loc.y + offset.y as u32,
        );
        Some(Self {
            source: Rectangle::new(
                origin.into(),
                (visible.size.w as u32, visible.size.h as u32).into(),
            ),
            destination: visible,
        })
    }
}
// Use the accumulated logical origin and round each edge just as Smithay does
// for the immutable GLES surface tree. Rounding each ancestor changes the result.
fn physical_bounds(
    origin: Point<i32, Logical>,
    size: Size<i32, Logical>,
    scale: f64,
) -> Rectangle<i32, Physical> {
    let start = origin.to_f64().to_physical(scale);
    let end = start + size.to_f64().to_physical(scale).to_point();
    let start = start.to_i32_round();
    Rectangle::new(start, (end.to_i32_round::<i32>() - start).to_size())
}

impl Layer {
    fn read(
        states: &SurfaceData,
        data: &RendererSurfaceState,
        view: SurfaceView,
        destination: Rectangle<i32, Physical>,
    ) -> Option<Self> {
        let alpha = states
            .cached_state
            .get_if_present::<AlphaModifierSurfaceCachedState>()
            .and_then(|mut state| state.current().multiplier_f32())
            .unwrap_or(1.);
        let attachment = data.buffer()?;
        let layout = get_dmabuf(attachment).ok()?;
        if alpha != 1.
            || data.buffer_transform() != Transform::Normal
            || view.src != Rectangle::from_size(data.buffer_size()?.to_f64())
            || !matches!(layout.format().code, Fourcc::Xrgb8888 | Fourcc::Xbgr8888)
            || !layout.flags().is_empty()
            || destination.is_empty()
        {
            return None;
        }
        Some(Self {
            attachment: attachment.clone(),
            layout: layout.clone(),
            commit: data.current_commit(),
            geometry: PlaneGeometry {
                source: Rectangle::from_size((layout.width(), layout.height()).into()),
                destination,
            },
        })
    }
    fn unchanged(&self, other: &Self) -> bool {
        self.geometry == other.geometry
            && self.commit == other.commit
            && self.attachment.same_attachment(&other.attachment)
    }
}
impl Candidate {
    /// Reuse the existing dispatch-side fullscreen coverage proof for Vulkan
    /// sampling. Retain the exact output extent used for that proof: an
    /// integer raster may overhang it, but must never be stretched to fit.
    #[cfg(feature = "vulkan")]
    pub(crate) fn sampleable(&self, size: Size<i32, Physical>) -> Option<(&Buffer, &Dmabuf)> {
        let b = &self.primary.layout;
        (self.overlay.is_none()
            && self.output_size == size
            && self.primary.geometry.destination.contains_rect(Rectangle::from_size(size))
            && b.format().code == Fourcc::Xrgb8888
            && b.format().modifier == smithay::backend::allocator::Modifier::Linear
            && b.num_planes() == 1
            && b.offsets().next() == Some(0))
        .then_some((&self.primary.attachment, b))
    }

    /// Retain an opaque, untransformed SHM attachment for a one-to-one
    /// Vulkan upload. The worker copies bytes only inside Smithay's pool guard.
    #[cfg(feature = "vulkan")]
    pub(crate) fn shm_window(
        window: &Window,
        location: Point<i32, Logical>,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Buffer> {
        let root = window.wl_surface()?;
        if location != window.geometry().loc
            || PopupManager::popups_for_surface(&root).next().is_some()
        {
            return None;
        }
        Self::shm_surface(&root, logical, pixels, scale)
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn shm_surface(
        root: &WlSurface,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Buffer> {
        use smithay::{
            reexports::wayland_server::protocol::wl_shm,
            wayland::shm::with_buffer_contents,
        };
        if logical != pixels.to_f64().to_logical(scale).to_i32_ceil() {
            return None;
        }
        let (attachment, offset) = with_states(root, |states| {
            let data = states
                .data_map
                .get::<RendererSurfaceStateUserData>()?
                .lock()
                .ok()?;
            let view = data.view()?;
            let alpha = states
                .cached_state
                .get_if_present::<AlphaModifierSurfaceCachedState>()
                .and_then(|mut state| state.current().multiplier_f32())
                .unwrap_or(1.);
            if alpha != 1.
                || data.buffer_transform() != Transform::Normal
                || view.src != Rectangle::from_size(data.buffer_size()?.to_f64())
                || view.dst != logical
                || physical_bounds(view.offset, view.dst, scale) != Rectangle::from_size(pixels)
            {
                return None;
            }
            let attachment = data.buffer()?;
            with_buffer_contents(attachment, |_, _, info| {
                (info.format == wl_shm::Format::Xrgb8888
                    && (info.width, info.height) == (pixels.w, pixels.h))
                    .then(|| (attachment.clone(), view.offset))
            })
            .ok()?
        })?;
        overlay_layer(root, offset, Rectangle::from_size(pixels), scale)
            .ok()?
            .is_none()
            .then_some(attachment)
    }

    pub(crate) fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }
    pub(crate) fn window(
        window: &Window,
        location: Point<i32, Logical>,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Self> {
        let root = window.wl_surface()?;
        if location != window.geometry().loc
            || PopupManager::popups_for_surface(&root).next().is_some()
        {
            return None;
        }
        Self::surface(&root, logical, pixels, scale)
    }
    pub(crate) fn surface(
        root: &WlSurface,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Self> {
        let (primary, root_view) = with_states(root, |states| {
            let data = states
                .data_map
                .get::<RendererSurfaceStateUserData>()?
                .lock()
                .ok()?;
            let view = data.view()?;
            let dest = physical_bounds(view.offset, view.dst, scale);
            Some((Layer::read(states, &data, view, dest)?, view))
        })?;
        // Fullscreen configures round the output up to whole logical units.
        // Sample the visible top-left of a matching, one-to-one client raster.
        // Connector::request uses the physical mode for both KMS rectangles.
        let raster = primary.geometry.destination.size;
        if root_view.dst != logical
            || logical != pixels.to_f64().to_logical(scale).to_i32_ceil()
            || primary.geometry.destination.loc != (0, 0).into()
            || raster.w < pixels.w
            || raster.h < pixels.h
            || primary.layout.size() != (raster.w, raster.h).into()
        {
            return None;
        }
        let overlay =
            overlay_layer(root, root_view.offset, Rectangle::from_size(pixels), scale).ok()?;
        Some(Self {
            #[cfg(feature = "vulkan")]
            output_size: pixels,
            primary,
            overlay,
        })
    }
    pub(super) fn unchanged(&self, other: &Self) -> bool {
        self.primary.unchanged(&other.primary)
            && match (&self.overlay, &other.overlay) {
                (None, None) => true,
                (Some(a), Some(b)) => a.unchanged(b),
                _ => false,
            }
    }
}

/// The caller has proved that the root covers every output pixel opaquely.
/// Walk front to back, using the same mapping boundary as GLES composition.
fn overlay_layer(
    root: &WlSurface,
    root_origin: Point<i32, Logical>,
    output: Rectangle<i32, Physical>,
    scale: f64,
) -> Result<Option<Layer>, ()> {
    let covered = Cell::new(false);
    let mut overlay = Ok(None);
    with_surface_tree_downward(
        root,
        root_origin,
        |surface, states, parent| {
            if covered.get() {
                return TraversalAction::Break;
            }
            if surface == root {
                return TraversalAction::DoChildren(root_origin);
            }
            let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                return TraversalAction::SkipChildren;
            };
            let Ok(data) = data.lock() else {
                overlay = Err(());
                return TraversalAction::Break;
            };
            let Some(view) = data.view() else {
                return TraversalAction::SkipChildren;
            };
            let origin = *parent + view.offset;
            let dest = physical_bounds(origin, view.dst, scale);
            if !dest.is_empty()
                && let Some(visible) = dest.intersection(output)
            {
                // Exactly one intersecting surface can occupy the overlay.
                if !matches!(overlay, Ok(None)) {
                    overlay = Err(());
                    return TraversalAction::Break;
                }
                let layer = Layer::read(states, &data, view, dest).and_then(|mut layer| {
                    layer.geometry = layer.geometry.crop_to(visible)?;
                    Some(layer)
                });
                let Some(layer) = layer else {
                    overlay = Err(());
                    return TraversalAction::Break;
                };
                overlay = Ok(Some(layer));
            }
            // Wayland does not clip a mapped subsurface to its parent's bounds.
            TraversalAction::DoChildren(origin)
        },
        |surface, _, _| {
            if surface == root {
                covered.set(true);
            }
        },
        |_, _, _| true,
    );
    overlay
}

/// The native output mode and eligible planes are fixed for this session.
/// Weak buffer identities allow a rejected pair to retire immediately.
#[derive(PartialEq)]
pub(super) struct OverlayLayout {
    primary: WeakDmabuf,
    overlay: WeakDmabuf,
    geometry: PlaneGeometry,
}
impl OverlayLayout {
    pub(super) fn new(primary: &Layer, child: &Layer) -> Self {
        Self {
            primary: primary.layout.weak(),
            overlay: child.layout.weak(),
            geometry: child.geometry,
        }
    }
}

pub(super) struct Imported {
    card: Arc<Card>,
    pub(super) id: framebuffer::Handle,
    retired: Cell<bool>,
    pub(super) primary_tested: Cell<bool>,
}
impl Imported {
    fn retire(&self) -> io::Result<()> {
        if !self.retired.get() {
            self.card.destroy_framebuffer(self.id)?;
            self.retired.set(true);
        }
        Ok(())
    }
}
impl Drop for Imported {
    fn drop(&mut self) {
        let _ = self.retire();
    }
}

// Retain framebuffer IDs for a small client swapchain. Only Active holds a
// Wayland attachment. Cached imports never delay the client's release point.
#[derive(Default)]
pub(super) struct Imports(VecDeque<(WeakDmabuf, Rc<Imported>)>);
impl Imports {
    pub(super) fn get(&mut self, output: &Connector, layout: &Dmabuf) -> io::Result<Rc<Imported>> {
        self.0.retain(|(key, _)| !key.is_gone());
        let key = layout.weak();
        if let Some((_, fb)) = self.0.iter().find(|(entry, _)| entry == &key) {
            return Ok(fb.clone());
        }
        // The VKMS sampler on both verified kernel versions applies the offset
        // twice despite accepting the framebuffer in TEST_ONLY.
        if output.physical.make == "vkms" && layout.offsets().any(|offset| offset != 0) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "VKMS buffer offset",
            ));
        }
        let id = crate::kms::import::import_id(&output.card, layout)?;
        let fb = Rc::new(Imported {
            retired: Cell::new(false),
            primary_tested: Cell::new(false),
            card: output.card.clone(),
            id,
        });
        if self.0.len() == 4 {
            self.0.pop_front();
        }
        self.0.push_back((key, fb.clone()));
        Ok(fb)
    }
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}
pub(super) struct Active {
    pub(super) client: Candidate,
    pub(super) fb: Rc<Imported>,
    pub(super) overlay: Option<(usize, Rc<Imported>)>,
}

impl Active {
    pub(super) fn retire_after_restore_failure(self) {
        // RMFB synchronously detaches a framebuffer from any active planes.
        // The two attachments may share the same ID after a timed-out flip.
        let mut retired = true;
        for fb in std::iter::once(self.fb).chain(self.overlay.map(|(_, fb)| fb)) {
            if let Err(error) = fb.retire() {
                retired = false;
                eprintln!(
                    "Could not retire client framebuffer {}: {error}",
                    u32::from(fb.id)
                );
            }
        }
        if !retired {
            std::mem::forget(self.client);
        }
    }
}

#[cfg(test)]
mod crop_tests {
    use super::*;

    #[test]
    fn overlapping_destinations_can_scan_out_different_source_texels() {
        let output = Rectangle::from_size((80, 60).into());
        let geometry = |left| PlaneGeometry {
            source: Rectangle::from_size((100, 70).into()),
            destination: Rectangle::new((left, -5).into(), (100, 70).into()),
        };
        let first = geometry(-3).crop_to(output).unwrap();
        let second = geometry(-4).crop_to(output).unwrap();
        assert_eq!(first.destination, second.destination);
        assert_eq!(first.source, Rectangle::new((3, 5).into(), (80, 60).into()));
        assert_eq!(second.source.loc, (4, 5).into());
        assert_ne!(first, second);

        let scaled = PlaneGeometry {
            source: Rectangle::from_size((50, 35).into()),
            ..geometry(-3)
        };
        assert_eq!(scaled.crop_to(scaled.destination), Some(scaled));
        assert!(scaled.crop_to(output).is_none());
    }
}
