//! GNOME's shared sound preference and PulseAudio's +11 dB UI limit.
use gio::prelude::SettingsExt;

pub const BOOST_KEY: &str = "allow-volume-above-100-percent";
pub const BOOST_LIMIT: u8 = 153;

pub fn settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup("org.gnome.desktop.sound", true)?;
    schema
        .has_key(BOOST_KEY)
        .then(|| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None))
}
pub fn maximum(settings: Option<&gio::Settings>) -> u8 {
    if settings.is_some_and(|s| s.boolean(BOOST_KEY)) {
        BOOST_LIMIT
    } else {
        100
    }
}
