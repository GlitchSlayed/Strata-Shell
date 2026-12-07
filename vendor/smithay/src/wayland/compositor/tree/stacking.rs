//! Parent-owned stacking order. Only explicit parent commits latch pending requests.
use super::Location;
use crate::utils::Serial;
use std::collections::VecDeque;
use wayland_server::protocol::wl_surface::WlSurface;

#[derive(Default)]
pub(super) struct ChildStack {
    pending: Option<Vec<WlSurface>>,
    committed: VecDeque<(Serial, Vec<WlSurface>)>,
}

impl ChildStack {
    pub(super) fn reorder(
        &mut self,
        active: &[WlSurface],
        child: &WlSurface,
        to: Location,
        sibling: &WlSurface,
    ) -> Result<(), ()> {
        if child == sibling {
            return Err(());
        }
        let previous = self
            .pending
            .as_deref()
            .or_else(|| self.committed.back().map(|(_, order)| order.as_slice()))
            .unwrap_or(active);
        // Children created after the last commit start above that entire stack.
        let order = previous.iter().chain(&active[previous.len()..]);
        let from = order.clone().position(|s| s == child).ok_or(())?;
        let anchor = order.clone().position(|s| s == sibling).ok_or(())?;
        let dest = anchor + usize::from(matches!(to, Location::After)) - usize::from(from < anchor);
        if from == dest {
            return Ok(());
        }
        if self.pending.is_none() {
            self.pending = Some(order.cloned().collect());
        }
        let pending = self.pending.as_mut().unwrap();
        if from < dest {
            pending[from..=dest].rotate_left(1);
        } else {
            pending[dest..=from].rotate_right(1);
        }
        Ok(())
    }

    pub(super) fn add_child(&mut self, child: &WlSurface) {
        if let Some(pending) = &mut self.pending {
            pending.push(child.clone());
        }
    }

    pub(super) fn remove_child(&mut self, child: &WlSurface) {
        // A new role on the same wl_surface is a new, topmost member.
        for order in self
            .pending
            .iter_mut()
            .chain(self.committed.iter_mut().map(|(_, order)| order))
        {
            order.retain(|s| s != child);
        }
    }

    pub(super) fn commit(&mut self, id: Serial) {
        if let Some(pending) = self.pending.take() {
            self.committed.push_back((id, pending));
        }
    }

    pub(super) fn apply(&mut self, id: Serial, active: &mut [WlSurface]) -> bool {
        let mut latest = None;
        while self.committed.front().is_some_and(|(serial, _)| *serial <= id) {
            latest = self.committed.pop_front();
        }
        let Some((_, mut order)) = latest else {
            return false;
        };
        let prefix = &mut active[..order.len()];
        if prefix == order {
            return false;
        }
        prefix.swap_with_slice(&mut order);
        true
    }
}
