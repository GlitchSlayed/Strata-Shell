//! Keyboard focus for shell groups and incoming notification actions.
use crate::Smallvil;
use smithay::input::keyboard::keysyms;
#[derive(Clone)]
pub struct BannerFocus {
    pub id: u32,
    pub key: Option<String>,
}
#[derive(Clone, Default)]
pub struct ShellFocus {
    pub dash: usize,
    pub panel: Option<PanelItem>,
    pub banner: Option<BannerFocus>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelItem {
    Activities,
    Clock,
    Tiling,
    Status,
    Dash,
}

impl Smallvil {
    pub fn cycle_system(&mut self, back: bool) {
        let Some((width, _)) = self.banner_output_size() else { return; };
        let layout = self.shell.panel_controls(width);
        let next = layout.step(self.shell.focus.panel, back, self.shell.overview);
        self.focus_panel_item(next);
    }

    fn focus_panel_item(&mut self, item: Option<PanelItem>) {
        self.shell.focus.panel = item;
        self.shell.quick_open = false;
        self.shell.calendar_open = false;
        self.shell.focus.banner = None;
        self.shell.invalidate_overlay();
    }
    pub(crate) fn active_shortcut_inhibitor(&self) -> Option<smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitor> {
        use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat;
        self.seat.get_keyboard()?.current_focus()
            .and_then(|surface| self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface))
            .filter(|inhibitor| inhibitor.is_active())
    }

    /// Apply a destination taken from a fresh semantic snapshot on the input thread.
    pub fn focus_shell_control(&mut self, target: crate::shell_ui::semantics::FocusTarget) -> bool {
        use crate::shell_ui::semantics::FocusTarget;
        match target {
            FocusTarget::Panel(item) => {
                self.focus_panel_item(Some(item));
                return true;
            }
            FocusTarget::Date(date) => {
                self.shell.select_calendar_date(date);
                if self.shell.calendar_date != date { return false; }
                self.shell.calendar_focus = crate::calendar::Section::Dates;
            }
            FocusTarget::Calendar(section) => self.shell.calendar_focus = section,
            FocusTarget::Quick(id) => {
                self.shell.quick_focus = id;
                self.shell.quick_keyboard = true;
            }
            FocusTarget::PowerRow(i) => {
                let Some(menu) = self.shell.power_menu.as_mut() else { return false };
                if i >= menu.count() { return false; }
                menu.selected = i;
                self.shell.quick_keyboard = true;
            }
            FocusTarget::Device(i) => {
                let Some((direction, selected)) = self.shell.device_selection.as_mut() else { return false };
                let Some(device) = direction.devices(&self.shell.system.state).get(i) else { return false };
                selected.clone_from(&device.name);
                self.shell.quick_keyboard = true;
            }
        }
        self.shell.take_popup_focus();
        self.shell.invalidate_overlay();
        true
    }

    pub fn focus_banner(&mut self) {
        let Some(size) = self.banner_output_size() else { return };
        let focus = self.shell.notifications.as_ref()
            .and_then(|s| s.current(self.shell.config.do_not_disturb))
            .map(|b| BannerFocus { id: b.id, key: b.focus_keys(size).next().flatten().map(str::to_owned) });
        if focus.is_some() {
            self.shell.quick_open = false;
            self.shell.calendar_open = false;
            self.shell.focus.panel = None;
            self.shell.focus.banner = focus;
            self.shell.invalidate_overlay();
        }
    }
    fn banner_output_size(&self) -> Option<(i32, i32)> {
        let g = self.shell_geometry()?;
        Some((g.size.w, g.size.h))
    }

