mod activation;
pub(crate) use activation::TouchActivation;
mod compositor;
pub(crate) mod cursor;
mod dialog;
mod xdg_shell;

use crate::Smallvil;

//
// Wl Seat
//

use smithay::input::dnd::{DnDGrab, DndGrabHandler, GrabType, Source};
use smithay::input::pointer::Focus;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::Serial;
use smithay::wayland::output::OutputHandler;
use smithay::wayland::pointer_constraints::PointerConstraintsHandler;
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::selection::data_device::{
    DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, set_data_device_focus,
};

impl SeatHandler for Smallvil {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Smallvil> {
        &mut self.seat_state
    }

    fn cursor_image(
        &mut self,
        seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        if seat == &self.seat {
            self.set_cursor_request(image);
        }
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        self.last_client_touch = None;
        if !self.lock.active
            && let Some(surface) = focused
            && self.space.elements().any(|w| w.toplevel().is_some_and(|top| top.wl_surface() == surface))
        {
            self.last_focused.insert(surface.clone(), std::time::Instant::now());
        }
        let dh = &self.display_handle;
        let client = focused
            .filter(|_| !self.lock.active)
            .and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client);
    }
}

impl PointerConstraintsHandler for Smallvil {}

//
// Wl Data Device
//

impl SelectionHandler for Smallvil {
    type SelectionUserData = crate::clipboard::Content;

    fn new_selection(
        &mut self,
        target: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        seat: smithay::input::Seat<Self>,
    ) {
        if target == smithay::wayland::selection::SelectionTarget::Clipboard && seat == self.seat {
            self.clipboard_text_mime = source.and_then(|s| crate::clipboard::text_mime(s.mime_types()));
        }
    }

    fn send_selection(
        &mut self,
        _: smithay::wayland::selection::SelectionTarget,
        mime: String,
        fd: std::os::fd::OwnedFd,
        _: smithay::input::Seat<Self>,
        content: &Self::SelectionUserData,
    ) {
        content.send(&mime, fd);
    }
}

impl DataDeviceHandler for Smallvil {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.data_device_state
    }
}

impl DndGrabHandler for Smallvil {}
impl WaylandDndGrabHandler for Smallvil {
    fn dnd_requested<S: Source>(
        &mut self,
        source: S,
        _icon: Option<WlSurface>,
        seat: Seat<Self>,
        serial: Serial,
        type_: GrabType,
    ) {
        if self.lock.active {
            source.cancel();
            return;
        }
        match type_ {
            GrabType::Pointer => {
                let ptr = seat.get_pointer().unwrap();
                let start_data = ptr.grab_start_data().unwrap();

                // create a dnd grab to start the operation
                let grab = DnDGrab::new_pointer(&self.display_handle, start_data, source, seat);
                ptr.set_grab(self, grab, serial, Focus::Keep);
            }
            GrabType::Touch => {
                // smallvil lacks touch handling
                source.cancel();
            }
        }
    }
}

//
// Wl Output & Xdg Output
//

impl OutputHandler for Smallvil {}

smithay::delegate_dispatch2!(Smallvil);

impl smithay::wayland::dmabuf::DmabufHandler for Smallvil {
    fn dmabuf_state(&mut self) -> &mut smithay::wayland::dmabuf::DmabufState {
        &mut self.dmabuf_state
    }
    fn dmabuf_imported(
        &mut self,
        _global: &smithay::wayland::dmabuf::DmabufGlobal,
        dmabuf: smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: smithay::wayland::dmabuf::ImportNotifier,
    ) {
        self.client_sync.validate(dmabuf, notifier);
    }
}

use smithay::wayland::keyboard_shortcuts_inhibit::{
    KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
};
impl KeyboardShortcutsInhibitHandler for Smallvil {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.shortcut_inhibit_state
    }
    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        inhibitor.activate();
    }
}
