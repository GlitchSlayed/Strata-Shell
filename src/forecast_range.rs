//! Native libgweather hourly high/low. Providers require the distributing application's contact.
use chrono::{Local, NaiveDate, TimeZone};
use gio::{glib, prelude::*};
use glib::translate::from_glib_full;
use std::{
    cell::Cell,
    ffi::{CString, c_char},
    rc::Rc,
    time::{Duration, Instant},
};
type Obj = *mut glib::gobject_ffi::GObject;
fn today_range(day: NaiveDate, hourly: impl Iterator<Item = (i64, f64)>) -> Option<(i32, i32)> {
    hourly
        .filter(|(time, t)| {
            t.is_finite()
                && Local
                    .timestamp_opt(*time, 0)
                    .single()
                    .is_some_and(|d| d.date_naive() == day)
        })
        .map(|(_, t)| t.round() as i32)
        .fold(None, |range, t| {
            Some(range.map_or((t, t), |(lo, hi): (i32, i32)| (lo.min(t), hi.max(t))))
        })
}
pub fn get(city: &str) -> Option<(i32, i32)> {
    let contact = std::env::var("STRATA_WEATHER_CONTACT").or_else(|_|std::env::var("AURORA_WEATHER_CONTACT"))
        .ok()
        .or_else(|| option_env!("STRATA_WEATHER_CONTACT").map(String::from))?;
    if !(contact.starts_with("https://") || contact.contains('@')) {
        return None;
    }
    let contact = CString::new(contact).ok()?;
    let ctx = glib::MainContext::new();
    ctx.with_thread_default(|| {
        let (loc, lib) = crate::clock_locations::weather_city(city)?;
        // All symbols below are public libgweather-4 ABI. The location, info and library
        // are kept alive until their borrowed forecast list has been consumed.
        unsafe {
            let new = lib
                .get::<unsafe extern "C" fn(Obj) -> Obj>(b"gweather_info_new\0")
                .ok()?;
            let set_id = lib
                .get::<unsafe extern "C" fn(Obj, *const c_char)>(
                    b"gweather_info_set_application_id\0",
                )
                .ok()?;
            let set_contact = lib
                .get::<unsafe extern "C" fn(Obj, *const c_char)>(
                    b"gweather_info_set_contact_info\0",
                )
                .ok()?;
            let providers = lib
                .get::<unsafe extern "C" fn(Obj, i32)>(b"gweather_info_set_enabled_providers\0")
                .ok()?;
            let update = lib
                .get::<unsafe extern "C" fn(Obj)>(b"gweather_info_update\0")
                .ok()?;
            let abort = lib
                .get::<unsafe extern "C" fn(Obj)>(b"gweather_info_abort\0")
                .ok()?;
            let forecasts = lib
                .get::<unsafe extern "C" fn(Obj) -> *mut glib::ffi::GSList>(
                    b"gweather_info_get_forecast_list\0",
                )
                .ok()?;
            let when = lib
                .get::<unsafe extern "C" fn(Obj, *mut libc::time_t) -> i32>(
                    b"gweather_info_get_value_update\0",
                )
                .ok()?;
            let temperature = lib
                .get::<unsafe extern "C" fn(Obj, i32, *mut f64) -> i32>(
                    b"gweather_info_get_value_temp\0",
                )
                .ok()?;
            let info = new(loc.as_ptr());
            if info.is_null() {
                return None;
            }
            let owned: glib::Object = from_glib_full(info);
            set_id(info, c"io.strata.Shell".as_ptr());
            set_contact(info, contact.as_ptr());
            providers(info, 1 | 8 | 16);
            let done = Rc::new(Cell::new(false));
            let ready = done.clone();
            owned.connect_local("updated", false, move |_| {
                ready.set(true);
                None
            });
            update(info);
            let start = Instant::now();
            while !done.get() && start.elapsed() < Duration::from_secs(12) {
                for _ in 0..32 {
                    if !ctx.iteration(false) {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if !done.get() {
                abort(info);
                return None;
            }
            let mut node = forecasts(info);
            let mut entries = Vec::new();
            while !node.is_null() {
                let item = (*node).data.cast();
                let mut stamp = 0;
                let mut temp = 0.;
                if when(item, &mut stamp) != 0 && temperature(item, 1, &mut temp) != 0 {
                    entries.push((stamp as i64, temp));
                }
                node = (*node).next;
            }
            today_range(Local::now().date_naive(), entries.into_iter())
        }
    })
    .ok()
    .flatten()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excludes_other_days_and_missing_measurements() {
        let t = Local::now();
        let day = t.date_naive();
        let entries = [
            (t.timestamp(), 12.8),
            (t.timestamp(), 4.2),
            (t.timestamp(), f64::NAN),
            (t.timestamp() + 172800, 97.),
        ];
        assert_eq!(today_range(day, entries.into_iter()), Some((4, 13)));
        assert_eq!(today_range(day, std::iter::empty()), None);
    }
}
