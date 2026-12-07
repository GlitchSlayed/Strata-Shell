use super::{Hit, Island, Layout};
use crate::{
    notifications::Banner,
    shell_ui::semantics::{Node, Role},
};
use std::collections::VecDeque;

impl Layout {
    pub fn semantics(&self, island: &Island, items: &VecDeque<Banner>) -> Node {
        let mut list = Node::new(
            "notification-history",
            Role::List,
            "Notifications",
            self.rect,
        );
        for control in self.controls() {
            let Some(bounds) = self.focus_bounds(&control) else {
                continue;
            };
            let message = control
                .card()
                .and_then(|id| items.iter().find(|b| b.id == id));
            let (id, label) = match &control {
                Hit::Toggle => ("expand".to_owned(), "Expand Notifications"),
                Hit::Clear => ("clear".into(), "Clear Notifications"),
                Hit::Previous => ("previous".into(), "Previous Notifications"),
                Hit::Next => ("next".into(), "Next Notifications"),
                Hit::Group(id) => (format!("group-{id}"), "Notification Group"),
                Hit::Detail(id) => (
                    format!("details-{id}"),
                    message.map_or("Details", |b| b.title.as_str()),
                ),
                Hit::Pin(id) => (format!("pin-{id}"), "Pin Notification"),
                Hit::Close(id) => (format!("dismiss-{id}"), "Dismiss Notification"),
                Hit::Action(id, key) => {
                    let Some((_, _, _, label)) =
                        self.actions.iter().find(|a| a.0 == *id && a.2 == *key)
                    else {
                        continue;
                    };
                    (format!("action-{id}-{key}"), label.as_str())
                }
                Hit::Padding => continue,
            };
            let mut node = Node::new(id, Role::Button, label, bounds);
            node.focused = island.focus.as_ref() == Some(&control);
            if let Some(message) = message {
                node.description = Some(message.title.clone());
            }
            match control {
                Hit::Toggle => node.expanded = Some(self.expanded),
                Hit::Detail(id) => node.expanded = Some(island.detail == Some(id)),
                Hit::Group(_) => {
                    node.expanded = message.map(|b| island.group.as_deref() == Some(&b.source))
                }
                Hit::Pin(_) => {
                    node.role = Role::ToggleButton;
                    node.checked = message.map(|b| b.pinned);
                }
                _ => {}
            }
            list.children.push(node);
        }
        list
    }
}
