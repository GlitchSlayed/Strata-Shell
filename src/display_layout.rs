//! Stage changes in the logical coordinates advertised by the active display server.
use crate::vrr::{self, AppliedLayout, State};
use gio::prelude::*;
#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub id: String,
    pub w: i32,
    pub h: i32,
    pub hz: f64,
    pub scales: Vec<f64>,
    pub preferred: f64,
    pub variable: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub id: String,
    pub label: String,
    pub modes: Vec<Mode>,
    pub mode: usize,
    pub scale: f64,
    pub native_scale_120: Option<u32>,
    pub transform: u32,
    pub x: i32,
    pub y: i32,
    pub enabled: bool,
    pub primary: bool,
}
#[derive(Clone, Debug)]
pub struct Layout {
    pub serial: u32,
    pub monitors: Vec<Monitor>,
    pub mirrored: bool,
    pub native: Option<strata_shell::native_display::monitors::Session>,
    physical_units: bool,
    global_scale: bool,
}
#[derive(Clone, Copy)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Monitor {
    pub fn extent(&self, physical: bool) -> (i32, i32) {
        let m = &self.modes[self.mode];
        let scale = if physical { 1. } else { self.scale };
        let (w, h) = if self.transform % 2 == 0 {
            (m.w, m.h)
        } else {
            (m.h, m.w)
        };
        (
            (w as f64 / scale).round() as i32,
            (h as f64 / scale).round() as i32,
        )
    }
}
impl Layout {
    fn from_state(s: &State) -> Result<Self, String> {
        let mut monitors = Vec::new();
        for (id, modes, props) in &s.1 {
            if vrr::flag(props, "is-for-lease") || modes.is_empty() {
                continue;
            }
            let layout = s.2.iter().find(|l| l.5.contains(id));
            let current = modes
                .iter()
                .position(|m| vrr::flag(&m.6, "is-current"))
                .or_else(|| modes.iter().position(|m| vrr::flag(&m.6, "is-preferred")))
                .unwrap_or(0);
            monitors.push(Monitor {
                id: id.0.clone(),
                label: props
                    .get("display-name")
                    .and_then(|v| v.str())
                    .unwrap_or(&id.0)
                    .to_owned(),
                mode: current,
                native_scale_120: None,
                scale: layout.map_or(modes[current].4, |l| l.2),
                transform: layout.map_or(0, |l| l.3),
                x: layout.map_or(0, |l| l.0),
                y: layout.map_or(0, |l| l.1),
                enabled: layout.is_some(),
                primary: layout.is_some_and(|l| l.4 && l.5.first() == Some(id)),
                modes: modes
                    .iter()
                    .map(|m| Mode {
                        id: m.0.clone(),
                        w: m.1,
                        h: m.2,
                        hz: m.3,
                        preferred: m.4,
                        scales: m.5.clone(),
                        variable: m.6.get("refresh-rate-mode").and_then(|v| v.str())
                            == Some("variable"),
                    })
                    .collect(),
            });
        }
        if s.2.iter().any(|l| l.5.len() > 1) && s.2.len() > 1 {
            return Err("This mixed mirror and extended arrangement is managed by the host".into());
        }
        if monitors.is_empty() {
            return Err("No configurable monitors".into());
        }
        Ok(Self {
            serial: s.0,
            monitors,
            mirrored: s.2.iter().any(|l| l.5.len() > 1),
            native: None,
            physical_units: s.3.get("layout-mode").and_then(|v| v.get::<u32>()) == Some(2),
            global_scale: vrr::flag(&s.3, "global-scale-required"),
        })
    }
    pub fn load() -> Result<Self, String> {
        if let Some(session) = strata_shell::native_display::monitors::Session::load()? {
            let monitors = session
                .heads
                .iter()
                .enumerate()
                .map(|(index, head)| {
                    let id = head.connectors[0].clone();
                    let [w, h] = head.pixels;
                    let mode = Mode {
                        id: format!("{w}x{h}"),
                        w,
                        h,
                        hz: f64::from(head.refresh_mhz) / 1000.,
                        scales: Vec::new(),
                        preferred: 1.,
                        variable: false,
                    };
                    Monitor {
                        id,
                        label: head.connectors.join(" + "),
                        modes: vec![mode],
                        mode: 0,
                        native_scale_120: session.scale_override(index),
                        scale: strata_shell::native_display::scale::factor(session.scale_override(index).unwrap_or_else(|| session.inherited_scale(index))),
                        transform: 0,
                        x: head.origin[0],
                        y: head.origin[1],
                        enabled: true,
                        primary: index == 0,
                    }
                })
                .collect();
            return Ok(Self {
                serial: 0,
                monitors,
                mirrored: false,
                native: Some(session),
                physical_units: false,
                global_scale: false,
            });
        }
        Self::from_state(&vrr::state(&vrr::connection()?)?)
    }
    pub fn set_resolution(
        &mut self,
        index: usize,
        (width, height): (i32, i32),
    ) -> Result<(), String> {
        let original = self.clone();
        let monitor = &mut self.monitors[index];
        let old = &monitor.modes[monitor.mode];
        let mode = monitor
            .modes
            .iter()
            .enumerate()
            .filter(|(_, mode)| (mode.w, mode.h) == (width, height))
            .min_by_key(|(_, mode)| {
                (
                    mode.variable != old.variable,
                    ((mode.hz - old.hz).abs() * 100.).round() as i32,
                )
            })
            .map(|(i, _)| i)
            .ok_or("This resolution is unavailable on the selected monitor")?;
        let previous = (monitor.mode, monitor.scale);
        monitor.mode = mode;
        if !monitor.modes[mode].scales.contains(&monitor.scale) {
            monitor.scale = monitor.modes[mode].preferred;
        }
        if self.mirrored {
            if let Err(error) = self.mirror_at(index, Some((width, height))) {
                (self.monitors[index].mode, self.monitors[index].scale) = previous;
                return Err(error);
            }
        } else {
            self.reflow_from(&original);
        }
        Ok(())
    }

