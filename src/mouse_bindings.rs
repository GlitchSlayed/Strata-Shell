//! Mutter-style compositor-modified window clicks.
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
    desktop::Window,
    input::{
        keyboard::ModifiersState,
        pointer::{ButtonEvent, Focus, GrabStartData},
    },
    utils::{Rectangle, Serial},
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
impl Smallvil {
    pub fn wm_pointer_action(
        &mut self,
        window: &Window,
        button: u32,
        time: smithay::backend::input::InputTime,
        serial: Serial,
    ) -> bool {
        let mods = self.seat.get_keyboard().unwrap().modifier_state();
        if !self.pointer_preferences.modified(mods) || !matches!(button, 0x110..=0x112) {
            return false;
        }
        self.shell.super_tap = false;
        let pointer = self.seat.get_pointer().unwrap();
        let pos = pointer.current_location();
        let parent=self.attached_parent(window);
        let window=if button==0x110 {parent.as_ref().unwrap_or(window)}else{window};
        let loc = self.space.element_location(window).unwrap();
        let rect = Rectangle::new(loc, window.geometry().size);
        let right_resize = self
            .pointer_preferences
            .wm
            .as_ref()
            .is_some_and(|s| s.boolean("resize-with-right-button"));
        let start = GrabStartData {
            focus: pointer
                .current_focus()
                .map(|surface| (surface, loc.to_f64())),
            button,
            location: pos,
        };
        match button {
            0x110 => pointer.set_grab(
                self,
                MoveSurfaceGrab {
                    start_data: start,
                    window: window.clone(),
                    initial_window_location: loc,
                },
                serial,
                Focus::Clear,
            ),
            b if b == if right_resize { 0x111 } else { 0x112 } => {
                let edge = edges(
                    (pos.x - loc.x as f64) / rect.size.w.max(1) as f64,
                    (pos.y - loc.y as f64) / rect.size.h.max(1) as f64,
                );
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
