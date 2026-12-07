//! Pointer, touch and keyboard actions for overview application icons.
use crate::{app_window_actions::{Capability, Watch}, uninstall::Package};
use smithay::reexports::wayland_server::Resource;
use crate::{
    Smallvil,
    dash::Item,
    shell_ui::{menu::{Layout, Style, Viewport}, semantics::{Node, Role}},
};
use smithay::{
    desktop::Window,
    input::keyboard::keysyms,
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
    utils::{Logical, Point, Size},
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
};
pub struct Operation {
    app_id: String,
    name: String,
    file: PathBuf,
    result: Receiver<Result<Option<Package>, String>>,
}
pub struct Menu {
    package: Option<(PathBuf, Package)>,
    details: bool,
    runtime: Option<Watch>,

    item: Item,
    name: String,
    anchor: Point<i32, Logical>,
    viewport: Viewport,
    pub selected: usize,
    pub rows: Vec<(String, Action)>,
}
#[derive(Clone, PartialEq)]
pub enum Action {
    Window(Window),
    Launch,
    Desktop(String),
    Pin,
    CreateFolder,
    RemoveFromFolder(String),
    Quit,
    Uninstall,
    Confirm,
    Close,
    Info,
}
impl Menu {
    fn style(&self, mut style: Style) -> Style {
        if self.details {
            style.width = 480;
        }
        style
    }

    pub fn layout(&self, size: Size<i32, Logical>, style: Style) -> Layout {
        self.viewport.layout(self.anchor, size, self.rows.len(), self.selected, self.style(style))
    }

    pub fn semantics(&self, size: Size<i32, Logical>, style: Style) -> Node {
        let layout = self.viewport.project(self.anchor, size, self.rows.len(), self.selected, self.style(style));
        layout.semantics("app-menu", &self.name, self.selected, |index, bounds| {
            let (label, action) = &self.rows[index];
            let id = match action {
                Action::Window(window) => format!("window-{}", window.id()),
                Action::Desktop(id) => format!("desktop-{id}"),
                Action::Info => return Node::new(format!("info-{index}"), Role::Label, label, bounds),
                Action::Launch => "launch".into(),
                Action::Pin => "pin".into(),
                Action::CreateFolder => "create-folder".into(),
                Action::RemoveFromFolder(_) => "remove-from-folder".into(),
                Action::Quit => "quit".into(),
                Action::Uninstall => "uninstall".into(),
                Action::Confirm => "confirm".into(),
                Action::Close => "close".into(),
            };
            Node::new(id, Role::MenuItem, label, bounds)
        })
    }
}
impl crate::shell::Shell {
    pub fn poll_uninstall(&mut self) {
        let Some(job) = &self.uninstall else { return };
        let result = match job.result.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("The package service disconnected.".into()),
        };
        let job = self.uninstall.take().unwrap();
        if matches!(result, Ok(None)) {
            self.refresh_app_catalog();
        }
        let Some(menu) = self
            .app_menu
            .as_mut()
            .filter(|m| m.details && m.item.id == job.app_id)
        else {
            if let Err(e) = result {
                self.launch_error = Some(e);
                self.invalidate_overlay();
            }
            return;
        };
        menu.rows.clear();
        menu.package = None;
        let mut info = |text: String| {
            let chars: Vec<char> = text
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(240)
                .collect();
            for line in chars.chunks(42) {
                menu.rows.push((line.iter().collect(), Action::Info));
            }
        };
        match result {
            Ok(Some(package)) => {
                info(format!("Uninstall {}?", job.name));
                info(package.description());
                menu.package = Some((job.file, package));
                menu.selected = menu.rows.len();
                menu.rows.extend([
                    ("Cancel".into(), Action::Close),
                    ("Uninstall".into(), Action::Confirm),
                ]);
            }
            other => {
                info(match other {
                    Ok(None) => format!("{} was uninstalled.", job.name),
                    Err(e) => e,
                    _ => unreachable!(),
                });
                menu.selected = menu.rows.len();
                menu.rows.push(("Close".into(), Action::Close));
            }
        }
        self.invalidate_overlay();
    }
}
impl Smallvil {
    pub fn icon_at(&self, size: (i32, i32), p: Point<i32, Logical>) -> Option<Item> {
        if !self.shell.overview
            || self.shell.quick_open
            || self.shell.calendar_open
            || self.shell.run_dialog.is_some()
        {
            return None;
        }
        let (w, h) = size;
        let (left, slot, count) = crate::dash::geometry(w, self.shell.dash.len());
        let x = p.x - left - 12;
        if self.shell.open_folder.is_none() && crate::shell_ui::overview::OverviewLayout::new(h).dock.contains(&p.y) && (0..slot * (count - 1)).contains(&x) {
            return self.shell.dash.get((x / slot) as usize).cloned();
        }
        let index = if !self.shell.query.trim().is_empty() {
            let results = self.shell.search_results();
            let rows = crate::search_text::ResultRows::new(size, results.len(), self.shell.focused_result);
            results[rows.hit(p)?]
        } else if self.shell.grid_open && (self.shell.open_folder.is_some() || p.y < crate::shell_ui::overview::OverviewLayout::new(h).grid_indicator - 15) {
            let cell = crate::app_grid::Grid::for_view(w, h, self.shell.theme.app_grid, self.shell.open_folder.is_some()).hit(
                p.x, p.y, self.shell.grid_selection, self.shell.grid_order.len(),
            )?;
            let crate::app_folders::Item::App(i) = *self.shell.grid_order.get(cell)? else { return None };
            i
        } else {
            return None;
        };
        let app = self.shell.applications.get(index)?;
        Some(Item {
            id: app.id.strip_suffix(".desktop")?.into(),
            icon: app.icon.clone(),
            command: None,
        })
    }

