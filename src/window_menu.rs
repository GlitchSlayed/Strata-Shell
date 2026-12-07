//! The xdg-shell window menu and Alt+Space use the same actions and geometry.
use crate::Smallvil;
use smithay::{
    desktop::{Window, space::{RenderZindex, SpaceElement}},
    input::keyboard::keysyms,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    utils::{Logical, Point, Size},
};

pub use crate::shell_ui::menu::Style;
use crate::shell_ui::{menu::{Layout, Viewport}, semantics::{Node, Role}};

pub struct Menu {
    pub window: Window,
    resizable: bool,
    can_maximize: bool,
    pub viewport: Viewport,
    anchor: Point<i32, Logical>,
    pub rows: Vec<(&'static str, &'static str)>,
    pub selected: usize,
}

impl Menu {
    pub fn semantics(&self, size: Size<i32, Logical>, style: Style) -> Node {
        let layout = self.viewport.project(self.anchor, size, self.rows.len(), self.selected, style);
        layout.semantics("window-menu", "Window Menu", self.selected, |index, bounds| {
            let (label, action) = self.rows[index];
            let checked_label = label.strip_prefix("✓ ");
            let mut row = Node::new(action, Role::MenuItem, checked_label.unwrap_or(label), bounds);
            row.enabled = self.enabled(index);
            if matches!(action, "toggle-above" | "toggle-on-all-workspaces") {
                row.checked = Some(checked_label.is_some());
            }
            row
        })
    }

    pub fn enabled(&self, index: usize) -> bool {
        self.rows.get(index).is_some_and(|(_, action)| match *action {
            "maximize" => self.can_maximize,
            "begin-resize" | "tiling-move-window-left" | "tiling-move-window-right" | "tiling-span-window-all-tiles" => self.resizable,
            _ => true,
        })
    }

    pub fn layout(&self, size: Size<i32, Logical>, style: Style) -> Layout {
        self.viewport.layout(self.anchor, size, self.rows.len(), self.selected, style)
    }
}

impl Smallvil {
    pub fn open_window_menu(&mut self, window: Window, anchor: Point<i32, Logical>) {
        if self.shell.run_dialog.is_some()
            || self.adjustment.is_some()
            || self.shell.overview
            || self.shell.quick_open
            || self.shell.calendar_open
            || self.shell.switcher.is_some()
        {
            return;
        }
        let Some(top) = window.toplevel() else { return };
        let (maximized, fullscreen) = top.with_pending_state(|s| {
            (
                s.states.contains(State::Maximized),
                s.states.contains(State::Fullscreen),
            )
        });
        let limits = crate::window_constraints::SizeLimits::current(top);
        let resizable = limits.resizable();
        let can_maximize = self.window_work_area(&window).is_some_and(|area| limits.can_resize_to(area.size));
        let mut rows = vec![("Take Screenshot", "screenshot-window"), ("Hide", "minimize")];
        if !fullscreen {
            rows.push(if maximized {
                ("Restore", "unmaximize")
            } else {
                ("Maximize", "maximize")
            });
            if !maximized {
                rows.extend([("Move", "begin-move"), ("Resize", "begin-resize")]);
            }
        }
        if !maximized && !fullscreen {
            let label = if window.z_index() == RenderZindex::Top as u8 {
                "✓ Always on Top"
            } else {
                "Always on Top"
            };
            rows.push((label, "toggle-above"));
        }
        let sticky = self.modal_family(&window, self.shell.workspace)
            .iter().any(|w| self.shell.sticky.contains(w));
        let label = if sticky { "✓ Always on Visible Workspace" } else { "Always on Visible Workspace" };
        rows.push((label, "toggle-on-all-workspaces"));
        if !sticky {
            if self.shell.workspace > 0 {
                rows.push(("Move to Workspace Left", "move-to-workspace-left"));
            }
            if self.shell.workspace + 1 < self.shell.parked.len() {
                rows.push(("Move to Workspace Right", "move-to-workspace-right"));
            }
        }
        if self.shell.config.tiling.menu&&!fullscreen{
           rows.extend([("Tile Left","tiling-move-window-left"),("Tile Right","tiling-move-window-right"),("Span Layout","tiling-span-window-all-tiles")]);
           if self.tiled.contains_key(&window){rows.push(("Untile","tiling-untile-window"));}
        }
        rows.push(("Close", "close"));
        let anchor = self.window_output(&window).and_then(|o| self.space.output_geometry(o))
            .map_or(anchor, |g| anchor - g.loc);
        self.shell.window_menu = Some(Menu {
            window,
            resizable,
            can_maximize,
            viewport: Viewport::default(),
            rows,
            anchor,
            selected: 0,
        });
        self.shell.invalidate_overlay();
    }

    pub fn refresh_menu_size_limits(&mut self, window: &Window) {
        if !self.shell.window_menu.as_ref().is_some_and(|m| &m.window == window) {
            return;
        }
        let Some(top) = window.toplevel() else { return };
        let limits = crate::window_constraints::SizeLimits::current(top);
        let resizable = limits.resizable();
        let can_maximize = self.window_work_area(window).is_some_and(|area| limits.can_resize_to(area.size));
        let menu = self.shell.window_menu.as_mut().unwrap();
        if (menu.resizable, menu.can_maximize) != (resizable, can_maximize) {
            menu.resizable = resizable;
            menu.can_maximize = can_maximize;
            self.shell.invalidate_overlay();
        }
    }

    pub fn close_window_menu(&mut self) {
        if self.shell.window_menu.take().is_some() {
            self.shell.invalidate_overlay();
        }
    }

    pub fn activate_menu_row(&mut self, row: usize) {
        if self.shell.window_menu.as_ref().is_some_and(|menu| !menu.enabled(row)) { return; }
        let Some(menu) = self.shell.window_menu.take() else {
            return;
        };
        self.shell.invalidate_overlay();
        if self.space.element_location(&menu.window).is_none() {
            return;
        }
        let Some(&(_, action)) = menu.rows.get(row) else {
            return;
        };
        if action == "screenshot-window" {
            self.queue_capture(crate::capture::Target::Window, false, Some(menu.window));
            return;
        }
        self.space.raise_element(&menu.window, true);
        self.focus_window(Some(menu.window.clone()));
        if let Some(id)=action.strip_prefix("tiling-"){self.tiling_action(id)}else{self.shortcut_action(action, 0);}
    }

    pub fn window_menu_key(&mut self, key: u32) {
        let Some(menu) = self.shell.window_menu.as_mut() else {
            return;
        };
        let len = menu.rows.len();
        match key {
            keysyms::KEY_Up | keysyms::KEY_Down => {
                let step = if key == keysyms::KEY_Up { len - 1 } else { 1 };
                for _ in 0..len {
                    menu.selected = (menu.selected + step) % len;
                    if menu.enabled(menu.selected) { break; }
                }
            }
            keysyms::KEY_Home => menu.selected = 0,
            keysyms::KEY_End => menu.selected = len - 1,
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => {
                let row = menu.selected;
                self.activate_menu_row(row);
                return;
            }
            keysyms::KEY_Escape => {
                self.close_window_menu();
                return;
            }
            _ => return,
        }
        self.shell.invalidate_overlay();
    }
}

