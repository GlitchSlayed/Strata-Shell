//! Committed xdg-toplevel size hints, expressed in surface-local logical pixels.
use smithay::{
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::{State, WmCapabilities},
    utils::{Logical, Point, Rectangle, Size},
    wayland::{
        compositor::with_states,
        shell::xdg::{SurfaceCachedState, ToplevelState, ToplevelSurface},
    },
};

/// Keep the window geometry inside the usable output while preserving as much of
/// its current position as possible. Oversize clients keep their title bar reachable.
pub(crate) fn fit_position(
    position: Point<i32, Logical>,
    size: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    // Smithay saturates Size subtraction at zero independently on each axis.
    position.constrain(Rectangle::new(area.loc, area.size - size))
}

#[derive(Clone, Copy)]
pub struct SizeLimits {
    pub min: Size<i32, Logical>,
    pub max: Size<i32, Logical>,
}

impl SizeLimits {
    pub fn current(top: &ToplevelSurface) -> Self {
        with_states(top.wl_surface(), |states| {
            let mut cache = states.cached_state.get::<SurfaceCachedState>();
            let hints = cache.current();
            Self {
                min: hints.min_size,
                max: hints.max_size,
            }
        })
    }

    pub fn constrain(self, width: i32, height: i32) -> Size<i32, Logical> {
        let axis = |value: i32, min: i32, max: i32| {
            let lower = min.max(1);
            let upper = if max == 0 { i32::MAX } else { max.max(lower) };
            value.clamp(lower, upper)
        };
        (
            axis(width, self.min.w, self.max.w),
            axis(height, self.min.h, self.max.h),
        )
            .into()
    }

    pub fn restore(self, saved: Size<i32, Logical>) -> Option<Size<i32, Logical>> {
        // A client that started maximized may have no previous windowed size.
        (saved.w > 0 && saved.h > 0).then(|| self.constrain(saved.w, saved.h))
    }

    pub fn resizable(self) -> bool {
        self.max.w == 0 || self.max.h == 0 || self.min != self.max
    }

    pub fn can_resize_to(self, size: Size<i32, Logical>) -> bool {
        self.resizable() && self.allows(size)
    }

    pub fn update_maximize_capability(
        self,
        pending: &mut ToplevelState,
        bounds: Option<Size<i32, Logical>>,
    ) -> bool {
        // A maximized window must keep its Restore control if its limits change.
        if pending.states.contains(State::Maximized)
            || bounds.is_some_and(|size| self.can_resize_to(size))
        {
            pending.capabilities.set(WmCapabilities::Maximize)
        } else {
            pending.capabilities.unset(WmCapabilities::Maximize)
        }
    }

    pub fn allows(self, size: Size<i32, Logical>) -> bool {
        size.w >= self.min.w
            && size.h >= self.min.h
            && (self.max.w == 0 || size.w <= self.max.w)
            && (self.max.h == 0 || size.h <= self.max.h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_windows_fit_the_available_work_area_after_a_scale_change() {
        let area = smithay::utils::Rectangle::new((10, 32).into(), (732, 380).into());
        let fit = |pos: (i32, i32), size: (i32, i32)| fit_position(pos.into(), size.into(), area);
        assert_eq!(fit((80, 72), (420, 210)), (80, 72).into());
        assert_eq!(fit((600, 290), (420, 210)), (322, 202).into());
        assert_eq!(fit((80, 72), (980, 700)), (10, 32).into());
        assert_eq!(fit((-95, 190), (800, 100)), (10, 190).into());
    }

    #[test]
    fn interactive_resize_respects_limits_and_keeps_unbounded_dimensions_positive() {
        let limits = SizeLimits {
            min: (0, 100).into(),
            max: (105, 0).into(),
        };
        assert_eq!(limits.constrain(-5, 90), (1, 100).into());
        assert_eq!(limits.constrain(110, 140), (105, 140).into());
    }

    #[test]
    fn restore_uses_current_limits_and_preserves_client_chosen_initial_size() {
        let limits = SizeLimits {
            min: (430, 100).into(),
            max: (0, 180).into(),
        };
        assert_eq!(limits.restore((300, 220).into()), Some((430, 180).into()));
        assert_eq!(limits.restore((800, 150).into()), Some((800, 150).into()));
        assert_eq!(limits.restore((0, 0).into()), None);
    }

    #[test]
    fn changing_size_limits_preserves_restore_and_unrelated_capabilities() {
        let mut state = ToplevelState::default();
        state.capabilities.set(WmCapabilities::Minimize);
        let bounds = Some((960, 640).into());
        let mut limits = SizeLimits {
            min: (320, 200).into(),
            max: (0, 0).into(),
        };
        assert!(limits.update_maximize_capability(&mut state, bounds));
        assert!(!limits.update_maximize_capability(&mut state, bounds));
        state.states.set(State::Maximized);
        limits.max = limits.min;
        assert!(!limits.update_maximize_capability(&mut state, bounds));
        state.states.unset(State::Maximized);
        assert!(limits.update_maximize_capability(&mut state, bounds));
        assert!(!state.capabilities.contains(WmCapabilities::Maximize));
        assert!(state.capabilities.contains(WmCapabilities::Minimize));
    }

    #[test]
    fn zero_maximum_is_unbounded_per_axis() {
        let fixed = SizeLimits {
            min: (320, 240).into(),
            max: (320, 240).into(),
        };
        assert!(!fixed.resizable());
        let vertical = SizeLimits {
            max: (320, 0).into(),
            ..fixed
        };
        assert!(vertical.resizable());
        assert!(vertical.allows((320, 1000).into()));
        assert!(!vertical.allows((321, 250).into()));
        assert!(!vertical.allows((320, 239).into()));
    }
}
