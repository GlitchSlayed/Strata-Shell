use super::*;

/// Retained lock image and presentation state for one logical output.
pub(super) struct LockedOutput {
    pub generation: u64,
    pub secure: bool,
    pub dirty: bool,
    pub surface_committed: bool,
    pub tree_presented: bool,
    pub surface: Option<LockSurface>,
    tree: Option<Arc<SurfaceTreeSnapshot>>,
}
impl LockedOutput {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            secure: false,
            dirty: true,
            surface_committed: false,
            tree_presented: false,
            surface: None,
            tree: None,
        }
    }

    pub fn wl_surface(&self) -> Option<&WlSurface> {
        self.surface
            .as_ref()
            .filter(|s| s.alive())
            .map(LockSurface::wl_surface)
    }

    pub fn forget_surface(&mut self) {
        self.surface = None;
        self.tree = None;
        self.tree_presented = false;
        self.dirty = true;
    }

    pub fn removed(&mut self, surface: &WlSurface) {
        if self
            .surface
            .as_ref()
            .is_some_and(|s| s.wl_surface() == surface)
        {
            self.forget_surface();
        } else if self
            .tree
            .as_ref()
            .is_some_and(|tree| tree.contains(surface))
        {
            self.dirty = true;
        }
    }

    pub(super) fn update_snapshot(&mut self, surface: Option<&WlSurface>) -> LockUpdate {
        let force = std::mem::take(&mut self.dirty);
        let committed = std::mem::take(&mut self.surface_committed);
        if !(force || committed)
            || !self.replace_tree(surface.map(SurfaceTreeSnapshot::capture), force)
        {
            return LockUpdate::Unchanged;
        }
        if force {
            LockUpdate::Full
        } else {
            LockUpdate::Surface
        }
    }

    fn replace_tree(&mut self, next: Option<SurfaceTreeSnapshot>, force: bool) -> bool {
        if !force
            && self.tree_presented
            && self
                .tree
                .as_ref()
                .zip(next.as_ref())
                .is_some_and(|(old, new)| old.same_contents(new))
        {
            return false;
        }
        self.tree = next.map(Arc::new);
        self.tree_presented = false;
        true
    }

    pub(super) fn snapshot(&self) -> Option<Arc<SurfaceTreeSnapshot>> {
        self.tree.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_and_forced_presentations_cannot_reuse_a_matching_snapshot() {
        let mut lock = LockedOutput::new(1);
        let tree = || Some(SurfaceTreeSnapshot::default());
        assert!(lock.replace_tree(tree(), false));
        assert!(lock.replace_tree(tree(), false));
        lock.tree_presented = true;
        let shown = lock.snapshot().unwrap();
        assert!(!lock.replace_tree(tree(), false));
        assert!(Arc::ptr_eq(&shown, lock.tree.as_ref().unwrap()));
        assert!(lock.replace_tree(tree(), true));
        assert!(!lock.tree_presented);
        assert!(lock.replace_tree(tree(), false));
        assert!(lock.replace_tree(None, false));
        assert!(lock.snapshot().is_none());
    }
}
