//! Move desktop placements when a configured scanout group loses its last connector.
use super::{Area, Output, Smallvil, select_output};
use crate::window_constraints::{SizeLimits, fit_position};
use smithay::{
    desktop::Window,
    utils::{Logical, Point},
};

struct Head {
    output: Output,
    geometry: Area,
    work: Area,
    previous_work: Area,
    offline: bool,
}

fn transfer<'a>(
    heads: &'a [Head],
    rect: Area,
    assigned: Option<&Output>,
) -> Option<(&'a Head, &'a Head)> {
    let from = assigned
        .and_then(|output| heads.iter().find(|h| h.output == *output))
        .or_else(|| select_output(rect, heads.iter().map(|h| (h, h.geometry))))?;
    if !from.offline {
        return None;
    }
    let to = select_output(
        rect,
        heads.iter().filter(|h| !h.offline).map(|h| (h, h.geometry)),
    )?;
    Some((from, to))
}

fn translate(rect: Area, from: &Head, to: &Head) -> Point<i32, Logical> {
    fit_position(
        to.geometry.loc + (rect.loc - from.geometry.loc),
        rect.size,
        to.work,
    )
}

/// Preserve tile edges as a fraction of the work area. Adjacent edges round identically.
fn project_tile(rect: Area, source: Area, target: Area) -> Area {
    let edge = |n: i32, old: i32, new: i32| {
        (i64::from(n.clamp(0, old)) * i64::from(new) / i64::from(old.max(1))) as i32
    };
    let offset = rect.loc - source.loc;
    let x = edge(offset.x, source.size.w, target.size.w);
    let y = edge(offset.y, source.size.h, target.size.h);
    let right = edge(
        offset.x.saturating_add(rect.size.w),
        source.size.w,
        target.size.w,
    );
    let bottom = edge(
        offset.y.saturating_add(rect.size.h),
        source.size.h,
        target.size.h,
    );
    Area::new(
        target.loc + Point::from((x, y)),
        ((right - x).max(1), (bottom - y).max(1)).into(),
    )
}

impl Smallvil {
    pub(crate) fn recover_outputs(&mut self, offline: Vec<Output>) {
        if self.offline_outputs == offline {
            return;
        }
        let old_primary = self.shell_output.clone();
        self.offline_outputs = offline;
        if let Some((next, _)) = self
            .output_hosts
            .iter()
            .find(|(o, _)| !self.offline_outputs.contains(o))
        {
            self.shell_output = Some(next.clone());
        }
        let heads: Vec<_> = self
            .space
            .outputs()
            .filter_map(|o| {
                Some(Head {
                    output: o.clone(),
                    geometry: self.space.output_geometry(o)?,
                    previous_work: if old_primary.as_ref().is_none_or(|p| p == o) {
                        super::work_area(self.space.output_geometry(o)?)
                    } else {
                        self.space.output_geometry(o)?
                    },
                    work: self.output_work_area(o)?,
                    offline: self.offline_outputs.contains(o),
                })
            })
            .collect();
        if heads.iter().any(|h| !h.offline) {
            // A window can be fullscreen on one monitor and have its restore rectangle on another.
            for rect in self
                .shell
                .restore_geometry
                .iter_mut()
                .map(|(_, r)| r)
                .chain(
                    self.shell
                        .fullscreen_restore
                        .values_mut()
                        .map(|p| &mut p.restore),
                )
            {
                if let Some((from, to)) = transfer(&heads, *rect, None) {
                    rect.loc = translate(*rect, from, to);
                }
            }
            let windows: Vec<_> = self
                .space
                .elements_with_locations()
                .map(|(w, p)| (w.clone(), p))
                .chain(
                    self.shell
                        .parked
                        .iter()
                        .chain(&self.shell.minimized)
                        .flatten()
                        .cloned(),
                )
                .collect();
            for (window, position) in windows {
                let rect = Area::new(position, window.geometry().size);
                let assigned = self
                    .shell
                    .fullscreen_restore
                    .get(&window)
                    .map(|p| &p.output);
                if let Some((from, to)) = transfer(&heads, rect, assigned) {
                    self.recover_window(&window, rect, from, to);
                }
            }
            self.recover_tiles(&heads);
            if let Some(pointer) = self.seat.get_pointer() {
                let pos = pointer.current_location();
                let point = Area::new(pos.to_i32_floor(), (1, 1).into());
                if let Some((from, to)) = transfer(&heads, point, None) {
                    pointer.set_location(
                        fit_position(
                            to.geometry.loc + (point.loc - from.geometry.loc),
                            point.size,
                            to.geometry,
                        )
                        .to_f64(),
                    );
                }
            }
            for h in heads.iter().filter(|h| !h.offline) {
                if h.previous_work != h.work && h.work.size.h < h.previous_work.size.h {
                    self.fit_floating_windows(&h.output, h.geometry, h.work);
                }
                self.resize_maximized_windows(&h.output);
                if self.has_shell_controls(&h.output) {
                    self.output_scale = h.output.current_scale().fractional_scale();
                }
            }
        }
        self.shell.invalidate_overlay();
        self.client_scene_changed(true);
        self.refresh_output_membership();
        self.refresh_window_scales(true);
        self.redraw_outputs();
    }

