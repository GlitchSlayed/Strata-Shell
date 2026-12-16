use crate::{
    app_folders::Item,
    dash,
    search_text::{self, Entry, ResultRows},
    shell::Shell,
    shell_ui::semantics::{Node, Role},
    system_focus::PanelItem,
};

impl Shell {
    pub(super) fn overview_semantics(&self, size: (i32, i32), surfaces: &mut Vec<Node>) {
        let (width, height) = size;
        let overview = crate::shell_ui::overview::OverviewLayout::new(height);
        let dock_height = overview.dock.end - overview.dock.start;
        let (left, slot, count) = dash::geometry(width, self.dash.len());
        let mut dock = Node::new(
            "dash",
            Role::Toolbar,
            "Dash",
            (left, overview.dock.start, slot * count + 24, dock_height),
        );
        for i in 0..count {
            let rect = (left + 12 + i * slot, overview.dock.start, slot, dock_height);
            let mut node = if i + 1 == count {
                let mut apps = Node::new("applications", Role::Button, "Show Applications", rect);
                apps.expanded = Some(self.grid_open);
                apps
            } else {
                let item = &self.dash[i as usize];
                let label = self
                    .applications
                    .iter()
                    .find(|app| {
                        app.id.trim_end_matches(".desktop") == item.id.trim_end_matches(".desktop")
                    })
                    .map_or(item.id.as_str(), |app| app.name.as_str());
                let mut app = Node::new(format!("app-{}", item.id), Role::Button, label, rect);
                if self.app_running(&item.id) {
                    let active = self.focused_dash_app.as_ref() == Some(&item.id);
                    app.description =
                        Some(if active { "Running, active" } else { "Running" }.into());
                }
                app
            };
            node.focused =
                self.focus.panel == Some(PanelItem::Dash) && self.focus.dash == i as usize;
            dock.children.push(node);
        }
        surfaces.push(dock);
        for page in self.workspace_peeks(size).into_iter().flatten() {
            let mut card = Node::new(
                format!("workspace-peek-{}", page.index),
                Role::Button,
                format!("Workspace {}", page.index + 1),
                page.bounds,
            );
            if self.unobstructed_picker() {
                card.activation = Some(crate::shell_ui::semantics::Activation::Workspace(
                    page.index,
                ));
            }
            surfaces.push(card);
        }
        let uncovered = self.focus.panel.is_none()
            && self.focus.banner.is_none()
            && !self.quick_open
            && !self.calendar_open
            && self.app_menu.is_none()
            && self.window_menu.is_none()
            && self.switcher.is_none()
            && self.layout_chooser.is_none()
            && self.run_dialog.is_none()
            && self.capture_ui.is_none();
        if self.open_folder.is_none() {
            let entry = Entry::overview(width, crate::typography::right_to_left(), &overview);
            let mut search = Node::new(
                "search",
                Role::SearchBox,
                search_text::MESSAGES.hint,
                entry.bounds(),
            );
            search.focused = uncovered
                && self.focused_result.is_none()
                && (!self.query.is_empty() || (self.grid_open && self.grid_header_focus));
            if !self.query.is_empty() {
                search.description = Some(self.query.clone());
            }
            surfaces.push(search);
        }
        if !self.query.trim().is_empty() {
            let results = self.search_results();
            let rows = ResultRows::new(size, results.len(), self.focused_result);
            for i in rows.indices.clone() {
                let app = &self.applications[results[i]];
                let r = rows.rect(i);
                let mut row = Node::new(
                    format!("result-{}", app.id),
                    Role::Button,
                    &app.name,
                    (r.loc.x, r.loc.y, r.size.w, r.size.h),
                );
                row.focused = uncovered && self.focused_result == Some(i);
                surfaces.push(row);
            }
        } else if self.grid_open {
            let layout = self.components.grid(
                width,
                height,
                self.theme.app_grid,
                self.open_folder.is_some(),
            );
            let first = self.grid_selection / layout.capacity() * layout.capacity();
            let (x, y) = layout.origin(0);
            let (last_x, last_y) = layout.origin(layout.capacity() - 1);
            let w = layout.style.cell_width;
            let h = layout.style.cell_height;
            let (id, name) = self
                .folder_index()
                .map_or(("applications", "Applications"), |i| {
                    ("folder", self.folders.entries[i].name.as_str())
                });
            let mut grid = Node::new(
                id,
                Role::Grid,
                name,
                layout
                    .dialog
                    .unwrap_or((x.min(last_x), y, (x - last_x).abs() + w, last_y - y + h)),
            );
            for (i, &item) in self
                .grid_order
                .iter()
                .enumerate()
                .skip(first)
                .take(layout.capacity())
            {
                let (x, y) = layout.origin(i);
                let label = match item {
                    Item::App(i) => &self.applications[i].name,
                    Item::Folder(i) => &self.folders.entries[i].name,
                };
                let mut cell = Node::new(self.grid_key(item), Role::GridCell, label, (x, y, w, h));
                cell.focused = uncovered
                    && self.folder_edit.is_none()
                    && !self.grid_header_focus
                    && i == self.grid_selection;
                grid.children.push(cell);
            }
            surfaces.push(grid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_workspaces_are_clipped_actionable_and_hidden_during_search() {
        let mut shell = Shell::default();
        shell.parked.resize_with(3, Vec::new);
        shell.overview = true;
        shell.workspace = 1;
        let size = (1280, 720);
        let pages = |shell: &Shell| {
            shell
                .semantic_surfaces(size)
                .into_iter()
                .filter(|node| node.id.starts_with("workspace-peek-"))
                .collect::<Vec<_>>()
        };
        let visible = pages(&shell);
        assert_eq!(visible.len(), 2);
        for node in visible {
            let (x, y, w, h) = node.bounds;
            assert!(x == 0 || x + w == size.0);
            let center = (x + w / 2, y + h / 2);
            let index = shell.workspace_peek_at(size, center).unwrap();
            assert_eq!(node.name, format!("Workspace {}", index + 1));
            assert_eq!(
                node.activation,
                Some(crate::shell_ui::semantics::Activation::Workspace(index))
            );
        }
        assert_eq!(shell.workspace_peek_at(size, (-1, 300)), None);
        shell.query = "files".into();
        assert!(pages(&shell).is_empty());
        shell.query.clear();
        shell.grid_open = true;
        assert!(pages(&shell).is_empty());
    }
}
