//! Compositor window move, resize and menu bindings.
use crate::{
    Smallvil,
    grabs::{
        MoveSurfaceGrab,
        resize_grab::{ResizeEdge, ResizeSurfaceGrab},
    },
};
use gio::prelude::*;
use smithay::{
    backend::input::ButtonState,
    desktop::{Window, WindowSurfaceType},
    input::{
        keyboard::ModifiersState,
        pointer::{ButtonEvent, Focus, GrabStartData},
    },
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    utils::{Logical, Point, Rectangle, Serial},
};

pub struct Preferences {
    wm: Option<gio::Settings>,
    mutter: Option<gio::Settings>,
    pad: Option<gio::Settings>,
    mouse: Option<gio::Settings>,
    enabled: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        let settings = |id| {
            gio::SettingsSchemaSource::default()
                .and_then(|s| s.lookup(id, true))
                .map(|s| gio::Settings::new_full(&s, gio::SettingsBackend::NONE, None))
        };
        Self {
            wm: settings("org.gnome.desktop.wm.preferences"),
            mutter: settings("org.gnome.mutter"),
            mouse: settings("org.gnome.desktop.peripherals.mouse"),
            pad: settings("org.gnome.desktop.peripherals.touchpad"),
            enabled: true,
        }
    }
}
impl Preferences {
    pub fn mutter_bool(&self,key:&str,fallback:bool)->bool{
        self.mutter.as_ref().filter(|s|s.settings_schema().is_some_and(|sc|sc.has_key(key))).map_or(fallback,|s|s.boolean(key))
    }
    pub fn overlay_key(&self, fallback:&str)->String{
        self.mutter.as_ref().filter(|s| s.settings_schema().is_some_and(|schema| schema.has_key("overlay-key")))
            .map_or_else(|| fallback.to_owned(), |s| s.string("overlay-key").to_string())
    }
    pub fn focus_mode(&self)->gio::glib::GString {self.wm.as_ref().map_or_else(||"click".into(),|s|s.string("focus-mode"))}
    pub fn raise_delay(&self)->std::time::Duration {std::time::Duration::from_millis(self.wm.as_ref().map_or(500,|s|s.int("auto-raise-delay")).max(0) as u64)}
    pub fn auto_raise(&self)->bool {self.wm.as_ref().is_some_and(|s|s.boolean("auto-raise"))}
    pub fn drag_threshold(&self) -> u32 {
        self.mouse.as_ref().map_or(8, |s| s.int("drag-threshold").max(0) as u32)
    }
    pub fn touchpad_enabled(&self) -> bool {
        self.pad
            .as_ref()
            .map_or(self.enabled, |s| s.string("send-events") != "disabled")
    }
    pub fn set_touchpad(&mut self, action: &str) {
        self.enabled = match action {
            "touchpad-on" => true,
            "touchpad-off" => false,
            _ => !self.touchpad_enabled(),
        };
        if let Some(s) = &self.pad {
            if let Err(e) = s.set_string(
                "send-events",
                if self.enabled { "enabled" } else { "disabled" },
            ) {
                eprintln!("Touchpad: {e}");
            }
        }
    }
    pub fn modified(&self, m: ModifiersState) -> bool {
        let mask = self
            .wm
            .as_ref()
            .map(|s| s.string("mouse-button-modifier"))
            .map_or(8, |s| {
                crate::shortcuts::normalize(&format!("{s}button")).map_or(0, |v| v.0)
            });
        let held =
            m.ctrl as u8 | ((m.alt as u8) << 1) | ((m.shift as u8) << 2) | ((m.logo as u8) << 3);
        mask != 0 && (held & mask) == mask
    }
}
fn edges(x: f64, y: f64) -> ResizeEdge {
    let mut edge = ResizeEdge::empty();
    if x < 1. / 3. {
        edge |= ResizeEdge::LEFT;
    } else if x > 2. / 3. {
        edge |= ResizeEdge::RIGHT;
    }
    if y < 1. / 3. {
        edge |= ResizeEdge::TOP;
    } else if y > 2. / 3. {
        edge |= ResizeEdge::BOTTOM;
    }
    edge
}