    fn recover_tiles(&mut self, heads: &[Head]) {
        let tiles: Vec<_> = self.tiled.iter().map(|(w, r)| (w.clone(), *r)).collect();
        for (window, rect) in tiles {
            let Some(from) = select_output(rect, heads.iter().map(|h| (h, h.geometry))) else {
                continue;
            };
            let to = if from.offline {
                let Some(dest) = select_output(
                    rect,
                    heads.iter().filter(|h| !h.offline).map(|h| (h, h.geometry)),
                ) else {
                    continue;
                };
                dest
            } else {
                from
            };
            if from.previous_work == to.work {
                continue;
            }
            let next = project_tile(rect, from.previous_work, to.work);
            let Some(top) = window.toplevel() else {
                continue;
            };
            if !SizeLimits::current(top).can_resize_to(next.size) {
                self.size_window(window, "unmaximize");
            } else if let Some(placement) = self.shell.fullscreen_restore.get_mut(&window) {
                self.tiled.insert(window, next);
                placement.restore = next;
            } else if self.place_tile(&window, next, rect.loc) {
                self.set_window_position(&window, next.loc);
            }
        }
    }

    fn recover_window(&mut self, window: &Window, rect: Area, from: &Head, to: &Head) {
        if self.shell.fullscreen_restore.contains_key(window) {
            self.fullscreen_on(window.clone(), true, Some(to.output.clone()));
            return;
        }
        let mut position = translate(rect, from, to);
        if self.tiled.contains_key(window) {
            return;
        }
        let mut size = rect.size;
        for (_, vertical, saved, length) in self
            .shell
            .axis_restore
            .iter_mut()
            .filter(|(w, ..)| w == window)
        {
            let mut old = rect;
            if *vertical {
                old.loc.y = *saved;
                old.size.h = *length;
            } else {
                old.loc.x = *saved;
                old.size.w = *length;
            }
            let moved = translate(old, from, to);
            if *vertical {
                *saved = moved.y;
                position.y = to.work.loc.y;
                size.h = to.work.size.h;
            } else {
                *saved = moved.x;
                position.x = to.work.loc.x;
                size.w = to.work.size.w;
            }
        }
        self.set_window_position(window, position);
        if let Some(top) = window.toplevel() {
            let limits = SizeLimits::current(top);
            if size != rect.size {
                top.with_pending_state(|s| s.size = limits.restore(size));
            }
            self.queue_work_area(window, to.work);
            if top.is_initial_configure_sent() {
                top.send_pending_configure();
            }
        }
    }
}
