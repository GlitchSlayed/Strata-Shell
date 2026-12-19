use smithay::{
    desktop::{
        PopupKind, PopupManager, Window, find_popup_root_surface, get_popup_toplevel_coords,
    },
    input::{
        Seat,
        pointer::{Focus, GrabStartData as PointerGrabStartData},
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            Resource,
            protocol::{wl_seat, wl_surface::WlSurface},
        },
    },
    utils::{IsAlive, Rectangle, Serial},
    wayland::{
        compositor::with_states,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
    },
};

use crate::{
    Smallvil,
    grabs::{MoveSurfaceGrab, ResizeSurfaceGrab},
};

impl XdgShellHandler for Smallvil {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.shell.dash_dirty = true;
        let pid = surface.wl_surface().client().and_then(|client| client.get_credentials(&self.display_handle).ok())
            .and_then(|credentials| u32::try_from(credentials.pid).ok());
        let now = std::time::Instant::now();
        let origin = pid.and_then(|pid| self.shell.workspace_lifetimes.iter_mut().position(|lifetime| {
            lifetime.refresh(now);
            lifetime.take_process(pid)
        }));
        let origin = self.pending_activation_workspace(surface.wl_surface()).or(origin);
        let window = Window::new_wayland_window(surface);
        window.user_data().insert_if_missing_threadsafe(|| super::activation::Created(now));
        let offset = (self.space.elements().count() as i32 % 8) * 32;
        let origin_point = self.pointer_output().and_then(|o| self.space.output_geometry(o))
            .map(|area| area.loc).unwrap_or_default();
        let position = origin_point + smithay::utils::Point::from((80 + offset, 72 + offset));
        if let Some(ws) = origin.filter(|&ws| ws != self.shell.workspace) {
            self.shell.parked[ws].push((window, position));
        } else {
            self.space.map_element(window, position, true);
        }
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        if let Some(w) = self.find_toplevel(&surface) {
            self.fullscreen_on(w, true, output.as_ref().and_then(smithay::output::Output::from_resource));
        }
    }
    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(w) = self.find_toplevel(&surface) {
            self.fullscreen(w, false);
        }
    }
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.find_toplevel(&surface) {
            let limits = crate::window_constraints::SizeLimits::current(&surface);
            if self.maximize_work_area(&window).is_some_and(|area| limits.can_resize_to(area.size)) {
                self.size_window(window, "maximize");
            } else if surface.is_initial_configure_sent() {
                surface.send_configure();
            }
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.find_toplevel(&surface) {
            self.size_window(window, "unmaximize");
        }
    }

    fn show_window_menu(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        location: smithay::utils::Point<i32, smithay::utils::Logical>,
    ) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };
        let wl = surface.wl_surface();
        let keyboard = self
            .last_client_key
            .as_ref()
            .is_some_and(|(s, focused)| *s == serial && focused == wl)
            && seat.get_keyboard().and_then(|k| k.current_focus()).as_ref() == Some(wl);
        if !keyboard && check_grab(&seat, wl, serial).is_none() {
            return;
        }
        let window = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(&surface))
            .cloned();
        if let Some(window) = window {
            if let Some(loc) = self.space.element_location(&window) {
                let origin = loc - window.geometry().loc;
                let anchor = (
                    origin.x.saturating_add(location.x),
                    origin.y.saturating_add(location.y),
                )
                    .into();
                self.last_client_key = None;
                self.open_window_menu(window, anchor);
            }
        }
    }

    fn title_changed(&mut self, top: ToplevelSurface) {
        if self.shell.switcher.is_some() {
            let title = with_states(top.wl_surface(), |s| {
                let role = s
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .unwrap()
                    .lock()
                    .unwrap();
                crate::window_switcher::window_title(role.title.as_deref(), role.app_id.as_deref()).to_owned()
            });
            self.update_switcher_title(&top, &title);
        }
        self.shell.dash_dirty |= self.shell.app_menu.is_some();
        self.shell.picker_cache.metadata_changed(&top);
    }
    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.find_toplevel(&surface) {
            let app_id = crate::dash::app_id(&window);
            self.shell.workspace_lifetimes[self.shell.workspace].finish_desktop_launch(&app_id);
        }
        self.shell.dash_dirty = true;
        self.shell.picker_cache.metadata_changed(&surface);
    }
    fn minimize_request(&mut self, surface: ToplevelSurface) {
        let window = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(&surface))
            .cloned();
        if !surface.is_initial_configure_sent() {
            return;
        }
        if let Some(window) = window {
            self.minimize_window(window);
        } else {
            let parked = self
                .shell
                .parked
                .iter()
                .enumerate()
                .find_map(|(ws, windows)| {
                    windows
                        .iter()
                        .find(|(w, _)| w.toplevel() == Some(&surface))
                        .map(|(w, _)| (ws, w.clone()))
                });
            if let Some((ws, window)) = parked {
                let family = self.modal_family(&window, ws);
                let entries = self.shell.parked[ws]
                    .extract_if(.., |(w, _)| family.contains(w))
                    .collect::<Vec<_>>();
                self.shell.minimized[ws].extend(entries);
            }
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.shell.picker_cache.retire(&surface);
        if self.shell.preview_drag.as_ref().is_some_and(|drag| drag.window.toplevel() == Some(&surface)) {
            // Keep the button paired so its release cannot reach a replacement client.
            self.shell.preview_drag = None;
            self.shell.invalidate_overlay();
        }
        let was_focused = self.seat.get_keyboard().and_then(|k| k.current_focus()).as_ref()
            == Some(surface.wl_surface());
        if let Some(window) = self.find_toplevel(&surface) {
            if !self.shell.sticky.contains(&window) {
                let ws = if self.space.element_location(&window).is_some() {
                    Some(self.shell.workspace)
                } else {
                    self.shell.parked.iter().zip(&self.shell.minimized).position(|(parked, hidden)|
                        parked.iter().chain(hidden).any(|(w, _)| w == &window))
                };
                if let Some(ws) = ws {
                    // GTK can create an xdg_dialog object even for an ordinary application window.
                    let dialog = surface.parent().is_some() || self.modal_surfaces.contains(surface.wl_surface());
                    self.shell.workspace_lifetimes[ws].removed_window(dialog, std::time::Instant::now());
                }
            }
            self.space.unmap_elem(&window);
        }
        self.last_focused.remove(surface.wl_surface());
        self.modal_surfaces.remove(surface.wl_surface());
        self.tiled.retain(|w, _| w.toplevel() != Some(&surface));
        self.shell.dash_dirty = true;
        if self
            .shell
            .window_menu
            .as_ref()
            .is_some_and(|menu| menu.window.toplevel() == Some(&surface))
        {
            self.close_window_menu();
        }
        self.shell
            .restore_geometry
            .retain(|(w, _)| w.toplevel() != Some(&surface));
        self.shell
            .axis_restore
            .retain(|(w, _, _, _)| w.toplevel() != Some(&surface));
        self.shell
            .fullscreen_restore
            .retain(|w, _| w.toplevel() != Some(&surface));
        self.shell.sticky.retain(|w| w.toplevel() != Some(&surface));
        for ws in &mut self.shell.desktop_hidden {
            ws.windows.retain(|w| w.toplevel() != Some(&surface));
            if ws.focus.as_ref().is_some_and(|w| w.toplevel() == Some(&surface)) { ws.focus = None; }
        }
        for workspace in &mut self.shell.minimized {
            workspace.retain(|(w, _)| w.toplevel() != Some(&surface));
        }
        for workspace in &mut self.shell.parked {
            workspace.retain(|(w, _)| w.toplevel() != Some(&surface));
        }
        self.remove_switcher_window(&surface);
        if was_focused && !self.lock.active {
            let visible = || self.space.elements().rev().filter(|w| w.alive() && !w.bbox().is_empty());
            let next = surface.parent().and_then(|parent| {
                visible().find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == &parent))
            }).or_else(|| visible().next()).cloned();
            if let Some(window) = &next {
                self.space.raise_element(window, false);
                let target = self.modal_target(window).clone();
                if &target != window {
                    self.space.raise_element(&target, false);
                }
            }
            self.focus_window(next);
        }
    }

    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.client_scene_changed(true);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Some(scale) = surface.get_parent_surface().and_then(|p| self.surface_output_scale(&p)) {
            crate::output_scale::notify_tree(surface.wl_surface(), scale);
        }
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let seat = Seat::from_resource(&seat).unwrap();

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let pointer = seat.get_pointer().unwrap();

            let Some(window) = self
                .space
                .elements()
                .find(|w| w.toplevel().unwrap().wl_surface() == wl_surface)
                .cloned()
            else {
                return;
            };
            let window=self.attached_parent(&window).unwrap_or(window);
            let initial_window_location = self.space.element_location(&window).unwrap();

            let grab = MoveSurfaceGrab {
                start_data,
                window,
                initial_window_location,
            };

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        if !crate::window_constraints::SizeLimits::current(&surface).resizable() { return; }
        let seat = Seat::from_resource(&seat).unwrap();

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let pointer = seat.get_pointer().unwrap();

            let Some(window) = self
                .space
                .elements()
                .find(|w| w.toplevel().unwrap().wl_surface() == wl_surface)
                .cloned()
            else {
                return;
            };
            let initial_window_location = self.space.element_location(&window).unwrap();
            let initial_window_size = window.geometry().size;

            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });

            surface.send_pending_configure();

            let grab = ResizeSurfaceGrab::start(
                start_data,
                window,
                edges.into(),
                Rectangle::new(initial_window_location, initial_window_size),
            );

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {
        // TODO popup grabs
    }
}

