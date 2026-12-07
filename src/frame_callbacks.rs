//! Bound frame acknowledgements to commits visible when dispatch submitted the scene.
pub(crate) mod pacing;
pub(crate) mod visibility;
use smithay::{
    backend::renderer::{
        element::surface::SurfaceTreeSnapshot, utils::RendererSurfaceStateUserData,
    },
    reexports::wayland_server::{
        Resource,
        protocol::{wl_callback::WlCallback, wl_surface::WlSurface},
    },
    wayland::compositor::{
        SurfaceAttributes, SurfaceData, TraversalAction, with_states, with_surface_tree_downward,
    },
};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct FrameCallbacks(Vec<(WlSurface, WlCallback)>);
impl FrameCallbacks {
    pub(crate) fn capture(&mut self, root: &WlSurface) -> SurfaceTreeSnapshot {
        let tree = SurfaceTreeSnapshot::capture(root);
        for surface in tree.surfaces() {
            with_states(surface, |states| self.record(surface, states));
        }
        tree
    }

    fn record(&mut self, surface: &WlSurface, states: &SurfaceData) {
        let mut attrs = states.cached_state.get::<SurfaceAttributes>();
        if let Some(last) = attrs.current().frame_callbacks.last() {
            self.0.push((surface.clone(), last.clone()));
        }
    }

    pub(crate) fn surface_tree(&mut self, root: &WlSurface) {
        let mapped = |states: &SurfaceData| {
            states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .is_some_and(|data| data.lock().unwrap().view().is_some())
        };
        with_surface_tree_downward(
            root,
            (),
            |_, states, _| {
                if mapped(states) {
                    TraversalAction::DoChildren(())
                } else {
                    TraversalAction::SkipChildren
                }
            },
            |surface, states, _| {
                if mapped(states) {
                    self.record(surface, states);
                }
            },
            |_, _, _| true,
        );
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    // Completions arrive in submission order. Only the newest acknowledged boundary
    // per surface is needed when several snapshots finish during one output period.
    fn merge(&mut self, newer: Self) {
        if self.0.is_empty() {
            *self = newer;
            return;
        }
        for (surface, callback) in newer.0 {
            if let Some((_, last)) = self.0.iter_mut().find(|(s, _)| *s == surface) {
                *last = callback;
            } else {
                self.0.push((surface, callback));
            }
        }
    }
    /// Independent outputs can finish the same surface's snapshots out of submission order.
    fn merge_presentations(&mut self, incoming: Self) -> bool {
        let mut accepted = false;
        for (surface, boundary) in incoming.0 {
            if !surface.is_alive() {
                continue;
            }
            let existing = self.0.iter_mut().find(|(s, _)| *s == surface);
            // Resource IDs can be reused. Compare markers in their applied commit order.
            let current = with_states(&surface, |states| {
                let mut attrs = states.cached_state.get::<SurfaceAttributes>();
                attrs.current().frame_callbacks.iter().rev().find(|c| {
                    **c == boundary || existing.as_ref().is_some_and(|(_, pending)| *c == pending)
                }) == Some(&boundary)
            });
            if current {
                if let Some((_, pending)) = existing {
                    *pending = boundary;
                } else {
                    self.0.push((surface, boundary));
                }
                accepted = true;
            }
        }
        accepted
    }

    pub(crate) fn presented(&self, time: Duration) -> bool {
        let mut delivered = false;
        for (surface, last) in &self.0 {
            if !surface.is_alive() {
                continue;
            }
            with_states(surface, |states| {
                let mut attrs = states.cached_state.get::<SurfaceAttributes>();
                let callbacks = &mut attrs.current().frame_callbacks;
                // Another queued snapshot can have acknowledged the same marker.
                if let Some(end) = callbacks.iter().position(|c| c == last) {
                    delivered = true;
                    for callback in callbacks.drain(..=end) {
                        callback.done(time.as_millis() as u32);
                    }
                }
            });
        }
        delivered
    }
}

#[cfg(test)]
mod pacing_tests;
