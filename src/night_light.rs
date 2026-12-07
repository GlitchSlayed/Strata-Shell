//! Local-time Night Light policy and display white-point adjustment.
use chrono::{DateTime, Datelike, Timelike, Utc};
use gio::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub enabled: bool,
    pub kelvin: u16,
    pub scheduled: bool,
    pub solar_schedule: bool,
    pub start: u16,
    pub end: u16,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: false,
            kelvin: 4000,
            scheduled: false,
            solar_schedule: false,
            start: 20 * 60,
            end: 6 * 60,
        }
    }
}

impl Preferences {
    pub fn normalize(&mut self) {
        self.kelvin = self.kelvin.clamp(1700, 6500);
        self.start = self.start.min(1439);
        self.end = self.end.min(1439);
    }

    fn active_at(&self, minute: u16) -> bool {
        self.enabled
            && (!self.scheduled
                || if self.start < self.end {
                    (self.start..self.end).contains(&minute)
                } else {
                    minute >= self.start || minute < self.end
                })
    }
}

const LOCATION_KEY: &str = "night-light-last-coordinates";

fn coordinates(value: (f64, f64)) -> Option<(f64, f64)> {
    ((-90.0..=90.0).contains(&value.0) && (-180.0..=180.0).contains(&value.1)).then_some(value)
}

/// NOAA fractional-year approximation. Apparent sunrise and sunset occur when
/// the center of the Sun crosses -0.833 degrees, including standard refraction.
fn after_sunset(now: DateTime<Utc>, (latitude, longitude): (f64, f64)) -> bool {
    let hour = f64::from(now.hour()) + f64::from(now.minute()) / 60.;
    let year_days = if now.date_naive().leap_year() {
        366.
    } else {
        365.
    };
    let gamma =
        std::f64::consts::TAU / year_days * (f64::from(now.ordinal0()) + (hour - 12.) / 24.);
    let (s, c) = gamma.sin_cos();
    let (s2, c2) = (2. * gamma).sin_cos();
    let (s3, c3) = (3. * gamma).sin_cos();
    let equation =
        229.18 * (0.000075 + 0.001868 * c - 0.032077 * s - 0.014615 * c2 - 0.040849 * s2);
    let declination = 0.006918 - 0.399912 * c + 0.070257 * s - 0.006758 * c2 + 0.000907 * s2
        - 0.002697 * c3
        + 0.00148 * s3;
    let hour_angle = (hour * 15. + equation / 4. + longitude - 180.).to_radians();
    let (slat, clat) = latitude.to_radians().sin_cos();
    let sin_altitude = slat * declination.sin() + clat * declination.cos() * hour_angle.cos();
    sin_altitude < (-0.833_f64).to_radians().sin()
}

pub struct Schedule {
    settings: Option<gio::Settings>,
    location_changed: std::rc::Rc<std::cell::Cell<bool>>,
    cached: Option<(i64, Preferences, Option<u16>)>,
}

impl Default for Schedule {
    fn default() -> Self {
        let settings = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup("org.gnome.settings-daemon.plugins.color", true))
            .filter(|schema| schema.has_key(LOCATION_KEY))
            .map(|schema| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None));
        let location_changed = std::rc::Rc::new(std::cell::Cell::new(false));
        if let Some(settings) = &settings {
            let changed = location_changed.clone();
            settings.connect_changed(Some(LOCATION_KEY), move |_, _| changed.set(true));
        }
        Self {
            settings,
            location_changed,
            cached: None,
        }
    }
}

impl Schedule {
    pub fn temperature(&mut self, prefs: Preferences) -> Option<u16> {
        if !prefs.enabled || !prefs.scheduled {
            return prefs.enabled.then_some(prefs.kelvin);
        }
        let now = Utc::now();
        let minute = now.timestamp().div_euclid(60);
        if !self.location_changed.replace(false)
            && let Some((last, old, result)) = self.cached
            && last == minute
            && old == prefs
        {
            return result;
        }
        let position = self
            .settings
            .as_ref()
            .filter(|_| prefs.solar_schedule)
            .and_then(|s| s.value(LOCATION_KEY).get::<(f64, f64)>())
            .and_then(coordinates);
        let active = match position {
            Some(position) => after_sunset(now, position),
            None => {
                let local = now.with_timezone(&chrono::Local);
                prefs.active_at((local.hour() * 60 + local.minute()) as u16)
            }
        };
        let result = active.then_some(prefs.kelvin);
        self.cached = Some((minute, prefs, result));
        result
    }
}

/// Approximate black-body sRGB white points, normalized to neutral at 6500 K.
pub fn gains(kelvin: u16) -> [f32; 4] {
    let t = f32::from(kelvin.clamp(1700, 6500)) / 100.;
    let green = |t: f32| 99.4708 * t.ln() - 161.1196;
    let blue = |t: f32| {
        if t <= 19. {
            0.
        } else {
            (138.5177 * (t - 10.).ln() - 305.0448).max(0.)
        }
    };
    [1., green(t) / green(65.), blue(t) / blue(65.), 1.]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solar_schedule_tracks_the_horizon_across_latitudes_and_longitudes() {
        use chrono::TimeZone;
        let june = |h, m| Utc.with_ymd_and_hms(2024, 6, 21, h, m, 0).unwrap();
        // Greenwich rises around 03:43 UTC and sets around 20:21 UTC.
        for (hour, minute, night) in [
            (3, 35, true),
            (3, 50, false),
            (20, 10, false),
            (20, 30, true),
        ] {
            assert_eq!(after_sunset(june(hour, minute), (51.48, 0.)), night);
        }
        assert!(!after_sunset(june(0, 0), (78., 15.)));
        assert!(after_sunset(june(12, 0), (-78., 15.)));
        assert!(!after_sunset(june(0, 0), (0., 179.9)));
        assert!(after_sunset(june(12, 0), (0., -179.9)));
        assert_eq!(coordinates((91., 181.)), None);
        assert_eq!(coordinates((f64::NAN, 0.)), None);
        assert_eq!(coordinates((0., 0.)), Some((0., 0.)));
    }

    #[test]
    fn local_schedule_covers_overnight_and_daytime_boundaries() {
        let mut p = Preferences {
            enabled: true,
            scheduled: true,
            ..Default::default()
        };
        assert!(p.active_at(1200) && p.active_at(0) && p.active_at(359));
        assert!(!p.active_at(360) && !p.active_at(1199));
        p.start = 360;
        p.end = 480;
        assert!(p.active_at(360) && !p.active_at(480));
        p.end = p.start;
        assert!(p.active_at(700));
        p.enabled = false;
        assert!(!p.active_at(700));
    }

    #[test]
    fn white_point_preserves_red_alpha_and_neutral_endpoint() {
        assert_eq!(gains(6500), [1.; 4]);
        let [r, g, b, a] = gains(4000);
        assert_eq!((r, a), (1., 1.));
        assert!(0. < b && b < g && g < r);
        assert_eq!(gains(1700)[2], 0.);
    }
}
