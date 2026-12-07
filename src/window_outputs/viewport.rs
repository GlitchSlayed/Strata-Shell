//! Coordinate system of one output's render snapshot.
use super::{Area, Smallvil};
use crate::{tiling::Preview, window_switcher::SavedWindow};
use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point},
};

#[derive(Clone, Copy)]
pub(crate) struct OutputViewport<'a> {
    output: &'a Output,
    pub geometry: Area,
    pub scale: f64,
    multiple: bool,
    online: bool,
    pub shell_controls: bool,
}

impl<'a> OutputViewport<'a> {
    pub fn mapped(state: &Smallvil, output: &'a Output) -> Option<Self> {
        Some(Self {
            output,
            geometry: state.space.output_geometry(output)?,
            scale: output.current_scale().fractional_scale(),
            online: !state.offline_outputs.contains(output),
            shell_controls: state.has_shell_controls(output),
            multiple: state.space.outputs().nth(1).is_some(),
        })
    }

    pub fn includes(&self, state: &Smallvil, window: &Window, position: Point<i32, Logical>) -> bool {
        if !self.online { return false; }
        if let Some(placement) = state.shell.fullscreen_restore.get(window) {
            return placement.output == *self.output && !window.bbox().is_empty();
        }
        if !self.multiple {
            return true;
        }
        // The root can be on a different output while a popup or child is visible here.
        let mut bounds = window.bbox_with_popups();
        bounds.loc += position - window.geometry().loc;
        !bounds.is_empty() && bounds.overlaps(self.geometry)
    }

    pub fn project_stack(&self, state: &Smallvil, windows: &mut Vec<SavedWindow>) -> bool {
        if !self.online { windows.clear(); return false; }
        if state.shell.fullscreen_restore.is_empty() && !self.multiple && self.geometry.loc == (0, 0).into() {
            return false;
        }
        let mut covered = false;
        windows.retain_mut(|(window, position)| {
            if covered || !self.includes(state, window, *position) {
                return false;
            }
            covered = state.shell.fullscreen_restore.contains_key(window);
            *position -= self.geometry.loc;
            true
        });
        covered
    }

    pub fn local_rect(&self, mut rect: Area) -> Option<Area> {
        if !rect.overlaps(self.geometry) {
            return None;
        }
        // Keep the full extent. Clipping here would draw false borders at monitor seams.
        rect.loc -= self.geometry.loc;
        Some(rect)
    }

    pub fn tiling_preview(&self, preview: &Preview) -> Preview {
        if !self.multiple && self.geometry.loc == (0, 0).into() {
            return preview.clone();
        }
        Preview {
            zones: preview
                .zones
                .iter()
                .filter_map(|r| self.local_rect(*r))
                .collect(),
            selected: preview.selected.and_then(|r| self.local_rect(r)),
            mini: preview
                .mini
                .iter()
                .filter_map(|(id, r)| Some((*id, self.local_rect(*r)?)))
                .collect(),
            span_anchor: preview.span_anchor.and_then(|r| self.local_rect(r)),
            snap_layout: preview.snap_layout,
            maximize: preview.maximize,
        }
    }
}
