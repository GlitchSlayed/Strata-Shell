//! Window-manager actions shared by the binding editor and xdg-shell.
use crate::Smallvil;
use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    utils::{Logical, Point, Rectangle},
};

#[derive(Default, Clone)]
pub struct HiddenDesktop {
    pub windows: std::collections::HashSet<Window>,
    pub focus: Option<Window>,
}

impl HiddenDesktop {
    pub fn forget(&mut self, window: &Window) {
        self.windows.remove(window);
        if self.focus.as_ref() == Some(window) {
            self.focus = None;
        }
    }
}

impl Smallvil {
    pub(crate) fn center_fullscreen(&mut self, window: &Window) {
        let Some(placement) = self.shell.fullscreen_restore.get(window) else { return };
        let Some(output) = self.space.output_geometry(&placement.output) else { return };
        let size = window.geometry().size;
        let mut position = output.loc;
        if !size.is_empty() {
            position.x += (output.size.w - size.w) / 2;
            position.y += (output.size.h - size.h) / 2;
        }
        if self.window_location(window) != Some(position) {
            self.set_window_position(window, position);
            self.client_scene_changed(true);
        }
    }

    pub fn fullscreen(&mut self, window: Window, enabled: bool) {
        self.fullscreen_on(window, enabled, None);
    }

    pub(crate) fn fullscreen_on(&mut self, window: Window, enabled: bool, requested: Option<smithay::output::Output>) {
        use smithay::reexports::wayland_server::Resource;
        let Some(top) = window.toplevel() else { return };
        let Some(location) = self.window_location(&window) else { return };
        let destination = requested.filter(|o| !self.offline_outputs.contains(o) && self.space.output_geometry(o).is_some())
            .or_else(|| self.window_output(&window).cloned());
        let Some(destination) = destination.or_else(|| {
            if enabled { None } else { self.shell.fullscreen_restore.get(&window).map(|p| p.output.clone()) }
        }) else { return };
        let output = self.space.output_geometry(&destination).unwrap();
        let placement_changed = self.shell.fullscreen_restore.get(&window).map(|p| &p.output)
            != enabled.then_some(&destination);
        let mut leave_maximized = false;
        let rect = if enabled {
            self.shell.fullscreen_restore.entry(window.clone())
                .and_modify(|p| p.output = destination.clone())
                .or_insert_with(|| crate::window_outputs::FullscreenPlacement {
                    restore: Rectangle::new(location, window.geometry().size),
                    output: destination.clone(),
                });
            output
        } else if let Some(placement) = self.shell.fullscreen_restore.remove(&window) {
            let mut old = placement.restore;
            let limits = crate::window_constraints::SizeLimits::current(top);
            if top.with_pending_state(|s| s.states.contains(State::Maximized)) {
                let work = self.output_work_area(self.output_for_rect(old).unwrap_or(&destination)).unwrap();
                if limits.can_resize_to(work.size) {
                    old = work;
                } else {
                    leave_maximized = true;
                    if let Some(i) = self.shell.restore_geometry.iter().position(|(w, _)| w == &window) {
                        old = self.shell.restore_geometry.swap_remove(i).1;
                    }
                }
            }
            old.size = limits.restore(old.size).unwrap_or_default();
            old
        } else {
            return;
        };
        top.with_pending_state(|s| {
            s.fullscreen_output = if enabled {
                top.wl_surface().client().and_then(|c| destination.client_outputs(&c).next())
            } else { None };
            if enabled {
                s.states.set(State::Fullscreen)
            } else {
                s.states.unset(State::Fullscreen)
            };
            if leave_maximized { s.states.unset(State::Maximized); }
            s.size = (rect.size.w > 0 && rect.size.h > 0).then_some(rect.size);
        });
        if enabled {
            self.center_fullscreen(&window);
        } else {
            self.set_window_position(&window, rect.loc);
        }
        if placement_changed { self.client_scene_changed(true); }
        let work = if enabled { self.output_work_area(&destination) } else {
            self.output_for_rect(rect).and_then(|o| self.output_work_area(o))
        };
        if let Some(work) = work { self.queue_work_area(&window, work); }
        top.send_pending_configure();
    }

    pub fn show_desktop(&mut self) {
        let ws = self.shell.workspace;
        if self.shell.desktop_hidden[ws].windows.is_empty() {
            let windows = self.space.elements().cloned().collect();
            let focus = self.active_window().cloned();
            self.close_window_menu();
            let hidden = self.take_visible_windows(&windows);
            self.shell.minimized[ws].extend(hidden);
            self.shell.desktop_hidden[ws] = HiddenDesktop { windows, focus };
            self.focus_window(None);
        } else {
            let hidden = std::mem::take(&mut self.shell.desktop_hidden[ws]);
            let restored = self.shell.minimized[ws].extract_if(.., |(w, _)| hidden.windows.contains(w));
            for (window, location) in restored {
                self.space.map_element(window, location, false);
            }
            let focus = hidden.focus.filter(|w| self.space.element_location(w).is_some())
                .or_else(|| self.space.elements().last().cloned());
            self.focus_window(focus);
        }
        self.shell.picker_cache.dirty = true;
    }

