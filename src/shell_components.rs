//! Retained UI nodes. Input and painting share immutable snapshots of each component's layout.
use crate::{
    app_grid, calendar, panel, quick_settings,
    shell_ui::{ComponentTrace, Retained},
};
use chrono::{Datelike, NaiveDate};
use std::sync::Arc;

pub struct Components {
    pub trace: Option<std::rc::Rc<ComponentTrace>>,
    pub profile_retain_panel: bool,
    pub(crate) panel_tree: panel::retained::Tree,
    pub rasters: crate::output_scale::RasterPool,
    pub banner_height: crate::output_scale::RetainedHeight<(u32, (i32, i32), u64)>,
    pub notifications: crate::island::retained::Nodes,
    quick_settings: Retained<quick_settings::LayoutProps, quick_settings::Layout>,
    panel: Retained<(i32, usize, i32, i32, bool), panel::Layout>,
    grids: [Retained<(i32, i32, app_grid::GridStyle), app_grid::Grid>; 2],
    calendar: Retained<(NaiveDate, i32, calendar::WeekLayout), calendar::Grid>,
}

impl Default for Components {
    fn default() -> Self {
        let trace = ComponentTrace::from_env();
        Self {
            trace: trace.clone(),
            profile_retain_panel: std::env::var_os("STRATA_PROFILE_RETAIN_PANEL").as_deref() == Some(std::ffi::OsStr::new("1")),
            panel_tree: Default::default(),
            rasters: crate::output_scale::RasterPool::new(trace.clone()),
            banner_height: Default::default(),
            notifications: crate::island::retained::Nodes::new(trace.clone()),
            quick_settings: Retained::new("quick-settings", trace.clone()),
            panel: Retained::new("panel", trace.clone()),
            grids: ["app-grid", "folder-grid"].map(|name| Retained::new(name, trace.clone())),
            calendar: Retained::new("calendar-month", trace),
        }
    }
}

impl Components {
    pub fn quick_settings(
        &self,
        props: quick_settings::LayoutProps,
    ) -> Arc<quick_settings::Layout> {
        self.quick_settings
            .snapshot(props, quick_settings::LayoutProps::layout)
    }

    pub fn panel(
        &self,
        width: i32,
        workspaces: usize,
        clock: i32,
        status: i32,
        tiling: bool,
    ) -> Arc<panel::Layout> {
        self.panel.snapshot(
            (width, workspaces, clock, status, tiling),
            |&(w, count, clock, status, indicator)| {
                panel::Layout::new(w, count, clock, status, indicator)
            },
        )
    }

    pub fn grid(
        &self,
        width: i32,
        height: i32,
        style: app_grid::GridStyle,
        folder: bool,
    ) -> Arc<app_grid::Grid> {
        self.grids[usize::from(folder)].snapshot((width, height, style), |&(w, h, style)| {
            app_grid::Grid::for_view(w, h, style, folder)
        })
    }

    pub fn calendar(
        &self,
        selected: NaiveDate,
        width: i32,
        week: calendar::WeekLayout,
    ) -> Arc<calendar::Grid> {
        self.calendar.snapshot(
            (selected.with_day(1).unwrap(), width.min(392), week),
            |&(month, width, week)| calendar::Grid::new(month, width, week),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_nodes_share_unchanged_snapshots() {
        let nodes = Components::default();
        let panel = nodes.panel(1200, 4, 80, 120, true);
        let week = calendar::Preferences::default().layout;
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let grid = nodes.calendar(today, 720, week);
        let same_month = nodes.calendar(today.succ_opt().unwrap(), 640, week);
        assert!(Arc::ptr_eq(&grid, &same_month));
        assert!(!Arc::ptr_eq(&grid, &nodes.calendar(today, 240, week)));
        assert!(Arc::ptr_eq(&panel, &nodes.panel(1200, 4, 80, 120, true)));
        assert!(!Arc::ptr_eq(&panel, &nodes.panel(1200, 4, 120, 120, true)));
    }
}
