//! Read saved locations and localized conditions from GNOME Weather's background provider.
use gio::{glib, prelude::*};
use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver},
    time::Instant,
};
const NAME: &str = "org.gnome.Weather.BackgroundService";
const PATH: &str = "/org/gnome/Weather/BackgroundService";
#[derive(Clone, PartialEq)]
pub struct Forecast {
    pub city: String,
    pub summary: String,
    pub temperature: Option<String>,
    pub range: Option<(i32, i32)>,
    pub icon: String,
}
pub const SCENE_WIDTH: i32 = 72;
pub const SCENE_HEIGHT: i32 = 56;
const PADDING: i32 = 12;

impl Forecast {
    pub fn height(&self, scale: f32) -> i32 {
        let lines = if self.range.is_some() { 60. } else { 40. };
        2 * PADDING + SCENE_HEIGHT.max((lines * scale).ceil() as i32)
    }
}

// GNOME Weather supplies localized conditions and a formatted temperature in one field.
// Keep the complete provider text when the unit or number cannot be separated safely.
fn conditions_and_temperature(description: &str) -> (&str, Option<String>) {
    let Some((degree, _)) = description.match_indices('°').next() else {
        return (description, None);
    };
    let before = description[..degree].trim_end();
    let numeric = |c: char| c.is_numeric() || matches!(c, '.' | ',' | '٫' | '−' | '-' | '+');
    let start = before.trim_end_matches(numeric).len();
    let number = &before[start..];
    if !number.chars().any(char::is_numeric) || !number.ends_with(char::is_numeric) {
        return (description, None);
    }
    let after = description[degree + '°'.len_utf8()..].trim_start();
    let (unit, after) = match after.strip_prefix(['C', 'F']) {
        Some(rest) => (&after[..1], rest),
        None => ("", after),
    };
    let separator = |c: char| c.is_whitespace() || matches!(c, ',' | '،' | '，' | ';' | '·');
    let left = before[..start].trim_end_matches(separator);
    let right = after.trim_start_matches(separator);
    if !left.is_empty() && !right.is_empty() {
        return (description, None);
    }
    (
        if left.is_empty() { right } else { left },
        Some(format!("{number}°{unit}")),
    )
}

#[derive(Default)]
pub struct Weather {
    pub address: Option<String>,
    pub report: Option<Forecast>,
    pub available: bool,
    pending: Option<Receiver<Option<Option<Forecast>>>>,
    last: Option<(String, Instant)>,
}
fn query(address: Option<String>, city: String) -> Option<Option<Forecast>> {
    let addr = match address {
        Some(a) => a.into(),
        None => gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .ok()?,
    };
    let bus = gio::DBusConnection::for_address_sync(
        &addr,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
    .ok()?;
    let call = |method: &str, args: &glib::Variant| {
        bus.call_sync(
            Some(NAME),
            PATH,
            "org.gnome.Shell.SearchProvider2",
            method,
            Some(args),
            None,
            gio::DBusCallFlags::NONE,
            12000,
            gio::Cancellable::NONE,
        )
        .ok()
    };
    let hits = call("GetInitialResultSet", &(vec![city],).to_variant())?
        .get::<(Vec<String>,)>()?
        .0;
    let Some(id) = hits.into_iter().next() else {
        return Some(None);
    };
    let result = call("GetResultMetas", &(vec![id],).to_variant())?;
    let (mut items,) = result.get::<(Vec<HashMap<String, glib::Variant>>,)>()?;
    let item = items.pop()?;
    let icon = item
        .get("icon")
        .and_then(gio::Icon::deserialize)
        .and_then(|i| i.downcast::<gio::ThemedIcon>().ok())
        .and_then(|i| i.names().first().map(ToString::to_string))
        .unwrap_or_default();
    let (summary, temperature) = conditions_and_temperature(item.get("description")?.str()?);
    Some(Some(Forecast {
        range: crate::forecast_range::get(item.get("name")?.str()?),
        city: item.get("name")?.str()?.to_owned(),
        summary: summary.to_owned(),
        temperature,
        icon,
    }))
}
impl Weather {
    pub fn card_height(&self, show_hint: bool, scale: f32) -> i32 {
        self.report
            .as_ref()
            .map_or(if self.available && show_hint { 48 } else { 0 }, |f| {
                f.height(scale)
            })
    }

    pub fn poll(&mut self, open: bool, filter: &str) -> bool {
        let mut changed = false;
        if let Some(result) = self.pending.as_ref().and_then(|r| r.try_recv().ok()) {
            self.pending = None;
            let available = result.is_some();
            let report = result.flatten();
            changed = self.available != available || self.report != report;
            self.available = available;
            self.report = report;
        }
        if open
            && self.pending.is_none()
            && self.last.as_ref().is_none_or(|(name, at)| {
                name != filter
                    || at.elapsed().as_secs() >= if self.report.is_some() { 600 } else { 60 }
            })
        {
            let (tx, rx) = mpsc::channel();
            let addr = self.address.clone();
            let city = filter.to_owned();
            self.last = Some((city.clone(), Instant::now()));
            std::thread::spawn(move || {
                let _ = tx.send(query(addr, city));
            });
            self.pending = Some(rx);
        }
        changed
    }
}
pub fn kind(icon: &str) -> i32 {
    for (s, k) in [
        ("storm", 6),
        ("snow", 5),
        ("shower", 4),
        ("rain", 4),
        ("fog", 3),
        ("windy", 3),
        ("overcast", 2),
        ("cloud", 1),
        ("clear", 0),
    ] {
        if icon.contains(s) {
            return k;
        }
    }
    2
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_replies_invalidate_only_changed_forecast_or_availability() {
        let mut weather = Weather::default();
        let mut receive = |reply| {
            let (tx, rx) = mpsc::channel();
            tx.send(reply).unwrap();
            weather.pending = Some(rx);
            weather.poll(false, "")
        };
        let rain = Forecast {
            city: "Oslo".into(), summary: "Light rain".into(), temperature: Some("6°C".into()),
            range: None, icon: "weather-showers".into(),
        };
        assert!(!receive(None));
        assert!(receive(Some(None)));
        assert!(!receive(Some(None)));
        assert!(receive(Some(Some(rain.clone()))));
        assert!(!receive(Some(Some(rain.clone()))));
        assert!(receive(Some(Some(Forecast { icon: "weather-clear-night".into(), ..rain }))));
        assert!(receive(None));
        assert!(!receive(None));
    }

    #[test]
    fn separates_localized_temperature_without_losing_unknown_conditions() {
        for (source, conditions, temp) in [
            ("Light rain, 6 °C", "Light rain", Some("6°C")),
            ("−4,5 °F, neige", "neige", Some("−4,5°F")),
            ("Nublado, 14°", "Nublado", Some("14°")),
            ("Fog", "Fog", None),
            (
                "Feels like 5°C in the shade",
                "Feels like 5°C in the shade",
                None,
            ),
        ] {
            let (summary, value) = conditions_and_temperature(source);
            assert_eq!((summary, value.as_deref()), (conditions, temp));
        }
    }
}
