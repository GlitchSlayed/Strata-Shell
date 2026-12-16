//! One dash order shared by numbered shortcuts and pointer activation.
use crate::Smallvil;
use smithay::{
    desktop::Window,
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
#[derive(Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub icon: String,
    pub command: Option<&'static str>,
}
pub fn geometry(width: i32, items: usize) -> (i32, i32, i32) {
    let count = items.min(9) as i32 + 1;
    let slot = ((width - 24) / count).clamp(1, 64);
    ((width - count * slot - 24) / 2, slot, count)
}
pub fn draw_running_dot(pixels: &mut crate::output_scale::Raster, size: (i32, i32),
    center_x: i32, top: i32, color: [u8; 4]) {
    crate::theme::rounded(pixels, size, (center_x - 2, top, 5, 5), 2.5, color);
}

/// One white pill per running app, independent of the number of its windows.
/// Leave the grid's small dots alone: the dash has a dedicated indicator row.
pub fn draw_indicator(
    pixels: &mut crate::output_scale::Raster,
    size: (i32, i32),
    center: (i32, i32),
    slot: i32,
    focused: bool,
) {
    let width = (if focused { 24 } else { 12 }).min((slot - 4).max(1));
    let height = 4.min(width);
    crate::theme::rounded(
        pixels,
        size,
        (center.0 - width / 2, center.1 - height / 2, width, height),
        height as f32 / 2.,
        [255; 4],
    );
}

pub fn favorites() -> Vec<Item> {
    let mut items = Vec::with_capacity(4);
    match crate::terminal::preferred() {
        Some(terminal) => items.push(Item {
            id: terminal.id,
            icon: terminal.icon,
            command: None,
        }),
        None => items.push(Item {
            id: crate::terminal::FALLBACK_ID.into(),
            icon: crate::terminal::FALLBACK_ICON.into(),
            command: None,
        }),
    }
    for (id, fallback, command) in [
        ("org.gnome.Nautilus", "org.gnome.Nautilus", "nautilus"),
        ("org.gnome.Calendar", "org.gnome.Calendar", "gnome-calendar"),
        (
            "io.strata.Shell.Settings",
            "preferences-system-symbolic",
            "strata-settings",
        ),
    ] {
        items.push(Item {
            id: id.into(),
            icon: crate::terminal::desktop_icon(id).unwrap_or_else(|| fallback.into()),
            command: Some(command),
        });
    }
    items
}
pub fn app_id(w: &Window) -> String {
    w.toplevel()
        .and_then(|t| {
            with_states(t.wl_surface(), |s| {
                s.data_map
                    .get::<XdgToplevelSurfaceData>()?
                    .lock()
                    .ok()?
                    .app_id
                    .clone()
            })
        })
        .unwrap_or_default()
}
impl Smallvil {
    pub fn pinned_ids(&self) -> Vec<String> {
        self.shell
            .config
            .dash_favorites
            .clone()
            .unwrap_or_else(|| favorites().into_iter().map(|i| i.id).collect())
    }
    pub fn save_pinned_ids(&mut self, ids: Vec<String>) {
        if ids == self.pinned_ids() { return; }
        let previous = &self.shell.config;
        let mut config = previous.clone();
        config.dash_favorites = Some(ids);
        match config.save_changes(previous) {
            Ok(saved) => {
                self.shell.config = saved;
                self.shell.dash_dirty = true;
                self.refresh_dash();
            }
            Err(error) => {
                self.shell.launch_error = Some(error.to_string());
                self.shell.invalidate_overlay();
            }
        }
    }

    pub fn drop_grid_favorite(&mut self, id: &str, size: (i32, i32), point: (i32, i32)) -> bool {
        let (left, slot, count) = geometry(size.0, self.shell.dash.len());
        let x = point.0 - left - 12;
        if !crate::shell_ui::overview::OverviewLayout::new(size.1).dock.contains(&point.1) || !(0..count * slot).contains(&x) {
            return false;
        }
        let mut ids = self.pinned_ids();
        let mut insertion = ((x + slot / 2) / slot) as usize;
        if let Some(old) = ids.iter().position(|p| p == id) {
            ids.remove(old);
            if old < insertion { insertion -= 1; }
        }
        ids.insert(insertion.min(ids.len()), id.to_owned());
        self.save_pinned_ids(ids);
        true
    }