    pub fn search_result_menu(&mut self) {
        let Some(area) = self.pointer_output().and_then(|o| self.space.output_geometry(o)) else {
            return;
        };
        let results = self.shell.search_results();
        let index = self.shell.focused_result.unwrap_or(0);
        let rows = crate::search_text::ResultRows::new((area.size.w, area.size.h), results.len(), Some(index));
        if rows.indices.contains(&index) {
            let rect = rows.rect(index);
            self.app_menu_at((rect.loc.x + rect.size.w / 2, rect.loc.y + rect.size.h / 2).into(), false);
        }
    }
    pub fn app_menu_at(&mut self, p: Point<i32, Logical>, middle: bool) -> bool {
        let Some(size) = self.pointer_output().and_then(|o| self.space.output_geometry(o))
            .map(|r| r.size)
        else {
            return false;
        };
        let Some(item) = self.icon_at((size.w, size.h), p) else {
            return false;
        };
        if middle {
            self.launch_dash_item(&item);
            self.shell.overview = false;
            return true;
        }
        let mut rows = Vec::new();
        if let Some(info) = gio::DesktopAppInfo::new(&format!("{}.desktop", item.id)) {
            rows.extend(
                info.list_actions()
                    .iter()
                    .map(|id| {
                        (
                            info.action_name(id).to_string(),
                            Action::Desktop(id.to_string()),
                        )
                    }),
            );
        }
        let pinned = self.pinned_ids().contains(&item.id);
        rows.push((
            if pinned {
                "Unpin from Dash"
            } else {
                "Pin to Dash"
            }
            .into(),
            Action::Pin,
        ));
        if (self.shell.grid_open || !self.shell.query.trim().is_empty())
            && p.y < crate::shell_ui::overview::OverviewLayout::new(size.h).grid_indicator - 15
            && self.shell.uninstall.is_none()
        {
            rows.push(("Uninstall…".into(), Action::Uninstall));
        }
        if self.shell.grid_open && self.shell.query.is_empty() && p.y < crate::shell_ui::overview::OverviewLayout::new(size.h).grid_indicator - 15 && self.shell.folders.available() {
            match &self.shell.open_folder {
                Some(key) => rows.push(("Remove from Folder".into(), Action::RemoveFromFolder(key.clone()))),
                None => rows.push(("Create Folder".into(), Action::CreateFolder)),
            }
        }
        let name = self.shell.applications.iter()
            .find(|app| app.id.strip_suffix(".desktop") == Some(&item.id))
            .map_or_else(|| item.id.clone(), |app| app.name.clone());
        self.shell.app_menu = Some(Menu {
            name,
            package: None,
            details: false,
            runtime: None,
            item,
            anchor: p,
            viewport: Viewport::default(),
            selected: 0,
            rows,
        });
        self.refresh_app_menu_windows(true);
        self.shell.invalidate_overlay();
        true
    }
    pub fn poll_app_menu_actions(&mut self) {
        if self.shell.app_menu.as_mut().and_then(|m| m.runtime.as_mut()).is_some_and(Watch::changed) {
            self.refresh_app_menu_windows(false);
        }
    }

