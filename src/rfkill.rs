//! GNOME's session radio service owns the software and hardware airplane switches.
use gio::{glib::Variant, prelude::*};
use std::{cell::OnceCell, collections::BTreeMap, rc::Rc};

const NAME: &str = "org.gnome.SettingsDaemon.Rfkill";
const PATH: &str = "/org/gnome/SettingsDaemon/Rfkill";

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct State {
    pub active: bool,
    pub hardware: bool,
}

#[derive(Default)]
pub struct Monitor {
    proxy: Rc<OnceCell<gio::DBusProxy>>,
    pub state: Option<State>,
}

impl Monitor {
    pub fn start(&self) {
        let target = self.proxy.clone();
        gio::DBusProxy::for_bus(
            gio::BusType::Session,
            gio::DBusProxyFlags::GET_INVALIDATED_PROPERTIES,
            None,
            NAME,
            PATH,
            NAME,
            gio::Cancellable::NONE,
            move |result| {
                if let Ok(proxy) = result {
                    let _ = target.set(proxy);
                }
            },
        );
    }

    pub fn refresh(&mut self) -> bool {
        let next = self.proxy.get().and_then(|proxy| {
            proxy.name_owner()?;
            let property = |name| proxy.cached_property(name)?.get::<bool>();
            if !property("HasAirplaneMode")? || !property("ShouldShowAirplaneMode")? {
                return None;
            }
            Some(State {
                active: property("AirplaneMode")?,
                hardware: property("HardwareAirplaneMode")?,
            })
        });
        let changed = next != self.state;
        self.state = next;
        changed
    }
}

/// A key event may arrive before the panel refreshes, so read the current switch
/// and hardware lock together on the service worker before requesting a change.
pub fn toggle(bluetooth: bool) -> Result<(), String> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    let call = |method: &str, args: Variant| {
        bus.call_sync(
            Some(NAME),
            PATH,
            "org.freedesktop.DBus.Properties",
            method,
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            1500,
            gio::Cancellable::NONE,
        )
        .map_err(|e| e.to_string())
    };
    let reply = call("GetAll", (NAME,).to_variant())?;
    let (props,) = reply
        .get::<(BTreeMap<String, Variant>,)>()
        .ok_or("Invalid radio properties")?;
    let (active, hardware) = if bluetooth {
        ("BluetoothAirplaneMode", "BluetoothHardwareAirplaneMode")
    } else {
        ("AirplaneMode", "HardwareAirplaneMode")
    };
    if props.get(hardware).and_then(Variant::get) == Some(true) {
        return Ok(());
    }
    let current = props
        .get(active)
        .and_then(Variant::get::<bool>)
        .ok_or("Radio switch unavailable")?;
    call("Set", (NAME, active, (!current).to_variant()).to_variant())?;
    Ok(())
}
