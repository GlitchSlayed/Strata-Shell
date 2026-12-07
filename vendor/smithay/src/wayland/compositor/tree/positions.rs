//! Subsurface positions are latched by their parent's own wl_surface.commit.
use super::PrivateSurfaceData;
use crate::{
    utils::{Logical, Point, Serial},
    wayland::compositor::{Cacheable, SubsurfaceCachedState},
};
use std::collections::HashMap;
use wayland_server::{
    DisplayHandle, Resource, Weak,
    protocol::{wl_subsurface::WlSubsurface, wl_surface::WlSurface},
};

#[derive(Default)]
pub(super) struct ChildPositions(
    pub(super) HashMap<Weak<WlSurface>, (Weak<WlSubsurface>, Point<i32, Logical>)>,
);

impl Cacheable for ChildPositions {
    fn commit(&mut self, _: &DisplayHandle) -> Self {
        std::mem::take(self)
    }

    fn merge_into(self, into: &mut Self, _: &DisplayHandle) {
        if into.0.is_empty() {
            *into = self;
        } else {
            into.0.extend(self.0);
        }
    }
}

impl PrivateSurfaceData {
    pub(crate) fn set_child_position(
        parent: &WlSurface,
        child: &WlSurface,
        role: &WlSubsurface,
        position: Point<i32, Logical>,
    ) {
        let mut data = Self::lock_user_data(parent);
        let positions = data.child_positions.get_or_insert_with(Default::default);
        positions
            .pending()
            .0
            .insert(child.downgrade(), (role.downgrade(), position));
    }

    pub(super) fn forget_child_position(&mut self, child: &WlSurface) {
        if let Some(positions) = &mut self.child_positions {
            positions.pending().0.remove(&child.downgrade());
        }
    }

    pub(super) fn apply_child_positions(&mut self, id: Serial, dh: &DisplayHandle) {
        let Some(positions) = &mut self.child_positions else {
            return;
        };
        positions.apply_state(id, dh);

        for (child, (role, location)) in positions.current().0.drain() {
            // A replacement role on the same live wl_surface has its own coordinates.
            let Ok(child) = child.upgrade() else { continue };
            if !role.is_alive() {
                continue;
            }
            Self::with_states(&child, |states| {
                let mut cache = states.cached_state.get::<SubsurfaceCachedState>();
                if cache.current().location != location {
                    // Queued child commits must not restore an older parent-owned position.
                    *cache = Default::default();
                    cache.current().location = location;
                    cache.pending().location = location;
                }
            });
        }
    }
}
