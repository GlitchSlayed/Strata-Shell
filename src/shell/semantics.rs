mod overview;
mod switcher;
use super::Shell;
use crate::{
    calendar::{self, Section},
    quick_settings as qs,
    shell_ui::semantics::{Bounds, FocusTarget, Node, RangeValue, Role},
    system_focus::PanelItem,
};

impl Shell {
    pub fn semantic_surfaces(&self, size: (i32, i32)) -> Vec<Node> {
        let modal = if let Some(menu) = &self.app_menu {
            Some(menu.semantics(size.into(), self.theme.window_menu))
        } else if let Some(dialog) = &self.run_dialog {
            Some(dialog.semantics(size, self.theme.run_dialog))
        } else {
            self.window_menu.as_ref().map(|menu| menu.semantics(size.into(), self.theme.window_menu))
        };
        if let Some(mut modal) = modal {
            return if modal.clip((0, 0, size.0, size.1)) { vec![modal] } else { Vec::new() };
        }
        let mut surfaces = Vec::new();
        if !self.panel_hidden {
            let mut panel = Node::new("panel", Role::Toolbar, "Top Bar", (0, 0, size.0, 32));
            for (item, range) in self.panel_controls(size.0).controls() {
                let (id, label, open) = match item {
                    PanelItem::Activities => ("activities", "Activities", self.overview),
                    PanelItem::Clock => ("clock", "Date and Time", self.calendar_open),
                    PanelItem::Tiling => {
                        ("tiling", "Tiling Layouts", self.layout_chooser.is_some())
                    }
                    PanelItem::Status => ("status", "Quick Settings", self.quick_open),
                    PanelItem::Dash => continue,
                };
                let mut node = Node::new(
                    id,
                    Role::Button,
                    label,
                    (range.start, 0, range.end - range.start, 32),
                );
                if item == PanelItem::Clock {
                    node.description = Some(self.clock.label().to_owned());
                }
                if self.switcher.is_none() && self.layout_chooser.is_none() && self.capture_ui.is_none() && self.folder_edit.is_none() {
                    node.focus_target = Some(FocusTarget::Panel(item));
                    node.activation = Some(crate::shell_ui::semantics::Activation::Panel(item));
                }
                node.focused = self.focus.panel == Some(item);
                node.expanded = Some(open);
                panel.children.push(node);
            }
            surfaces.push(panel);
        }
        if self.overview {
            self.overview_semantics(size, &mut surfaces);
        }
        if self.calendar_open {
            surfaces.push(self.calendar_semantics(size));
        }
        if self.quick_open {
            surfaces.push(self.quick_semantics(size));
            if let (Some(layout), Some(service)) = (self.island_layout(size), &self.notifications) {
                surfaces.push(layout.semantics(&self.island, &service.history()));
            }
        }
        if let Some(switcher) = self.switcher.as_ref().filter(|s| s.popup_visible()) {
            switcher::surfaces(switcher, size, self.theme.switcher, &mut surfaces);
        }
        if let Some(banner) = self.banner() {
            surfaces.push(banner.semantics(
                size,
                &mut self.typography.borrow_mut(),
                self.focus.banner.as_ref(),
            ));
        }
        surfaces.retain_mut(|surface| surface.clip((0, 0, size.0, size.1)));
        surfaces
    }

    fn calendar_semantics(&self, size: (i32, i32)) -> Node {
        let bounds @ (x, y, width, _) = self.calendar_rect(size.0, size.1);
        let mut popup = Node::new("calendar", Role::Dialog, "Calendar", bounds);
        let grid =
            self.components
                .calendar(self.calendar_date, width, self.calendar_preferences.layout);
        let left = x + self.month_offset(size.0);
        let mut dates = Node::new(
            "dates",
            Role::Grid,
            calendar::month_label(self.calendar_date, chrono::Local::now().date_naive()),
            (left, y + 126, width.min(392), 204),
        );
        for (i, name) in grid.accessible_dates().iter().enumerate() {
            let date = name.date;
            let (dx, dy, w, h) = grid.cell_rect(i);
            let mut cell = Node::new(
                &name.id,
                Role::GridCell,
                &name.label,
                (left + dx, y + dy, w, h),
            );
            cell.focus_target = Some(FocusTarget::Date(date));
            cell.selected = Some(date == self.calendar_date);
            cell.focused = date == self.calendar_date && self.calendar_focus == Section::Dates;
            dates.children.push(cell);
        }
        popup.children.push(dates);
        for (section, id, name) in [
            (Section::Today, "today", "Today"),
            (
                Section::Month { forward: false },
                "previous-month",
                "Previous Month",
            ),
            (Section::Month { forward: true }, "next-month", "Next Month"),
            (Section::Clocks, "clocks", calendar::CARD_LABELS[0]),
            (Section::Weather, "weather", "Weather"),
            (Section::Events, "events", "Events"),
        ] {
            if let Some(rect) = self.calendar_focus_rect(size, section) {
                let mut node = Node::new(id, Role::Button, name, rect);
                node.focus_target = Some(FocusTarget::Calendar(section));
                node.focused = self.calendar_focus == section;
                popup.children.push(node);
            }
        }
        popup
    }