    pub(crate) fn focus_border(&self) -> Option<crate::tiling_layout::Area> {
        let highlight = self.highlight_until.is_some_and(|t| t > std::time::Instant::now());
        if self.shell.overview || self.shell.panel_hidden || !(self.shell.config.tiling.border || highlight) {
            return None;
        }
        let window = self.active_window()?;
        Some(Rectangle::new(self.space.element_location(window)?, window.geometry().size))
    }

    pub fn active_window(&self) -> Option<&Window> {
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        self.space
            .elements()
            .find(|w| {
                w.toplevel()
                    .is_some_and(|t| Some(t.wl_surface()) == focus.as_ref())
            })
            .or_else(|| self.space.elements().last())
    }
    pub fn window_binding(&mut self, action: &str) {
        let Some(window) = self.active_window().cloned() else {
            return;
        };
        match action {
            "toggle-fullscreen" => {
                let on = self
                    .shell
                    .fullscreen_restore.contains_key(&window);
                self.fullscreen(window, !on);
            }
            "toggle-above" | "always-on-top" => {
                use smithay::desktop::space::{RenderZindex, SpaceElement};
                let above = window.z_index() == RenderZindex::Top as u8;
                window.override_z_index(if above {
                    RenderZindex::Shell
                } else {
                    RenderZindex::Top
                } as u8);
                self.space.raise_element(&window, true);
            }
            "raise" => self.space.raise_element(&window, true),
            "raise-or-lower" if self.space.element_geometry(&window).is_some_and(|rect| {
                self.space.elements().rev().take_while(|other| *other != &window)
                    .any(|other| self.space.element_geometry(other).is_some_and(|above| rect.overlaps(above)))
            }) => {
                self.space.raise_element(&window, true)
            }
            "lower" | "raise-or-lower" => {
                self.space.lower_element(&window);
                self.focus_front_window();
            }
            "toggle-on-all-workspaces" => {
                let family = self.modal_family(&window, self.shell.workspace);
                if family.iter().any(|w| self.shell.sticky.contains(w)) {
                    self.shell.sticky.retain(|w| !family.contains(w));
                } else {
                    self.shell.sticky.extend(family);
                }
            }
            _ => {
                let Some(g) = self.window_output(&window).and_then(|o| self.space.output_geometry(o))
                else {
                    return;
                };
                let Some(loc) = self.space.element_location(&window) else {
                    return;
                };
                let size = window.geometry().size;
                let left = g.loc.x;
                let top = g.loc.y + 32;
                let right = (g.loc.x + g.size.w - size.w).max(left);
                let bottom = (g.loc.y + g.size.h - size.h).max(top);
                let center = ((left + right) / 2, (top + bottom) / 2);
                if matches!(action, "maximize-vertically" | "maximize-horizontally") {
                    let vertical = action.ends_with("vertically");
                    if self
                        .shell
                        .fullscreen_restore.contains_key(&window)
                    {
                        return;
                    }
                    let mut position = loc;
                    let mut extent = size;
                    let entry = self
                        .shell
                        .axis_restore
                        .iter()
                        .position(|(w, v, _, _)| w == &window && *v == vertical);
                    if entry.is_none() {
                        let Some(top) = window.toplevel() else { return };
                        let limits = crate::window_constraints::SizeLimits::current(top);
                        let mut target = size;
                        if vertical { target.h = (g.size.h - 32).max(1); } else { target.w = g.size.w; }
                        if !limits.can_resize_to(target) { return; }
                    }
                    let (origin, length) = if let Some(i) = entry {
                        let (_, _, origin, length) = self.shell.axis_restore.swap_remove(i);
                        (origin, length)
                    } else if vertical {
                        self.shell
                            .axis_restore
                            .push((window.clone(), true, loc.y, size.h));
                        (top, (g.size.h - 32).max(1))
                    } else {
                        self.shell
                            .axis_restore
                            .push((window.clone(), false, loc.x, size.w));
                        (left, g.size.w)
                    };
                    if vertical {
                        position.y = origin;
                        extent.h = length;
                    } else {
                        position.x = origin;
                        extent.w = length;
                    }
                    if let Some(top) = window.toplevel() {
                        let size = crate::window_constraints::SizeLimits::current(top).restore(extent);
                        top.with_pending_state(|s| {
                            s.states.unset(State::Maximized);
                            s.size = size
                        });
                        top.send_pending_configure();
                    }
                    self.space.relocate_element(&window, position);
                    return;
                }
                let point = match action {
                    "move-to-center" => center,
                    "move-to-corner-nw" => (left, top),
                    "move-to-corner-ne" => (right, top),
                    "move-to-corner-sw" => (left, bottom),
                    "move-to-corner-se" => (right, bottom),
                    "move-to-side-w" => (left, loc.y),
                    "move-to-side-e" => (right, loc.y),
                    "move-to-side-n" => (loc.x, top),
                    "move-to-side-s" => (loc.x, bottom),
                    _ => return,
                };
                self.space
                    .relocate_element(&window, Point::<i32, Logical>::from(point));
            }
        }
    }
}
