//! Nested pointer requests stay on the dispatch thread. Winit owns the outer cursor,
//! so changing a shape does not damage a client frame or inhibit direct presentation.
use crate::{Smallvil, presentation::Host};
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
        if self.cursor_request == image {
            return;
        }
        self.cursor_request = image;
        for (_, host) in &self.output_hosts {
            let Host::Nested(host) = host else { continue };
            let window = host.window();
            match &self.cursor_request {
                CursorImageStatus::Hidden => window.set_cursor_visible(false),
                CursorImageStatus::Named(icon) => {
                    window.set_cursor((*icon).into());
                    window.set_cursor_visible(true);
                }
                CursorImageStatus::Surface(_) => {
                    window.set_cursor(Default::default());
                    window.set_cursor_visible(true);
                }
            }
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
