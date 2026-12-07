//! Import GNOME Clocks' serialized libgweather locations without requiring Weather at startup.
use gio::{glib, prelude::*};
use glib::translate::{ToGlibPtr, from_glib_full};
use std::{
    ffi::{CStr, c_char},
    sync::{
        OnceLock,
        mpsc::{self, Receiver},
    },
    time::Instant,
};
type Obj = *mut glib::gobject_ffi::GObject;
struct LocationsApi {
    world: unsafe extern "C" fn() -> Obj,
    deserialize: unsafe extern "C" fn(Obj, *mut glib::ffi::GVariant) -> Obj,
    zone: unsafe extern "C" fn(Obj) -> *const c_char,
    city: unsafe extern "C" fn(Obj) -> *mut c_char,
    _lib: libloading::Library,
}
fn api() -> Option<&'static LocationsApi> {
    static API: OnceLock<Option<LocationsApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let lib = libloading::Library::new("libgweather-4.so.0").ok()?;
        Some(LocationsApi {
            world: *lib.get(b"gweather_location_get_world\0").ok()?,
            deserialize: *lib.get(b"gweather_location_deserialize\0").ok()?,
            zone: *lib.get(b"gweather_location_get_timezone_str\0").ok()?,
            city: *lib.get(b"gweather_location_get_city_name\0").ok()?,
            _lib: lib,
        })
    })
    .as_ref()
}
fn read(address: Option<String>) -> Vec<(String, String)> {
    let mut saved = Vec::new();
    if let Some(address) = address
        && let Ok(bus) = gio::DBusConnection::for_address_sync(
            &address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        )
        && let Ok(r) = bus.call_sync(
            Some("org.gnome.clocks"),
            "/org/gnome/clocks",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&("org.gnome.Shell.ClocksIntegration", "Locations").to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
            gio::Cancellable::NONE,
        )
    {
        saved.extend(
            r.child_get::<glib::Variant>(0)
                .iter()
                .filter_map(|v| v.as_variant()),
        );
    }
    if saved.is_empty()
        && let Some(source) = gio::SettingsSchemaSource::default()
    {
        for (name, key) in [
            ("org.gnome.clocks", "world-clocks"),
            ("org.gnome.shell.world-clocks", "locations"),
        ] {
            let Some(schema) = source.lookup(name, true).filter(|s| s.has_key(key)) else {
                continue;
            };
            let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
            for v in settings.value(key).iter() {
                if v.type_().as_str() == "v"
                    && let Some(value) = v.as_variant()
                {
                    saved.push(value)
                } else if v.type_().as_str() == "a{sv}"
                    && let Some(value) =
                        glib::VariantDict::new(Some(&v)).lookup_value("location", None)
                {
                    saved.push(value)
                }
            }
            if !saved.is_empty() {
                break;
            }
        }
    }
    if saved.is_empty() {
        return vec![];
    }
    let Some(api) = api() else { return vec![] };
    // libgweather returns owned GObjects for both constructors and an owned string for the city.
    unsafe {
        let world = (api.world)();
        if world.is_null() {
            return vec![];
        }
        let _world: glib::Object = from_glib_full(world);
        saved
            .iter()
            .take(64)
            .filter(|v| v.type_().as_str() == "(uv)")
            .filter_map(|v| {
                let loc = (api.deserialize)(world, v.to_glib_none().0);
                if loc.is_null() {
                    return None;
                }
                let _loc: glib::Object = from_glib_full(loc);
                let zone = (api.zone)(loc);
                if zone.is_null() {
                    return None;
                }
                let zone = CStr::from_ptr(zone).to_str().ok()?.to_string();
                zone.parse::<chrono_tz::Tz>().ok()?;
                let raw = (api.city)(loc);
                let city = if raw.is_null() {
                    zone.rsplit('/').next()?.replace('_', " ")
                } else {
                    let city: glib::GString = from_glib_full(raw);
                    city.to_string()
                };
                Some((city, zone))
            })
            .collect()
    }
}
#[derive(Default)]
pub struct Clocks {
    pub entries: Vec<(String, String)>,
    rx: Option<Receiver<Vec<(String, String)>>>,
    last: Option<Instant>,
}
impl Clocks {
    pub fn poll(&mut self, open: bool, address: Option<&str>) -> bool {
        let mut changed = false;
        if let Some(entries) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) {
            self.rx = None;
            changed = entries != self.entries;
            self.entries = entries;
        }
        if open && self.rx.is_none() && self.last.is_none_or(|t| t.elapsed().as_secs() >= 10) {
            let address = address.map(str::to_string);
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            self.last = Some(Instant::now());
            std::thread::spawn(move || {
                let _ = tx.send(read(address));
            });
        }
        changed
    }
}

/// Resolve the provider's city against GNOME Weather's saved GWeatherLocation objects.
pub fn weather_city(name: &str) -> Option<(glib::Object, &'static libloading::Library)> {
    let source = gio::SettingsSchemaSource::default()?;
    let api = api()?;
    unsafe {
        let raw = (api.world)();
        if raw.is_null() {
            return None;
        }
        let world: glib::Object = from_glib_full(raw);
        for key in ["org.gnome.Weather", "org.gnome.shell.weather"] {
            let Some(schema) = source.lookup(key, true).filter(|s| s.has_key("locations")) else {
                continue;
            };
            let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
            let list = settings.value("locations");
            if list.type_().as_str() != "av" {
                continue;
            }
            for v in list
                .iter()
                .filter_map(|v| v.as_variant())
                .filter(|v| v.type_().as_str() == "(uv)")
                .take(64)
            {
                let loc = (api.deserialize)(world.as_ptr(), v.to_glib_none().0);
                if loc.is_null() {
                    continue;
                }
                let location: glib::Object = from_glib_full(loc);
                let city = (api.city)(loc);
                if !city.is_null() {
                    let city: glib::GString = from_glib_full(city);
                    if city.eq_ignore_ascii_case(name) {
                        return Some((location, &api._lib));
                    }
                }
            }
        }
    }
    None
}