    pub fn shell_focus_key(&mut self, key: u32, shift: bool) -> bool {
        if let Some(focus) = &self.shell.focus.banner {
            let id = focus.id;
            let size = self.banner_output_size();
            let reverse = match key {
                keysyms::KEY_Left => Some(!crate::typography::right_to_left()),
                keysyms::KEY_Right => Some(crate::typography::right_to_left()),
                keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab => Some(shift || key == keysyms::KEY_ISO_Left_Tab),
                _ => None,
            };
            let selection = self.shell.notifications.as_ref()
                .and_then(|s| s.current(self.shell.config.do_not_disturb)).filter(|b| b.id == id)
                .zip(size).map(|(b, size)| {
                    let index = b.focus_keys(size).position(|key| key == focus.key.as_deref());
                    let next_key = reverse.and_then(|back| {
                        let count = b.focus_keys(size).count();
                        let next = match (index, back) {
                            (Some(i), true) => (i + count - 1) % count,
                            (Some(i), false) => (i + 1) % count,
                            (None, true) => count - 1,
                            (None, false) => 0,
                        };
                        b.focus_keys(size).nth(next).flatten().map(str::to_owned)
                    });
                    (index.is_some(), next_key)
                });
            if let Some((available, next_key)) = selection {
                match key {
                    keysyms::KEY_Escape => {
                        if let Some(service) = &self.shell.notifications {
                            service.hide_banner(id);
                        }
                        self.shell.focus.banner = None;
                    }
                    _ if reverse.is_some() => {
                        self.shell.focus.banner = Some(BannerFocus { id, key: next_key });
                    }
                    keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => {
                        if available {
                            let svc = self.shell.notifications.as_ref().unwrap();
                            if let Some(action) = &focus.key {
                                svc.invoke(id, action);
                            } else {
                                svc.dismiss_banner(id);
                            }
                        }
                        self.shell.focus.banner = None;
                    }
                    _ => return false,
                }
                self.shell.invalidate_overlay();
                return true;
            }
            self.shell.focus.banner = None;
        }
        if self.shell.focus.panel == Some(PanelItem::Dash) && self.shell.overview {
            let items = self.shell.dash.len().min(9);
            let current = self.shell.focus.dash.min(items);
            match key {
                keysyms::KEY_Left => self.shell.focus.dash = (current + items) % (items + 1),
                keysyms::KEY_Right => self.shell.focus.dash = (current + 1) % (items + 1),
                keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => {
                    self.shell.focus.panel = None;
                    if current == items {
                        self.shell.grid_open = !self.shell.grid_open;
                        self.shell.clear_search();
                    } else {
                        self.dash_activate(current, false);
                        self.shell.overview = false;
                    }
                }
                keysyms::KEY_Menu | keysyms::KEY_F10 if key == keysyms::KEY_Menu || shift => {
                    let size = self.shell_geometry()
                        .map(|g| g.size);
                    if let Some(s) = size {
                        let (left, slot, _) = crate::dash::geometry(s.w, items);
                        self.app_menu_at(
                            (left + 12 + slot * current as i32 + slot / 2, s.h - 50).into(),
                            false,
                        );
                    }
                }
                _ => return self.panel_key(key, shift),
            }
            self.shell.invalidate_overlay();
            return true;
        }
        self.panel_key(key, shift)
    }
    pub fn activate_panel(&mut self, item: PanelItem) {
        self.shell.focus.panel = None;
        let action = match item {
            PanelItem::Activities => "overview",
            PanelItem::Clock => "calendar",
            PanelItem::Status => "quick",
            PanelItem::Dash => "search",
            PanelItem::Tiling => {
                self.shell.focus.panel = Some(item);
                self.shell.toggle_layout_chooser();
                return;
            }
        };
        self.shortcut_action(action, 0);
        self.shell.invalidate_overlay();
    }
    fn panel_key(&mut self, key: u32, shift: bool) -> bool {
        if let Some(index) = self.shell.focus.panel {
            match key {
                keysyms::KEY_Tab
                | keysyms::KEY_ISO_Left_Tab
                | keysyms::KEY_Left
                | keysyms::KEY_Right => self.cycle_system(shift || matches!(key, keysyms::KEY_Left | keysyms::KEY_ISO_Left_Tab)),
                keysyms::KEY_Escape => self.shell.focus.panel = None,
                keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space | keysyms::KEY_Down => {
                    // A resize may collapse the target between Tab and Enter.
                    // Consume the activation even if the control disappeared.
                    let Some((width, _)) = self.banner_output_size() else { return true };
                    let panel = self.shell.panel_controls(width);
                    self.shell.reconcile_panel_focus(&panel);
                    if self.shell.focus.panel.is_some() {
                        self.activate_panel(index);
                    }
                    return true;
                }
                _ => return false,
            }
            self.shell.invalidate_overlay();
            return true;
        }
        false
    }
}