    pub fn refresh_dash(&mut self) {
        // Focus can move without changing the set of running applications.
        let active = self.active_window().map(app_id).filter(|id| !id.is_empty());
        if self.shell.focused_dash_app != active {
            self.shell.focused_dash_app = active;
            self.shell.invalidate_overlay();
        }
        if !std::mem::take(&mut self.shell.dash_dirty) {
            return;
        }
        self.refresh_app_menu_windows(false);
        let defaults = favorites();
        let terminal = defaults.first().map(|item| item.id.clone());
        let mut items: Vec<Item> = Vec::new();
        for id in self.pinned_ids() {
            let id = if id == crate::terminal::FALLBACK_ID {
                terminal.clone().unwrap_or(id)
            } else {
                id
            };
            if items.iter().any(|item| item.id == id) {
                continue;
            }
            let item = defaults
                .iter()
                .find(|item| item.id == id)
                .cloned()
                .unwrap_or_else(|| {
                    let icon = self
                        .shell
                        .applications
                        .iter()
                        .find(|a| a.id.strip_suffix(".desktop") == Some(&id))
                        .map(|a| a.icon.clone())
                        .unwrap_or_else(|| "application-x-executable-symbolic".into());
                    Item {
                        id,
                        icon,
                        command: None,
                    }
                });
            items.push(item);
        }
        let windows = self
            .space
            .elements()
            .chain(self.shell.parked.iter().flatten().map(|(w, _)| w))
            .chain(self.shell.minimized.iter().flatten().map(|(w, _)| w));
        let mut ids: Vec<_> = windows.map(app_id).filter(|s| !s.is_empty()).collect();
        ids.sort();
        ids.dedup();
        for id in &ids {
            if items.iter().any(|i| &i.id == id) {
                continue;
            }
            let icon = self
                .shell
                .applications
                .iter()
                .find(|a| a.id.strip_suffix(".desktop") == Some(&id))
                .map(|a| a.icon.clone())
                .unwrap_or_else(|| "application-x-executable-symbolic".into());
            items.push(Item {
                id: id.clone(),
                icon,
                command: None,
            });
        }
        if items != self.shell.dash || ids != self.shell.running_app_ids {
            self.shell.running_app_ids = ids;
            self.shell.dash = items;
            self.shell.invalidate_overlay();
        }
    }
    pub fn dash_activate(&mut self, index: usize, new_window: bool) {
        self.refresh_dash();
        let Some(item) = self.shell.dash.get(index).cloned() else {
            return;
        };
        self.activate_app_item(item, new_window);
    }
    pub fn activate_grid_item(&mut self, item: crate::app_folders::Item, new_window: bool) {
        match item {
            crate::app_folders::Item::App(i) => self.activate_catalog_app(i, new_window),
            crate::app_folders::Item::Folder(i) => self.shell.enter_folder(i),
        }
    }
    pub fn activate_catalog_app(&mut self, index: usize, new_window: bool) {
        if let Some(app) = self.shell.applications.get(index) {
            let item = Item {
                id: app.id.trim_end_matches(".desktop").into(),
                icon: app.icon.clone(),
                command: None,
            };
            self.activate_app_item(item, new_window);
        }
    }
    pub fn activate_app_item(&mut self, item: Item, new_window: bool) {
        if !new_window {
            let current = self.shell.workspace;
            for workspace in std::iter::once(current)
                .chain((0..self.shell.parked.len()).filter(|&i| i != current))
            {
                let visible = if workspace == current {
                    self.space
                        .elements()
                        .rev()
                        .find(|w| app_id(w) == item.id)
                        .cloned()
                } else {
                    self.shell.parked[workspace]
                        .iter()
                        .rev()
                        .find(|(w, _)| app_id(w) == item.id)
                        .map(|(w, _)| w.clone())
                };
                let window = visible.or_else(|| {
                    self.shell.minimized[workspace]
                        .iter()
                        .rev()
                        .find(|(w, _)| app_id(w) == item.id)
                        .map(|(w, _)| w.clone())
                });
                if let Some(w) = window {
                    self.switch_workspace(workspace);
                    self.activate_selected_window(&w);
                    self.shell.overview = false;
                    self.shell.grid_open = false;
                    self.shell.clear_search();
                    return;
                }
            }
        }
        if new_window {
            self.launch_dash_item(&item);
        } else {
            self.launch_app_default(&item);
        }
    }
    pub fn launch_dash_item(&mut self, item: &Item) {
        if let Some(info) = gio::DesktopAppInfo::new(&format!("{}.desktop", item.id))
            && let Some(id) = info
                .list_actions()
                .iter()
                .find(|id| id.as_str() == "new-window")
        {
            self.launch_desktop_action(&item.id, id);
            self.shell.overview = false;
            self.shell.clear_search();
            return;
        }
        if self.shell.applications.iter().any(|a| a.single_main_window == Some(true) && a.id.strip_suffix(".desktop") == Some(&item.id)) {
            self.activate_app_item(item.clone(), false);
            return;
        }
        self.launch_app_default(item);
    }
    fn launch_app_default(&mut self, item: &Item) {
        let terminal = crate::terminal::preferred();
        if item.id == crate::terminal::FALLBACK_ID
            || terminal.as_ref().is_some_and(|t| t.id == item.id)
        {
            self.launch_terminal();
            return;
        }
        if let Some(i) = self
            .shell
            .applications
            .iter()
            .position(|a| a.id.strip_suffix(".desktop") == Some(&item.id))
        {
            self.launch_application(i);
        } else if let Some(command) = item.command {
            self.launch(command);
        }
    }