    pub fn refresh_app_menu_windows(&mut self, opening: bool) {
        let Some(menu) = self.shell.app_menu.as_mut().filter(|m| !m.details) else { return };
        let selected = menu.rows.get(menu.selected).map(|(_, action)| action.clone());
        let mut windows = Vec::new();
        let mut pids = Vec::new();
        let app = self.shell.applications.iter()
            .find(|app| app.id.strip_suffix(".desktop") == Some(&menu.item.id));
        let fallback = app.map_or(menu.item.id.as_str(), |app| app.name.as_str());
        for window in self.space.elements().rev()
            .chain(self.shell.parked.iter().flatten().map(|(w, _)| w))
            .chain(self.shell.minimized.iter().flatten().map(|(w, _)| w))
        {
            let Some(top) = window.toplevel() else { continue };
            let title = with_states(top.wl_surface(), |state| {
                let data = state.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
                if data.app_id.as_deref() != Some(&menu.item.id) { return None; }
                Some(data.title.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(fallback)
                    .chars().take(256).collect::<String>())
            });
            if let Some(title) = title {
                if let Some(cred) = top.wl_surface().client().and_then(|c| c.get_credentials(&self.display_handle).ok()) {
                    pids.push(cred.pid);
                }
                windows.push((title, Action::Window(window.clone())));
            }
        }
        menu.rows.retain(|(_, action)| !matches!(action, Action::Window(_) | Action::Info | Action::Quit | Action::Launch));
        let has_new_window = menu.rows.iter().any(|(_, action)| {
            matches!(action, Action::Desktop(id) if id == "new-window")
        });
        pids.sort_unstable();
        pids.dedup();
        if has_new_window || pids.is_empty() || !gio::Application::id_is_valid(&menu.item.id) {
            menu.runtime = None;
        } else if menu.runtime.as_ref().is_none_or(|w| w.pids != pids) {
            let address = self.app_session.as_ref().map(|s| s.address().to_owned());
            menu.runtime = Some(Watch::new(menu.item.id.clone(), address, pids));
        }
        let capability = menu.runtime.as_ref().map_or(&Capability::Unknown, |w| &w.capability);
        if !has_new_window && (app.is_some() || menu.item.command.is_some() || matches!(capability, Capability::NewWindow { .. }))
            && (windows.is_empty() || capability.allows_new_window(app.and_then(|a| a.single_main_window)))
        {
            menu.rows.insert(0, ("New Window".into(), Action::Launch));
        }
        if !windows.is_empty() {
            windows.insert(0, ("Open Windows".into(), Action::Info));
            menu.rows.splice(0..0, windows);
            let pos = menu.rows.iter().position(|(_, a)| *a == Action::Uninstall).unwrap_or(menu.rows.len());
            menu.rows.insert(pos, ("Quit".into(), Action::Quit));
        }
        let first = usize::from(matches!(menu.rows.first(), Some((_, Action::Info))));
        menu.selected = selected.filter(|_| !opening)
            .and_then(|action| menu.rows.iter().position(|(_, a)| *a == action)).unwrap_or(first);
        self.shell.invalidate_overlay();
    }

