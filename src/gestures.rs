//! Overview, workspace and application-page navigation from directional swipes.
use crate::Smallvil;
use std::{
    collections::{BTreeMap, VecDeque},
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Default)]
struct Swipe {
    origin: Option<usize>,
    width: f64,
    delta: (f64, f64),
    vertical: Option<bool>,
    history: VecDeque<(u32, f64)>,
    touch_height: Option<f64>,
}
impl Swipe {
    fn update(&mut self, x: f64, y: f64, time: u32) {
        self.delta.0 += x;
        self.delta.1 += y;
        let (dx, dy) = self.delta;
        if self.vertical.is_none() && dx.hypot(dy) >= 16. {
            self.vertical = Some(dy.abs() >= dx.abs());
        }
        if let Some(vertical) = self.vertical {
            let distance = if vertical { dy } else { dx };
            self.trim_history(time);
            if let Some(last) = self.history.back_mut().filter(|last| last.0 == time) {
                last.1 = distance;
            } else {
                self.history.push_back((time, distance));
            }
        }
    }
    fn trim_history(&mut self, time: u32) {
        while self
            .history
            .front()
            .is_some_and(|(t, _)| time.wrapping_sub(*t) > 150)
        {
            self.history.pop_front();
        }
    }
    fn release_velocity(&mut self, time: u32) -> f64 {
        self.trim_history(time);
        match (self.history.front(), self.history.back()) {
            (Some((begin, first)), Some((end, last))) if begin != end => {
                (last - first) / end.wrapping_sub(*begin) as f64
            }
            _ => 0.,
        }
    }
    fn finish(&self, velocity: f64) -> Option<Step> {
        let vertical = self.vertical?;
        let (distance, extent) = if vertical {
            (self.delta.1, self.touch_height.unwrap_or(300.))
        } else {
            (self.delta.0, self.width)
        };
        let progress = (distance / extent).clamp(-1., 1.);
        // Project the release onto the adjacent snap points, as in GNOME's SwipeTracker.
        let (threshold, friction) = if self.touch_height.is_some() {
            (0.3, 0.998)
        } else {
            (0.6, 0.997)
        };
        let speed = velocity.abs();
        let destination = if speed < threshold {
            progress.round()
        } else {
            let slope = friction / (1. - friction) / 1000.;
            let excess = (speed - 2.).max(0.);
            let projected = (progress
                + velocity.signum() * (speed * slope + 0.35 * excess * excess))
                .clamp(-1., 1.);
            if projected * velocity > 0. {
                projected.signum()
            } else {
                projected.round()
            }
        };
        if destination == 0. {
            return None;
        }
        Some(match (vertical, destination < 0.) {
            (true, true) => Step::Up,
            (true, false) => Step::Down,
            (false, true) => Step::Left,
            (false, false) => Step::Right,
        })
    }
}
struct Settle {
    start: Instant,
    origin: usize,
    offset: f64,
    step: isize,
    duration: f64,
}
#[derive(Clone, Copy)]
pub struct WorkspaceMotion {
    from: f64,
    to: f64,
    clock: Option<(Instant, f64)>,
}
impl WorkspaceMotion {
    pub fn sample(self, now: Instant) -> Option<f64> {
        if let Some((start, duration)) = self.clock {
            let left =
                (1. - now.saturating_duration_since(start).as_secs_f64() / duration).clamp(0., 1.);
            let p = self.to + (self.from - self.to) * left.powi(3);
            ((p - self.to).abs() > 0.0001).then_some(p)
        } else {
            Some(self.from)
        }
    }
    pub fn moving(self, now: Instant) -> bool {
        self.clock.is_some() && self.sample(now).is_some()
    }
}
#[derive(Default)]
pub struct Navigation {
    swipe: Option<Swipe>,
    settle: Option<Settle>,
    touches: BTreeMap<i32, (f64, f64)>,
    tracking_touch: bool,
    pub claimed_touch: bool,
    grid_wheel: GridWheel,
    scrolling: f64,
    last_scroll: Option<u32>,
    scroll_committed: bool,
}
#[derive(Default)]
struct GridWheel {
    accumulated: f64,
    last_event: Option<u32>,
    last_page: Option<u32>,
}
impl GridWheel {
    fn step(&mut self, vertical: f64, horizontal: f64, rtl: bool, time: u32) -> Option<Step> {
        let delta = if vertical != 0. { vertical } else if rtl { -horizontal } else { horizontal };
        if delta == 0. || self.last_page.is_some_and(|t| time.wrapping_sub(t) < 150) {
            return None;
        }
        if self.last_event.is_none_or(|t| time.wrapping_sub(t) > 180) {
            self.accumulated = 0.;
        }
        self.last_event = Some(time);
        self.accumulated += delta;
        if self.accumulated.abs() < 120. {
            return None;
        }
        let forward = self.accumulated > 0.;
        self.accumulated = 0.;
        self.last_page = Some(time);
        Some(if forward { Step::Left } else { Step::Right })
    }
}
impl Navigation {
    pub fn grid_wheel(&mut self, vertical: f64, horizontal: f64, time: u32) -> Option<Step> {
        self.grid_wheel.step(vertical, horizontal, crate::typography::right_to_left(), time)
    }
    pub fn has_contact(&self, slot: i32) -> bool { self.touches.contains_key(&slot) }
    pub fn no_contacts(&self) -> bool {
        self.touches.is_empty()
    }
    pub fn begin(&mut self, fingers: u32, origin: Option<usize>, width: f64) {
        self.settle = None;
        self.swipe = (fingers >= 3).then(|| Swipe {
            origin,
            width: width.max(1.),
            ..Default::default()
        });
    }
    pub fn update(&mut self, dx: f64, dy: f64, time: u32) {
        if let Some(s) = &mut self.swipe {
            s.update(dx, dy, time);
        }
    }
    pub fn end(&mut self, time: u32, cancelled: bool) -> Option<Step> {
        let mut swipe = self.swipe.take()?;
        let preview = swipe
            .origin
            .zip(swipe.vertical)
            .filter(|(_, vertical)| !*vertical)
            .map(|(origin, _)| (origin, (-swipe.delta.0 / swipe.width).clamp(-1., 1.)));
        let release = swipe.release_velocity(time);
        let velocity = -release / swipe.width;
        let result = if cancelled {
            None
        } else {
            swipe.finish(release)
        };
        if let Some((origin, offset)) = preview {
            let step = match result {
                Some(Step::Left) => 1,
                Some(Step::Right) => -1,
                _ => 0,
            };
            let distance = step as f64 - offset;
            let speed = if distance * velocity > 0. {
                velocity.abs()
            } else {
                0.002
            };
            let duration = (distance.abs() / speed * 3.).clamp(100., 400.) / 1000.;
            self.settle = Some(Settle {
                start: Instant::now(),
                origin,
                offset,
                step,
                duration,
            });
        }
        result
    }
    pub fn keyboard_switch(&mut self, origin: usize, target: usize) {
        self.swipe = None;
        self.settle = (origin.abs_diff(target) == 1).then(|| Settle {
            start: Instant::now(),
            origin,
            offset: 0.,
            step: if target > origin { 1 } else { -1 },
            duration: 0.25,
        });
    }
    pub fn workspace_motion(
        &self,
        current: usize,
        count: usize,
        animate: bool,
    ) -> Option<WorkspaceMotion> {
        let limit = count.checked_sub(1)?;
        let clamp = |v: f64| v.clamp(0., limit as f64);
        let to = current as f64;
        let (from, clock) = if let Some(s) = &self.swipe {
            if s.origin != Some(current) || s.vertical != Some(false) {
                return None;
            }
            (clamp(to + (-s.delta.0 / s.width).clamp(-1., 1.)), None)
        } else {
            let s = self.settle.as_ref()?;
            if !animate || current != s.origin.saturating_add_signed(s.step).min(limit) {
                return None;
            }
            (
                clamp(s.origin as f64 + s.offset),
                Some((s.start, s.duration)),
            )
        };
        ((from - to).abs() > 0.0001).then_some(WorkspaceMotion { from, to, clock })
    }
    #[cfg(test)]
    fn workspace_position(
        &self,
        current: usize,
        count: usize,
        now: Instant,
        animate: bool,
    ) -> Option<f64> {
        self.workspace_motion(current, count, animate)?.sample(now)
    }
    pub fn down(&mut self, slot: i32, pos: (f64, f64), origin: Option<usize>, size: (f64, f64)) {
        self.touches.insert(slot, pos);
        if self.touches.len() == 3 && !self.claimed_touch {
            self.claimed_touch = true;
            self.begin(3, origin, size.0);
            if let Some(swipe) = &mut self.swipe {
                swipe.touch_height = Some(size.1.max(1.));
            }
            self.tracking_touch = true;
        }
        if self.touches.len() > 3 {
            self.swipe = None;
            self.tracking_touch = false;
        }
    }
    pub fn motion(&mut self, slot: i32, pos: (f64, f64), time: u32) {
        let Some(contact) = self.touches.get_mut(&slot) else {
            return;
        };
        let old = std::mem::replace(contact, pos);
        if self.tracking_touch {
            self.update((pos.0 - old.0) / 3., (pos.1 - old.1) / 3., time);
        }
    }
    pub fn up(&mut self, slot: i32, time: u32) -> Option<Step> {
        self.touches.remove(&slot)?;
        if self.touches.is_empty() {
            self.claimed_touch = false;
        }
        if std::mem::take(&mut self.tracking_touch) {
            self.end(time, false)
        } else {
            None
        }
    }
    pub fn scroll(&mut self, amount: f64, time: u32, wheel: bool) -> Option<Step> {
        if self
            .last_scroll
            .is_none_or(|old| time.wrapping_sub(old) > 180)
            || amount == 0.
        {
            self.scrolling = 0.;
            self.scroll_committed = false;
        }
        self.last_scroll = Some(time);
        self.scrolling += amount;
        if self.scroll_committed || self.scrolling.abs() < if wheel { 120. } else { 45. } {
            return None;
        }
        let forward = self.scrolling > 0.;
        self.scrolling = 0.;
        self.scroll_committed = !wheel;
        Some(if forward { Step::Left } else { Step::Right })
    }
}
impl Smallvil {
    fn navigation_blocked(&self) -> bool {
        self.shell.app_menu.is_some()
            || self.lock.active
            || self.shell.capture_ui.is_some()
            || self.shell.calendar_open
            || self.shell.quick_open
            || self.shell.run_dialog.is_some()
            || self.shell.window_menu.is_some()
            || self.shell.switcher.is_some()
            || self.adjustment.is_some()
    }
    pub fn swipe_workspace(&self) -> Option<usize> {
        (!self.navigation_blocked() && !self.shell.overview && !self.shell.screen_keyboard.visible)
            .then_some(self.shell.workspace)
    }
    pub fn navigate_swipe(&mut self, step: Step) {
        let step = if self.shell.overview && self.shell.query.is_empty()
            && crate::typography::right_to_left()
        {
            match step {
                Step::Left => Step::Right,
                Step::Right => Step::Left,
                vertical => vertical,
            }
        } else {
            step
        };
        self.navigate(step);
    }
    pub fn navigate(&mut self, step: Step) {
        if self.navigation_blocked() {
            return;
        }
        self.shell.super_tap = false;
        match step {
            Step::Up | Step::Down => self.shortcut_action(
                if step == Step::Up {
                    "shift-overview-up"
                } else {
                    "shift-overview-down"
                },
                0,
            ),
            _ if self.shell.grid_open && self.shell.overview && self.shell.query.is_empty() => {
                if let Some(g) = self.shell_geometry()
                {
                    let grid =
                        crate::app_grid::Grid::for_view(g.size.w, g.size.h, self.shell.theme.app_grid, self.shell.open_folder.is_some());
                    self.shell.grid_header_focus = false;
                    self.shell.grid_selection = grid.step_page(self.shell.grid_selection, step == Step::Left, self.shell.grid_order.len());
                }
            }
            _ => self.switch_workspace(
                self.shell
                    .workspace
                    .saturating_add_signed(if step == Step::Left { 1 } else { -1 })
                    .min(self.shell.parked.len() - 1),
            ),
        }
        self.shell.invalidate_overlay();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_wheel_handles_partial_ticks_diagonals_rtl_and_bursts() {
        let mut wheel = GridWheel::default();
        assert_eq!(wheel.step(60., -120., true, 0), None);
        assert_eq!(wheel.step(60., -120., true, 10), Some(Step::Left));
        assert_eq!(wheel.step(120., 0., false, 159), None);
        assert_eq!(wheel.step(0., 120., true, 160), Some(Step::Right));
        assert_eq!(wheel.step(-120., 0., true, 310), Some(Step::Right));
    }
    #[test]
    fn workspace_progress_tracks_reversals_clamps_edges_and_settles() {
        let mut n = Navigation::default();
        n.begin(3, Some(1), 400.);
        n.update(-100., 0., 10);
        assert_eq!(n.workspace_position(1, 4, Instant::now(), true), Some(1.25));
        n.update(200., 0., 20);
        assert_eq!(n.workspace_position(1, 4, Instant::now(), true), Some(0.75));
        assert_eq!(n.end(30, true), None);
        let start = n.settle.as_ref().unwrap().start;
        assert_eq!(n.workspace_position(1, 4, start, true), Some(0.75));
        assert_eq!(
            n.workspace_position(1, 4, start + std::time::Duration::from_secs(1), true),
            None
        );
        n.begin(3, Some(0), 800.);
        n.update(300., 0., 10);
        assert_eq!(n.workspace_position(0, 4, Instant::now(), true), None);
        n.update(-800., 0., 20);
        assert_eq!(n.end(25, false), Some(Step::Left));
        let start = n.settle.as_ref().unwrap().start;
        assert_eq!(n.workspace_position(1, 4, start, true), Some(0.625));
        assert_eq!(n.workspace_position(1, 4, start, false), None);
    }
    #[test]
    fn release_uses_recent_motion_across_timestamp_wrap() {
        let mut n = Navigation::default();
        for (end, expected) in [(34, Some(Step::Left)), (250, None)] {
            n.begin(3, Some(1), 400.);
            n.update(-18., 0., u32::MAX - 40);
            n.update(-75., 0., 30);
            n.update(1., 0., 33);
            assert_eq!(n.end(end, false), expected);
        }
        n.begin(3, Some(1), 400.);
        n.update(-270., 0., 0);
        n.update(0., 0., 210);
        n.update(55., 0., 240);
        assert_eq!(n.end(241, false), Some(Step::Right));
    }
    #[test]
    fn touch_release_uses_output_height_and_touch_flick_threshold() {
        for (height, delta, expected) in [(800., -230., None), (400., -230., Some(Step::Up))] {
            let mut n = Navigation::default();
            for slot in 0..3 {
                n.down(slot, (0., 0.), Some(1), (1000., height));
            }
            for slot in 0..3 {
                n.motion(slot, (0., delta), 10);
            }
            assert_eq!(n.up(0, 200), expected);
        }
        let mut n = Navigation::default();
        for slot in 0..3 {
            n.down(slot, (0., 0.), Some(1), (1000., 800.));
        }
        for (time, y) in [(10, -20.), (110, -64.)] {
            for slot in 0..3 {
                n.motion(slot, (0., y), time);
            }
        }
        assert_eq!(n.up(0, 111), Some(Step::Up));
    }
    #[test]
    fn hover_motion_before_touch_down_does_not_claim_contact() {
        let mut n = Navigation::default();
        n.motion(0, (40., 100.), 4);
        assert!(n.no_contacts());
        n.down(0, (40., 100.), Some(0), (1000., 800.));
        assert!(!n.no_contacts());
        n.up(0, 10);
        n.motion(0, (40., 100.), 12);
        assert!(n.no_contacts());
    }
    #[test]
    fn cancels_short_swipes_and_locks_dominant_direction() {
        let mut n = Navigation::default();
        n.begin(2, Some(0), 400.);
        n.update(-250., 0., 20);
        assert_eq!(n.end(30, false), None);
        for (x, y, expected) in [
            (-230., 20., Some(Step::Left)),
            (0., 160., Some(Step::Down)),
            (0., -40., None),
        ] {
            n.begin(3, Some(0), 400.);
            n.update(x, y, 30);
            assert_eq!(n.end(32, false), expected);
        }
        n.begin(4, Some(0), 400.);
        n.update(33., 0., 10);
        n.update(35., 0., 30);
        assert_eq!(n.end(32, false), Some(Step::Right));
        n.begin(3, Some(0), 400.);
        n.update(0., -250., 50);
        assert_eq!(n.end(60, true), None);
    }
}
