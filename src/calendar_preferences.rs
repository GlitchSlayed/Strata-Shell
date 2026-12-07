//! Desktop calendar schema shared by the compositor and the Settings panel.
pub const FIRST_DAY: &str = "week-start-day";
pub const WEEK_NUMBERS: &str = "show-weekdate";
pub const DAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

pub fn desktop() -> Option<(gio::SettingsSchema, gio::Settings)> {
    let schema =
        gio::SettingsSchemaSource::default()?.lookup("org.gnome.desktop.calendar", true)?;
    let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
    Some((schema, settings))
}
