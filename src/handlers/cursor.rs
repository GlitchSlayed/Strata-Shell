//! Nested pointer requests stay on the dispatch thread. Winit owns the outer cursor,
//! so changing a shape does not damage a client frame or inhibit direct presentation.
mod bitmap;
use crate::{Smallvil, presentation::Host};
pub(crate) use bitmap::{Bitmap, bitmap};
use smithay::{
    input::pointer::CursorImageStatus, reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::cursor_shape::CursorShapeManagerState,
};

// The shape protocol includes optional tablet tools. This satisfies its dispatch
// bounds without advertising a tablet seat or synthesizing tablet input.
impl smithay::input::tablet::TabletSeatHandler for Smallvil {
    type ToolFocus = WlSurface;
}

impl Smallvil {
    pub(crate) fn enable_nested_cursors(&self) {
        CursorShapeManagerState::new::<Self>(&self.display_handle);
    }

    pub(crate) fn reset_cursor(&mut self) {
        self.set_cursor_request(CursorImageStatus::default_named());
    }

    pub(crate) fn set_cursor_request(&mut self, image: CursorImageStatus) {
        // Never query the pointer here: Smithay can call this with the seat's
        // pointer lock held when replacing or dropping focus.
        let image = if self.lock.active {
            CursorImageStatus::default_named()
        } else {
            image
        };
        if self.cursor_request == image && !matches!(image, CursorImageStatus::Surface(_)) {
            return;
        }
        self.cursor_request = image;
        self.refresh_nested_cursor();
    }

    pub(crate) fn cursor_committed(&mut self, surface: &WlSurface) {
        // wl_surface.offset changes the image origin, not the pointer location.
        smithay::wayland::compositor::with_states(surface, |states| {
            use smithay::{
                input::pointer::CursorImageSurfaceData, wayland::compositor::SurfaceAttributes,
            };
            if let Some(delta) = states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .buffer_delta
                .take()
                && let Some(data) = states.data_map.get::<CursorImageSurfaceData>()
            {
                let mut attrs = data.lock().unwrap();
                attrs.hotspot.x = attrs.hotspot.x.saturating_sub(delta.x);
                attrs.hotspot.y = attrs.hotspot.y.saturating_sub(delta.y);
            }
        });
        if matches!(&self.cursor_request, CursorImageStatus::Surface(s) if s == surface) {
            self.refresh_nested_cursor();
        }
    }

    pub(crate) fn refresh_nested_cursor(&mut self) {
        self.cursor_epoch = self.cursor_epoch.wrapping_add(1);
        self.cursor_markers = Default::default();
        let Some(host) = self.output_hosts.iter().find_map(|(_, host)| match host {
            Host::Nested(host) => Some(host),
            Host::Kms(..) => None,
        }) else {
            return;
        };
        match &self.cursor_request {
            CursorImageStatus::Hidden => host.set_pointer_icon(None),
            CursorImageStatus::Named(icon) => host.set_pointer_icon(Some(*icon)),
            CursorImageStatus::Surface(surface) => match bitmap(surface, self.output_scale) {
                Bitmap::Unmapped => host.set_pointer_icon(None),
                Bitmap::Unsupported => host.set_pointer_icon(Some(Default::default())),
                Bitmap::Ready(image) => {
                    self.cursor_markers.surface_tree(surface);
                    host.queue_custom_cursor(self.cursor_epoch, image);
                }
            },
        }
    }

    pub(crate) fn cursor_applied(
        &mut self,
        serial: u64,
        applied: bool,
        callbacks: &crate::frame_callbacks::pacing::OutputCallbacks,
    ) {
        // A named cursor, another image or the lock may have superseded this
        // event between the Winit pump and dispatch. Never ack a newer commit.
        if self.cursor_epoch != serial {
            return;
        }
        let markers = std::mem::take(&mut self.cursor_markers);
        if applied && !self.lock.active && callbacks.mapped(self) {
            callbacks.completed(markers, self, crate::output_timing::CallbackClock::Timer);
        }
    }

    pub(crate) fn cursor_surface_removed(&mut self, surface: &WlSurface) {
        if self.cursor_request == CursorImageStatus::default_named() {
            return;
        }
        if matches!(&self.cursor_request, CursorImageStatus::Surface(s) if s == surface)
            || self
                .seat
                .get_pointer()
                .and_then(|p| p.current_focus())
                .as_ref()
                == Some(surface)
        {
            self.reset_cursor();
        }
    }
}
