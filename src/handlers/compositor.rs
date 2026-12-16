use crate::{Smallvil, grabs::resize_grab, state::ClientState};
use smithay::{
    backend::renderer::utils::update_buffer_tree,
    reexports::wayland_server::{
        Client, Resource,
        protocol::{wl_buffer, wl_surface::WlSurface},
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent, get_role,
            is_sync_subsurface,
        },
        shm::{ShmHandler, ShmState},
    },
};

use super::xdg_shell;

fn root_of(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        root = parent;
    }
    root
}

impl Smallvil {
    pub(crate) fn window_with_root(&self, root: &WlSurface) -> Option<smithay::desktop::Window> {
        self.space.elements()
            .chain(self.shell.minimized.iter().flatten().map(|(w, _)| w))
            .chain(self.shell.parked.iter().flatten().map(|(w, _)| w))
            .find(|w| w.toplevel().unwrap().wl_surface() == root)
            .cloned()
    }
}

impl CompositorHandler for Smallvil {
    fn new_surface(&mut self, surface:&WlSurface) {
        self.client_sync.install(surface);
        if self.kms_profile.is_some() { crate::kms::client_profile::ClientProfile::install_surface_hook(surface); }
        // New core surfaces already prefer scale 1 and the normal transform.
        if surface.version() >= 6 {
            let scale = self.sole_output_scale().unwrap_or(self.output_scale);
            if scale > 1.0 { crate::output_scale::notify(surface, scale); }
        }
    }
    fn new_subsurface(&mut self, surface: &WlSurface, parent: &WlSurface) {
        if let Some(scale) = self.surface_output_scale(parent) {
            crate::output_scale::notify_tree(surface,scale);
        }
    }

    fn destroyed(&mut self,surface:&WlSurface) {
        if get_role(surface).is_some() {
            self.client_scene_changed(true);
        }
        self.lock.surface_removed(surface);
        self.cursor_surface_removed(surface);
        self.client_sync.destroyed(surface);
        self.modal_surfaces.remove(surface);
    }
    fn subsurface_destroyed(&mut self, surface: &WlSurface, parent: &WlSurface) {
        self.lock.surface_removed(surface);
        if let Some(window) = self.window_with_root(&root_of(parent)) {
            window.on_commit();
            self.center_fullscreen(&window);
        }
        self.client_scene_changed(true);
    }

    fn subsurface_order_changed(&mut self, parent: &WlSurface) {
        if get_role(parent).is_some() {
            self.client_scene_changed(true);
        }
    }

    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        use smithay::wayland::compositor::{with_states, SurfaceAttributes};
        let damaged = with_states(surface, |states| {
            states.role?;
            let (buffer_scale, transform) = {
                let mut cache = states.cached_state.get::<SurfaceAttributes>();
                let attrs = cache.current();
                if attrs.buffer.is_some() || !attrs.damage.is_empty() || !attrs.frame_callbacks.is_empty()
                {
                    return Some(true);
                }
                (attrs.buffer_scale, attrs.buffer_transform.into())
            };
            // A client can rotate or rescale a mapped attachment with no damage and no callback.
            Some(states.data_map.get::<smithay::backend::renderer::utils::RendererSurfaceStateUserData>()
                .is_some_and(|state| {
                    let state = state.lock().unwrap();
                    state.buffer().is_some() && (state.buffer_scale() != buffer_scale || state.buffer_transform() != transform)
                }))
        });
        // Apply the buffer even before a role is assigned. A later subsurface
        // can display this attachment and acknowledge its pending frame callbacks.
        let view_changed = update_buffer_tree::<Self>(surface);
        let Some(damaged) = damaged else { return };
        if get_role(surface) == Some(smithay::wayland::seat::CURSOR_IMAGE_ROLE) {
            self.cursor_committed(surface);
            return;
        }
        // Blocked DMA-BUF commits can become visible outside client socket dispatch.
        let synchronized = is_sync_subsurface(surface);
        // This handler sees applied state, including children released by a parent commit.
        self.client_scene_changed(damaged || view_changed);
        if !synchronized {
            let root = root_of(surface);
            if self.lock.active {
                self.lock.surface_committed(&root);
            }

            if let Some(window) = self.window_with_root(&root) {
                let first_map =
                    self.space.element_location(&window).is_some() && window.bbox().is_empty();
                window.on_commit();
                self.center_fullscreen(&window);
                if surface == &root {
                    self.configure_committed_toplevel(&window);
                    self.refresh_menu_size_limits(&window);
                }
                if first_map && !window.bbox().is_empty() && !self.lock.active {
                    let fullscreen = self.shell.fullscreen_restore.contains_key(&window);
                    if !fullscreen {
                        if let Some(area) = self.window_work_area(&window) {
                            let size = window.geometry().size;
                            if let Some(mut pos) = self.space.element_location(&window) {
                                if self.pointer_preferences.mutter_bool("center-new-windows", self.shell.config.center_windows) {
                                    pos = area.loc + ((area.size - size) / 2).to_point();
                                }
                                self.space.relocate_element(&window, crate::window_constraints::fit_position(pos, size, area));
                            }
                        }
                        self.autotile(&window);
                    }
                    self.focus_front_window();
                }
            }
        };

        xdg_shell::handle_popup_commit(&mut self.popups, surface);
        resize_grab::handle_commit(&mut self.space, surface);
    }
}

impl BufferHandler for Smallvil {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Smallvil {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}