    fn quick_semantics(&self, size: (i32, i32)) -> Node {
        let layout = self.quick_layout(size);
        let mut popup = Node::new(
            "quick-settings",
            Role::Dialog,
            "Quick Settings",
            layout.bounds,
        );
        if let Some(menu) = &self.power_menu {
            popup
                .children
                .push(Node::new("back", Role::Button, "Back", layout.gear));
            for (i, &bounds) in layout.power_rows.iter().flatten().enumerate() {
                if let Some(label) = menu.row_label(i) {
                    let mut row = Node::new(format!("row-{i}"), Role::MenuItem, label, bounds);
                    row.focus_target = Some(FocusTarget::PowerRow(i));
                    row.focused = self.quick_keyboard && i == menu.selected;
                    popup.children.push(row);
                }
            }
            return popup;
        }
        let hardware_blocked = self.rfkill.state.is_some_and(|s| s.hardware);
        let controls = layout.focus_controls(
            self.config.avatar_action != crate::config::AvatarAction::None,
            hardware_blocked,
        );
        for (id, bounds) in controls {
            let Some(mut node) = self.quick_control(id, bounds) else {
                continue;
            };
            node.enabled = self.system.state.focus_enabled(id);
            if self.device_selection.is_none() && node.enabled {
                node.focus_target = Some(FocusTarget::Quick(id));
            }
            node.focused = node.enabled
                && self.island.focus.is_none()
                && self.quick_keyboard
                && self.device_selection.is_none()
                && self.quick_focus == id;
            popup.children.push(node);
        }
        if let Some((direction, selected)) = &self.device_selection {
            let state = &self.system.state;
            for &(i, bounds) in &layout.devices {
                if let Some(device) = direction.devices(state).get(i) {
                    let mut node = Node::new(
                        format!("device-{}", device.name),
                        Role::MenuItem,
                        &device.description,
                        bounds,
                    );
                    node.focus_target = Some(FocusTarget::Device(i));
                    node.selected = Some(direction.default_name(state) == Some(&device.name));
                    node.focused = self.quick_keyboard && selected == &device.name;
                    popup.children.push(node);
                }
            }
            if let Some([previous, next]) = layout.page_buttons {
                popup.children.push(Node::new(
                    "previous-devices",
                    Role::Button,
                    "Previous Devices",
                    previous,
                ));
                popup.children.push(Node::new(
                    "next-devices",
                    Role::Button,
                    "Next Devices",
                    next,
                ));
            }
        }
        popup
    }

    fn quick_control(&self, id: usize, bounds: Bounds) -> Option<Node> {
        use qs::*;
        let state = &self.system.state;
        let (name, role) = match id {
            0 => ("Mute Output", Role::ToggleButton),
            MICROPHONE => ("Mute Microphone", Role::ToggleButton),
            BRIGHTNESS => ("Brightness", Role::Slider),
            VOLUME_SLIDER => ("Output Volume", Role::Slider),
            MICROPHONE_SLIDER => ("Microphone Volume", Role::Slider),
            SCREENSHOT => ("Take Screenshot", Role::Button),
            LOCK => ("Lock Screen", Role::Button),
            POWER => ("Power Options", Role::Button),
            4 => ("Settings", Role::Button),
            OUTPUT_MENU => ("Sound Outputs", Role::Button),
            INPUT_MENU => ("Sound Inputs", Role::Button),
            WIFI_MENU => ("Wi-Fi Settings", Role::Button),
            BLUETOOTH_MENU => ("Bluetooth Settings", Role::Button),
            MODE_MENU => ("Power Profiles", Role::Button),
            MORE_TILES => ("More Controls", Role::Button),
            EXPAND => ("Change Quick Settings Size", Role::Button),
            AVATAR => ("User Account", Role::Button),
            _ => {
                let (_, name, active, subtitle) = self.quick_tile(id)?;
                let mut tile = Node::new(format!("control-{id}"), Role::ToggleButton, name, bounds);
                if id == MODE {
                    tile.role = Role::Button;
                } else {
                    tile.checked = Some(active);
                }
                tile.description = subtitle;
                return Some(tile);
            }
        };
        let mut node = Node::new(format!("control-{id}"), role, name, bounds);
        node.checked = match id {
            0 => Some(state.playback.muted),
            MICROPHONE => state.microphone.as_ref().map(Capture::muted),
            _ => None,
        };
        node.value_target = match id {
            BRIGHTNESS => Some(Slider::Brightness),
            VOLUME_SLIDER => Some(Slider::Volume),
            MICROPHONE_SLIDER => Some(Slider::Microphone),
            _ => None,
        };
        node.value = node.value_target
            .and_then(|slider| slider.display_value(state, self.slider_drag, self.audio_limit))
            .map(|(current, maximum)| RangeValue { current, maximum });
        Some(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use std::{hint::black_box, time::Instant};

    #[test]
    #[ignore = "calendar semantic snapshot profiler"]
    fn profile_retained_month_labels() {
        let grid = calendar::Grid::new(
            NaiveDate::from_ymd_opt(2024, 2, 29).unwrap(),
            391,
            calendar::Preferences::default().layout,
        );
        let times = |cached| {
            let start = Instant::now();
            for _ in 0..1000 {
                let nodes: Vec<_> = (0..calendar::GRID_DAYS)
                    .map(|index| {
                        let bounds = grid.cell_rect(index);
                        if cached {
                            let name = &grid.accessible_dates()[index];
                            Node::new(&name.id, Role::GridCell, &name.label, bounds)
                        } else {
                            let date = grid.date(index);
                            Node::new(
                                date.to_string(),
                                Role::GridCell,
                                calendar::full_date_label(date),
                                bounds,
                            )
                        }
                    })
                    .collect();
                black_box(nodes);
            }
            start.elapsed().as_micros() as f64 / 1000.
        };
        let dates = grid.accessible_dates();
        let bytes = std::mem::size_of_val(dates)
            + dates
                .iter()
                .map(|day| day.label.capacity() + day.id.capacity())
                .sum::<usize>();
        for trial in 0..7 {
            let (direct, retained) = if trial % 2 == 0 {
                (times(false), times(true))
            } else {
                let retained = times(true);
                (times(false), retained)
            };
            println!(
                "month-labels direct_us={direct} retained_us={retained} retained_bytes={bytes}"
            );
        }
    }
}