fn border_edges(rect: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> ResizeEdge {
    const OUTSIDE: f64 = 6.;
    const INSIDE: f64 = 1.;
    let offset = pos - rect.loc.to_f64();
    let (w, h) = (f64::from(rect.size.w), f64::from(rect.size.h));
    let (x, y) = (offset.x, offset.y);
    if rect.is_empty()
        || x < -OUTSIDE || x >= w + OUTSIDE || y < -OUTSIDE || y >= h + OUTSIDE
        || (x >= INSIDE && x < w - INSIDE && y >= INSIDE && y < h - INSIDE)
    {
        return ResizeEdge::empty();
    }

    let mut edge = ResizeEdge::empty();
    if x < OUTSIDE && x <= w / 2. {
        edge |= ResizeEdge::LEFT;
    } else if x >= w - OUTSIDE {
        edge |= ResizeEdge::RIGHT;
    }
    if y < OUTSIDE && y <= h / 2. {
        edge |= ResizeEdge::TOP;
    } else if y >= h - OUTSIDE {
        edge |= ResizeEdge::BOTTOM;
    }
    edge
}

impl Smallvil {
    pub(crate) fn border_resize_target(
        &self,
        pos: Point<f64, Logical>,
        client: Option<(&Window, Point<i32, Logical>)>,
    ) -> Option<(Window, ResizeEdge)> {
        let output = self.space.output_under(pos).next()?;
        if self.offline_outputs.contains(output) {
            return None;
        }

        let window_edge = |window: &Window, edge: ResizeEdge| {
            let top = window.toplevel()?;
            (!edge.is_empty()
                && !self.shell.fullscreen_restore.contains_key(window)
                && self.modal_target(window) == window
                && crate::window_constraints::SizeLimits::current(top).resizable()
                && !top.with_pending_state(|state| state.states.contains(State::Maximized)))
                .then(|| (window.clone(), edge))
        };

        if let Some((window, origin)) = client {
            let rect = window.geometry();
            let local = pos - origin.to_f64();
            let edge = border_edges(rect, local);
            if edge.is_empty() || !rect.to_f64().contains(local) {
                return None;
            }
            // Preserve client-owned handles outside the xdg geometry and popup input.
            let (surface, _) = window.surface_under(local, WindowSurfaceType::ALL)?;
            if window.toplevel()?.wl_surface() != &surface {
                return None;
            }
            return window_edge(window, edge);
        }

        // A fullscreen backing can hide windows even where there is no client surface.
        if self.shell.fullscreen_restore.values().any(|placement| &placement.output == output) {
            return None;
        }
        self.space.elements_with_locations().rev().find_map(|(window, location)| {
            let rect = Rectangle::new(location, window.geometry().size);
            window_edge(window, border_edges(rect, pos))
        })
    }

    pub fn wm_pointer_action(
        &mut self,
        window: &Window,
        button: u32,
        time: smithay::backend::input::InputTime,
        serial: Serial,
        border: Option<ResizeEdge>,
    ) -> bool {
        let mods = self.seat.get_keyboard().unwrap().modifier_state();
        if border.is_none()
            && (!self.pointer_preferences.modified(mods) || !matches!(button, 0x110..=0x112))
        {
            return false;
        }
        self.shell.super_tap = false;
        let pointer = self.seat.get_pointer().unwrap();
        let pos = pointer.current_location();
        let parent = self.attached_parent(window);
        let window = if button == 0x110 && border.is_none() {
            parent.as_ref().unwrap_or(window)
        } else {
            window
        };
        let loc = self.space.element_location(window).unwrap();
        let rect = Rectangle::new(loc, window.geometry().size);
        let right_resize = self
            .pointer_preferences
            .wm
            .as_ref()
            .is_some_and(|s| s.boolean("resize-with-right-button"));
        let resize_button = if right_resize { 0x111 } else { 0x112 };
        let start = GrabStartData {
            focus: pointer
                .current_focus()
                .map(|surface| (surface, loc.to_f64())),
            button,
            location: pos,
        };
        match button {
            0x110 if border.is_none() => pointer.set_grab(
                self,
                MoveSurfaceGrab {
                    start_data: start,
                    window: window.clone(),
                    initial_window_location: loc,
                },
                serial,
                Focus::Clear,
            ),
            b if border.is_some() || b == resize_button => {
                let edge = border.unwrap_or_else(|| edges(
                    (pos.x - loc.x as f64) / rect.size.w.max(1) as f64,
                    (pos.y - loc.y as f64) / rect.size.h.max(1) as f64,
                ));
                if edge.is_empty() || !window.toplevel().is_some_and(|top| crate::window_constraints::SizeLimits::current(top).resizable()) {
                    self.switcher_button = Some(button);
                    return true;
                }
                pointer.set_grab(
                    self,
                    ResizeSurfaceGrab::start(start, window.clone(), edge, rect),
                    serial,
                    Focus::Clear,
                );
            }
            _ => {
                self.switcher_button = Some(button);
                self.open_window_menu(window.clone(), pos.to_i32_floor());
                return true;
            }
        }
        self.wm_drag_button = Some(button);
        pointer.button(
            self,
            &ButtonEvent {
                button,
                state: ButtonState::Pressed,
                serial,
                time,
            },
        );
        pointer.frame(self);
        true
    }
}
