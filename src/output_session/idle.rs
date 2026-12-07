//! Inputs a settled desktop can reuse between service polls on one output.
use crate::{render_thread::OutputView, tiling_layout::Area, window_switcher::SavedWindow};
use smithay::{
    desktop::{Space, Window},
    output::Mode,
};

#[derive(PartialEq)]
pub(super) struct DesktopRevision {
    pub shell: u64,
    pub clients: u64,
    pub workspace: usize,
    pub origin: smithay::utils::Point<i32, smithay::utils::Logical>,
    pub mode: Mode,
    pub adaptive_sync: Option<bool>,
    pub scale: f64,
    pub view: OutputView,
    pub focus_border: Option<Area>,
}

#[derive(Default)]
pub(super) struct IdleDesktop {
    revision: Option<DesktopRevision>,
    stack: Vec<SavedWindow>,
}

impl IdleDesktop {
    pub fn invalidate(&mut self) {
        self.revision = None;
        self.stack.clear();
    }

    /// Return an owned front-to-back stack only when the output needs a new scene.
    pub fn windows_for_snapshot(
        &mut self,
        space: &Space<Window>,
        revision: Option<DesktopRevision>,
    ) -> Option<Vec<SavedWindow>> {
        let mapped = || space.elements_with_locations().rev();
        let owned = || mapped().map(|(window, location)| (window.clone(), location));
        let Some(revision) = revision else {
            self.invalidate();
            return Some(owned().collect());
        };

        // Placement and stacking can change without any new client buffer.
        let same_stack =
            self.stack.len() == space.elements().len()
                && self.stack.iter().zip(mapped()).all(
                    |((saved, position), (window, location))| {
                        saved == window && *position == location
                    },
                );
        if same_stack && self.revision.as_ref() == Some(&revision) {
            return None;
        }
        if !same_stack {
            self.stack.clear();
            self.stack.extend(owned());
        }
        self.revision = Some(revision);
        Some(self.stack.clone())
    }
}
