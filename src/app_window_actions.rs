//! Read the GTK action group of the process that owns a displayed window.
use gio::glib::{self, variant::ToVariant};
use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

#[derive(Clone, PartialEq)]
pub enum Capability {
    Unknown,
    Unique,
    NewWindow {
        bus: gio::DBusConnection,
        owner: String,
        path: String,
    },
}

impl Capability {
    pub fn allows_new_window(&self, single_main_window: Option<bool>) -> bool {
        match self {
            Self::NewWindow { .. } => true,
            Self::Unique => single_main_window == Some(false),
            Self::Unknown => single_main_window != Some(true),
        }
    }

    pub fn activate(&self) -> bool {
        let Self::NewWindow { bus, owner, path } = self.clone() else {
            return false;
        };
        std::thread::spawn(move || {
            activate(&bus, &owner, &path, "new-window");
        });
        true
    }
}

fn session_bus(address: Option<&str>) -> Result<gio::DBusConnection, glib::Error> {
    match address {
        Some(address) => gio::DBusConnection::for_address_sync(
            address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        ),
        None => gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE),
    }
}

fn activate(bus: &gio::DBusConnection, owner: &str, path: &str, name: &str) {
    let args = (
        name,
        Vec::<glib::Variant>::new(),
        HashMap::<String, glib::Variant>::new(),
    )
        .to_variant();
    if let Err(error) = bus.call_sync(
        Some(owner),
        path,
        "org.gtk.Actions",
        "Activate",
        Some(&args),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        3000,
        gio::Cancellable::NONE,
    ) {
        eprintln!("Activate GTK {name}: {error}");
    }
}

fn owned_action_group(
    bus: &gio::DBusConnection,
    id: &str,
    pids: &[i32],
) -> Option<(String, String)> {
    let daemon = |method, name: &str| {
        bus.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            method,
            Some(&(name,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1500,
            gio::Cancellable::NONE,
        )
        .ok()
    };
    let (owner,) = daemon("GetNameOwner", id)?.get::<(String,)>()?;
    let (pid,) = daemon("GetConnectionUnixProcessID", &owner)?.get::<(u32,)>()?;
    if !pids.contains(&i32::try_from(pid).ok()?) {
        return None;
    }
    let path = format!("/{}", id.replace('.', "/").replace('-', "_"));
    Some((owner, path))
}

fn action_description(
    bus: &gio::DBusConnection,
    owner: &str,
    path: &str,
    name: &str,
) -> Option<(bool, String)> {
    let desc = bus
        .call_sync(
            Some(owner),
            path,
            "org.gtk.Actions",
            "Describe",
            Some(&(name,).to_variant()),
            Some(glib::VariantTy::new("((bgav))").unwrap()),
            gio::DBusCallFlags::NO_AUTO_START,
            1500,
            gio::Cancellable::NONE,
        )
        .ok()?;
    let action = desc.child_value(0);
    Some((
        action.child_value(0).get::<bool>()?,
        action.child_value(1).str()?.to_owned(),
    ))
}

fn inspect(bus: &gio::DBusConnection, id: &str, pids: &[i32]) -> Option<Capability> {
    let (owner, path) = owned_action_group(bus, id, pids)?;
    let reply = bus
        .call_sync(
            Some(&owner),
            &path,
            "org.gtk.Actions",
            "List",
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1500,
            gio::Cancellable::NONE,
        )
        .ok()?;
    let (actions,) = reply.get::<(Vec<String>,)>()?;
    if actions.iter().any(|a| a == "new-window")
        && let (true, param) = action_description(bus, &owner, &path, "new-window")?
        && param.is_empty()
    {
        return Some(Capability::NewWindow {
            bus: bus.clone(),
            owner,
            path,
        });
    }
    Some(Capability::Unique)
}

// A disabled, parameterless quit action leaves the decision with the application.
pub fn request_quit(address: Option<&str>, id: &str, pids: &[i32]) -> bool {
    let Ok(bus) = session_bus(address) else {
        return false;
    };
    let Some((owner, path)) = owned_action_group(&bus, id, pids) else {
        return false;
    };
    let Some((enabled, parameter)) = action_description(&bus, &owner, &path, "quit") else {
        return false;
    };
    if !parameter.is_empty() {
        return false;
    }
    if enabled {
        activate(&bus, &owner, &path, "quit");
    }
    true
}

pub struct Watch {
    pub pids: Vec<i32>,
    pub capability: Capability,
    updates: mpsc::Receiver<Capability>,
    stopped: Arc<AtomicBool>,
    context: glib::MainContext,
}
impl Watch {
    pub fn new(id: String, address: Option<String>, pids: Vec<i32>) -> Self {
        let (tx, updates) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let context = glib::MainContext::new();
        let stop = stopped.clone();
        let worker = context.clone();
        let clients = pids.clone();
        std::thread::spawn(move || {
            let _ = worker.with_thread_default(|| {
                let Ok(bus) = session_bus(address.as_deref()) else {
                    return;
                };
                let dirty = Rc::new(Cell::new(true));
                let flag = dirty.clone();
                let path = format!("/{}", id.replace('.', "/").replace('-', "_"));
                let _actions = bus.subscribe_to_signal(
                    Some(&id),
                    Some("org.gtk.Actions"),
                    Some("Changed"),
                    Some(&path),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |_| flag.set(true),
                );
                let flag = dirty.clone();
                let _owners = bus.subscribe_to_signal(
                    Some("org.freedesktop.DBus"),
                    Some("org.freedesktop.DBus"),
                    Some("NameOwnerChanged"),
                    Some("/org/freedesktop/DBus"),
                    Some(&id),
                    gio::DBusSignalFlags::NONE,
                    move |_| flag.set(true),
                );
                let mut previous = Capability::Unknown;
                while !stop.load(Ordering::Acquire) {
                    if dirty.replace(false) {
                        let value = inspect(&bus, &id, &clients).unwrap_or(Capability::Unknown);
                        if value != previous {
                            previous = value.clone();
                            if tx.send(value).is_err() {
                                break;
                            }
                        }
                    }
                    if !stop.load(Ordering::Acquire) {
                        worker.iteration(true);
                    }
                }
            });
        });
        Self {
            pids,
            capability: Capability::Unknown,
            updates,
            stopped,
            context,
        }
    }
    pub fn changed(&mut self) -> bool {
        let Some(next) = self.updates.try_iter().last() else {
            return false;
        };
        self.capability = next;
        true
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.context.wakeup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_window_metadata_precedes_unique_app_fallback() {
        assert!(!Capability::Unique.allows_new_window(None));
        assert!(Capability::Unique.allows_new_window(Some(false)));
        assert!(!Capability::Unknown.allows_new_window(Some(true)));
        assert!(Capability::Unknown.allows_new_window(None));
    }
}