    pub fn set_scale(&mut self, index: usize, scale: f64) -> Result<(), String> {
        let shared = self.mirrored || self.global_scale;
        let affected = |i: usize, m: &Monitor| if shared { m.enabled } else { i == index };
        if self.monitors.iter().enumerate().any(|(i, monitor)| {
            affected(i, monitor) && !monitor.modes[monitor.mode].scales.contains(&scale)
        }) {
            return Err("This scale is unavailable on the selected monitors".into());
        }
        let original = self.clone();
        for (i, monitor) in self.monitors.iter_mut().enumerate() {
            if affected(i, monitor) {
                monitor.scale = scale;
            }
        }
        self.reflow_from(&original);
        Ok(())
    }
    pub fn set_native_scale(&mut self, index: usize, units: Option<u32>) -> Result<(), String> {
        use strata_shell::native_display::{placement, scale};
        let session = self.native.as_ref().ok_or("Native output required")?;
        if units.is_some_and(|n| !scale::RANGE.contains(&n)) {
            return Err("Display scale must be between 50% and 400%".into());
        }
        let mut rects: Vec<_> = self.monitors.iter().enumerate().map(|(i, monitor)| {
            placement::MonitorRect {
                name: &monitor.id,
                origin: [monitor.x, monitor.y],
                size: self.extent(i).into(),
            }
        }).collect();
        let profile = placement::capture(&rects).ok_or("Connect the monitor edges before changing scale")?;
        let effective = units.unwrap_or_else(|| session.inherited_scale(index));
        rects[index].size = scale::logical_size(session.heads[index].pixels, effective);
        let origins = placement::resolve(&profile, &rects).ok_or("This scale would overlap another monitor")?;
        self.monitors[index].scale = scale::factor(effective);
        self.monitors[index].native_scale_120 = units;
        for (monitor, [x, y]) in self.monitors.iter_mut().zip(origins) {
            (monitor.x, monitor.y) = (x, y);
        }
        Ok(())
    }

