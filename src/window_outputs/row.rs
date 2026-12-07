//! Apply a saved native arrangement while preserving output-local window positions.
use super::*;
use crate::presentation::Host;

impl Smallvil {
    pub(crate) fn apply_output_settings(&mut self) -> bool {
        if !self.shell.apply_settings_reply() {
            return false;
        }
        self.arrange_native_outputs(None);
        true
    }

    pub(crate) fn arrange_native_outputs(&mut self, resized: Option<(&Output, Area)>) {
        use strata_shell::native_display::placement::{MonitorRect, profile_key, resolve};
        if self.output_hosts.len() < 2 {
            return;
        }
        let heads: Vec<_> = self
            .output_hosts
            .iter()
            .map(|(output, host)| {
                debug_assert!(matches!(host, Host::Kms(..)));
                (
                    output.clone(),
                    output.name(),
                    self.space.output_geometry(output).unwrap(),
                )
            })
            .collect();
        let rects: Vec<_> = heads
            .iter()
            .map(|(_, name, area)| MonitorRect {
                name,
                origin: [area.loc.x, area.loc.y],
                size: [area.size.w, area.size.h],
            })
            .collect();
        let key = profile_key(rects.iter().map(|r| r.name));
        let origins = self
            .shell
            .config
            .native_layouts
            .get(&key)
            .and_then(|links| resolve(links, &rects))
            .unwrap_or_else(|| {
                let mut x = 0;
                rects
                    .iter()
                    .map(|r| {
                        let origin = [x, 0];
                        x += r.size[0];
                        origin
                    })
                    .collect()
            });
        let shifts: Vec<_> = heads
            .into_iter()
            .zip(origins)
            .map(|((output, _, current), [x, y])| {
                let before = resized
                    .filter(|(o, _)| *o == &output)
                    .map_or(current, |(_, area)| area);
                (output, before, Point::from((x, y)) - before.loc)
            })
            .collect();
        if shifts.iter().all(|(_, _, delta)| *delta == (0, 0).into()) {
            return;
        }

        let shift = |rect| {
            select_output(rect, shifts.iter().map(|(_, area, delta)| (*delta, *area)))
                .unwrap_or_default()
        };
        let movement = |window: &Window, position| {
            shifts
                .iter()
                .find(|(o, _, _)| {
                    self.shell
                        .fullscreen_restore
                        .get(window)
                        .is_some_and(|p| &p.output == o)
                })
                .map(|(_, _, delta)| *delta)
                .unwrap_or_else(|| shift(Area::new(position, window.geometry().size)))
        };
        let moves: Vec<_> = self
            .space
            .elements()
            .filter_map(|window| {
                let pos = self.space.element_location(window)?;
                let delta = movement(window, pos);
                (delta != (0, 0).into()).then(|| (window.clone(), pos + delta))
            })
            .collect();
        for (window, position) in self
            .shell
            .parked
            .iter_mut()
            .chain(&mut self.shell.minimized)
            .flatten()
        {
            *position += movement(window, *position);
        }
        for (window, position) in moves {
            self.space.relocate_element(&window, position);
        }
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
            rect.loc += shift(*rect);
        }
        if let Some(pointer) = self.seat.get_pointer() {
            let pos = pointer.current_location();
            let delta = shift(Area::new(pos.to_i32_floor(), (1, 1).into()));
            pointer.set_location(pos + delta.to_f64());
        }
        for (output, before, delta) in shifts {
            if delta != (0, 0).into() {
                let origin = before.loc + delta;
                output.change_current_state(None, None, None, Some(origin));
                self.space.map_output(&output, origin);
            }
        }
        self.redraw_outputs();
    }
}
