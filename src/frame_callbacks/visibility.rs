//! Match completed render elements to the client trees captured for that output.
use super::FrameCallbacks;
use smithay::{
    backend::renderer::element::{Id, RenderElementStates},
    desktop::Window,
};

pub(crate) enum PresentedWindows {
    // One opaque fullscreen window, via KMS scanout or a nested Vulkan draw.
    Fullscreen(Window),
    #[cfg(feature = "vulkan")]
    Sampled(Vec<Id>),
    Composited {
        desktop: RenderElementStates,
        previews: RenderElementStates,
    },
}

struct WindowMarkers {
    window: Window,
    members: Vec<Id>,
    markers: FrameCallbacks,
}

#[derive(Default)]
pub(crate) struct SnapshotCallbacks {
    pub lock_surface: FrameCallbacks,
    windows: Vec<WindowMarkers>,
}

impl SnapshotCallbacks {
    pub fn window(
        &mut self,
        window: &Window,
        markers: FrameCallbacks,
        members: impl Iterator<Item = Id>,
    ) {
        if !markers.is_empty() {
            self.windows.push(WindowMarkers {
                window: window.clone(),
                members: members.collect(),
                markers,
            });
        }
    }

    pub fn needs_visibility(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn complete(
        self,
        presented: Option<&PresentedWindows>,
        output: &super::pacing::OutputCallbacks,
        state: &crate::Smallvil,
        clock: crate::output_timing::CallbackClock,
    ) {
        if self.windows.is_empty() && self.lock_surface.is_empty() || !output.mapped(state) {
            return;
        }
        let independent = state.space.outputs().nth(1).is_some();
        let mut ready = self.lock_surface;
        for entry in self.windows {
            let visible = match presented {
                Some(PresentedWindows::Fullscreen(front)) => front == &entry.window,
                #[cfg(feature = "vulkan")]
                Some(PresentedWindows::Sampled(surfaces)) => {
                    entry.members.iter().any(|id| surfaces.contains(id))
                }
                Some(PresentedWindows::Composited { desktop, previews }) => {
                    entry.members.iter().any(|id| {
                        desktop.element_was_presented(id.clone())
                            || previews.element_was_presented(id.clone())
                    })
                }
                None => false,
            };
            if visible {
                if independent || super::pacing::OutputCallbacks::window_clock_exists(&entry.window)
                {
                    output.window_completed(&entry.window, entry.markers, state, clock);
                } else {
                    ready.merge(entry.markers);
                }
            }
        }
        output.completed(ready, state, clock);
    }
}