fn check_grab(
    seat: &Seat<Smallvil>,
    surface: &WlSurface,
    serial: Serial,
) -> Option<PointerGrabStartData<Smallvil>> {
    let pointer = seat.get_pointer()?;

    // Check that this surface has a click grab.
    if !pointer.has_grab(serial) {
        return None;
    }

    let start_data = pointer.grab_start_data()?;

    let (focus, _) = start_data.focus.as_ref()?;
    // If the focus was for a different surface, ignore the request.
    if !focus.id().same_client_as(&surface.id()) {
        return None;
    }

    Some(start_data)
}

/// Queue only changes to the work area and the operations this window supports.
fn update_window_hints(top: &ToplevelSurface, bounds: Option<smithay::utils::Size<i32, smithay::utils::Logical>>) -> bool {
    let version = top.xdg_toplevel().version();
    if version < xdg_toplevel::EVT_CONFIGURE_BOUNDS_SINCE {
        return false;
    }
    let limits = (version >= xdg_toplevel::EVT_WM_CAPABILITIES_SINCE)
        .then(|| crate::window_constraints::SizeLimits::current(top));
    top.with_pending_state(|pending| {
        let bounds_changed = pending.bounds != bounds;
        pending.bounds = bounds;
        let capability_changed = limits.is_some_and(|limits| limits.update_maximize_capability(pending, bounds));
        bounds_changed || capability_changed
    })
}