    pub fn set_orientation(&mut self, index: usize, transform: u32) -> Result<(), String> {
        if transform > 7 || !self.monitors[index].enabled {
            return Err("Choose a supported orientation for an enabled display".into());
        }
        let original = self.clone();
        for (i, monitor) in self.monitors.iter_mut().enumerate() {
            if i == index || (self.mirrored && monitor.enabled) {
                monitor.transform = transform;
            }
        }
        self.reflow_from(&original);
        Ok(())
    }

    pub fn extent(&self, i: usize) -> (i32, i32) {
        if let Some(session) = &self.native {
            if self.monitors[i].native_scale_120 == session.scale_override(i) {
                return session.heads[i].size.into();
            }
            let units = self.monitors[i].native_scale_120.unwrap_or_else(|| session.inherited_scale(i));
            return strata_shell::native_display::scale::logical_size(session.heads[i].pixels, units).into();
        }
        self.monitors[i].extent(self.physical_units)
    }
    pub fn enabled(&self) -> impl Iterator<Item = usize> + '_ {
        self.monitors
            .iter()
            .enumerate()
            .filter(|(_, m)| m.enabled)
            .map(|(i, _)| i)
    }
    pub fn bounds(&self) -> (i32, i32, i32, i32) {
        self.enabled()
            .map(|i| {
                let m = &self.monitors[i];
                let (w, h) = self.extent(i);
                (m.x, m.y, m.x + w, m.y + h)
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
            .unwrap_or((0, 0, 1, 1))
    }
    pub fn row(&mut self) {
        let mut x = 0;
        for m in self.monitors.iter_mut().filter(|m| m.enabled) {
            m.x = x;
            m.y = 0;
            x += m.extent(self.physical_units).0;
        }
    }
    fn touching(&self, i: usize, j: usize) -> (bool, bool) {
        let (a, b) = (&self.monitors[i], &self.monitors[j]);
        let (w, h) = self.extent(i);
        let (v, k) = self.extent(j);
        let dx = (a.x + w).min(b.x + v) - a.x.max(b.x);
        let dy = (a.y + h).min(b.y + k) - a.y.max(b.y);
        (dx > 0 && dy > 0, (dx == 0 && dy > 0) || (dy == 0 && dx > 0))
    }
    fn connected(&self) -> bool {
        let Some(first) = self.enabled().next() else {
            return false;
        };
        let mut seen = vec![first];
        let mut i = 0;
        while i < seen.len() {
            for n in self.enabled() {
                if !seen.contains(&n) && self.touching(seen[i], n).1 {
                    seen.push(n);
                }
            }
            i += 1;
        }
        seen.len() == self.enabled().count()
            && self
                .enabled()
                .all(|a| self.enabled().all(|b| a == b || !self.touching(a, b).0))
    }
    pub fn position_beside(&self, i: usize, anchor: usize, side: Side) -> (i32, i32) {
        let (w, h) = self.extent(i);
        let (aw, ah) = self.extent(anchor);
        let (x, y) = (self.monitors[anchor].x, self.monitors[anchor].y);
        match side {
            Side::Left => (x - w, y),
            Side::Right => (x + aw, y),
            Side::Above => (x, y - h),
            Side::Below => (x, y + ah),
        }
    }

    /// Align the leading edges, keeping the entire extended desktop connected.
    pub fn place_beside(&mut self, i: usize, anchor: usize, side: Side) -> Result<(), String> {
        if self.mirrored
            || i == anchor
            || !self.monitors[i].enabled
            || !self.monitors[anchor].enabled
        {
            return Err("Choose two enabled displays in an extended arrangement".into());
        }
        let old = (self.monitors[i].x, self.monitors[i].y);
        (self.monitors[i].x, self.monitors[i].y) = self.position_beside(i, anchor, side);
        if self.connected() {
            Ok(())
        } else {
            (self.monitors[i].x, self.monitors[i].y) = old;
            Err("That position would overlap or disconnect another display".into())
        }
    }

    pub fn snap(&mut self, i: usize, x: i32, y: i32) {
        if self.mirrored || self.enabled().count() < 2 {
            return;
        }
        let (w, h) = self.extent(i);
        let mut candidates = Vec::new();
        let align = |p: i32, first: i32, second: i32| {
            [first, second]
                .into_iter()
                .min_by_key(|q| p.abs_diff(*q))
                .filter(|q| p.abs_diff(*q) <= 32)
                .unwrap_or(p)
        };
        for j in self.enabled().filter(|j| *j != i) {
            let m = &self.monitors[j];
            let (v, k) = self.extent(j);
            for left in [m.x - w, m.x + v] {
                for top in [
                    align(y, m.y, m.y + k - h).clamp(m.y - h + 1, m.y + k - 1),
                    m.y,
                    m.y + k - h,
                ] {
                    candidates.push((left, top));
                }
            }
            for top in [m.y - h, m.y + k] {
                for left in [
                    align(x, m.x, m.x + v - w).clamp(m.x - w + 1, m.x + v - 1),
                    m.x,
                    m.x + v - w,
                ] {
                    candidates.push((left, top));
                }
            }
        }
        candidates.sort_by_key(|(a, b)| {
            let dx = i64::from(*a) - i64::from(x);
            let dy = i64::from(*b) - i64::from(y);
            dx * dx + dy * dy
        });
        let old = (self.monitors[i].x, self.monitors[i].y);
        for (left, top) in candidates {
            self.monitors[i].x = left;
            self.monitors[i].y = top;
            if self.connected() {
                return;
            }
        }
        (self.monitors[i].x, self.monitors[i].y) = old;
    }
    pub fn mirror(&mut self, reference: usize) -> Result<(), String> {
        self.mirror_at(reference, None)
    }
    fn mirror_at(
        &mut self,
        reference: usize,
        resolution: Option<(i32, i32)>,
    ) -> Result<(), String> {
        if self.enabled().count() < 2 {
            return Err("Enable two monitors to mirror them".into());
        }
        let r = &self.monitors[reference];
        let current = &r.modes[r.mode];
        let mut choices = r
            .modes
            .iter()
            .filter(|mode| resolution.is_none_or(|size| size == (mode.w, mode.h)))
            .collect::<Vec<_>>();
        choices.sort_by_key(|m| {
            (
                m.w != current.w || m.h != current.h,
                -i64::from(m.w) * i64::from(m.h),
            )
        });
        let plan = choices
            .into_iter()
            .find_map(|m| {
                let mut scales = m.scales.clone();
                scales.sort_by(|a, b| (a - r.scale).abs().total_cmp(&(b - r.scale).abs()));
                scales.into_iter().find_map(|scale| {
                    let modes = self
                        .enabled()
                        .map(|i| {
                            let monitor = &self.monitors[i];
                            monitor
                                .modes
                                .iter()
                                .enumerate()
                                .filter(|(_, n)| {
                                    n.w == m.w && n.h == m.h && n.scales.contains(&scale)
                                })
                                .min_by_key(|(j, n)| {
                                    (
                                        *j != monitor.mode,
                                        n.variable,
                                        (n.hz - m.hz).abs().round() as i32,
                                    )
                                })
                                .map(|(j, _)| (i, j))
                        })
                        .collect::<Option<Vec<_>>>()?;
                    Some((scale, modes))
                })
            })
            .ok_or("These monitors have no shared resolution and scale")?;
        let transform = r.transform;
        for (i, mode) in plan.1 {
            let m = &mut self.monitors[i];
            m.mode = mode;
            m.scale = plan.0;
            m.x = 0;
            m.y = 0;
            m.transform = transform;
        }
        self.mirrored = true;
        Ok(())
    }
    /// Follow existing shared edges outward from the primary monitor after a size change.
    fn reflow_from(&mut self, old: &Self) {
        if self.mirrored || self.connected() {
            return;
        }
        let Some(root) = self
            .enabled()
            .find(|&i| self.monitors[i].primary)
            .or_else(|| self.enabled().next())
        else {
            return;
        };
        let mut placed = vec![root];
        let mut next = 0;
        while next < placed.len() {
            let a = placed[next];
            next += 1;
            for b in 0..self.monitors.len() {
                if !self.monitors[b].enabled || placed.contains(&b) || !old.touching(a, b).1 {
                    continue;
                }
                let (oa, ob) = (&old.monitors[a], &old.monitors[b]);
                let (ow, oh) = old.extent(a);
                let (bw, bh) = old.extent(b);
                let (w, h) = self.extent(a);
                let (v, k) = self.extent(b);
                let (x, y) = (self.monitors[a].x, self.monitors[a].y);
                // Preserve aligned far edges and otherwise keep the original offset within the shared edge.
                let offset = |d: i32, old_a, old_b, a: i32, b: i32| {
                    if d != 0 && d + old_b == old_a {
                        a - b
                    } else {
                        d.clamp(1 - b, a - 1)
                    }
                };
                let position = if oa.x + ow == ob.x || ob.x + bw == oa.x {
                    (
                        if ob.x > oa.x { x + w } else { x - v },
                        y + offset(ob.y - oa.y, oh, bh, h, k),
                    )
                } else {
                    (
                        x + offset(ob.x - oa.x, ow, bw, w, v),
                        if ob.y > oa.y { y + h } else { y - k },
                    )
                };
                (self.monitors[b].x, self.monitors[b].y) = position;
                placed.push(b);
            }
        }
        self.reflow();
    }

    pub fn reflow(&mut self) {
        if !self.mirrored && !self.connected() {
            self.row();
        }
    }
    pub fn apply(&self) -> Result<(), String> {
        if let Some(session) = &self.native {
            let origins: Vec<_> = self.monitors.iter().map(|m| [m.x, m.y]).collect();
            let scales = self.monitors.iter().map(|m| m.native_scale_120).collect::<Vec<_>>();
            return session.apply_scaled(&origins, &scales);
        }
        let bus = vrr::connection()?;
        let state = vrr::state(&bus)?;
        if state.0 != self.serial {
            return Err("The monitors changed. Reopen the arrangement before applying.".into());
        }
        let ids = self.enabled().collect::<Vec<_>>();
        if ids.is_empty() || (!self.mirrored && !self.connected()) {
            return Err("Arrange enabled monitors so their edges touch".into());
        }
        if self.global_scale
            && ids
                .iter()
                .any(|i| self.monitors[*i].scale != self.monitors[ids[0]].scale)
        {
            return Err("This host requires the same scale on every monitor".into());
        }
        let (left, top, _, _) = self.bounds();
        let mut layout: Vec<AppliedLayout> = Vec::new();
        for i in ids {
            let m = &self.monitors[i];
            let mode = &m.modes[m.mode];
            let original = state
                .1
                .iter()
                .find(|o| o.0.0 == m.id)
                .ok_or("Output disconnected")?;
            let entry = (
                m.id.clone(),
                mode.id.clone(),
                vrr::monitor_properties(&original.2),
            );
            if self.mirrored && !layout.is_empty() {
                layout[0].5.push(entry);
            } else {
                layout.push((
                    m.x - left,
                    m.y - top,
                    m.scale,
                    m.transform,
                    m.primary || self.mirrored,
                    vec![entry],
                ));
            }
        }
        for method in [0u32, 2] {
            vrr::call(
                &bus,
                "ApplyMonitorsConfig",
                Some(&(state.0, method, &layout, vrr::global_properties(&state)).to_variant()),
            )?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> Layout {
        let monitor = Monitor {
            id: "DP-1".into(),
            label: "A".into(),
            x: 0,
            y: 0,
            primary: true,
            enabled: true,
            transform: 0,
            mode: 0,
            scale: 1.,
            native_scale_120: None,
            modes: vec![Mode {
                id: "1080".into(),
                w: 1920,
                h: 1080,
                hz: 60.,
                scales: vec![1., 1.25],
                preferred: 1.,
                variable: false,
            }],
        };
        let mut other = monitor.clone();
        other.id = "HDMI-1".into();
        other.x = 1920;
        other.primary = false;
        Layout {
            serial: 1,
            monitors: vec![monitor, other],
            mirrored: false,
            native: None,
            physical_units: false,
            global_scale: false,
        }
    }
    #[test]
    fn rejected_shared_changes_leave_every_monitor_unchanged() {
        let mut layout = pair();
        layout.monitors[1].modes[0].scales = vec![1.];
        let mut extra = layout.monitors[0].modes[0].clone();
        extra.w = 1280;
        layout.monitors[0].modes.push(extra);
        layout.mirror(0).unwrap();
        let before = layout.monitors.clone();
        assert!(layout.set_resolution(0, (1280, 1080)).is_err());
        assert_eq!(layout.monitors, before);
        assert!(layout.set_scale(0, 1.25).is_err());
        assert_eq!(layout.monitors, before);
    }
    #[test]
    fn changing_scale_keeps_a_vertical_stack_and_its_right_alignment() {
        let mut l = pair();
        l.monitors[1].x = 384;
        l.monitors[1].scale = 1.25;
        l.monitors[1].y = 1080;
        l.set_scale(0, 1.25).unwrap();
        assert_eq!((l.monitors[1].x, l.monitors[1].y), (0, 864));
        assert!(l.connected());
    }
    #[test]
    fn rotation_updates_attached_edges_and_the_entire_mirror_group() {
        let mut l = pair();
        l.set_orientation(0, 1).unwrap();
        assert_eq!(l.monitors[1].x, 1080);
        l.mirror(0).unwrap();
        l.set_orientation(1, 3).unwrap();
        assert!(l.monitors.iter().all(|m| m.transform == 3));
        assert!(l.set_orientation(1, 8).is_err());
    }
    #[test]
    fn relative_placement_uses_rotated_logical_sizes_and_rolls_back_collisions() {
        let mut l = pair();
        l.monitors[1].scale = 1.25;
        l.monitors[1].transform = 1;
        l.place_beside(1, 0, Side::Above).unwrap();
        assert_eq!((l.monitors[1].x, l.monitors[1].y), (0, -1536));
        let mut third = l.monitors[0].clone();
        third.x = 1920;
        l.monitors.push(third);
        let before = l.monitors.clone();
        assert!(l.place_beside(1, 0, Side::Right).is_err());
        assert_eq!(l.monitors, before);
    }
    #[test]
    fn drag_snaps_edges_and_aligns_nearby_corners_at_fractional_scale() {
        let mut l = pair();
        l.monitors[1].scale = 1.25;
        l.snap(1, -1528, 12);
        assert_eq!((l.monitors[1].x, l.monitors[1].y), (-1536, 0));
        l.snap(1, 77, 1090);
        assert_eq!((l.monitors[1].x, l.monitors[1].y), (77, 1080));
        assert!(l.connected());
    }
    #[test]
    fn mirror_selects_a_shared_resolution_scale_and_preserves_rate() {
        let mut l = pair();
        l.monitors[0].modes[0].w = 2560;
        l.monitors[0].scale = 1.25;
        let mut second = l.monitors[1].modes[0].clone();
        second.scales = vec![1.];
        second.hz = 120.;
        l.monitors[0].modes.push(second);
        l.mirror(0).unwrap();
        assert_eq!((l.monitors[0].mode, l.monitors[0].scale), (1, 1.));
        assert_eq!(l.monitors[1].mode, 0);
        assert_eq!(l.monitors[1].x, 0);
        l.mirrored = false;
        l.row();
        assert_eq!(l.monitors[1].x, 1920);
        l.monitors[1].modes[0].w = 800;
        assert!(l.mirror(0).is_err());
    }
}
