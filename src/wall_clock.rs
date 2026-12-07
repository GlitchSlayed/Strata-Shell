//! Locale-aware panel clock. Format once per displayed minute or second.
use chrono::{DateTime, Local};
use std::sync::LazyLock;
use crate::shell_ui::SettingsInputs;
use strata_shell::{clock_preferences::Preference, config::Config};

static FORMATS: LazyLock<[&str; 16]> = LazyLock::new(|| {
    let locale = ["LC_ALL", "LC_TIME", "LANG"].into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "C".into());
    let languages = gio::glib::locale_variants(&locale);
    crate::translations::resolve(languages.iter().map(|s| s.as_str()), include_str!("../data/wall-clock.tsv"), [
        "%R", "%R:%S", "%l:%M %p", "%l:%M:%S %p",
        "%a %R", "%a %R:%S", "%a %l:%M %p", "%a %l:%M:%S %p",
        "%b %-e_%R", "%b %-e_%R:%S", "%b %-e_%l:%M %p", "%b %-e_%l:%M:%S %p",
        "%a %b %-e_%R", "%a %b %-e_%R:%S", "%a %b %-e_%l:%M %p", "%a %b %-e_%l:%M:%S %p",
    ])
});

pub fn time_label(local: chrono::NaiveDateTime, hour24: bool) -> String {
    let format = FORMATS[if hour24 { 0 } else { 2 }];
    gio::glib::DateTime::from_unix_utc(local.and_utc().timestamp())
        .and_then(|time| time.format(format))
        .map_or_else(|_| local.format("%H:%M").to_string(), |label| label.trim().into())
}

pub struct Clock {
    inputs: SettingsInputs<[Option<bool>; 4]>,
    hour24: bool,
    format: usize,
    stamp: Option<(i64, i32)>,
    text: String,
}

impl Clock {
    pub fn new(config: &Config, desktop: Option<&gio::Settings>) -> Self {
        let mut clock = Self {
            inputs: SettingsInputs::new(desktop, &Preference::ALL.map(Preference::key)),
            hour24: true,
            format: 0,
            stamp: None,
            text: String::new(),
        };
        clock.configure(config);
        clock
    }

    pub fn configure(&mut self, config: &Config) -> bool {
        let overrides = [config.clock_24h, config.clock_seconds, config.clock_date, config.clock_weekday];
        if !self.inputs.changed(overrides) {
            return false;
        }
        let desktop = self.inputs.settings();
        let [hour24, seconds, date, weekday] = Preference::ALL.map(|p| p.read(config, desktop));
        let format = 8 * usize::from(date) + 4 * usize::from(weekday) + 2 * usize::from(!hour24) + usize::from(seconds);
        let changed = self.format != format;
        if changed { self.stamp = None; }
        self.format = format;
        self.hour24 = hour24;
        changed
    }

    pub fn hour24(&self) -> bool { self.hour24 }
    pub fn label(&self) -> &str { &self.text }

    pub fn update(&mut self, now: DateTime<Local>) -> &str {
        let second = now.timestamp();
        let offset = now.offset().local_minus_utc();
        let tick = if self.format % 2 == 1 { second } else { second.div_euclid(60) };
        if self.stamp != Some((tick, offset)) {
            // Use the same UTC offset as the tick, including across daylight-saving transitions.
            self.text = gio::glib::DateTime::from_unix_utc(second + i64::from(offset))
                .and_then(|time| time.format(FORMATS[self.format]))
                .map_or_else(|_| now.format("%H:%M").to_string(), |text| text.replace(['_', ' '], " "));
            self.stamp = Some((tick, offset));
        }
        self.label()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use gio::prelude::SettingsExt;

    #[test]
    fn desktop_clock_changes_and_resets_override_cached_config() {
        let schema = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup("org.gnome.desktop.interface", true));
        let Some(schema) = schema else { return };
        let backend = gio::memory_settings_backend_new();
        let observer = gio::Settings::new_full(&schema, Some(&backend), None);
        let writer = gio::Settings::new_full(&schema, Some(&backend), None);
        let mut config = Config { clock_24h: Some(true), clock_seconds: Some(false), ..Config::default() };
        let mut clock = Clock::new(&config, Some(&observer));
        let now = Local.with_ymd_and_hms(2026, 12, 2, 13, 20, 30).single().unwrap();
        let minutes = clock.update(now).to_owned();
        writer.set_boolean("clock-show-seconds", true).unwrap();
        assert!(clock.configure(&config));
        let seconds = clock.update(now).to_owned();
        assert_ne!(minutes, seconds);
        assert!(!clock.configure(&config));

        config.clock_weekday = Some(true);
        assert!(clock.configure(&config));
        assert_ne!(clock.update(now), seconds);
        config.clock_weekday = Some(false);
        writer.reset("clock-show-seconds");
        assert!(clock.configure(&config));
        assert_eq!(clock.update(now), minutes);

        writer.set_string("clock-format", "12h").unwrap();
        assert!(clock.configure(&config));
        assert!(!clock.hour24());
        writer.reset("clock-format");
        assert!(clock.configure(&config));
        assert!(clock.hour24());
    }

    #[test]
    fn same_minute_reuses_label_until_seconds_are_enabled() {
        let mut config = Config { clock_date: Some(false), clock_24h: Some(true), ..Config::default() };
        let mut clock = Clock::new(&config, None);
        let now = Local.with_ymd_and_hms(2026, 12, 2, 13, 20, 30).single().unwrap();
        let later = now + Duration::seconds(1);
        let minute = clock.update(now).to_owned();
        assert_eq!(clock.update(later), minute);
        config.clock_seconds = Some(true);
        assert!(clock.configure(&config));
        let seconds = clock.update(now).to_owned();
        assert_ne!(minute, seconds);
        assert_ne!(clock.update(later), seconds);
        assert!(!clock.configure(&config));
    }
}