    pub fn launch_terminal(&mut self) {
        if let Some(terminal) = crate::terminal::preferred() {
            let desktop = format!("{}.desktop", terminal.id);
            if gio::DesktopAppInfo::new(&desktop).is_some() {
                match self.launch_entry(&desktop, &terminal.name, None) {
                    Ok(()) => return,
                    Err(error) => {
                        self.shell.launch_error =
                            Some(format!("Could not launch {}: {error}", terminal.name));
                        self.shell.invalidate_overlay();
                        return;
                    }
                }
            }
            let argv = terminal.launch();
            match self.spawn_program(&argv[0], &argv[1..], None) {
                Ok(()) => {}
                Err(error) => {
                    self.shell.launch_error =
                        Some(format!("Could not launch {}: {error}", terminal.name));
                    self.shell.invalidate_overlay();
                }
            }
            return;
        }
        self.install_terminal();
    }

    pub fn install_terminal(&mut self) {
        if self.shell.terminal_install.is_some() {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(crate::terminal::install_fallback());
        });
        self.shell.terminal_install = Some(receiver);
        self.shell.launch_error = Some("Installing GNOME Console…".into());
        self.shell.invalidate_overlay();
    }

    pub fn poll_terminal_install(&mut self) {
        let Some(receiver) = &self.shell.terminal_install else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("The package service disconnected.".into())
            }
        };
        self.shell.terminal_install = None;
        match result {
            Ok(()) => {
                self.shell.launch_error = Some("GNOME Console installed".into());
                self.shell.refresh_app_catalog();
                self.shell.dash_dirty = true;
                self.refresh_dash();
            }
            Err(error) => self.shell.launch_error = Some(error),
        }
        self.shell.invalidate_overlay();
    }
}

#[cfg(test)]
mod tests {
    use super::draw_indicator;

    #[test]
    fn indicators_are_centered_rounded_white_and_scale_with_the_dock() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let mut pixels = crate::output_scale::Raster::new((128, 24), scale);
            for (x, focused) in [(32, false), (96, true)] {
                draw_indicator(&mut pixels, (128, 24), (x, 12), 64, focused);
            }
            let width = (128. * scale) as usize;
            let row = (12. * scale) as usize;
            let covered = |x: usize| pixels[4 * (row * width + x) + 3] != 0;
            for (center, span) in [(32., 12.), (96., 24.)] {
                let center = (center * scale) as usize;
                let half = (span * scale / 2.).round() as usize;
                assert!(covered(center));
                assert!(covered(center - half + 1) && covered(center + half - 2));
                assert!(!covered(center - half - 1) && !covered(center + half + 1));
            }
            assert!(pixels.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255));
            assert!(pixels.chunks_exact(4).all(|p| p == [p[3]; 4]));
        }
    }
}
