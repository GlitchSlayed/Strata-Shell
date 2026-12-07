//! Resolve desktop window geometry against the logical rectangles mapped in Smithay Space.
mod recovery;
mod row;
mod viewport;
pub(crate) use viewport::OutputViewport;
use crate::{Smallvil, tiling_layout::Area};
use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point},
};

#[derive(Clone)]
pub(crate) struct FullscreenPlacement {
    pub restore: Area,
    pub output: Output,
}

/// Prefer the largest visible portion, then the output containing the geometry origin.
/// Unmapped buffers and windows outside the desktop use their nearest output.
fn rank(rect: Area, output: Area) -> (i64, bool, std::cmp::Reverse<i128>) {
    let (x, y) = (i64::from(rect.loc.x), i64::from(rect.loc.y));
    let (ox, oy) = (i64::from(output.loc.x), i64::from(output.loc.y));
    let (right, bottom) = (ox + i64::from(output.size.w), oy + i64::from(output.size.h));
    let width = ((x + i64::from(rect.size.w)).min(right) - x.max(ox)).max(0);
    let height = ((y + i64::from(rect.size.h)).min(bottom) - y.max(oy)).max(0);
    let inside = (ox..right).contains(&x) && (oy..bottom).contains(&y);
    let dx = i128::from(x - x.clamp(ox, right - 1));
    let dy = i128::from(y - y.clamp(oy, bottom - 1));
    (width * height, inside, std::cmp::Reverse(dx * dx + dy * dy))
}

pub(crate) fn select_output<T>(rect: Area, outputs: impl Iterator<Item = (T, Area)>) -> Option<T> {
    // Keep the first mapped output for exact ties. It is also the common single-output case.
    let mut outputs = outputs.filter(|(_, area)| !area.is_empty());
    let mut best = outputs.next()?;
    for candidate in outputs {
        if rank(rect, candidate.1) > rank(rect, best.1) {
            best = candidate;
        }
    }
    Some(best.0)
}

pub(crate) fn work_area(mut geometry: Area) -> Area {
    geometry.loc.y += 32;
    geometry.size.h = (geometry.size.h - 32).max(1);
    geometry
}

impl Smallvil {
    pub(crate) fn refresh_output_membership(&mut self) {
        let fullscreen = &self.shell.fullscreen_restore;
        let offline = &self.offline_outputs;
        if fullscreen.is_empty() && offline.is_empty() {
            self.space.refresh();
        } else {
            self.space.refresh_with_output_filter(|window, output| {
                !offline.contains(output) && fullscreen.get(window).is_none_or(|placement| &placement.output == output && !window.bbox().is_empty())
            });
        }
    }

    pub(crate) fn output_for_rect(&self, rect: Area) -> Option<&Output> {
        select_output(
            rect,
            self.space
                .outputs()
                .filter(|o| !self.offline_outputs.contains(o))
                .filter_map(|o| Some((o, self.space.output_geometry(o)?))),
        )
    }

    pub(crate) fn window_location(&self, window: &Window) -> Option<Point<i32, Logical>> {
        self.space.element_location(window).or_else(|| {
            self.shell
                .parked
                .iter()
                .chain(&self.shell.minimized)
                .flatten()
                .find(|(w, _)| w == window)
                .map(|(_, p)| *p)
        })
    }

    pub(crate) fn set_window_position(&mut self, window: &Window, position: Point<i32, Logical>) {
        if self.space.element_location(window).is_some() {
            self.space.relocate_element(window, position);
        } else if let Some((_, location)) = self
            .shell
            .parked
            .iter_mut()
            .chain(&mut self.shell.minimized)
            .flatten()
            .find(|(w, _)| w == window)
        {
            *location = position;
        }
    }

    pub(crate) fn pointer_output(&self) -> Option<&Output> {
        let point = self.seat.get_pointer()?.current_location().to_i32_floor();
        self.output_for_rect(Area::new(point, (0, 0).into()))
    }

    pub(crate) fn window_output(&self, window: &Window) -> Option<&Output> {
        let mut mapped = self.space.outputs().filter(|o| !self.offline_outputs.contains(o));
        let first = mapped.next()?;
        if mapped.next().is_none() {
            return Some(first);
        }
        // The pending buffer can still have the old monitor's size after a retarget.
        if let Some(placement) = self.shell.fullscreen_restore.get(window)
            && !self.offline_outputs.contains(&placement.output) && self.space.output_geometry(&placement.output).is_some()
        {
            return Some(&placement.output);
        }
        self.window_location(window)
            .and_then(|p| self.output_for_rect(Area::new(p, window.geometry().size)))
            .or_else(|| self.pointer_output())
    }

    pub(crate) fn shell_geometry(&self) -> Option<Area> {
        let output = self.shell_output.as_ref().or_else(|| self.space.outputs().next())?;
        if self.offline_outputs.contains(output) { return None; }
        self.space.output_geometry(output)
    }

    pub(crate) fn has_shell_controls(&self, output: &Output) -> bool {
        !self.offline_outputs.contains(output) && self.shell_output.as_ref().is_none_or(|primary| primary == output)
    }

    pub(crate) fn output_work_area(&self, output: &Output) -> Option<Area> {
        let geometry = self.space.output_geometry(output)?;
        Some(if self.has_shell_controls(output) {
            work_area(geometry)
        } else {
            geometry
        })
    }

    pub(crate) fn maximize_work_area(&self, window: &Window) -> Option<Area> {
        if let Some(p) = self.shell.fullscreen_restore.get(window) {
            return self
                .output_for_rect(p.restore)
                .and_then(|o| self.output_work_area(o));
        }
        self.window_work_area(window)
    }

    pub(crate) fn window_work_area(&self, window: &Window) -> Option<Area> {
        self.output_work_area(self.window_output(window)?)
    }
}

#[cfg(test)]
mod tests;
