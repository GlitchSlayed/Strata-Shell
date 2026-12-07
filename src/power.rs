//! Query logind on the service worker. Interactive requests have their own worker.
use gio::prelude::*;
use std::sync::mpsc::{self, Receiver};

const NAME: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const IFACE: &str = "org.freedesktop.login1.Manager";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Operation {
    Suspend,
    Hibernate,
    Restart,
    PowerOff,
    Logout,
}
impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hibernate => "Hibernate",
            Self::Suspend => "Suspend",
            Self::Restart => "Restart",
            Self::PowerOff => "Power Off",
            Self::Logout => "Log Out",
        }
    }
    pub fn question(self) -> &'static str {
        match self {
            Self::Hibernate => "Hibernate this computer?",
            Self::Suspend => "Suspend this computer?",
            Self::Restart => "Restart this computer?",
            Self::PowerOff => "Power off this computer?",
            Self::Logout => "End this Strata session?",
        }
    }
    fn methods(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Hibernate => Some(("CanHibernate", "Hibernate")),
            Self::Suspend => Some(("CanSuspend", "Suspend")),
            Self::Restart => Some(("CanReboot", "Reboot")),
            Self::PowerOff => Some(("CanPowerOff", "PowerOff")),
            Self::Logout => None,
        }
    }
}
pub fn available() -> Vec<Operation> {
    let mut items = Vec::new();
    if let Ok(bus) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
        for op in [
            Operation::Suspend,
            Operation::Hibernate,
            Operation::Restart,
            Operation::PowerOff,
        ] {
            let reply = bus.call_sync(
                Some(NAME),
                PATH,
                IFACE,
                op.methods().unwrap().0,
                None,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                1000,
                gio::Cancellable::NONE,
            );
            if reply
                .ok()
                .and_then(|v| v.get::<(String,)>())
                .is_some_and(|(v,)| matches!(v.as_str(), "yes" | "challenge"))
            {
                items.push(op);
            }
        }
    }
    items.push(Operation::Logout);
    items
}
pub fn request(op: Operation) -> Receiver<Result<(), String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| {
            let (_, method) = op.methods().ok_or("Unknown system power operation")?;
            let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
                .map_err(|e| e.to_string())?;
            bus.call_sync(
                Some(NAME),
                PATH,
                IFACE,
                method,
                Some(&(true,).to_variant()),
                None,
                gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION,
                120000,
                gio::Cancellable::NONE,
            )
            .map(|_| ())
            .map_err(|mut e| {
                gio::DBusError::strip_remote_error(&mut e);
                e.message().to_string()
            })
        })();
        let _ = tx.send(result);
    });
    rx
}
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Profiles(Vec<crate::power_profiles::Profile>),
    Users(Vec<(String, String)>),
    Actions,
    Confirm(Operation),
    Waiting,
    Error(String),
}
pub struct Menu {
    pub items: Vec<Operation>,
    pub page: Page,
    pub selected: usize,
}
impl Menu {
    pub fn row_label(&self, i: usize) -> Option<&str> {
        Some(match &self.page {
            Page::Users(users) => users
                .get(i)
                .map_or("Log In as Another User…", |(_, name)| name.as_str()),
            Page::Profiles(profiles) => profiles.get(i).map_or("Power Settings", |p| p.label()),
            Page::Actions => match *self.items.get(i)? {
                crate::power::Operation::Hibernate => "Hibernate…",
                crate::power::Operation::Suspend => "Suspend",
                crate::power::Operation::Restart => "Restart…",
                crate::power::Operation::PowerOff => "Power Off…",
                crate::power::Operation::Logout => "Log Out…",
            },
            Page::Confirm(op) => {
                if i == 0 {
                    "Cancel"
                } else {
                    op.label()
                }
            }
            Page::Error(_) => "Back",
            Page::Waiting => return None,
        })
    }

    pub fn new(mut items: Vec<Operation>) -> Self {
        if items.is_empty() {
            items.push(Operation::Logout);
        }
        Self {
            items,
            page: Page::Actions,
            selected: 0,
        }
    }
    pub fn profiles(modes: &crate::power_profiles::Modes) -> Self {
        Self {
            items: Vec::new(),
            selected: modes
                .supported
                .iter()
                .position(|p| Some(*p) == modes.active)
                .unwrap_or(0),
            page: Page::Profiles(modes.supported.clone()),
        }
    }
    pub fn sync(&mut self, items: &[Operation]) {
        if items.is_empty() || self.items == items {
            return;
        }
        let selected = self.items.get(self.selected).copied();
        self.items = items.to_vec();
        if matches!(self.page, Page::Confirm(op) if !items.contains(&op)) {
            self.page = Page::Actions;
        }
        if self.page == Page::Actions {
            self.selected = self
                .items
                .iter()
                .position(|op| Some(*op) == selected)
                .unwrap_or(0);
        }
    }
    pub fn count(&self) -> usize {
        match self.page {
            Page::Users(ref users) => users.len() + 1,
            Page::Profiles(ref choices) => choices.len() + 1,
            Page::Actions => self.items.len(),
            Page::Confirm(_) => 2,
            Page::Waiting => 0,
            Page::Error(_) => 1,
        }
    }
    pub fn step(&mut self, reverse: bool) {
        let count = self.count();
        if count > 0 {
            self.selected = (self.selected + if reverse { count - 1 } else { 1 }) % count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn losing_a_capability_cancels_confirmation_and_preserves_valid_focus() {
        let mut menu = Menu::new(vec![
            Operation::Restart,
            Operation::PowerOff,
            Operation::Logout,
        ]);
        menu.selected = 2;
        menu.sync(&[Operation::PowerOff, Operation::Logout]);
        assert_eq!(menu.items[menu.selected], Operation::Logout);
        menu.page = Page::Confirm(Operation::PowerOff);
        menu.sync(&[Operation::Logout]);
        assert_eq!(menu.page, Page::Actions);
        assert_eq!(menu.selected, 0);
    }
}
