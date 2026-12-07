//! BlueZ calls run on the shell service worker or a settings background task.
use gio::{
    glib::{Variant, variant::ObjectPath},
    prelude::*,
};
use std::collections::BTreeMap;

type Objects = BTreeMap<ObjectPath, BTreeMap<String, BTreeMap<String, Variant>>>;
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub path: String,
    pub name: String,
    pub connected: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Adapter {
    pub path: String,
    pub powered: bool,
    pub devices: Vec<Device>,
}
impl Adapter {
    pub fn subtitle(&self) -> Option<String> {
        let mut connected = self.devices.iter().filter(|d| d.connected && self.powered);
        let first = connected.next()?;
        match connected.count() {
            0 => Some(first.name.clone()),
            n => Some(format!("{} Connected", n + 1)),
        }
    }
}
fn call(
    path: &str,
    interface: &str,
    method: &str,
    args: Option<&Variant>,
    timeout: i32,
) -> Result<Variant, String> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    bus.call_sync(
        Some("org.bluez"),
        path,
        interface,
        method,
        args,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        timeout,
        gio::Cancellable::NONE,
    )
    .map_err(|e| e.to_string())
}
pub fn read() -> Option<Adapter> {
    let reply = call(
        "/",
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        None,
        1500,
    )
    .ok()?;
    let (objects,) = reply.get::<(Objects,)>()?;
    let (path, powered) = objects.iter().find_map(|(path, interfaces)| {
        let powered = interfaces
            .get("org.bluez.Adapter1")?
            .get("Powered")?
            .get::<bool>()?;
        let name = path.as_str().rsplit('/').next()?;
        let root = std::path::Path::new("/sys/class/bluetooth").join(name);
        let blocked = std::fs::read_dir(root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                e.file_name().to_string_lossy().starts_with("rfkill")
                    && std::fs::read_to_string(e.path().join("hard")).is_ok_and(|v| v.trim() == "1")
            });
        (!blocked).then_some((path, powered))
    })?;
    let mut devices: Vec<_> = objects
        .iter()
        .filter_map(|(device_path, interfaces)| {
            let p = interfaces.get("org.bluez.Device1")?;
            let flag = |key| p.get(key).and_then(Variant::get::<bool>).unwrap_or(false);
            if p.get("Adapter")?.get::<ObjectPath>()? != *path
                || (!flag("Paired") && !flag("Trusted"))
            {
                return None;
            }
            Some(Device {
                path: device_path.to_string(),
                name: p.get("Alias")?.get()?,
                connected: flag("Connected"),
            })
        })
        .collect();
    devices.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    Some(Adapter {
        path: path.to_string(),
        powered,
        devices,
    })
}
pub fn power(path: &str, on: bool) -> Result<(), String> {
    let args = ("org.bluez.Adapter1", "Powered", on.to_variant()).to_variant();
    call(
        path,
        "org.freedesktop.DBus.Properties",
        "Set",
        Some(&args),
        2000,
    )
    .map(|_| ())
}

#[cfg(feature = "settings-app")]
pub fn connection(path: &str, connect: bool) -> Result<(), String> {
    call(
        path,
        "org.bluez.Device1",
        if connect { "Connect" } else { "Disconnect" },
        None,
        15000,
    )
    .map(|_| ())
}
