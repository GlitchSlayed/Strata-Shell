use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, GestureBeginEvent,
        GestureEndEvent, GesturePinchUpdateEvent, GestureSwipeUpdateEvent, InputBackend,
        InputEvent, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, TouchEvent,
    },
    input::{
        keyboard::{FilterResult, KeyboardSource},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Physical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::state::Smallvil;

impl Smallvil {
    pub(crate) fn release_nested_keyboard(&mut self) {
        // The Wayland host stops sending key events when the nested window loses focus.
        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.release_source(self, KeyboardSource::MAIN);
        let still_pressed = keyboard.pressed_keys();
        self.intercepted_keys.retain(|key| still_pressed.contains(key));
        self.shell.super_tap = false;
        self.shell.last_super_tap = None;
    }

    pub(crate) fn cancel_client_touches(&mut self) {
        self.last_client_touch = None;
        self.client_touches.clear();
        self.seat.get_touch().unwrap().cancel(self);
    }

    fn quick_controls(&self) -> Vec<(usize, crate::quick_settings::Rect)> {
        let Some(g) = self.pointer_output().and_then(|o| self.space.output_geometry(o)) else {
            return Vec::new();
        };
        self.shell.quick_layout((g.size.w, g.size.h)).focus_controls(
            self.shell.config.avatar_action != crate::config::AvatarAction::None,
            self.shell.rfkill.state.is_some_and(|s| s.hardware),
        )
    }

    fn next_quick_focus(&self, current: Option<usize>, reverse: bool) -> usize {
        let order: Vec<_> = self.quick_controls().into_iter().map(|(id, _)| id).collect();
        if order.is_empty() { return 4; }
        self.shell.system.state.focus_order(current, reverse, &order)
    }
    fn open_world_clocks(&mut self) {
        self.shell.calendar_open = false;
        self.shell.overview = false;
        self.shell.invalidate_overlay();
        if let Some(i) = self.shell.applications.iter()
            .position(|app| app.id == "org.gnome.clocks.desktop")
        {
            self.activate_catalog_app(i, false);
        } else {
            self.launch("strata-settings");
        }
    }
    fn open_weather(&mut self) {
        self.shell.calendar_open = false;
        self.shell.overview = false;
        self.shell.invalidate_overlay();
        if let Some(i) = self.shell.applications.iter().position(|app| app.id == "org.gnome.Weather.desktop") {
            self.activate_catalog_app(i, false);
        } else {
            self.launch("gnome-weather");
        }
    }

    fn calendar_key(&mut self, key: u32, shift: bool) {
        use crate::calendar::Section;
        use smithay::input::keyboard::keysyms;
        if key == keysyms::KEY_Escape {
            self.shell.calendar_open = false;
            self.shell.invalidate_overlay();
            return;
        }
        let Some(bounds) = self.pointer_output().and_then(|o| self.space.output_geometry(o)) else { return };
        let size = (bounds.size.w, bounds.size.h);
        if matches!(key, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab) {
            self.shell.cycle_calendar_focus(size, shift || key == keysyms::KEY_ISO_Left_Tab);
            return;
        }
        let rtl = self.shell.calendar_preferences.layout.rtl;
        let focused = self.shell.calendar_focus;
        if focused != Section::Dates && self.shell.calendar_focus_rect(size, focused).is_none() {
            self.shell.calendar_focus = Section::Dates;
            self.shell.invalidate_overlay();
            return;
        }
        if focused == Section::Today {
            if matches!(key, keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space | keysyms::KEY_Home) {
                self.shell.calendar_focus = Section::Dates;
                self.shell.select_calendar_date(chrono::Local::now().date_naive());
            }
            return;
        }
        if let Section::Month { forward } = focused {
            match key {
                keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => self.shell.activate_month_button(forward),
                keysyms::KEY_Page_Up => self.shell.activate_month_button(false),
                keysyms::KEY_Page_Down => self.shell.activate_month_button(true),
                keysyms::KEY_Left | keysyms::KEY_Right => {
                    self.shell.calendar_focus = Section::Month { forward: (key == keysyms::KEY_Right) != rtl };
                    self.shell.invalidate_overlay();
                }
                keysyms::KEY_Home | keysyms::KEY_Down => {
                    self.shell.calendar_focus = Section::Dates;
                    if key == keysyms::KEY_Home { self.shell.select_calendar_date(chrono::Local::now().date_naive()); }
                    self.shell.invalidate_overlay();
                }
                _ => {}
            }
            return;
        }
        if matches!(focused, Section::Weather | Section::Events) {
            if matches!(key, keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space) {
                if focused == Section::Weather { self.open_weather(); } else { self.open_agenda(); }
            }
            return;
        }
        if focused == Section::Clocks {
            let forward = match key {
                keysyms::KEY_Left => rtl,
                keysyms::KEY_Right => !rtl,
                keysyms::KEY_Page_Up => false,
                keysyms::KEY_Page_Down => true,
                keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => return self.open_world_clocks(),
                _ => return,
            };
            let (_, _, rows, _) = self.shell.clock_layout(size);
            self.shell.step_clock_page(rows, forward);
            return;
        }
        match key {
            keysyms::KEY_Page_Up => self.shell.step_calendar_month(false),
            keysyms::KEY_Page_Down => self.shell.step_calendar_month(true),
            keysyms::KEY_Home => self.shell.select_calendar_date(chrono::Local::now().date_naive()),
            keysyms::KEY_Left | keysyms::KEY_Right | keysyms::KEY_Up | keysyms::KEY_Down => {
                let days = match key {
                    keysyms::KEY_Left if rtl => 1,
                    keysyms::KEY_Right if rtl => -1,
                    keysyms::KEY_Left => -1,
                    keysyms::KEY_Right => 1,
                    keysyms::KEY_Up => -7,
                    _ => 7,
                };
                self.shell.select_calendar_date(self.shell.calendar_date + chrono::Duration::days(days));
            }
            _ => {}
        }
    }

    fn island_key(&mut self, key: u32, reverse: bool) -> bool {
        use smithay::input::keyboard::keysyms;
        let Some(size) = self.pointer_output().and_then(|o| self.space.output_geometry(o))
            .map(|g| (g.size.w, g.size.h))
        else {
            return false;
        };
        let activates = matches!(key, keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space
            | keysyms::KEY_Delete | keysyms::KEY_KP_Delete | keysyms::KEY_BackSpace);
        let Some(layout) = self.shell.island_layout(size) else {
            let had_focus = self.shell.island.focus.is_some();
            self.shell.reconcile_island_focus(None, &[]);
            if had_focus {
                self.shell.invalidate_overlay();
            }
            return had_focus && activates;
        };
        let controls = layout.controls();
        let stale = self.shell.island.focus.as_ref().is_some_and(|hit| !controls.contains(hit));
        if stale {
            self.shell.reconcile_island_focus(Some(&layout), &controls);
            self.shell.invalidate_overlay();
            if activates {
                return true;
            }
        }
        let selected = self.shell.island.focus.clone();
        if matches!(key, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab) {
            if selected.is_none() && !self.shell.calendar_open {
                if !self.shell.quick_keyboard
                    || self.shell.quick_focus != self.next_quick_focus(None, !reverse)
                {
                    return false;
                }
            }
            let index = selected
                .as_ref()
                .and_then(|hit| controls.iter().position(|h| h == hit));
            let next = if let Some(i) = index {
                i.checked_add_signed(if reverse { -1 } else { 1 })
            } else {
                Some(if reverse { controls.len() - 1 } else { 0 })
            };
            self.shell.island.focus = next.and_then(|i| controls.get(i).cloned());
            if self.shell.island.focus.is_none() {
                self.shell.quick_focus = self.next_quick_focus(None, reverse);
            }
            self.shell.quick_keyboard = self.shell.island.focus.is_none();
        } else if let Some(hit) = selected {
            if matches!(
                key,
                keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space
            ) {
                self.shell
                    .island
                    .activate(hit, self.shell.notifications.as_ref().unwrap());
            } else if matches!(key, keysyms::KEY_Delete | keysyms::KEY_KP_Delete | keysyms::KEY_BackSpace) {
                use crate::island::Hit;
                let id = match hit {
                    Hit::Pin(id) | Hit::Close(id) | Hit::Detail(id) | Hit::Group(id) | Hit::Action(id, _) => id,
                    _ => return false,
                };
                self.shell.island.activate(Hit::Close(id), self.shell.notifications.as_ref().unwrap());
            } else if matches!(key, keysyms::KEY_Down | keysyms::KEY_Up) {
                self.shell
                    .island
                    .scroll(key == keysyms::KEY_Down, &layout, Some(&hit));
            } else {
                return false;
            }
        } else {
            return false;
        }
        self.shell.invalidate_overlay();
        true
    }
    pub(crate) fn shortcut_action(&mut self, action: &str, mask: u8) {
        use crate::quick_settings::Action;
        if let Some(id)=action.strip_prefix("tiling-"){if self.shell.config.tiling.keys{self.tiling_action(id);}return}
        if let Some(binding) = crate::shortcuts::actions()
            .iter()
            .find(|item| item.id == action && !item.command.is_empty())
        {
            if let Err(error) = self.spawn_program(&binding.command[0], &binding.command[1..], None)
            {
                eprintln!("Shortcut {action}: {error}");
            }
            return;
        }
        match action {
            id if id.starts_with("switch-to-application-")
                || id.starts_with("open-new-window-application-") =>
            {
                if let Some(i) = id
                    .rsplit('-')
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| n.checked_sub(1))
                {
                    self.dash_activate(i, id.starts_with("open-new"));
                }
            }
            "show-screenshot-ui" | "show-screen-recording-ui" => {
                self.open_capture(action == "show-screen-recording-ui")
            }
            "screenshot" | "screenshot-window" => {
                self.queue_capture(
                    if action == "screenshot" {
                        crate::capture::Target::Screen
                    } else {
                        crate::capture::Target::Window
                    },
                    false,
                    None,
                );
            }
            "www" | "media" => {
                use gio::prelude::AppInfoExt;
                let app = if action == "www" {
                    gio::AppInfo::default_for_uri_scheme("https")
                } else {
                    gio::AppInfo::default_for_type("audio/ogg", false)
                };
                if let Some(id) = app.and_then(|a| a.id()) {
                    let _ = self.spawn_program("gtk-launch", &[id.to_string()], None);
                }
            }
            "focus-active-notification" => self.focus_banner(),
            "switch-panels"
            | "switch-panels-backward"
            | "cycle-panels"
            | "cycle-panels-backward" => self.cycle_system(action.ends_with("backward")),
            "power" | "shutdown" | "reboot" | "logout" | "hibernate" | "suspend"
            | "battery-status" => {
                self.shell.take_popup_focus();
                self.shell.overview = false;
                self.shell.calendar_open = false;
                self.shell.quick_open = true;
                self.shell.quick_keyboard = true;
                self.shell.quick_focus = crate::quick_settings::POWER;
                if action != "battery-status" {
                    let mut menu = crate::power::Menu::new(self.shell.system.state.power.clone());
                    let op = match action {
                        "logout" => crate::power::Operation::Logout,
                        "suspend" => crate::power::Operation::Suspend,
                        "reboot" => crate::power::Operation::Restart,
                        "hibernate" => crate::power::Operation::Hibernate,
                        _ => crate::power::Operation::PowerOff,
                    };
                    if menu.items.contains(&op) {
                        menu.page = crate::power::Page::Confirm(op);
                    }
                    self.shell.power_menu = Some(menu);
                }
                self.shell.system.request(Action::Refresh);
                self.shell.invalidate_overlay();
            }
            "playback-repeat"
            | "keyboard-brightness-toggle"
            | "rotate-video-lock"
            | "rfkill"
            | "rfkill-bluetooth" => {
                use crate::device_keys::DeviceKey;
                let key = match action {
                    "playback-repeat" => DeviceKey::Repeat,
                    "keyboard-brightness-toggle" => DeviceKey::KeyboardLight,
                    "rotate-video-lock" => DeviceKey::RotationLock,
                    _ => DeviceKey::Airplane(action == "rfkill-bluetooth"),
                };
                self.shell.system.request(Action::Device(key));
            }
            "screen-brightness-up-monitor"
            | "screen-brightness-down-monitor"
            | "screen-brightness-cycle-monitor" => {
                let level = self.output_brightness;
                self.output_brightness = match action {
                    "screen-brightness-up-monitor" => level.saturating_add(5).min(100),
                    "screen-brightness-down-monitor" => level.saturating_sub(5).max(5),
                    _ if level >= 100 => 5,
                    _ => (level / 25 + 1) * 25,
                };
            }
            "screen-brightness-cycle" => {
                if let Some(current) = self.shell.system.state.brightness {
                    self.shell.system.request(Action::Backlight(
                        crate::backlight::Change::Percent(if current >= 100 {
                            0
                        } else {
                            (current / 25 + 1) * 25
                        }),
                    ));
                }
            }
            "switch-input-source" | "switch-input-source-backward" => {
                self.seat
                    .get_keyboard()
                    .unwrap()
                    .with_xkb_state(self, |mut xkb| {
                        if action.ends_with("backward") {
                            xkb.cycle_prev_layout()
                        } else {
                            xkb.cycle_next_layout()
                        }
                    });
                if self.shell.screen_keyboard.visible {
                    self.refresh_keycaps();
                }
            }
            "overview" | "search" => {
                let grid = action == "search";
                self.shell.overview = !(self.shell.overview && self.shell.grid_open == grid);
                self.shell.grid_open = grid;
                self.shell.clear_search();
                self.shell.quick_open = false;
                self.shell.calendar_open = false;
            }
            "screenreader" => {
                use gio::prelude::*;
                if let Some(schema) = gio::SettingsSchemaSource::default()
                    .and_then(|s| s.lookup("org.gnome.desktop.a11y.applications", true))
                {
                    let prefs = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
                    let enabled = prefs.boolean("screen-reader-enabled");
                    let args = if enabled {
                        vec!["--quit".to_owned()]
                    } else {
                        vec![]
                    };
                    if gio::glib::find_program_in_path("orca").is_some() {
                        match self.spawn_program("orca", &args, None) {
                            Ok(()) => {
                                let _ = prefs.set_boolean("screen-reader-enabled", !enabled);
                            }
                            Err(e) => eprintln!("Screen reader: {e}"),
                        }
                    } else {
                        eprintln!("Screen reader: install Orca to use this shortcut");
                    }
                }
            }
            "magnifier" | "magnifier-zoom-in" | "magnifier-zoom-out" => {
                self.magnifier.shortcut(action)
            }
            "touchpad-toggle" | "touchpad-on" | "touchpad-off" => {
                self.pointer_preferences.set_touchpad(action);
                self.gestures.end(0, true);
            }
            "increase-text-size" | "decrease-text-size" | "toggle-contrast" => {
                let previous = self.shell.config.clone();
                let mut changed = previous.clone();
                match action {
                    "toggle-contrast" => changed.high_contrast = !changed.high_contrast,
                    "increase-text-size" => {
                        changed.text_scale = (changed.text_scale + 0.25).clamp(0.75, 2.)
                    }
                    _ => changed.text_scale = (changed.text_scale - 0.25).clamp(0.75, 2.),
                }
                if let Err(e) = changed.save_changes(&previous) {
                    eprintln!("Accessibility settings: {e}");
                }
            }
            "on-screen-keyboard" => self.toggle_keyboard(),
            "screensaver" => self.start_locker(),
            "show-desktop" => self.show_desktop(),
            "panel-main-menu" => self.shortcut_action("overview", mask),
            "maximize-vertically"
            | "maximize-horizontally"
            | "always-on-top"
            | "toggle-above"
            | "toggle-fullscreen"
            | "toggle-on-all-workspaces"
            | "raise"
            | "lower"
            | "raise-or-lower"
            | "move-to-center" => self.window_binding(action),
            id if id.starts_with("move-to-side-") || id.starts_with("move-to-corner-") => {
                self.window_binding(id)
            }
            "panel-run-dialog" => self.open_run_dialog(),
            "activate-window-menu" => {
                let front = self.active_window().cloned();
                if let Some(window) = front {
                    if let Some(loc) = self.space.element_location(&window) {
                        self.open_window_menu(window, loc);
                    }
                }
            }
            "begin-move" | "begin-resize" => self.begin_adjustment(action == "begin-resize"),
            "shift-overview-up" | "shift-overview-down" => {
                let level = if self.shell.overview {
                    1 + u8::from(self.shell.grid_open)
                } else {
                    0
                };
                let next = if action.ends_with("up") {
                    (level + 1).min(2)
                } else {
                    level.saturating_sub(1)
                };
                self.shell.overview = next > 0;
                self.shell.grid_open = next == 2;
                self.shell.quick_open = false;
                self.shell.calendar_open = false;
                self.shell.clear_search();
            }
            "calendar" => self.shell.toggle_calendar(),
            "quick" => self.shell.toggle_quick_settings(true),
            "screen-brightness-up" | "screen-brightness-down" => {
                self.shell
                    .system
                    .media_key(Action::Backlight(crate::backlight::Change::Step(action.ends_with("-up"))), crate::osd::Control::Brightness)
            }
            "terminal" => self.launch_terminal(),
            "settings" => self.launch("strata-settings"),
            "mute" | "volume-mute-quiet" => self.shell.system.media_key(Action::Mute, crate::osd::Control::Speakers),
            "mic-mute" => self.shell.system.media_key(Action::MicMute, crate::osd::Control::Microphone),
            "volume-up"
            | "volume-down"
            | "volume-up-quiet"
            | "volume-down-quiet"
            | "volume-up-precise"
            | "volume-down-precise" => {
                self.shell.system.media_key(Action::Step {
                    up: action.starts_with("volume-up"),
                    precise: action.ends_with("-precise"),
                }, crate::osd::Control::Speakers);
            }
            "quit" => self.loop_signal.stop(),
            "maximize" | "unmaximize" | "toggle-maximized" | "tile-left" | "tile-right" => {
                let front = self.active_window().cloned();
                if let Some(window) = front {
                    self.size_window(window, action);
                }
            }
            "close" => {
                if self.shell.overview {
                    if self.shell.query.is_empty() && !self.shell.grid_open {
                        self.close_tile(self.shell.tile_selection);
                    }
                    return;
                }
                if let Some(top) = self.active_window().and_then(|w| w.toplevel()) {
                    top.send_close();
                }
            }
            id if id.starts_with("switch-to-workspace-")
                || id.starts_with("move-to-workspace-") =>
            {
                let current = self.shell.workspace;
                let target = match id.rsplit('-').next() {
                    Some("last") => self.shell.parked.len() - 1,
                    Some("up" | "left") => current.saturating_sub(1),
                    Some("down" | "right") => (current + 1).min(self.shell.parked.len() - 1),
                    Some(number) => {
                        match number.parse::<usize>().ok().and_then(|n| n.checked_sub(1)) {
                            Some(index) if index < self.shell.parked.len() => index,
                            _ => return,
                        }
                    }
                    None => return,
                };
                if target != current && id.starts_with("move-") {
                    let top = self.active_window().cloned();
                    if let Some(window) = top {
                        self.move_window_to_workspace(&window,target);
                    }
                }
                if target != current
                    && id.starts_with("switch-")
                    && self.swipe_workspace().is_some()
                {
                    self.gestures.keyboard_switch(current, target);
                }
                self.switch_workspace(target);
            }
            "minimize" => {
                let front = self.active_window().cloned();
                if let Some(window) = front {
                    self.minimize_window(window);
                }
            }
            "switch-windows"
            | "switch-windows-backward"
            | "switch-applications"
            | "switch-applications-backward"
            | "cycle-windows"
            | "cycle-windows-backward"
            | "switch-group"
            | "switch-group-backward"
            | "cycle-group"
            | "cycle-group-backward" => self.step_switch(action, mask),
            _ => {}
        }
    }
    pub fn size_window(&mut self, window: smithay::desktop::Window, action: &str) {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
        use smithay::utils::{IsAlive, Rectangle};
        self.shell.restore_geometry.retain(|(w, _)| w.alive());
        let Some(top) = window.toplevel() else {
            return;
        };
        let Some(mut area) = self.maximize_work_area(&window) else { return };
        let saved = self
            .shell
            .restore_geometry
            .iter()
            .position(|(w, _)| w == &window);
        let restore = action == "unmaximize"
            || (action == "toggle-maximized"
                && top.with_pending_state(|state| state.states.contains(State::Maximized)));
        let maximized = !restore && !action.starts_with("tile-");
        // While fullscreen, maximize requests select the state to restore on exit.
        if let Some(placement) = self.shell.fullscreen_restore.get_mut(&window) {
            let previous = &mut placement.restore;
            if action.starts_with("tile-") { return; }
            if restore {
                if let Some(index) = saved {
                    *previous = self.shell.restore_geometry.swap_remove(index).1;
                    self.tiled.remove(&window);
                }
            } else if crate::window_constraints::SizeLimits::current(top).can_resize_to(area.size) {
                if saved.is_none() { self.shell.restore_geometry.push((window.clone(), *previous)); }
            } else {
                return;
            }
            top.with_pending_state(|state| {
                if restore { state.states.unset(State::Maximized); }
                else { state.states.set(State::Maximized); }
            });
            if top.is_initial_configure_sent() { top.send_configure(); }
            return;
        }
        if !restore {
            if !maximized {
                let split = area.size.w / 2;
                if action == "tile-right" {
                    area.loc.x += split;
                    area.size.w -= split;
                } else {
                    area.size.w = split;
                }
            }
            let limits = crate::window_constraints::SizeLimits::current(top);
            if !limits.can_resize_to(area.size) { return; }
        }
        self.tiled.remove(&window);
        self.shell.axis_restore.retain(|(w, _, _, _)| w != &window);
        if restore {
            let Some(index) = saved else {
                return;
            };
            area = self.shell.restore_geometry.swap_remove(index).1;
            area.size = crate::window_constraints::SizeLimits::current(top).restore(area.size).unwrap_or_default();
        } else if saved.is_none() {
            let Some(loc) = self.window_location(&window) else { return };
            self.shell
                .restore_geometry
                .push((window.clone(), Rectangle::new(loc, window.geometry().size)));
        }
        top.with_pending_state(|state| {
            state.size = (area.size.w > 0 && area.size.h > 0).then_some(area.size);
            if maximized {
                state.states.set(State::Maximized);
            } else {
                state.states.unset(State::Maximized);
            }
        });
        if top.is_initial_configure_sent() {
            top.send_pending_configure();
        }
        self.set_window_position(&window, area.loc);
    }
    fn pointer_position(
        &mut self,
        pos: smithay::utils::Point<f64, smithay::utils::Logical>,
        time: smithay::backend::input::InputTime,
    ) {
        let Some(output_geo) = self.output_for_rect(Rectangle::new(pos.to_i32_floor(), (0, 0).into())).and_then(|o| self.space.output_geometry(o))
        else { return };
        let local = pos - output_geo.loc.to_f64();
        if let Some(d) = &mut self.shell.preview_drag {
            d.point = (local.x as i32, local.y as i32);
            self.shell.invalidate_overlay();
        }
        if let Some(ui) = &mut self.shell.capture_ui
            && ui.drag
            && let crate::capture::Target::Area(_, b) = &mut ui.target
        {
            *b = (local.x as i32, local.y as i32);
            self.shell.invalidate_overlay();
        }
        if let Some(press) = &mut self.shell.grid_press {
            let point = local.to_i32_floor::<i32>();
            let threshold = self.pointer_preferences.drag_threshold();
            press.dragged |= point.x.abs_diff(press.origin.0).max(point.y.abs_diff(press.origin.1)) > threshold;
            if press.dragged {
                let size = output_geo.size;
                let grid = self.shell.components.grid(size.w, size.h, self.shell.theme.app_grid, self.shell.open_folder.is_some());
                let selected = self.shell.grid_selection;
                let count = self.shell.grid_order.len();
                if let Some(cell) = grid.hit(point.x, point.y, selected, count) {
                    self.shell.grid_selection = cell;
                    if self.shell.open_folder.is_none() && !press.app.starts_with("folder:")
                        && let crate::app_folders::Item::App(index) = self.shell.grid_order[cell]
                        && let id = &self.shell.applications[index].id
                        && *id != press.app && grid.over_icon(cell, point.x, point.y)
                        && self.shell.folders.available()
                    {
                        if !press.merge_target.as_ref().is_some_and(|(target, _)| target == id) {
                            press.merge_target = Some((id.clone(), std::time::Instant::now()));
                        }
                    } else {
                        press.merge_target = None;
                    }
                } else {
                    press.merge_target = None;
                    let pages = grid.indicators(size.w, size.h,
                        count.div_ceil(grid.capacity()), selected / grid.capacity());
                    if let Some(page) = pages.hit(point.x, point.y) {
                        self.shell.grid_selection = grid.selection_on_page(selected, page, count);
                    }
                }
            }
        }
        let serial = SERIAL_COUNTER.next_serial();

        let pointer = self.seat.get_pointer().unwrap();

        if let Some(switcher) = &mut self.shell.switcher
            && switcher.pointer_motion(
                (output_geo.size.w, output_geo.size.h),
                self.shell.theme.switcher,
                (local.x as i32, local.y as i32),
            )
        {
            self.shell.invalidate_overlay();
        }
        if let Some(menu) = &mut self.shell.window_menu {
            if let Some(row) = menu
                .layout(output_geo.size, self.shell.theme.window_menu)
                .hit(local.to_i32_floor())
            {
                if menu.selected != row {
                    menu.selected = row;
                    self.shell.invalidate_overlay();
                }
            }
        }
        if let Some((kind, previous)) = self.shell.slider_drag.filter(|_| self.shell.quick_open) {
            let layout = self
                .shell
                .quick_layout((output_geo.size.w, output_geo.size.h));
            let rect = match kind {
                crate::quick_settings::Slider::Volume => Some(layout.audio),
                crate::quick_settings::Slider::Brightness => layout.brightness,
                crate::quick_settings::Slider::Microphone => layout.microphone,
            };
            if let Some(rect) = rect {
                let value = layout.slider.value(rect, local.x as i32, if kind == crate::quick_settings::Slider::Brightness { 100 } else { layout.audio_limit });
                if value != previous {
                    self.shell.slider_drag = Some((kind, value));
                    self.shell.invalidate_overlay();
                }
            }
        }
        if self.shell.quick_open && self.shell.power_menu.is_some() {
            let layout = self
                .shell
                .quick_layout((output_geo.size.w, output_geo.size.h));
            if let crate::quick_settings::Hit::PowerRow(index) =
                layout.hit(local.x as i32, local.y as i32)
            {
                if let Some(menu) = &mut self.shell.power_menu {
                    if !self.shell.quick_keyboard || menu.selected != index {
                        menu.selected = index;
                        self.shell.quick_keyboard = true;
                        self.shell.invalidate_overlay();
                    }
                }
            }
        }
        if self.shell.quick_open || self.shell.calendar_open {
            let hover = self
                .shell
                .island_layout((output_geo.size.w, output_geo.size.h))
                .and_then(|l| l.hit(local.x as i32, local.y as i32))
                .and_then(|hit| hit.card());
            let drag_changed = self.shell.notifications.as_ref().is_some_and(|service|
                self.shell.island.drag_motion((local.x as i32, local.y as i32), hover, service));
            if drag_changed || self.shell.island.hover != hover {
                self.shell.island.hover = hover;
                self.shell.invalidate_overlay();
            }
        }
        let hit = self.picker_hit((local.x as i32, local.y as i32));
        let visible = hit.is_some();
        let selected = hit.map_or(self.shell.tile_selection, |(i, _)| i);
        if visible != self.shell.picker_controls_visible || selected != self.shell.tile_selection {
            self.shell.picker_controls_visible = visible;
            self.shell.tile_selection = selected;
            self.shell.invalidate_overlay();
        }
        let shell_target = self.shell.app_menu.is_some() || self.shell.layout_chooser.is_some() ||self.shell.run_dialog.is_some()
            || self.shell.window_menu.is_some()
            || self.shell.switcher.is_some()
            || self.shell.overview
            || self.shell.quick_open
            || self.shell.calendar_open
            || self.shell.banner_hit(
                (output_geo.size.w, output_geo.size.h),
                local.x as i32,
                local.y as i32,
            )
            || self
                .shell
                .screen_keyboard
                .contains(output_geo.size.h, local.y)
            || (!self.shell.panel_hidden && local.y < 32.0);
        let under = if shell_target {
            None
        } else {
            self.surface_under(pos)
        };

        if shell_target || under.is_none(){self.pending_raise=None;}
        if !shell_target && !self.lock.active && !pointer.is_grabbed() && let Some(kb) = self.seat.get_keyboard() && !kb.is_grabbed() {
            let mode = self.pointer_preferences.focus_mode();
            if mode != "click" {
                let hovered = self.window_under(pos).map(|(w,_)|self.modal_target(w).clone());
                let target = hovered.as_ref().and_then(|w|w.toplevel()).map(|t|t.wl_surface().clone());
                if (target.is_some() || mode == "mouse") && target != kb.current_focus() {
                    self.pending_raise=hovered.clone().filter(|_|self.pointer_preferences.auto_raise()).map(|w|(w,std::time::Instant::now()+self.pointer_preferences.raise_delay()));
                    for w in self.space.elements() {
                        w.set_activated(Some(w)==hovered.as_ref());
                        if let Some(top)=w.toplevel(){top.send_pending_configure();}
                    }
                    kb.set_focus(self,target,serial);
                }
            }
        }
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location: pos,
                serial,
                time: time,
            },
        );
        pointer.frame(self);
    }
    pub(crate) fn pointer_button(
        &mut self,
        button: u32,
        button_state: ButtonState,
        time: smithay::backend::input::InputTime,
    ) {
        let global = self.seat.get_pointer().unwrap().current_location();
        let geometry = self.output_for_rect(Rectangle::new(global.to_i32_floor(), (0, 0).into()))
            .and_then(|o| self.space.output_geometry(o));
        let local = global - geometry.map_or_else(Default::default, |area| area.loc.to_f64());
        if button_state == ButtonState::Pressed { self.shell.cancel_grid_key(); self.shell.grid_header_focus = false; }
        let finish_folder_edit = button_state == ButtonState::Pressed && self.shell.folder_edit.is_some();
        if finish_folder_edit {
            self.shell.finish_folder_name();
        }
        if button == 0x110 && button_state == ButtonState::Released
            && let Some(press) = self.shell.grid_press.take()
        {
            let area = geometry;
            if self.shell.overview && self.shell.grid_open && self.shell.query.is_empty()
                && !self.shell.quick_open && !self.shell.calendar_open && self.shell.app_menu.is_none()
                && self.shell.switcher.is_none() && self.shell.run_dialog.is_none()
                && let Some(area) = area
            {
                let pointer = local.to_i32_floor();
                if press.dragged && let Some(id) = press.app.strip_suffix(".desktop")
                    && self.shell.applications.iter().any(|app| app.id == press.app)
                    && self.drop_grid_favorite(id, (area.size.w, area.size.h), (pointer.x, pointer.y))
                {
                    return;
                }
                let grid = self.shell.components.grid(area.size.w, area.size.h, self.shell.theme.app_grid, self.shell.open_folder.is_some());
                if let Some(cell) = grid.hit(pointer.x, pointer.y, self.shell.grid_selection, self.shell.grid_order.len())
                    && let Some(source) = self.shell.grid_order.iter().position(|&item| self.shell.grid_key(item) == press.app)
                {
                    if press.dragged {
                        if let (crate::app_folders::Item::App(i), crate::app_folders::Item::Folder(f)) =
                            (self.shell.grid_order[source], self.shell.grid_order[cell]) {
                            if let Err(e) = self.shell.folders.add(f, &self.shell.applications[i].id) {
                                self.shell.launch_error = Some(e.to_string());
                                self.shell.invalidate_overlay();
                            }
                        } else if let crate::app_folders::Item::App(index) = self.shell.grid_order[cell]
                            && grid.over_icon(cell, pointer.x, pointer.y)
                            && let target = &self.shell.applications[index].id
                            && press.ready_to_merge() == Some(target.as_str())
                        {
                            let crate::app_folders::Item::App(from) = self.shell.grid_order[source] else { return; };
                            let name = crate::app_folders::suggested_name(&self.shell.applications[index], &self.shell.applications[from]);
                            match self.shell.folders.create(&name, &[target, &press.app]) {
                                Ok(key) => self.shell.reload_folders(Some(&key)),
                                Err(e) => {
                                    self.shell.launch_error = Some(e.to_string());
                                    self.shell.invalidate_overlay();
                                }
                            }
                        } else {
                            self.shell.move_grid_app(source, cell);
                        }
                    } else if cell == source {
                        let fresh = self.seat.get_keyboard().unwrap().modifier_state().ctrl;
                        self.activate_grid_item(self.shell.grid_order[cell], fresh);
                    }
                }
            }
            return;
        }
        if self.switcher_pointer_button(button, button_state == ButtonState::Pressed) {
            return;
        }
        if button == 0x110
            && button_state == ButtonState::Released
            && self.shell.preview_drag.is_some()
        {
            let p = local.to_i32_floor();
            let size = geometry
                .map(|g| g.size);
            if let Some(s) = size {
                self.drop_preview((s.w, s.h), (p.x, p.y));
            } else {
                self.shell.preview_drag = None;
                self.shell.invalidate_overlay();
            }
            self.switcher_button = None;
            return;
        }
        if self.shell.app_menu.is_some() {
            if button_state == ButtonState::Released && self.switcher_button == Some(button) {
                self.switcher_button = None;
            }
            if button_state == ButtonState::Pressed {
                let pos = local.to_i32_floor();
                let row = geometry
                    .and_then(|g| {
                        self.shell
                            .app_menu
                            .as_ref()?
                            .layout(g.size, self.shell.theme.window_menu)
                            .hit(pos)
                    });
                self.switcher_button = Some(button);
                self.app_menu_activate(row.filter(|_| button == 0x110));
            }
            return;
        }
        if button_state == ButtonState::Pressed
            && matches!(button, 0x111 | 0x112)
            && self.shell.overview && !self.shell.quick_open && !self.shell.calendar_open
        {
            let pos = local.to_i32_floor();
            if self.app_menu_at(pos, button == 0x112) {
                self.switcher_button = Some(button);
                return;
            }
        }
        if button_state == ButtonState::Pressed {
            self.shell.focus = Default::default();
        }
        if let Some(ui) = &mut self.shell.capture_ui {
            let p = local.to_i32_floor();
            if button == 0x110 && button_state == ButtonState::Pressed {
                ui.target = crate::capture::Target::Area((p.x, p.y), (p.x, p.y));
                ui.drag = true;
            }
            if button == 0x110 && button_state == ButtonState::Released && ui.drag {
                ui.drag = false;
            }
            self.shell.invalidate_overlay();
            return;
        }
        let size = geometry
            .map(|g| g.size);
        if button_state == ButtonState::Pressed
            && self.shell.screen_keyboard.visible
            && let Some(size) = size
        {
            let p = local;
            if self.shell.screen_keyboard.contains(size.h, p.y) {
                self.switcher_button = Some(button);
                if button == 0x110 {
                    self.tap_key((size.w, size.h), (p.x as i32, p.y as i32), time);
                }
                return;
            }
        }
        if self.wm_drag_button == Some(button) && button_state == ButtonState::Released {
            self.wm_drag_button = None;
            let pointer = self.seat.get_pointer().unwrap();
            pointer.button(
                self,
                &ButtonEvent {
                    button: button,
                    state: button_state,
                    serial: SERIAL_COUNTER.next_serial(),
                    time: time,
                },
            );
            pointer.frame(self);
            return;
        }
        if button == 0x110 && button_state == ButtonState::Released {
            if self.shell.island.dragging() {
                let pos = local.to_i32_floor();
                let over = size.and_then(|s| self.shell.island_layout((s.w, s.h)))
                    .and_then(|layout| layout.hit(pos.x, pos.y)).and_then(|hit| hit.card());
                if let Some(service) = &self.shell.notifications {
                    self.shell.island.finish_drag(over, service);
                } else {
                    self.shell.island.cancel_drag();
                }
                self.switcher_button = None;
                self.shell.invalidate_overlay();
                return;
            }
            if let Some((action, sx, sy)) = self.shell.tile_drag.take() {
                if self.shell.quick_open
                    && let Some(g) = geometry
                {
                    let pos = local.to_i32_floor();
                    let layout = self.shell.quick_layout((g.size.w, g.size.h));
                    if let crate::quick_settings::Hit::Control(target) = layout.hit(pos.x, pos.y) {
                        if (pos.x - sx).abs() < 8 && (pos.y - sy).abs() < 8 {
                            if target == action { self.quick_activate(action); }
                        } else if let Ok(mut config) = crate::config::Config::load()
                            && let Some(order) = crate::quick_settings::reorder_tiles(
                                &config.toggle_order, &layout.tile_ids, action, target,
                            )
                        {
                            let previous = config.clone();
                            config.toggle_order = order;
                            match config.save_changes(&previous) {
                                Ok(saved) => self.shell.config = saved,
                                Err(e) => self.shell.system.state.error = Some(e.to_string()),
                            }
                        }
                    }
                }
                self.shell.invalidate_overlay();
                return;
            }
            if let Some((kind, value)) = self.shell.slider_drag.take() {
                if self.shell.quick_open {
                    self.shell.system.request(kind.action(value));
                }
                self.shell.invalidate_overlay();
                return;
            }
        }
        if button_state == ButtonState::Released && self.switcher_button == Some(button) {
            self.switcher_button = None;
            return;
        }
        if button_state == ButtonState::Pressed {
            let pos = local.to_i32_floor();
            if let Some(g) = geometry
                .filter(|g| self.shell.banner_hit((g.size.w, g.size.h), pos.x, pos.y))
            {
                self.switcher_button = Some(button);
                if button == 0x110 {
                    self.shell.notifications.as_ref().unwrap().click(
                        self.shell.config.do_not_disturb,
                        (g.size.w, g.size.h),
                        (pos.x, pos.y),
                        &mut self.shell.typography.borrow_mut(),
                    );
                    self.shell.invalidate_overlay();
                }
                return;
            }
        }
        if self.shell.run_dialog.is_some() && button_state == ButtonState::Pressed {
            self.switcher_button = Some(button);
            if button == 0x110 {
                let p = self.seat.get_pointer().unwrap().current_location();
                let target = self.space.output_under(p).next().and_then(|output| {
                    Some((output.name(), output.current_scale().fractional_scale(), self.space.output_geometry(output)?))
                });
                if let Some((name, scale, geometry)) = target {
                    let local = p.to_i32_floor() - geometry.loc;
                    self.command_click(&name, scale, (local.x, local.y), (geometry.size.w, geometry.size.h));
                }
            }
            return;
        }
        if let Some(menu) = &self.shell.window_menu {
            if button_state == ButtonState::Pressed {
                let pos = local.to_i32_floor();
                let row = geometry
                    .and_then(|g| menu.layout(g.size, self.shell.theme.window_menu).hit(pos));
                self.switcher_button = Some(button);
                if let Some(row) = row.filter(|_| button == 0x110) {
                    self.activate_menu_row(row);
                } else {
                    self.close_window_menu();
                }
                return;
            }
        }
        if self.adjustment.is_some() && button_state == ButtonState::Pressed {
            self.adjust_window(smithay::input::keyboard::keysyms::KEY_Return, false);
        }
        let pointer = self.seat.get_pointer().unwrap();
        let keyboard = self.seat.get_keyboard().unwrap();

        let serial = SERIAL_COUNTER.next_serial();

        let pos = local;
        use crate::system_focus::PanelItem;
        // Preserve the difference between a blank point on the toolbar and
        // an event outside it: the former still dismisses an open popover.
        let panel_pointer = geometry.and_then(|area| {
            let p = pos.to_i32_floor();
            (!self.shell.panel_hidden && (0..32).contains(&p.y) && (0..area.size.w).contains(&p.x))
                .then(|| self.shell.panel_controls(area.size.w).hit(p.x))
        });
        if self.shell.quick_open && self.shell.power_menu.is_none()
            && button == 0x111 && button_state == ButtonState::Pressed
            && let Some(area) = geometry
        {
            use crate::quick_settings::{self as qs, Hit};
            let point = pos.to_i32_floor();
            let control = match self.shell.quick_layout((area.size.w, area.size.h)).hit(point.x, point.y) {
                Hit::Control(id) => Some(id),
                Hit::Volume(_) => Some(qs::VOLUME_SLIDER),
                Hit::MicVolume(_) => Some(qs::MICROPHONE_SLIDER),
                Hit::Brightness(_) => Some(qs::BRIGHTNESS),
                _ => None,
            };
            if control.is_some_and(|id| self.open_quick_preferences(id)) {
                self.switcher_button = Some(button);
                return;
            }
        }
        let indicator = panel_pointer == Some(Some(PanelItem::Tiling));
        if (indicator || self.shell.layout_chooser.is_some()) && let Some(area) = geometry {
            if button_state == ButtonState::Pressed && button == 0x110 {
                self.switcher_button = Some(button);
                if indicator {
                    self.shell.focus.panel = None;
                    self.shell.toggle_layout_chooser();
                } else {
                    self.shell.layout_chooser = None;
                    let local = pos.to_i32_floor();
                    if let Some(index) = self.shell.layout_cards((area.size.w, area.size.h))
                        .iter().position(|rect| rect.contains(local)) {
                        self.select_layout(index);
                    }
                }
                self.shell.invalidate_overlay();
            }
            return;
        }
        if panel_pointer.is_some()
            || self.shell.overview
            || self.shell.quick_open
            || self.shell.calendar_open
        {
            if button_state == ButtonState::Pressed && button == 0x110 {
                let Some(size) = geometry.map(|g| g.size) else { return };
                if let Some(item) = panel_pointer {
                    if item == Some(PanelItem::Activities) {
                        self.shell.calendar_open = false;
                        self.shell.quick_open = false;
                        self.shell.overview = !self.shell.overview;
                    } else if item == Some(PanelItem::Status) {
                        self.shell.toggle_quick_settings(false);
                    } else if item == Some(PanelItem::Clock) {
                        self.shell.toggle_calendar();
                    } else if self.shell.quick_open || self.shell.calendar_open {
                        self.shell.quick_open = false;
                        self.shell.calendar_open = false;
                        self.shell.invalidate_overlay();
                    }
                } else {
                    if let Some(layout) = self.shell.island_layout((size.w, size.h)) {
                        if let Some(hit) = layout.hit(pos.x as i32, pos.y as i32) {
                            let service = self.shell.notifications.as_ref().unwrap();
                            let dragging = keyboard.modifier_state().ctrl && hit.card().is_some_and(|id|
                                self.shell.island.begin_drag(id, (pos.x as i32, pos.y as i32), self.pointer_preferences.drag_threshold(), service));
                            if !dragging { self.shell.island.activate(hit, service); }
                            self.shell.invalidate_overlay();
                            self.switcher_button = Some(button);
                            return;
                        }
                    }
                    if self.shell.calendar_open {
                        if self.shell.calendar_focus != crate::calendar::Section::Dates {
                            self.shell.calendar_focus = crate::calendar::Section::Dates;
                            self.shell.invalidate_overlay();
                        }
                        let (x, y, w, h) = self.shell.calendar_rect(size.w, size.h);
                        let dx = pos.x - (x + self.shell.month_offset(size.w)) as f64;
                        let dy = pos.y - y as f64;
                        if self
                            .shell
                            .weather_rect((size.w, size.h))
                            .is_some_and(|(x, y, w, h)| {
                                (x..x + w).contains(&(pos.x as i32))
                                    && (y..y + h).contains(&(pos.y as i32))
                            })
                        {
                            self.open_weather();
                            return;
                        }
                        if let Some(agenda) = &self.shell.agenda
                            && let Some((left, top, width, height)) = self.shell.agenda_rect(
                                (size.w, size.h), agenda.events_on(self.shell.calendar_date).len())
                            && (left..left + width).contains(&(pos.x as i32))
                            && (top..top + height).contains(&(pos.y as i32))
                        {
                            self.open_agenda();
                            return;
                        }
                        let (cx, cy, rows, step) = self.shell.clock_layout((size.w, size.h));
                        let count = self.shell.clock_count();
                        let pages = count.div_ceil(rows);
                        let page = self.shell.clock_page.min(pages.saturating_sub(1));
                        let visible = count.saturating_sub(page * rows).min(rows);
                        let px = pos.x.floor() as i32;
                        let py = pos.y.floor() as i32;
                        let header = crate::calendar::ClockHeader::new(cx, self.shell.clock_width((size.w, size.h)),
                            pages, page, self.shell.calendar_preferences.layout.rtl);
                        let in_card = (cx..cx + self.shell.clock_width((size.w, size.h))).contains(&px)
                            && (y..y + h).contains(&py);
                        if in_card && (cy..cy + 24).contains(&py) && let Some(dot) = header.hit(px) {
                            self.shell.select_clock_page(dot);
                        } else if in_card && (cy..cy + 32 + visible as i32 * step).contains(&py) {
                            self.open_world_clocks();
                        } else if pos.x < x as f64 || pos.x >= (x + w) as f64 || dy < 0. || dy >= h as f64 {
                            self.shell.calendar_open = false;
                        } else if self.shell.calendar_focus_rect((size.w, size.h), crate::calendar::Section::Today)
                            .is_some_and(|(tx, ty, tw, th)| (tx..tx + tw).contains(&px) && (ty..ty + th).contains(&py))
                        {
                            self.shell.select_calendar_date(chrono::Local::now().date_naive());
                        } else if (0.0..w.min(392) as f64).contains(&dx) && (50.0..90.0).contains(&dy) {
                            let header = crate::calendar::MonthHeader::new(w);
                            if let Some(forward) = header.month_step(dx as i32, self.shell.calendar_preferences.layout.rtl) {
                                self.shell.activate_month_button(forward);
                            } else {
                                self.shell.select_calendar_date(chrono::Local::now().date_naive());
                            }
                        } else if let Some(date) = self.shell.components.calendar(self.shell.calendar_date, w, self.shell.calendar_preferences.layout).hit(dx as i32, dy as i32) {
                            self.shell.select_calendar_date(date);
                        }
                        return;
                    }
                    if self.shell.quick_open {
                        self.shell.quick_keyboard = false;
                        self.shell.island.focus = None;
                        use crate::quick_settings::{Hit, Slider};
                        let layout = self.shell.quick_layout((size.w, size.h));
                        match layout.hit(pos.x as i32, pos.y as i32) {
                            Hit::Outside => self.shell.quick_open = false,
                            Hit::PowerRow(i) => self.power_activate(i),
                            Hit::PowerBack => self.power_back(),
                            Hit::Device(i) => self.select_sound_device(i),
                            Hit::Page(forward) => {
                                let visible = &layout.devices;
                                let direction = self.shell.menu_direction();
                                let devices = direction.devices(&self.shell.system.state);
                                let next = if forward {
                                    visible.last().map(|(i, _)| {
                                        (i + 1).min(devices.len() - 1)
                                    })
                                } else {
                                    visible.first().map(|(i, _)| i.saturating_sub(1))
                                };
                                if let Some(i) = next {
                                    self.shell.device_selection =
                                        Some((direction, devices[i].name.clone()));
                                    self.shell.invalidate_overlay();
                                }
                            }
                            Hit::Control(i) if crate::quick_settings::is_draggable_tile(i) => {
                                self.shell.tile_drag = Some((i, pos.x as i32, pos.y as i32));
                            }
                            Hit::Control(i) => self.quick_activate(i),
                            Hit::MicVolume(value) => {
                                self.shell.slider_drag = Some((Slider::Microphone, value));
                                self.shell.invalidate_overlay();
                            }
                            Hit::Brightness(value) => {
                                self.shell.slider_drag = Some((Slider::Brightness, value));
                                self.shell.invalidate_overlay();
                            }
                            Hit::Volume(value) if self.shell.system.state.playback.volume.is_some() => {
                                self.shell.slider_drag = Some((Slider::Volume, value));
                                self.shell.invalidate_overlay();
                            }
                            _ => {}
                        }
                        return;
                    }
                    let overview = crate::shell_ui::overview::OverviewLayout::new(size.h);
                    if self.shell.overview && (!self.shell.query.is_empty() || self.shell.grid_open && self.shell.open_folder.is_none()) {
                        let entry = crate::search_text::Entry::overview(size.w, crate::typography::right_to_left(), &overview);
                        if entry.contains(pos.x as i32, pos.y as i32) {
                            self.shell.grid_header_focus = self.shell.grid_open;
                            if entry.clear_hit(pos.x as i32, pos.y as i32, &self.shell.query) {
                                self.shell.clear_search();
                            } else {
                                self.shell.focused_result = None;
                            }
                            self.switcher_button = Some(button);
                            return;
                        }
                    }
                    if !self.shell.query.trim().is_empty() {
                        let results = self.shell.search_results();
                        let rows = crate::search_text::ResultRows::new((size.w, size.h), results.len(), self.shell.focused_result);
                        if let Some(row) = rows.hit(pos.to_i32_floor()) {
                            self.shell.focused_result = Some(row);
                            self.activate_catalog_app(results[row], keyboard.modifier_state().ctrl);
                            return;
                        }
                    }
                    if self.shell.grid_open && self.shell.query.is_empty()
                        && (self.shell.open_folder.is_some() || pos.y < (overview.grid_indicator - 15) as f64)
                    {
                        let grid = self.shell.components.grid(size.w, size.h, self.shell.theme.app_grid, self.shell.open_folder.is_some());
                        let cell = grid.hit(pos.x as i32, pos.y as i32, self.shell.grid_selection, self.shell.grid_order.len());
                        if cell.is_none() && let Some((x, y, w, h)) = grid.dialog {
                            let px = pos.x as i32;
                            let py = pos.y as i32;
                            let header = crate::search_text::Entry::new(w, crate::typography::right_to_left());
                            let pages = self.shell.grid_order.len().div_ceil(grid.capacity());
                            let strip = grid.indicators(size.w, size.h, pages, self.shell.grid_selection / grid.capacity());
                            if !(x..x+w).contains(&px) || !(y..y+h).contains(&py) {
                                self.shell.leave_folder();
                            } else if header.contains(px-x, py-y+52) {
                                if (header.icon_x(false)-12..header.icon_x(false)+28).contains(&(px-x)) {
                                    self.shell.leave_folder();
                                } else if !finish_folder_edit {
                                    self.shell.edit_folder_name();
                                }
                            } else if let Some(page) = strip.hit(px, py) {
                                self.shell.grid_selection = grid.selection_on_page(self.shell.grid_selection, page, self.shell.grid_order.len());
                            }
                            self.switcher_button = Some(button);
                            return;
                        }
                        if let Some(index) = cell
                        {
                            if let Some(&app) = self.shell.grid_order.get(index) {
                                self.shell.grid_selection = index;
                                self.shell.grid_press = Some(crate::app_grid::Press {
                                    app: self.shell.grid_key(app).to_owned(),
                                    origin: (pos.x as i32, pos.y as i32), dragged: false, merge_target: None,
                                });
                            }
                            return;
                        }
                    }
                    let (dock_left, slot, count) =
                        crate::dash::geometry(size.w, self.shell.dash.len());
                    if (overview.dock.start as f64..overview.dock.end as f64).contains(&pos.y)
                        && pos.x >= (dock_left + 12) as f64
                        && pos.x < (dock_left + 12 + count * slot) as f64
                    {
                        let index = ((pos.x - dock_left as f64 - 12.) / slot as f64) as usize;
                        if index + 1 == count as usize {
                            self.shell.grid_open = !self.shell.grid_open;
                            self.shell.clear_search();
                            return;
                        }
                        self.dash_activate(index, keyboard.modifier_state().ctrl);
                        self.shell.overview = false;
                    }
                    if self.shell.grid_open
                        && self.shell.query.is_empty()
                        && pos.y >= (overview.grid_indicator - 19) as f64
                        && pos.y < (overview.grid_indicator + 19) as f64
                    {
                        let grid = self.shell.components.grid(size.w, size.h, self.shell.theme.app_grid, self.shell.open_folder.is_some());
                        let capacity = grid.capacity();
                        let pages = self.shell.grid_order.len().div_ceil(capacity);
                        let strip = grid.indicators(size.w, size.h, pages, self.shell.grid_selection / capacity);
                        if self.shell.index_ready && self.shell.launch_error.is_none()
                            && let Some(page) = strip.hit(pos.x as i32, pos.y as i32)
                        {
                            self.shell.grid_selection = grid.selection_on_page(self.shell.grid_selection, page, self.shell.grid_order.len());
                        }
                        return;
                    }
                    if let Some(index) = self
                        .shell
                        .workspace_peek_at((size.w, size.h), (pos.x as i32, pos.y as i32))
                    {
                        self.switch_workspace(index);
                        self.switcher_button = Some(button);
                        return;
                    }
                    if !self.shell.grid_open
                        && let Some(index) = crate::app_grid::PageIndicators::workspaces(
                            (size.w, size.h), self.shell.parked.len(), self.shell.workspace
                        ).hit(pos.x as i32, pos.y as i32)
                    {
                        self.switch_workspace(index);
                        self.switcher_button = Some(button);
                        return;
                    }
                    if let Some((index, close)) = self.picker_hit((pos.x as i32, pos.y as i32)) {
                        self.switcher_button = Some(button);
                        if close {
                            self.close_tile(index);
                        } else {
                            let tile = &self.shell.tiles[index];
                            let start = (pos.x as i32, pos.y as i32);
                            self.shell.preview_drag = Some(crate::window_picker::Drag {
                                window: tile.window.clone(),
                                start,
                                point: start,
                                bounds: tile.rect,
                            });
                        }
                        return;
                    }
                    let (x, y, w, h) = crate::shell::Shell::preview(size.w, size.h);
                    if !self.shell.grid_open
                        && self.shell.query.trim().is_empty()
                        && pos.x >= x as f64
                        && pos.x < (x + w) as f64
                        && pos.y >= y as f64
                        && pos.y < (y + h) as f64
                    {
                        self.shell.overview = false;
                    }
                }
            }
            return;
        }

        if ButtonState::Pressed == button_state && !pointer.is_grabbed() {
            let pos = pointer.current_location();
            let client = self.window_under(pos);
            let mods = keyboard.modifier_state();
            let target = if button == 0x110 && !(mods.logo || mods.ctrl || mods.alt || mods.shift) {
                self.border_resize_target(pos, client)
            } else {
                None
            };
            let target = target.map(|(window, edge)| (window, Some(edge)))
                .or_else(|| client.map(|(window, _)| (window.clone(), None)));
            if let Some((window, border)) = target {
                let modal=self.modal_target(&window).clone();
                if modal!=window{
                    self.space.raise_element(&window,false);
                    self.space.raise_element(&modal,true);
                    self.focus_window(Some(modal));
                    return;
                }
                self.space.raise_element(&window, true);
                keyboard.set_focus(
                    self,
                    Some(window.toplevel().unwrap().wl_surface().clone()),
                    serial,
                );
                self.space.elements().for_each(|window| {
                    window.toplevel().unwrap().send_pending_configure();
                });
                if self.wm_pointer_action(&window, button, time, serial, border) {
                    return;
                }
            } else {
                self.space.elements().for_each(|window| {
                    window.set_activated(false);
                    window.toplevel().unwrap().send_pending_configure();
                });
                keyboard.set_focus(self, Option::<WlSurface>::None, serial);
            }
        };

        pointer.button(
            self,
            &ButtonEvent {
                button,
                state: button_state,
                serial,
                time: time,
            },
        );
        pointer.frame(self);
    }
    fn absolute_input<I: InputBackend>(
        &self,
        output: &smithay::output::Output,
        event: &impl AbsolutePositionEvent<I>,
    ) -> Option<(Rectangle<i32, Logical>, Point<f64, Logical>)> {
        let geometry = self.space.output_geometry(output)?;
        let mode = output
            .current_transform()
            .transform_size(output.current_mode()?.size);
        // Layout rounds up to whole logical units. Input must follow the
        // physical raster, including its partial final logical row or column.
        let pixels: Point<f64, Physical> =
            (event.x_transformed(mode.w), event.y_transformed(mode.h)).into();
        Some((
            geometry,
            pixels.to_logical(output.current_scale().fractional_scale()),
        ))
    }

    pub fn process_input_event<I: InputBackend>(&mut self, output: &smithay::output::Output, event: InputEvent<I>) {
        if self.lock.active {
            if let InputEvent::Keyboard { event, .. } = event {
                let keyboard = self.seat.get_keyboard().unwrap();
                let focus = self.lock.surface(output);
                if keyboard.current_focus() != focus {
                    keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
                }
                keyboard.input::<(), _>(
                    self,
                    event.key_code(),
                    event.state(),
                    SERIAL_COUNTER.next_serial(),
                    event.time(),
                    |_, _, _| FilterResult::Forward,
                );
            }
            return;
        }
        if matches!(
            &event,
            InputEvent::GestureSwipeBegin { .. }
                | InputEvent::GesturePinchBegin { .. }
                | InputEvent::GesturePinchUpdate { .. }
                | InputEvent::GestureHoldBegin { .. }
        ) && !self.pointer_preferences.touchpad_enabled()
        {
            return;
        }
        match event {
            InputEvent::GestureSwipeBegin { event } => {
                self.gestures
                    .begin(event.fingers(), self.swipe_workspace(), 400.)
            }
            InputEvent::GestureSwipeUpdate { event } => {
                self.gestures
                    .update(event.delta_x(), event.delta_y(), event.time().millis())
            }
            InputEvent::GestureSwipeEnd { event } => {
                if let Some(step) = self.gestures.end(event.time().millis(), event.cancelled()) {
                    self.navigate_swipe(step);
                }
            }
            InputEvent::GesturePinchBegin { event } => {
                let p = self.seat.get_pointer().unwrap();
                p.gesture_pinch_begin(
                    self,
                    &smithay::input::pointer::GesturePinchBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GesturePinchUpdate { event } => {
                let p = self.seat.get_pointer().unwrap();
                p.gesture_pinch_update(
                    self,
                    &smithay::input::pointer::GesturePinchUpdateEvent {
                        time: event.time(),
                        delta: event.delta(),
                        scale: event.scale(),
                        rotation: event.rotation(),
                    },
                );
            }
            InputEvent::GesturePinchEnd { event } => {
                let p = self.seat.get_pointer().unwrap();
                p.gesture_pinch_end(
                    self,
                    &smithay::input::pointer::GesturePinchEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::GestureHoldBegin { event } => {
                let p = self.seat.get_pointer().unwrap();
                p.gesture_hold_begin(
                    self,
                    &smithay::input::pointer::GestureHoldBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GestureHoldEnd { event } => {
                let p = self.seat.get_pointer().unwrap();
                p.gesture_hold_end(
                    self,
                    &smithay::input::pointer::GestureHoldEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::TouchDown { event } => {
                self.last_client_touch = None;
                if let Some((g, p)) = self.absolute_input::<I>(output, &event) {
                    let t = self.seat.get_touch().unwrap();
                    self.app_hold = if self.gestures.no_contacts()
                        && self.shell.app_menu.is_none()
                        && self
                            .icon_at((g.size.w, g.size.h), p.to_i32_floor())
                            .is_some()
                    {
                        Some((std::time::Instant::now(), p.to_i32_floor()))
                    } else {
                        None
                    };
                    self.keyboard_edge = if self.gestures.no_contacts()
                        && p.y >= g.size.h as f64 - 12.
                        && !self.shell.screen_keyboard.visible
                    {
                        Some((event.slot().into(), p.y))
                    } else {
                        None
                    };
                    let shell_hit = self.shell.screen_keyboard.contains(g.size.h, p.y)
                        || self.shell.overview
                        || self.shell.quick_open
                        || self.shell.calendar_open
                        || self.shell.run_dialog.is_some()
                        || self.shell.window_menu.is_some()
                        || self.shell.switcher.is_some()
                        || (!self.shell.panel_hidden && p.y < 32.)
                        || self
                            .shell
                            .banner_hit((g.size.w, g.size.h), p.x as i32, p.y as i32);
                    self.touch_target = if self.gestures.no_contacts() && shell_hit {
                        Some((event.slot().into(), p, p))
                    } else {
                        None
                    };
                    let claimed = self.gestures.claimed_touch;
                    self.gestures.down(
                        event.slot().into(),
                        (p.x, p.y),
                        self.swipe_workspace(),
                        (g.size.w as f64, g.size.h as f64),
                    );
                    if !claimed && self.gestures.claimed_touch {
                        self.cancel_client_touches();
                    } else if !self.gestures.claimed_touch && !shell_hit {
                        let global = p + g.loc.to_f64();
                        let focus = self.surface_under(global);
                        if focus.is_none() {
                            return;
                        }
                        self.client_touches.insert(event.slot().into());
                        if let Some((w, _)) =
                            self.window_under(global).map(|(w, l)| (w.clone(), l))
                        {
                            self.space.raise_element(&w, true);
                            self.focus_window(Some(w));
                        }
                        let serial = SERIAL_COUNTER.next_serial();
                        t.down(
                            self,
                            focus,
                            &smithay::input::touch::DownEvent {
                                slot: event.slot(),
                                location: global,
                                serial,
                                time: event.time(),
                            },
                        );
                        if t.last_down() == Some(serial)
                            && let Some((surface, _)) = t.grab_start_data().and_then(|grab| grab.focus) {
                            self.last_client_touch = Some(crate::handlers::TouchActivation {
                                surface, slot: event.slot().into(), down: serial, up: None, time: std::time::Instant::now(),
                            });
                        }
                        t.frame(self);
                    }
                }
            }
            InputEvent::TouchMotion { event } => {
                if let Some((g, p)) = self.absolute_input::<I>(output, &event) {
                    if self.app_hold.is_some_and(|(_, start)| {
                        (p - start.to_f64()).x.hypot((p - start.to_f64()).y) > 12.
                    }) {
                        self.app_hold = None;
                    }
                    if self
                        .keyboard_edge
                        .is_some_and(|(slot, y)| slot == i32::from(event.slot()) && y - p.y > 64.)
                    {
                        self.cancel_client_touches();
                        self.touch_target = None;
                        self.keyboard_edge = None;
                        self.toggle_keyboard();
                        return;
                    }
                    if let Some((slot, _, end)) = &mut self.touch_target
                        && *slot == i32::from(event.slot())
                    {
                        *end = p;
                    }
                    self.gestures
                        .motion(event.slot().into(), (p.x, p.y), event.time().millis());
                    if self.client_touches.contains(&i32::from(event.slot())) {
                        let t = self.seat.get_touch().unwrap();
                        let global = p + g.loc.to_f64();
                        let focus = self.surface_under(global);
                        t.motion(
                            self,
                            focus,
                            &smithay::input::touch::MotionEvent {
                                slot: event.slot(),
                                location: global,
                                time: event.time(),
                            },
                        );
                        t.frame(self);
                    }
                }
            }
            InputEvent::TouchUp { event } => {
                self.app_hold = None;
                self.keyboard_edge = None;
                if let Some((slot, start, end)) = self.touch_target.take()
                    && slot == i32::from(event.slot())
                    && !self.gestures.claimed_touch
                {
                    let delta = end - start;
                    if delta.x.hypot(delta.y) < 16. {
                        if let Some(geometry) = self.space.output_geometry(output) {
                            self.pointer_position(end + geometry.loc.to_f64(), event.time());
                        }
                        self.pointer_button(0x110, ButtonState::Pressed, event.time());
                        self.pointer_button(0x110, ButtonState::Released, event.time());
                    } else if self.shell.overview
                        && delta.x.abs() > 60.
                        && delta.x.abs() > delta.y.abs()
                    {
                        self.navigate_swipe(if delta.x < 0. {
                            crate::gestures::Step::Left
                        } else {
                            crate::gestures::Step::Right
                        });
                    }
                }
                if self.client_touches.remove(&i32::from(event.slot())) {
                    let t = self.seat.get_touch().unwrap();
                    let serial = SERIAL_COUNTER.next_serial();
                    if let Some(tap) = self.last_client_touch.as_mut().filter(|tap| tap.slot == i32::from(event.slot())) {
                        tap.up = Some(serial);
                        tap.time = std::time::Instant::now();
                    }
                    t.up(
                        self,
                        &smithay::input::touch::UpEvent {
                            slot: event.slot(),
                            time: event.time(),
                            serial,
                        },
                    );
                    t.frame(self);
                }
                if let Some(step) = self.gestures.up(event.slot().into(), event.time().millis()) {
                    self.navigate_swipe(step);
                }
            }
            InputEvent::TouchCancel { event } => {
                // Winit also reports a pointer leave after a successful touch up.
                if !self.gestures.has_contact(event.slot().into()) { return; }
                self.cancel_client_touches();
                self.app_hold = None;
                self.keyboard_edge = None;
                self.touch_target = None;
                self.gestures = Default::default();
            }
            InputEvent::Keyboard { event, .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time(&event);

                let mut accept_after_release = false;
                let intercepted = self.seat.get_keyboard().unwrap().input::<(), _>(
                    self,
                    event.key_code(),
                    event.state(),
                    serial,
                    time,
                    |state, modifiers, keys| {
                        use smithay::input::keyboard::keysyms;
                        let key = keys.modified_sym().raw();
                        let pressed = event.state() == smithay::backend::input::KeyState::Pressed;
                        let code = u32::from(event.key_code());
                        if let Some(held) = &state.shell.grid_key_press {
                            if !pressed && held.code == code {
                                let target = state.shell.grid_key_target().filter(|&item| state.shell.grid_key(item) == held.item);
                                let new_window = held.new_window;
                                let rename = held.rename;
                                let same_focus = rename == state.shell.grid_header_focus;
                                state.shell.cancel_grid_key();
                                if same_focus && let Some(item) = target {
                                    if rename { state.shell.edit_folder_name(); }
                                    else { state.activate_grid_item(item, new_window); }
                                }
                                return FilterResult::Intercept(());
                            }
                            if pressed && held.code != code { state.shell.cancel_grid_key(); }
                        }
                        if state.shell.grid_open && state.shell.overview && state.shell.query.is_empty()
                            && !state.shell.quick_open && !state.shell.calendar_open && state.shell.app_menu.is_none()
                            && state.shell.run_dialog.is_none() && state.shell.switcher.is_none()
                            && state.shell.folder_index().is_some()
                        {
                            if let Some(name) = &mut state.shell.folder_edit {
                                if pressed {
                                    match key {
                                        keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab => {
                                            state.shell.finish_folder_name();
                                            if state.shell.folder_edit.is_none() {
                                                state.shell.grid_header_focus = false;
                                                state.shell.grid_selection = if modifiers.shift || key == keysyms::KEY_ISO_Left_Tab {
                                                    state.shell.grid_order.len().saturating_sub(1)
                                                } else { 0 };
                                            }
                                        }
                                        keysyms::KEY_Return | keysyms::KEY_KP_Enter => {
                                            state.shell.finish_folder_name();
                                        }
                                        keysyms::KEY_Escape => state.shell.folder_edit = None,
                                        keysyms::KEY_a | keysyms::KEY_A if modifiers.ctrl => state.shell.folder_select_all = true,
                                        keysyms::KEY_BackSpace => {
                                            if state.shell.folder_select_all {
                                                name.clear();
                                            } else if let Some((start, _)) =
                                                unicode_segmentation::UnicodeSegmentation::grapheme_indices(name.as_str(), true).next_back()
                                            {
                                                name.truncate(start);
                                            }
                                            state.shell.folder_select_all = false;
                                        }
                                        _ => if !modifiers.ctrl && !modifiers.alt && !modifiers.logo
                                            && let Some(ch) = keys.modified_sym().key_char().filter(|c| !c.is_control()) {
                                            if state.shell.folder_select_all { name.clear(); }
                                            name.push(ch);
                                            state.shell.folder_select_all = false;
                                        }
                                    }
                                    state.shell.invalidate_overlay();
                                }
                                return FilterResult::Intercept(());
                            }
                            if pressed && key == keysyms::KEY_F2 {
                                state.shell.edit_folder_name();
                                return FilterResult::Intercept(());
                            }
                        }
                        if pressed && key == keysyms::KEY_Escape && state.shell.grid_press.take().is_some() {
                            state.switcher_button = Some(0x110);
                            return FilterResult::Intercept(());
                        }
                        let super_key = matches!(key,keysyms::KEY_Super_L | keysyms::KEY_Super_R) && matches!((key,state.pointer_preferences.overlay_key(&state.shell.config.overlay_key).as_str()),(keysyms::KEY_Super_L,"Super_L")|(keysyms::KEY_Super_R,"Super_R"));
                        let mask = modifiers.ctrl as u8
                            | ((modifiers.alt as u8) << 1)
                            | ((modifiers.shift as u8) << 2)
                            | ((modifiers.logo as u8) << 3);
                        if let Some(switcher) = &mut state.shell.switcher {
                            switcher.modifiers_changed(mask);
                        }
                        if !pressed {
                            accept_after_release = state.shell.switcher.as_ref().is_some_and(|s| s.hold!=0&&s.hold & mask == 0);
                            if super_key && std::mem::take(&mut state.shell.super_tap) {
                                state.shell.calendar_open = false;
                                state.shell.quick_open = false;
                                let double=state.shell.last_super_tap.take().is_some_and(|prev|time.millis().wrapping_sub(prev)<=400);
                                state.shell.grid_open=double;
                                state.shell.overview=double || !state.shell.overview;
                                state.shell.last_super_tap=(!double).then_some(time.millis());
                                state.shell.clear_search();
                            }
                            return if state.intercepted_keys.contains(&event.key_code()) {
                                FilterResult::Intercept(())
                            } else {
                                FilterResult::Forward
                            };
                        }
                        if key==keysyms::KEY_Escape && state.shell.island.cancel_drag(){state.shell.invalidate_overlay();return FilterResult::Intercept(());}
                        if key==keysyms::KEY_Escape && state.shell.preview_drag.take().is_some(){state.shell.invalidate_overlay();return FilterResult::Intercept(());}
                        state.shell.super_tap = false;
                        if !super_key {state.shell.last_super_tap=None;}
                        if state.shell.app_menu.is_some(){state.app_menu_key(key);return FilterResult::Intercept(());}
                        if let Some(ui)=&mut state.shell.capture_ui{
                            use crate::capture::Target;
                            match key{
                                keysyms::KEY_Escape=>state.shell.capture_ui=None,
                                keysyms::KEY_Return|keysyms::KEY_KP_Enter|keysyms::KEY_space=>state.confirm_capture(),
                                keysyms::KEY_s=>ui.target=Target::Screen,keysyms::KEY_w=>ui.target=Target::Window,keysyms::KEY_a=>ui.target=Target::Area((0,0),(0,0)),_=>{}
                            }
                            state.shell.invalidate_overlay();return FilterResult::Intercept(());
                        }
                        if state.shell.run_dialog.is_some() {
                            state.command_key(key, keys.modified_sym().key_char(), mask);
                            return FilterResult::Intercept(());
                        }
                        if state.shell.layout_chooser.is_some() {
                            state.layout_chooser_key(key, modifiers.shift);
                            return FilterResult::Intercept(());
                        }
                        if state.shell.window_menu.is_some() {
                            state.window_menu_key(key);
                            return FilterResult::Intercept(());
                        }
                        if state.adjustment.is_some() {
                            state.adjust_window(key, modifiers.ctrl);
                            return FilterResult::Intercept(());
                        }
                        let sym = keys.raw_latin_sym_or_raw_current_sym().unwrap_or(keys.modified_sym());
                        let name = smithay::input::keyboard::xkb::keysym_get_name(sym);
                        let bindings = &state.shell.config.shortcuts;
                        let action = if u32::from(event.key_code()) == 49 {
                            crate::shortcuts::lookup(bindings, mask, "Above_Tab",state.shell.config.tiling.keys)
                        } else { None }.or_else(|| crate::shortcuts::lookup(bindings, mask, &name,state.shell.config.tiling.keys));
                        if state.shell.switcher.is_some() {
                            if let Some(binding @ ("screensaver" | "screenshot")) = action {
                                state.shortcut_action(binding, mask);
                            } else {
                                state.switcher_key(key, action);
                            }
                            return FilterResult::Intercept(());
                        }
                        if !state.shell.overview && !state.shell.calendar_open && !state.shell.quick_open {
                            if let Some(inhibitor) = state.active_shortcut_inhibitor() {
                                if action == Some("restore-shortcuts") {
                                    inhibitor.inactivate();
                                    return FilterResult::Intercept(());
                                }
                                return FilterResult::Forward;
                            }
                        }
                        if super_key {
                            state.shell.super_tap = mask == 8;
                            return FilterResult::Intercept(());
                        }
                        if let Some(action) = action.filter(|id| *id != "restore-shortcuts") {
                            state.shortcut_action(action, mask);
                            return FilterResult::Intercept(());
                        }
                        if state.shell_focus_key(key,modifiers.shift){return FilterResult::Intercept(());}
                        if pressed && state.shell.quick_open && state.shell.quick_keyboard
                            && let Some(bounds) = state.shell_geometry()
                        {
                            let layout = state.shell.quick_layout((bounds.size.w, bounds.size.h));
                            state.shell.reconcile_quick_focus(&layout);
                        }
                        if pressed && (state.shell.calendar_open || state.shell.quick_open) && state.island_key(key,modifiers.shift || key==keysyms::KEY_ISO_Left_Tab){
                            return FilterResult::Intercept(());
                        }
                        if state.shell.calendar_open {
                            if pressed {
                                state.calendar_key(key, modifiers.shift);
                            }
                            return FilterResult::Intercept(());
                        }
                        if state.shell.quick_open {
                            if pressed {
                                if let Some(menu) = &mut state.shell.power_menu {
                                    match key {
                                        k if crate::quick_settings::submenu_back(k, crate::typography::right_to_left()) => {
                                            state.shell.quick_keyboard = true;
                                            state.power_back();
                                        }
                                        keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => { let i=menu.selected; state.power_activate(i); }
                                        keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab | keysyms::KEY_Up | keysyms::KEY_Down => {
                                            menu.step(modifiers.shift || matches!(key,keysyms::KEY_Up|keysyms::KEY_ISO_Left_Tab));
                                            state.shell.quick_keyboard=true;state.shell.invalidate_overlay();
                                        }
                                        _=>{}
                                    }
                                    return FilterResult::Intercept(());
                                }
                                if let Some(index) = state.shell.device_index() {
                                    match key {
                                        k if crate::quick_settings::submenu_back(k, crate::typography::right_to_left()) => {
                                            state.shell.quick_focus = state.shell.menu_direction().control();
                                            state.shell.device_selection = None;
                                        }
                                        keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => state.select_sound_device(index),
                                        keysyms::KEY_Up => state.shell.move_device(false, 1),
                                        keysyms::KEY_Down => state.shell.move_device(true, 1),
                                        keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab => {
                                            let reverse = modifiers.shift || key == keysyms::KEY_ISO_Left_Tab;
                                            if (reverse && index == 0) || (!reverse && index + 1 == state.shell.menu_direction().devices(&state.shell.system.state).len()) {
                                                let control = state.shell.menu_direction().control();
                                                state.shell.device_selection = None;
                                                state.shell.quick_focus = state.next_quick_focus(Some(control), reverse);
                                            } else {
                                                state.shell.move_device(!reverse, 1);
                                            }
                                        }
                                        _ => {}
                                    }
                                    state.shell.quick_keyboard = true;
                                    state.shell.invalidate_overlay();
                                    return FilterResult::Intercept(());
                                }
                                if state.shell.quick_keyboard && state.shell.island.focus.is_none()
                                    && (key == keysyms::KEY_Menu || key == keysyms::KEY_F10 && modifiers.shift)
                                    && state.open_quick_preferences(state.shell.quick_focus)
                                {
                                    return FilterResult::Intercept(());
                                }
                                if key == keysyms::KEY_Escape {
                                    state.shell.quick_open = false;
                                } else if matches!(key, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab) {
                                    let current = state.shell.quick_keyboard.then_some(state.shell.quick_focus);
                                    state.shell.quick_focus = state.next_quick_focus(current, modifiers.shift || key == keysyms::KEY_ISO_Left_Tab);
                                    state.shell.quick_keyboard = true;
                                } else if state.shell.quick_keyboard && matches!(key, keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space) {
                                    state.quick_activate(state.shell.quick_focus);
                                } else if state.shell.quick_keyboard
                                    && matches!(key, keysyms::KEY_Left | keysyms::KEY_Right | keysyms::KEY_Up | keysyms::KEY_Down)
                                    && !(modifiers.shift || modifiers.ctrl || modifiers.alt || modifiers.logo
                                        || modifiers.iso_level3_shift || modifiers.iso_level5_shift)
                                {
                                    use crate::quick_settings::{Slider, BRIGHTNESS, MICROPHONE_SLIDER, VOLUME_SLIDER};
                                    let slider = match state.shell.quick_focus {
                                        VOLUME_SLIDER if state.shell.system.state.playback.volume.is_some() => Some(Slider::Volume),
                                        MICROPHONE_SLIDER if state.shell.system.state.microphone.is_some() => Some(Slider::Microphone),
                                        BRIGHTNESS if state.shell.system.state.brightness.is_some() => Some(Slider::Brightness),
                                        _ => None,
                                    };
                                    if let Some(slider) = slider.filter(|_| matches!(key, keysyms::KEY_Left | keysyms::KEY_Right)) {
                                        let increase = (key == keysyms::KEY_Right) != crate::typography::right_to_left();
                                        state.shell.system.adjust_slider(slider, if increase { 10 } else { -10 }, false);
                                    } else {
                                        state.shell.quick_focus = crate::quick_settings::arrow_focus(
                                            &state.quick_controls(), &state.shell.system.state, state.shell.quick_focus, key,
                                        );
                                    }
                                }
                            }
                            return FilterResult::Intercept(());
                        }
                        if state.shell.overview {
                            if pressed {
                                if !state.shell.grid_open && state.shell.query.is_empty() && mask == 0 {
                                    let current = state.shell.workspace;
                                    let last = state.shell.parked.len().saturating_sub(1);
                                    let target = match key {
                                        keysyms::KEY_Page_Up => Some(current.saturating_sub(1)),
                                        keysyms::KEY_Page_Down => Some((current + 1).min(last)),
                                        keysyms::KEY_Home => Some(0),
                                        keysyms::KEY_End => Some(last),
                                        _ => None,
                                    };
                                    if let Some(target) = target {
                                        state.switch_workspace(target);
                                        return FilterResult::Intercept(());
                                    }
                                }
                                if !state.shell.grid_open && state.shell.query.is_empty() && !state.shell.tiles.is_empty() {
                                    match key {
                                        keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab | keysyms::KEY_Left | keysyms::KEY_Right | keysyms::KEY_Up | keysyms::KEY_Down => {
                                            state.step_picker(key, modifiers.shift);
                                            return FilterResult::Intercept(());
                                        }
                                        keysyms::KEY_Return | keysyms::KEY_KP_Enter => {
                                            state.choose_tile(state.shell.tile_selection);
                                            return FilterResult::Intercept(());
                                        }
                                        _ => {}
                                    }
                                }
                                if !state.shell.query.trim().is_empty()
                                    && (key == keysyms::KEY_Menu || (key == keysyms::KEY_F10 && modifiers.shift))
                                {
                                    state.search_result_menu();
                                    return FilterResult::Intercept(());
                                }
                                if state.shell.grid_open && state.shell.query.is_empty() {
                                    let size = state.shell_geometry()
                                        .map(|r| r.size)
                                        .unwrap_or((800, 600).into());
                                    let grid = state.shell.components.grid(size.w, size.h, state.shell.theme.app_grid, state.shell.open_folder.is_some());
                                    if matches!(key, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab) && mask & !4 == 0 {
                                        let header = grid.dialog.is_none_or(|(_, _, w, _)| crate::search_text::Entry::new(w, false).width >= 84);
                                        let current = (!state.shell.grid_header_focus).then_some(state.shell.grid_selection);
                                        let next = crate::app_grid::tab_target(current, state.shell.grid_order.len(),
                                            modifiers.shift || key == keysyms::KEY_ISO_Left_Tab, header);
                                        state.shell.grid_header_focus = next.is_none() && header;
                                        if let Some(i) = next { state.shell.grid_selection = i; }
                                        state.shell.invalidate_overlay();
                                        return FilterResult::Intercept(());
                                    }
                                    if state.shell.grid_header_focus {
                                        if matches!(key, keysyms::KEY_Down | keysyms::KEY_Up) {
                                            state.shell.grid_selection = if key == keysyms::KEY_Down { 0 } else { state.shell.grid_order.len().saturating_sub(1) };
                                            state.shell.grid_header_focus = false;
                                            return FilterResult::Intercept(());
                                        }
                                        if matches!(key, keysyms::KEY_Menu | keysyms::KEY_F10 | keysyms::KEY_Left | keysyms::KEY_Right) {
                                            return FilterResult::Intercept(());
                                        }
                                    }
                                    if key==keysyms::KEY_Menu || (key==keysyms::KEY_F10 && modifiers.shift) {
                                        let (x,y)=grid.origin(state.shell.grid_selection);
                                        state.app_menu_at((x+grid.style.cell_width/2,y+grid.style.cell_height/2).into(),false);
                                        return FilterResult::Intercept(());
                                    }
                                    if !modifiers.ctrl && !modifiers.alt && !modifiers.shift && !modifiers.logo
                                        && matches!(key, keysyms::KEY_Home | keysyms::KEY_End)
                                    {
                                        let count = state.shell.grid_order.len();
                                        let page = if key == keysyms::KEY_Home { 0 } else { count.saturating_sub(1) / grid.capacity() };
                                        state.shell.grid_header_focus = false;
                                        state.shell.grid_selection = grid.selection_on_page(state.shell.grid_selection, page, count);
                                        return FilterResult::Intercept(());
                                    }
                                    if matches!(key, keysyms::KEY_Page_Up | keysyms::KEY_Page_Down) {
                                        state.shell.grid_header_focus = false;
                                        state.shell.grid_selection = grid.step_page(state.shell.grid_selection, key == keysyms::KEY_Page_Down, state.shell.grid_order.len());
                                        return FilterResult::Intercept(());
                                    }
                                    let delta = match key {
                                        keysyms::KEY_Left => grid.horizontal_step(false),
                                        keysyms::KEY_Right => grid.horizontal_step(true),
                                        keysyms::KEY_Up => -(grid.columns as isize),
                                        keysyms::KEY_Down => grid.columns as isize,
                                        _ => 0,
                                    };
                                    if delta != 0 {
                                        let from = state.shell.grid_selection;
                                        let to = from.saturating_add_signed(delta)
                                            .min(state.shell.grid_order.len().saturating_sub(1));
                                        if modifiers.ctrl && !modifiers.alt && !modifiers.logo && !modifiers.shift {
                                            state.shell.move_grid_app(from, to);
                                        } else {
                                            state.shell.grid_selection = to;
                                        }
                                        return FilterResult::Intercept(());
                                    }
                                    if matches!(key, keysyms::KEY_space | keysyms::KEY_Return | keysyms::KEY_ISO_Enter | keysyms::KEY_KP_Enter) {
                                        if !state.intercepted_keys.contains(&event.key_code())
                                            && let Some(item) = state.shell.grid_key_target()
                                        {
                                            state.shell.grid_key_press = Some(crate::app_grid::KeyPress {
                                                code, item: state.shell.grid_key(item).to_owned(), new_window: modifiers.ctrl, rename: state.shell.grid_header_focus,
                                            });
                                            state.shell.invalidate_overlay();
                                        }
                                        return FilterResult::Intercept(());
                                    }
                                }
                                if key == keysyms::KEY_Escape {
                                    state.shell.overview_escape();
                                } else if key == keysyms::KEY_BackSpace {
                                    state.shell.query.pop();
                                    state.shell.focused_result = None;
                                    state.shell.launch_error = None;
                                } else if matches!(key, keysyms::KEY_Return | keysyms::KEY_KP_Enter) {
                                    state.activate_result(modifiers.ctrl);
                                } else if matches!(key, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab | keysyms::KEY_Up | keysyms::KEY_Down) {
                                    let backwards = matches!(key, keysyms::KEY_Up | keysyms::KEY_ISO_Left_Tab)
                                        || (key == keysyms::KEY_Tab && modifiers.shift);
                                    let tab = matches!(key, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab);
                                    state.shell.focused_result = crate::search_text::next_result(
                                        state.shell.focused_result, state.shell.search_results().len(), backwards, tab);
                                } else if let Some(c) = keys.modified_sym().key_char() {
                                    if !c.is_control() && state.shell.query.len() < 128 {
                                        state.shell.query.push(c);
                                        state.shell.focused_result = None;
                                        state.shell.launch_error = None;
                                    }
                                }
                            }
                            return FilterResult::Intercept(());
                        }
                        FilterResult::Forward
                    },
                );
                if event.state() == smithay::backend::input::KeyState::Pressed {
                    self.last_client_key = self
                        .seat
                        .get_keyboard()
                        .and_then(|k| k.current_focus())
                        .filter(|_| intercepted.is_none())
                        .map(|s| (serial, s));
                }
                if accept_after_release {
                    self.finish_switch(true);
                }
                if event.state() == smithay::backend::input::KeyState::Pressed
                    && intercepted.is_some()
                {
                    self.intercepted_keys.insert(event.key_code());
                } else if event.state() == smithay::backend::input::KeyState::Released {
                    self.intercepted_keys.remove(&event.key_code());
                }
            }
            InputEvent::PointerMotion { .. } => {}
            InputEvent::PointerMotionAbsolute { event, .. } => {
                if let Some((g, local)) = self.absolute_input::<I>(output, &event) {
                    let pos = local + g.loc.to_f64();
                    let inside = local.x < 1. && local.y < 1.;
                    use gio::prelude::SettingsExt;
                    if inside
                        && !self.in_hot_corner
                        && !self.shell.panel_hidden
                        && self.wm_drag_button.is_none()
                        && self.shell.capture_ui.is_none()
                        && self
                            .shell
                            .desktop_settings
                            .as_ref()
                            .is_none_or(|s| s.boolean("enable-hot-corners"))
                    {
                        self.shortcut_action("overview", 0);
                    }
                    self.in_hot_corner = inside;
                    self.pointer_position(pos, event.time());
                }
            }
            InputEvent::PointerButton { event, .. } => {
                self.pointer_button(event.button_code(), event.state(), event.time())
            }
            InputEvent::PointerAxis { event, .. } => {
                let global = self.seat.get_pointer().unwrap().current_location();
                let geometry = self.output_for_rect(Rectangle::new(global.to_i32_floor(), (0, 0).into()))
                    .and_then(|o| self.space.output_geometry(o));
                let pos = global - geometry.map_or_else(Default::default, |g| g.loc.to_f64());
                let modified = self
                    .pointer_preferences
                    .modified(self.seat.get_keyboard().unwrap().modifier_state());
                let finger = event.source() == AxisSource::Finger;
                if finger && !self.pointer_preferences.touchpad_enabled() {
                    return;
                }
                if let Some(sw)=&mut self.shell.switcher {
                    let delta=event.amount_v120(Axis::Vertical).unwrap_or_else(||event.amount(Axis::Vertical).unwrap_or(0.)*8.);
                    if let Some(step)=self.gestures.scroll(delta,event.time().millis(),!finger){
                        sw.scroll(step==crate::gestures::Step::Right);
                        self.shell.invalidate_overlay();
                    }
                    return;
                }
                if let Some(menu) = &mut self.shell.window_menu {
                    if let Some(area) = geometry {
                        let layout = menu.layout(area.size, self.shell.theme.window_menu);
                        if layout.visible < menu.rows.len() && let Some(row) = layout.hit(pos.to_i32_floor()) {
                            let delta = event.amount_v120(Axis::Vertical)
                                .unwrap_or_else(|| event.amount(Axis::Vertical).unwrap_or(0.) * 8.);
                            if let Some(step) = self.gestures.scroll(delta, event.time().millis(), !finger) {
                                menu.selected = menu.viewport.scroll(&layout, menu.rows.len(), step == crate::gestures::Step::Left, row);
                                self.shell.invalidate_overlay();
                            }
                        }
                    }
                    return;
                }
                if let Some(menu) = &self.shell.app_menu {
                    let area = geometry;
                    if let Some(area) = area {
                        let layout = menu.layout(area.size, self.shell.theme.window_menu);
                        if layout.visible < menu.rows.len() && layout.hit(pos.to_i32_floor()).is_some() {
                            let delta = event.amount_v120(Axis::Vertical)
                                .unwrap_or_else(|| event.amount(Axis::Vertical).unwrap_or(0.) * 8.);
                            if let Some(step) = self.gestures.scroll(delta, event.time().millis(), !finger) {
                                use smithay::input::keyboard::keysyms;
                                self.app_menu_key(if step == crate::gestures::Step::Left { keysyms::KEY_Down } else { keysyms::KEY_Up });
                            }
                        }
                    }
                    return;
                }
                if let Some(area) = geometry
                    && let Some(direction) = self.shell.panel_audio_at(area.size.w,
                        pos.x.floor() as i32, pos.y.floor() as i32)
                {
                    let steps = event.amount_v120(Axis::Vertical).map(|v| v / 120.)
                        .or_else(|| event.amount(Axis::Vertical).map(|v| v / 15.)).unwrap_or(0.);
                    self.shell.system.panel_scroll(direction, steps, event.time().millis(), self.shell.quick_open);
                    return;
                }
                let panel_workspace = !self.shell.panel_hidden && geometry.is_some_and(|area| {
                        let p = pos.to_i32_floor::<i32>();
                        (0..32).contains(&p.y) && self.shell.panel_controls(area.size.w).activities.contains(&p.x)
                    });
                if !self.shell.quick_open
                    && !self.shell.calendar_open
                    && (self.shell.overview || panel_workspace || (modified && finger))
                {
                    let app_grid = self.shell.overview && self.shell.grid_open && self.shell.query.is_empty();
                    if app_grid && !finger
                        && (matches!(event.source(), AxisSource::Wheel | AxisSource::WheelTilt)
                            || event.amount_v120(Axis::Vertical).is_some()
                            || event.amount_v120(Axis::Horizontal).is_some())
                    {
                        let ticks = |axis| event.amount_v120(axis)
                            .unwrap_or_else(|| event.amount(axis).unwrap_or(0.) * 8.);
                        if let Some(step) = self.gestures.grid_wheel(ticks(Axis::Vertical), ticks(Axis::Horizontal), event.time().millis()) {
                            self.navigate(step);
                        }
                        return;
                    }
                    let amount = if finger {
                        event
                            .amount(Axis::Horizontal)
                            .filter(|x| x.abs() > 0.)
                            .map(|x| if app_grid && crate::typography::right_to_left() { -x } else { x })
                            .or_else(|| {
                                if self.shell.overview || panel_workspace {
                                    event.amount(Axis::Vertical)
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0.)
                    } else {
                        event
                            .amount_v120(Axis::Vertical)
                            .or_else(|| event.amount_v120(Axis::Horizontal))
                            .unwrap_or(0.)
                    };
                    if let Some(step) = self.gestures.scroll(amount, event.time().millis(), !finger)
                    {
                        self.navigate(step);
                    }
                    if amount != 0. || self.shell.overview || panel_workspace {
                        return;
                    }
                }
                if self.shell.quick_open || self.shell.calendar_open {
                    let p = pos.to_i32_floor();
                    let size = geometry
                        .map(|g| (g.size.w, g.size.h));
                    if let Some(l) = size
                        .and_then(|s| self.shell.island_layout(s))
                        .filter(|l| l.hit(p.x, p.y).is_some())
                    {
                        let delta = event
                            .amount_v120(Axis::Vertical)
                            .or_else(|| event.amount(Axis::Vertical))
                            .unwrap_or(0.);
                        if delta != 0. {
                            self.shell
                                .island
                                .scroll(delta > 0., &l, l.hit(p.x, p.y).as_ref());
                            self.shell.invalidate_overlay();
                        }
                        return;
                    }
                    if self.shell.quick_open && self.shell.slider_drag.is_none()
                        && let Some(size) = size
                    {
                        use crate::quick_settings::{Hit, Slider};
                        let slider = match self.shell.quick_layout(size).hit(p.x, p.y) {
                            Hit::Volume(_) if self.shell.system.state.playback.volume.is_some() => Some(Slider::Volume),
                            Hit::MicVolume(_) => Some(Slider::Microphone),
                            Hit::Brightness(_) => Some(Slider::Brightness),
                            _ => None,
                        };
                        if let Some(slider) = slider {
                            let steps = event.amount_v120(Axis::Vertical).filter(|v| *v != 0.)
                                .map(|v| -v / 120.)
                                .or_else(|| event.amount(Axis::Horizontal).map(|v| {
                                    use smithay::backend::input::AxisRelativeDirection;
                                    let inverted = event.relative_direction(Axis::Horizontal) == AxisRelativeDirection::Inverted;
                                    (if inverted != crate::typography::right_to_left() { -v } else { v }) / 15.
                                }))
                                .unwrap_or(0.);
                            self.shell.system.scroll_slider(slider, steps, event.time().millis(), false);
                            return;
                        }
                    }
                    if self.shell.calendar_open && let Some((width,height))=size {
                        let delta = |axis| if finger { event.amount(axis).unwrap_or(0.) } else {
                            event.amount_v120(axis).unwrap_or_else(|| event.amount(axis).unwrap_or(0.) * 8.)
                        };
                        let (dx, dy) = (delta(Axis::Horizontal), delta(Axis::Vertical));
                        if self.shell.scroll_clocks((width, height), (p.x, p.y), dx, dy) { return; }
                        let (x,y,w,h)=self.shell.calendar_rect(width,height);
                        let x = x + self.shell.month_offset(width);
                        if (x..x+w.min(392)).contains(&p.x) && (y+48..y+h.min(330)).contains(&p.y) {
                            let amount = if dx < 0. || dy < 0. { dx.min(dy) } else { dx.max(dy) };
                            if let Some(step) = self.gestures.scroll(amount, event.time().millis(), !finger) {
                                self.shell.activate_month_button(step == crate::gestures::Step::Left);
                            }
                            return;
                        }
                    }
                }
                if self.shell.run_dialog.is_some()
                    || self.shell.window_menu.is_some()
                    || self.shell.overview
                    || self.shell.quick_open
                    || self.shell.calendar_open
                {
                    return;
                }
                let source = event.source();

                let horizontal_amount = event.amount(Axis::Horizontal).unwrap_or_else(|| {
                    event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.
                });
                let vertical_amount = event.amount(Axis::Vertical).unwrap_or_else(|| {
                    event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.
                });
                let horizontal_amount_discrete = event.amount_v120(Axis::Horizontal);
                let vertical_amount_discrete = event.amount_v120(Axis::Vertical);

                let mut frame = AxisFrame::new(event.time()).source(source);
                if horizontal_amount != 0.0 {
                    frame = frame.value(Axis::Horizontal, horizontal_amount);
                    if let Some(discrete) = horizontal_amount_discrete {
                        frame = frame.v120(Axis::Horizontal, discrete as i32);
                    }
                }
                if vertical_amount != 0.0 {
                    frame = frame.value(Axis::Vertical, vertical_amount);
                    if let Some(discrete) = vertical_amount_discrete {
                        frame = frame.v120(Axis::Vertical, discrete as i32);
                    }
                }

                if source == AxisSource::Finger {
                    if event.amount(Axis::Horizontal) == Some(0.0) {
                        frame = frame.stop(Axis::Horizontal);
                    }
                    if event.amount(Axis::Vertical) == Some(0.0) {
                        frame = frame.stop(Axis::Vertical);
                    }
                }

                let pointer = self.seat.get_pointer().unwrap();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }
}
