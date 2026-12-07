//! Keep attached xdg-dialog surfaces aligned with their mapped parent.
use crate::Smallvil;
use smithay::{
    desktop::Window,
    utils::{Logical, Point, Rectangle, Size},
    wayland::shell::xdg::{
        ToplevelSurface,
        dialog::{ToplevelDialogHint, XdgDialogHandler},
    },
};

impl XdgDialogHandler for Smallvil {
    fn dialog_hint_changed(&mut self, top: ToplevelSurface, hint: ToplevelDialogHint) {
        if hint == ToplevelDialogHint::Modal {
            self.modal_surfaces.insert(top.wl_surface().clone());
        } else {
            self.modal_surfaces.remove(top.wl_surface());
        }
        self.redraw_outputs();
    }
}

fn center(
    parent: Rectangle<i32, Logical>,
    child: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
    panel: i32,
) -> Point<i32, Logical> {
    let top = area.loc.y + panel.min(area.size.h);
    let x = parent.loc.x + (parent.size.w - child.w) / 2;
    let y = parent.loc.y + (parent.size.h - child.h) / 2;
    (
        x.clamp(
            area.loc.x,
            (area.loc.x + area.size.w - child.w).max(area.loc.x),
        ),
        y.clamp(top, (area.loc.y + area.size.h - child.h).max(top)),
    )
        .into()
}

impl Smallvil {
    pub fn modal_target<'a>(&'a self, window: &'a Window) -> &'a Window {
        let mut target = window;
        for _ in 0..self.modal_surfaces.len() {
            let Some(top) = target.toplevel() else { break };
            let child = self.space.elements().rev().find(|w| {
                w.toplevel().is_some_and(|t| {
                    self.modal_surfaces.contains(t.wl_surface())
                        && t.parent().as_ref() == Some(top.wl_surface())
                }) && !w.bbox().is_empty()
            });
            let Some(child) = child else { break };
            target = child;
        }
        target
    }

    /// A window operation can start on either end of a modal relationship.
    /// Include parked and minimized windows whose Wayland roles remain live.
    pub fn modal_family(
        &self,
        window: &Window,
        workspace: usize,
    ) -> std::collections::HashSet<Window> {
        use std::collections::{HashMap, HashSet};
        let mut family = HashSet::from([window.clone()]);
        if self.modal_surfaces.is_empty() {
            return family;
        }
        let visible = self
            .space
            .elements()
            .filter(|_| workspace == self.shell.workspace);
        let saved = self.shell.parked[workspace]
            .iter()
            .chain(&self.shell.minimized[workspace])
            .map(|(w, _)| w);
        let windows: HashMap<_, _> = visible
            .chain(saved)
            .filter_map(|w| Some((w.toplevel()?.wl_surface(), w)))
            .collect();
        let mut neighbors: HashMap<&Window, Vec<&Window>> = HashMap::new();
        for surface in &self.modal_surfaces {
            let Some(&child) = windows.get(surface) else {
                continue;
            };
            let Some(parent) = child.toplevel().and_then(|t| t.parent()) else {
                continue;
            };
            if let Some(&parent) = windows.get(&parent) {
                neighbors.entry(parent).or_default().push(child);
                neighbors.entry(child).or_default().push(parent);
            }
        }
        let mut pending = vec![window];
        while let Some(w) = pending.pop() {
            if let Some(related) = neighbors.get(w) {
                for &relative in related {
                    if family.insert(relative.clone()) {
                        pending.push(relative);
                    }
                }
            }
        }
        family
    }

    /// GNOME presents an attached dialog through its outermost visible or minimized parent.
    pub fn preview_root<'a>(&'a self, window: &'a Window) -> &'a Window {
        if self.modal_surfaces.is_empty()
            || !window
                .toplevel()
                .is_some_and(|top| self.modal_surfaces.contains(top.wl_surface()))
            || !self
                .pointer_preferences
                .mutter_bool("attach-modal-dialogs", self.shell.config.attach_dialogs)
        {
            return window;
        }
        let mut root = window;
        for _ in 0..self.modal_surfaces.len() {
            let Some(top) = root.toplevel() else { break };
            if !self.modal_surfaces.contains(top.wl_surface()) {
                break;
            }
            let Some(parent) = top.parent() else { break };
            let Some(next) = self
                .space
                .elements()
                .chain(
                    self.shell.parked.iter().chain(&self.shell.minimized).flatten()
                        .map(|(w, _)| w),
                )
                .find(|w| {
                    w.toplevel().is_some_and(|t| t.wl_surface() == &parent) && !w.bbox().is_empty()
                })
            else {
                break;
            };
            root = next;
        }
        root
    }

    pub fn attached_parent(&self, window: &Window) -> Option<Window> {
        if self
            .pointer_preferences
            .mutter_bool("attach-modal-dialogs", self.shell.config.attach_dialogs)
        {
            self.modal_parent(window)
        } else {
            None
        }
    }

    fn modal_parent(&self, window: &Window) -> Option<Window> {
        let top = window.toplevel()?;
        if !self.modal_surfaces.contains(top.wl_surface()) {
            return None;
        }
        let parent = top.parent()?;
        self.space
            .elements()
            .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == &parent))
            .cloned()
    }

    pub fn update_attached_dialogs(&mut self) {
        if self.modal_surfaces.is_empty() {
            return;
        }
        let attached = self
            .pointer_preferences
            .mutter_bool("attach-modal-dialogs", self.shell.config.attach_dialogs);
        let mut links: Vec<_> = self
            .space
            .elements()
            .filter_map(|w| Some((w.clone(), self.modal_parent(w)?)))
            .collect();
        // Position ancestors first. Stop if a client has supplied a cyclic parent chain.
        while let Some(i) = links
            .iter()
            .position(|(_, parent)| !links.iter().any(|(child, _)| child == parent))
        {
            let (child, parent) = links.remove(i);
            if self.shell.sticky.contains(&parent) && !self.shell.sticky.contains(&child) {
                self.shell.sticky.push(child.clone());
            }
            if child.bbox().is_empty() {
                continue;
            }
            if attached && !self.shell.fullscreen_restore.contains_key(&child)
                && let Some(output) = self.window_output(&parent)
                && let Some(area) = self.space.output_geometry(output)
                && let Some(rect) = self.space.element_geometry(&parent)
            {
                let pos = center(
                    rect,
                    child.geometry().size,
                    area,
                    if self.has_shell_controls(output) && !self.shell.panel_hidden { 32 } else { 0 },
                );
                if self.space.element_location(&child) != Some(pos) {
                    self.space.relocate_element(&child, pos);
                }
            }
            let below = self
                .space
                .elements()
                .find(|w| *w == &child || *w == &parent)
                == Some(&child);
            if below {
                self.space.raise_element_above(&child, &parent, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialog_tracks_resized_parent_and_stays_on_screen() {
        let area = Rectangle::new((100, 0).into(), (1000, 800).into());
        let rect = Rectangle::new((140, 70).into(), (810, 480).into());
        assert_eq!(center(rect, (310, 180).into(), area, 32), (390, 220).into());
        assert_eq!(center(rect, (1300, 900).into(), area, 32), (100, 32).into());
        assert_eq!(center(rect, (1300, 900).into(), area, 0), (100, 0).into());
    }
}
