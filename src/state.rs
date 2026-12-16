use std::{ffi::OsString, sync::Arc};

use smithay::{
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    input::{Seat, SeatState},
    reexports::{
        calloop::{EventLoop, Interest, LoopSignal, Mode, PostAction, generic::Generic},
        wayland_server::{
            Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::XdgShellState,
        shm::ShmState,
        socket::ListeningSocketSource,
    },
};

pub struct Smallvil {
    pub output_scale:f64,
    pub(crate) surface_scales: crate::output_scale::Preferences,
    pub last_focused:std::collections::HashMap<WlSurface,std::time::Instant>,
    pub modal_surfaces:std::collections::HashSet<WlSurface>,
    pub(crate) kms_profile: Option<crate::kms::client_profile::ClientProfile>,
    /// Applied surface commits and role destruction affecting retained client pixels.
    pub(crate) client_scene_revision: u64,
    client_redraw_pending: bool,
    pub(crate) shell_output: Option<smithay::output::Output>,
    pub(crate) output_service: crate::output_session::ServiceTimer,
    pub(crate) offline_outputs: Vec<smithay::output::Output>,
    pub(crate) output_hosts: Vec<(smithay::output::Output, crate::presentation::Host)>,
    pub renderer_failure:Option<String>,
    pub highlight_until:Option<std::time::Instant>,
    pub output_brightness: u8,
    pub app_hold: Option<(std::time::Instant, Point<i32, Logical>)>,
    pub(crate) last_client_touch: Option<crate::handlers::TouchActivation>,
    pub client_touches: std::collections::HashSet<i32>,
    pub keyboard_edge: Option<(i32, f64)>,
    pub lock_manager: smithay::wayland::session_lock::SessionLockManagerState,
    pub lock: crate::session_lock::Lock,
    pub in_hot_corner: bool,
    pub magnifier: crate::magnifier::Preferences,
    pub input_sources: crate::input_sources::Sources,
    pub wm_drag_button: Option<u32>,
    pub pending_raise:Option<(Window,std::time::Instant)>,
    pub pointer_preferences: crate::mouse_bindings::Preferences,
    pub(crate) clipboard_text_mime: Option<String>,
    pub(crate) clipboard_read: Option<crate::clipboard::Pending>,
    pub capture: crate::capture::Capture,
    pub touch_target: Option<(i32, Point<f64, Logical>, Point<f64, Logical>)>,
    pub gestures: crate::gestures::Navigation,
    pub shortcut_inhibit_state:
        smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState,
    pub adjustment: Option<crate::grabs::keyboard::Adjustment>,
    pub last_client_key: Option<(smithay::utils::Serial, WlSurface)>,
    pub pending_quits: std::collections::HashMap<String, std::thread::JoinHandle<()>>,
    pub switcher_button: Option<u32>,
    pub switcher_pressed_buttons: std::collections::HashSet<u32>,
    pub intercepted_keys: std::collections::HashSet<smithay::input::keyboard::Keycode>,
    pub client_sync: crate::client_sync::ClientSync,
    pub dmabuf_state: smithay::wayland::dmabuf::DmabufState,
    pub app_session: Option<crate::app_session::Session>,
    pub shell: crate::shell::Shell,
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,

    pub tiled:std::collections::HashMap<Window,crate::tiling_layout::Area>,
    pub space: Space<Window>,
    pub(crate) loop_handle: smithay::reexports::calloop::LoopHandle<'static, Self>,
    pub loop_signal: LoopSignal,

    // Smithay State
    pub compositor_state: CompositorState,
    pub activation: smithay::wayland::xdg_activation::XdgActivationState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Smallvil>,
    pub data_device_state: DataDeviceState,
    pub popups: PopupManager,

    pub seat: Seat<Self>,
    pub(crate) cursor_request: smithay::input::pointer::CursorImageStatus,
    pub(crate) cursor_epoch: u64,
    pub(crate) cursor_markers: crate::frame_callbacks::FrameCallbacks,
}

impl Smallvil {
    pub fn new(event_loop: &mut EventLoop<'static, Self>, display: Display<Self>, shared_bus: bool, seat_name: &str) -> Self {
        let start_time = std::time::Instant::now();

        let dh = display.handle();
        smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<Self>(&dh);
        smithay::wayland::viewporter::ViewporterState::new::<Self>(&dh);
        smithay::wayland::alpha_modifier::AlphaModifierState::new::<Self>(&dh);
        smithay::wayland::single_pixel_buffer::SinglePixelBufferState::new::<Self>(&dh);

        // Here we initialize implementations of some wayland protocols
        // Some of them require us to implement traits on the Smallvil state,
        // you can find those implementations in the `crate::handlers` module

        // Initialize protocols needed for displaying windows
        let compositor_state = CompositorState::new_v6::<Self>(&dh);
        smithay::wayland::shell::xdg::dialog::XdgDialogState::new::<Self>(&dh);
        let activation = smithay::wayland::xdg_activation::XdgActivationState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let popups = PopupManager::default();

        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);

        // Data device is responsible for clipboard and drag-and-drop
        let data_device_state = DataDeviceState::new::<Self>(&dh);

        // A seat is a group of keyboards, pointer and touch devices.
        // A seat typically has a pointer and maintains a keyboard focus and a pointer focus.
        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, seat_name);

        // Notify clients that we have a keyboard, for the sake of the example we assume that keyboard is always present.
        // You may want to track keyboard hot-plug in real compositor.
        seat.add_keyboard(Default::default(), 200, 25).unwrap();

        // Notify clients that we have a pointer (mouse)
        // Here we assume that there is always pointer plugged in
        seat.add_pointer();
        seat.add_touch();
        smithay::wayland::pointer_gestures::PointerGesturesState::new::<Self>(&dh);

        // A space represents a two-dimensional plane. Windows and Outputs can be mapped onto it.
        //
        // Windows get a position and stacking order through mapping.
        // Outputs become views of a part of the Space and can be rendered via Space::render_output.
        let space = Space::default();

        // Setup a wayland socket that will be used to accept clients
        let socket_name = Self::init_wayland_listener(display, event_loop);

        // Get the loop signal, used to stop the event loop
        let loop_signal = event_loop.get_signal();
        let settings_ready = crate::config_watch::install(&event_loop.handle());

        Self {
            input_sources: Default::default(),
            wm_drag_button: None,
            pending_raise:None,
            pointer_preferences: Default::default(),
            clipboard_text_mime: None,
            clipboard_read: None,
            capture: Default::default(),
            touch_target: None,
            lock_manager: smithay::wayland::session_lock::SessionLockManagerState::new::<Self, _>(
                &dh,
                |c| c.get_data::<ClientState>().is_some_and(|data| data.locker),
            ),
            output_scale:1.,
            surface_scales: Default::default(),
            last_focused:Default::default(),
            modal_surfaces:Default::default(),
            kms_profile: None,
            client_scene_revision: 0,
            client_redraw_pending: false,
            output_hosts: Vec::new(),
            output_service: crate::output_session::ServiceTimer::new(settings_ready.is_some()),
            offline_outputs: Vec::new(),
            shell_output: None,
            renderer_failure:None,
            highlight_until:None,
            output_brightness: 100,
            last_client_touch: None,
            client_touches: Default::default(),
            app_hold: None,
            keyboard_edge: None,
            lock: Default::default(),
            in_hot_corner: false,
            magnifier: Default::default(),
            gestures: Default::default(),
            shortcut_inhibit_state:
                smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState::new::<
                    Self,
                >(&dh),
            client_sync: crate::client_sync::ClientSync::new(event_loop.handle()),
            dmabuf_state: smithay::wayland::dmabuf::DmabufState::new(),
            tiled:Default::default(),
            adjustment: None,
            last_client_key: None,
            pending_quits: Default::default(),
            switcher_button: None,
            switcher_pressed_buttons: Default::default(),
            intercepted_keys: Default::default(),
            app_session: None,
            shell: crate::shell::Shell::new(shared_bus, settings_ready),
            start_time,
            display_handle: dh,

            space,
            loop_handle: event_loop.handle(),
            loop_signal,
            socket_name,

            compositor_state,
            xdg_shell_state,
            activation,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            popups,
            seat,
            cursor_request: smithay::input::pointer::CursorImageStatus::default_named(),
            cursor_epoch: 0,
            cursor_markers: Default::default(),
        }
    }

    fn init_wayland_listener(
        display: Display<Smallvil>,
        event_loop: &mut EventLoop<Self>,
    ) -> OsString {
        // Creates a new listening socket, automatically choosing the next available `wayland` socket name.
        let listening_socket = ListeningSocketSource::new_auto().unwrap();

        // Get the name of the listening socket.
        // Clients will connect to this socket.
        let socket_name = listening_socket.socket_name().to_os_string();

        let loop_handle = event_loop.handle();

        loop_handle
            .insert_source(listening_socket, move |client_stream, _, state| {
                // Inside the callback, you should insert the client into the display.
                //
                // You may also associate some data with the client when inserting the client.
                state
                    .display_handle
                    .insert_client(client_stream, Arc::new(ClientState::default()))
                    .unwrap();
            })
            .expect("Failed to init the wayland event source.");

        // You also need to add the display itself to the event loop, so that client events will be processed by wayland-server.
        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // Safety: we don't drop the display
                    unsafe {
                        display.get_mut().dispatch_clients(state).unwrap();
                    }
                    Ok(PostAction::Continue)
                },
            )
            .unwrap();

        socket_name
    }

    pub(crate) fn client_scene_changed(&mut self, wake: bool) {
        self.client_scene_revision = self.client_scene_revision.wrapping_add(1);
        self.client_redraw_pending |= wake;
    }

    pub(crate) fn redraw_outputs(&self) {
        for (_, host) in &self.output_hosts {
            host.redraw();
        }
    }

    pub(crate) fn take_client_redraw_request(&mut self) -> bool {
        std::mem::take(&mut self.client_redraw_pending)
    }

    pub(crate) fn window_under(&self, pos: Point<f64, Logical>) -> Option<(&Window, Point<i32, Logical>)> {
        if !self.offline_outputs.is_empty()
            && !self.space.output_under(pos).any(|o| !self.offline_outputs.contains(o)) {
            return None;
        }
        if self.shell.fullscreen_restore.is_empty() {
            return self.space.element_under(pos);
        }
        let output = self.space.output_under(pos).next();
        for (window, position) in self.space.elements_with_locations().rev() {
            let fullscreen = self.shell.fullscreen_restore.get(window);
            if let Some(placement) = fullscreen
                && (Some(&placement.output) != output || window.bbox().is_empty()) {
                continue;
            }
            let origin = position - window.geometry().loc;
            let local = pos - origin.to_f64();
            if window.bbox_with_popups().to_f64().contains(local)
                && window.surface_under(local, WindowSurfaceType::ALL).is_some() {
                return Some((window, origin));
            }
            if fullscreen.is_some() { break; }
        }
        None
    }

    pub fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.window_under(pos)
            .and_then(|(window, location)| {
                if self.modal_target(window)!=window{return None}
                window
                    .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + location).to_f64()))
            })
    }
}

/// Data associated with a wayland client that connects to Smallvil.
/// One instance of this type per client.
#[derive(Default)]
pub struct ClientState {
    pub locker: bool,
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