    pub fn app_menu_activate(&mut self, index: Option<usize>) {
        let Some(mut menu) = self.shell.app_menu.take() else {
            return;
        };
        self.shell.invalidate_overlay();
        let Some((_, action)) = index.and_then(|i| menu.rows.get(i)) else {
            return;
        };
        match action {
            Action::Window(window) => {
                let workspace = if self.space.element_location(window).is_some() {
                    Some(self.shell.workspace)
                } else {
                    self.shell.parked.iter().zip(&self.shell.minimized).position(|(parked, minimized)| {
                        parked.iter().chain(minimized).any(|(w, _)| w == window)
                    })
                };
                if let Some(workspace) = workspace {
                    self.switch_workspace(workspace);
                    self.activate_selected_window(window);
                    self.shell.overview = false;
                    self.shell.grid_open = false;
                    self.shell.clear_search();
                }
            }
            Action::Info => {
                self.shell.app_menu = Some(menu);
            }
            Action::Close => {}
            Action::Uninstall | Action::Confirm => {
                if self.shell.uninstall.is_some() {
                    return;
                }
                let Some(app) = self
                    .shell
                    .applications
                    .iter()
                    .find(|app| app.id == format!("{}.desktop", menu.item.id))
                else {
                    return;
                };
                let name = app.name.clone();
                let file = app.desktop_file.clone();
                let (tx, rx) = mpsc::channel();
                let task = file.clone();
                let approved = menu.package.take();
                if matches!(action, Action::Confirm)
                    && approved.as_ref().is_none_or(|(p, _)| *p != file)
                {
                    return;
                }
                let removing = approved.is_some();
                std::thread::spawn(move || {
                    let result = match approved {
                        Some((_, package)) => {
                            crate::uninstall::remove(&task, &package).map(|_| None)
                        }
                        None => crate::uninstall::resolve(&task).map(Some),
                    };
                    let _ = tx.send(result);
                });
                menu.runtime = None;
                menu.details = true;
                menu.selected = 1;
                menu.rows = vec![
                    (
                        if removing {
                            "Uninstalling application…"
                        } else {
                            "Finding the installed package…"
                        }
                        .into(),
                        Action::Info,
                    ),
                    ("Close".into(), Action::Close),
                ];
                self.shell.uninstall = Some(Operation {
                    app_id: menu.item.id.clone(),
                    name,
                    file,
                    result: rx,
                });
                self.shell.app_menu = Some(menu);
            }
            Action::Launch => {
                if !menu.runtime.as_ref().is_some_and(|w| w.capability.activate()) {
                    self.launch_dash_item(&menu.item);
                }
                self.shell.overview = false;
            }
            Action::Desktop(id) => {
                self.launch_desktop_action(&menu.item.id, id);
                self.shell.overview = false;
            }
            Action::CreateFolder => {
                let id = format!("{}.desktop", menu.item.id);
                if let Some(app) = self.shell.applications.iter().find(|a| a.id == id) {
                    match self.shell.folders.create(&app.name, &[id.as_str()]) {
                        Ok(key) => self.shell.reload_folders(Some(&key)),
                        Err(e) => self.shell.launch_error = Some(e.to_string()),
                    }
                }
            }
            Action::RemoveFromFolder(key) => {
                if let Some(i) = self.shell.folders.entries.iter().position(|f| &f.key == key) {
                    let id = format!("{}.desktop", menu.item.id);
                    match self.shell.folders.remove_member(i, &id) {
                        Ok(()) => self.shell.reload_folders(Some(&id)),
                        Err(e) => self.shell.launch_error = Some(e.to_string()),
                    }
                }
            }
            Action::Pin => {
                let mut ids = self.pinned_ids();
                if ids.contains(&menu.item.id) {
                    ids.retain(|s| s != &menu.item.id)
                } else {
                    ids.push(menu.item.id);
                }
                self.save_pinned_ids(ids);
            }
            Action::Quit => self.request_application_quit(&menu.item.id,None),
        }
    }
    pub fn launch_desktop_action(&mut self, id: &str, action: &str) {
        if action == "new-window" {
            if let Err(error) = self.launch_entry(&format!("{id}.desktop"), id, Some(action)) {
                self.shell.launch_error = Some(format!("Could not open a new window: {error}"));
            }
            return;
        }
        if let Ok(path) = std::env::current_exe()
            && let Some(exe) = path.to_str()
        {
            if let Err(e) = self.spawn_program(
                exe,
                &[
                    "--desktop-action".into(),
                    format!("{id}.desktop"),
                    action.into(),
                ],
                None,
            ) {
                eprintln!("Desktop action: {e}");
            }
        }
    }
    pub fn app_menu_key(&mut self, key: u32) {
        let Some(m) = &mut self.shell.app_menu else {
            return;
        };
        let n = m.rows.len();
        match key {
            keysyms::KEY_Escape => self.app_menu_activate(None),
            keysyms::KEY_Up | keysyms::KEY_ISO_Left_Tab => {
                for _ in 0..n {
                    m.selected = (m.selected + n - 1) % n;
                    if !matches!(m.rows[m.selected].1, Action::Info) {
                        break;
                    }
                }
            }
            keysyms::KEY_Down | keysyms::KEY_Tab => {
                for _ in 0..n {
                    m.selected = (m.selected + 1) % n;
                    if !matches!(m.rows[m.selected].1, Action::Info) {
                        break;
                    }
                }
            }
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => {
                let i = m.selected;
                self.app_menu_activate(Some(i));
            }
            _ => return,
        }
        self.shell.invalidate_overlay();
    }
}