pub fn handle_popup_commit(popups: &mut PopupManager, surface: &WlSurface) {
    popups.commit(surface);
    if let Some(popup) = popups.find_popup(surface) {
        match popup {
            PopupKind::Xdg(ref xdg) => {
                if !xdg.is_initial_configure_sent() {
                    // NOTE: This should never fail as the initial configure is always
                    // allowed.
                    xdg.send_configure().expect("initial configure failed");
                }
            }
            PopupKind::InputMethod(ref _input_method) => {}
        }
    }
}

impl Smallvil {
    pub(crate) fn queue_work_area(&self, window: &Window, area: crate::tiling_layout::Area) {
        if let Some(top) = window.toplevel() { update_window_hints(top, Some(area.size)); }
    }

    pub fn configure_committed_toplevel(&self, window: &Window) {
        let Some(top) = window.toplevel() else { return };
        let changed = update_window_hints(top, self.window_work_area(window).map(|area| area.size));
        if !top.is_initial_configure_sent() {
            top.send_configure();
        } else if changed {
            top.send_pending_configure();
        }
    }

    fn find_toplevel(&self, surface: &ToplevelSurface) -> Option<Window> {
        self.space
            .elements()
            .chain(
                self.shell
                    .parked
                    .iter()
                    .chain(&self.shell.minimized)
                    .flatten()
                    .map(|(w, _)| w),
            )
            .find(|w| w.toplevel() == Some(surface))
            .cloned()
    }

