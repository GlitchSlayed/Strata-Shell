//! Clock settings shared by the panel, Settings and the desktop portal.
use crate::config::Config;
use gio::{glib::{Variant, variant::ToVariant}, prelude::SettingsExt};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Preference { Hour24, Seconds, Date, Weekday }

impl Preference {
    pub const ALL: [Self; 4] = [Self::Hour24, Self::Seconds, Self::Date, Self::Weekday];

    pub fn key(self) -> &'static str {
        match self {
            Self::Hour24 => "clock-format",
            Self::Seconds => "clock-show-seconds",
            Self::Date => "clock-show-date",
            Self::Weekday => "clock-show-weekday",
        }
    }

    fn stored(self, c: &Config) -> Option<bool> {
        match self {
            Self::Hour24 => c.clock_24h,
            Self::Seconds => c.clock_seconds,
            Self::Date => c.clock_date,
            Self::Weekday => c.clock_weekday,
        }
    }

    pub fn set_stored(self, c: &mut Config, value: Option<bool>) {
        match self {
            Self::Hour24 => c.clock_24h = value,
            Self::Seconds => c.clock_seconds = value,
            Self::Date => c.clock_date = value,
            Self::Weekday => c.clock_weekday = value,
        }
    }

    pub fn variant(self, enabled: bool) -> Variant {
        if self == Self::Hour24 {
            (if enabled { "24h" } else { "12h" }).to_variant()
        } else { enabled.to_variant() }
    }

    pub fn read(self, c: &Config, desktop: Option<&gio::Settings>) -> bool {
        let default = self.stored(c);
        let Some(s) = desktop.filter(|s| s.settings_schema().is_some_and(|schema| schema.has_key(self.key()))) else {
            return default.unwrap_or(matches!(self, Self::Hour24 | Self::Date));
        };
        if s.is_writable(self.key()) && s.user_value(self.key()).is_none()
            && let Some(value) = default { return value; }
        if self == Self::Hour24 { s.string(self.key()) == "24h" } else { s.boolean(self.key()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_date_and_weekday_preserve_legacy_configs() {
        let legacy = Config::parse(br#"{"clock_date":true}"#).unwrap();
        assert!(Preference::Weekday.read(&legacy, None));
        assert!(!Preference::Weekday.read(&Config::default(), None));
        let separate = Config::parse(br#"{"clock_date":false,"clock_weekday":true}"#).unwrap();
        assert!(!Preference::Date.read(&separate, None));
        assert!(Preference::Weekday.read(&separate, None));
    }

    #[test]
    fn desktop_user_values_override_saved_panel_preferences() {
        let Some(schema) = gio::SettingsSchemaSource::default().and_then(|s| s.lookup("org.gnome.desktop.interface", true)) else { return };
        let desktop = gio::Settings::new_full(&schema, Some(&gio::memory_settings_backend_new()), None);
        let legacy = Config::parse(br#"{"clock_24h":false,"clock_seconds":true}"#).unwrap();
        for (pref, before) in [(Preference::Hour24, false), (Preference::Seconds, true)] {
            assert_eq!(pref.read(&legacy, Some(&desktop)), before);
            desktop.set_value(pref.key(), &pref.variant(!before)).unwrap();
            assert_eq!(pref.read(&legacy, Some(&desktop)), !before);
            desktop.reset(pref.key());
            assert_eq!(pref.read(&legacy, Some(&desktop)), before);
        }
    }
}
