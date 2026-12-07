//! Distribute per-output raster preferences on the Wayland dispatch thread.
use super::notify_state;
use crate::{Smallvil, window_outputs::select_output};
use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point, Rectangle},
};
use std::{cell::Cell, collections::HashSet};

type Area = Rectangle<i32, Logical>;

#[derive(Default)]
pub(crate) struct Preferences {
    sole_scale: Option<f64>,
    // Reuse the allocation for the current set of mapped outputs across frame callbacks.
    heads: Vec<(Output, Area, f64)>,
}

struct WindowScale(Cell<f64>);

impl Smallvil {
    pub(crate) fn refresh_window_scales(&mut self, scale_changed: bool) {
        let sole = self.sole_output_scale();
        let all = scale_changed || sole != self.surface_scales.sole_scale;
        self.surface_scales.sole_scale = sole;
        if let Some(scale) = sole {
            if all {
                self.surface_scales.heads.clear();
                self.output_scale = scale;
                for surface in self.compositor_state.surfaces() {
                    super::notify(surface, scale);
                }
            }
            return;
        }
        let heads = &mut self.surface_scales.heads;
        heads.clear();
        if !all && self.space.elements().len() == 0 {
            return;
        }
        heads.extend(self.space.outputs().filter(|o| !self.offline_outputs.contains(o)).filter_map(|output| {
            let area = self.space.output_geometry(output)?;
            Some((
                output.clone(),
                area,
                output.current_scale().fractional_scale(),
            ))
        }));

        if heads.is_empty() {
            return;
        }

        let mut visited = HashSet::new();
        let mut publish = |window: &Window, position: Point<i32, Logical>| {
            let assigned = self
                .shell
                .fullscreen_restore
                .get(window)
                .and_then(|p| heads.iter().find(|(output, _, _)| output == &p.output));
            let scale = assigned.map(|(_, _, scale)| *scale).or_else(|| {
                let rect = Area::new(position, window.geometry().size);
                select_output(rect, heads.iter().map(|(_, area, scale)| (*scale, *area)))
            });
            let Some(scale) = scale else { return };
            window
                .user_data()
                .insert_if_missing(|| WindowScale(Cell::new(0.)));
            let last = &window.user_data().get::<WindowScale>().unwrap().0;
            if last.replace(scale) != scale || all {
                window.with_surfaces(|surface, states| {
                    notify_state(surface, states, scale);
                    if all {
                        visited.insert(surface.clone());
                    }
                });
            }
        };
        for (window, position) in self.space.elements_with_locations() {
            publish(window, position);
        }
        if all {
            for (window, position) in self
                .shell
                .parked
                .iter()
                .chain(&self.shell.minimized)
                .flatten()
            {
                publish(window, *position);
            }
            // Lock, cursor, pending popup and roleless surfaces also receive output-scale changes.
            for surface in self.compositor_state.surfaces() {
                if !visited.contains(surface) {
                    let scale = self
                        .surface_output_scale(surface)
                        .unwrap_or(self.output_scale);
                    super::notify(surface, scale);
                }
            }
        }
    }
}