    /// A size or scale change updates the XDG work-area hint. A floating
    /// client may honor the new size while retaining its old compositor position.
    pub fn output_geometry_changed(
        &mut self,
        output: &smithay::output::Output,
        previous: smithay::utils::Size<i32, smithay::utils::Logical>,
    ) {
        let geometry = self.space.output_geometry(output).unwrap();
        let logical = geometry.size;
        self.configure_locker(output);
        if logical.w < previous.w || logical.h < previous.h {
            self.fit_floating_windows(output, Rectangle::new(geometry.loc, previous), self.output_work_area(output).unwrap());
        }
        self.resize_maximized_windows(output);
    }

    pub(crate) fn fit_floating_windows(&mut self, output: &smithay::output::Output, previous: crate::tiling_layout::Area, area: crate::tiling_layout::Area) {
        let layout: Vec<_> = self.space.outputs().filter_map(|o| {
            let changed = o == output;
            Some((changed, if changed { previous } else { self.space.output_geometry(o)? }))
        }).collect();
        let owned = |rect| crate::window_outputs::select_output(rect, layout.iter().copied()) == Some(true);
        let tiled = &self.tiled;
        let fit = |window: &Window, position| {
            let size = window.geometry().size;
            if size.is_empty() || !owned(Rectangle::new(position, size))
                || tiled.contains_key(window)
                || window.toplevel().is_some_and(|top| {
                    top.with_pending_state(|pending| {
                        pending.states.contains(xdg_toplevel::State::Fullscreen)
                            || pending.states.contains(xdg_toplevel::State::Maximized)
                    })
                })
            {
                return position;
            }
            crate::window_constraints::fit_position(position, size, area)
        };
        let moves: Vec<_> = self
            .space
            .elements()
            .filter_map(|window| {
                let pos = self.space.element_location(window)?;
                let next = fit(window, pos);
                (next != pos).then(|| (window.clone(), next))
            })
            .collect();
        for (window, position) in moves {
            self.space.relocate_element(&window, position);
        }
        for (window, position) in self
            .shell
            .parked
            .iter_mut()
            .chain(&mut self.shell.minimized)
            .flatten()
        {
            *position = fit(window, *position);
        }
        for rect in self
            .shell
            .restore_geometry
            .iter_mut().map(|(_, rect)| rect)
            .chain(self.shell.fullscreen_restore.values_mut().map(|p| &mut p.restore))
        {
            if !rect.size.is_empty() && owned(*rect) {
                rect.loc = crate::window_constraints::fit_position(rect.loc, rect.size, area);
            }
        }
    }

    pub(crate) fn resize_maximized_windows(&mut self, output: &smithay::output::Output) {
        let bounds = self.output_work_area(output).map(|area| area.size);
        let changed: Vec<_> = self.space.elements()
            .chain(self.shell.parked.iter().chain(&self.shell.minimized).flatten().map(|(w, _)| w))
            .filter(|w| self.window_output(w) == Some(output))
            .filter_map(Window::toplevel)
            .filter(|top| top.is_initial_configure_sent() && update_window_hints(top, bounds))
            .cloned().collect();
        if let Some(window) = self.shell.window_menu.as_ref().map(|m| m.window.clone()) {
            self.refresh_menu_size_limits(&window);
        }
        let windows: Vec<_> = self
            .shell
            .restore_geometry
            .iter()
            .filter_map(|(w, _)| {
                if self.window_output(w) != Some(output) { return None; }
                let top = w.toplevel()?;
                top.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Maximized))
                    .then(|| w.clone())
            })
            .collect();
        let fullscreen: Vec<_> = self.shell.fullscreen_restore.iter().filter(|(_, p)| &p.output == output).map(|(w, _)| w.clone()).collect();
        for w in fullscreen {
            self.fullscreen(w, true);
        }
        for window in windows {
            if self.shell.fullscreen_restore.contains_key(&window) {
                continue;
            }
            self.size_window(window, "maximize");
        }
        for top in changed {
            top.send_pending_configure();
        }
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self
            .space
            .elements()
            .find(|w| w.toplevel().unwrap().wl_surface() == &root)
        else {
            return;
        };

        let Some(output_geo) = self.window_output(window).and_then(|o| self.space.output_geometry(o)) else { return };
        let window_geo = self.space.element_geometry(window).unwrap();

        // The target geometry for the positioner should be relative to its parent's geometry, so
        // we will compute that here.
        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}
