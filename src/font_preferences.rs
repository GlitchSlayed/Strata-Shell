//! Desktop family names used by the shell, Settings and the settings portal.
pub const INTERFACE: [&str; 2] = ["Ubuntu Sans", "Adwaita Sans"];

pub fn family(gnome: bool) -> &'static str {
    INTERFACE[usize::from(gnome)]
}

pub fn monospace(gnome: bool) -> &'static str {
    if gnome {
        "Adwaita Mono"
    } else {
        "Ubuntu Sans Mono"
    }
}

/// Pango descriptions may specify several family names in order of preference.
pub fn families(description_family: &str) -> impl Iterator<Item = &str> {
    description_family.split(',').map(str::trim).filter(|name| !name.is_empty())
}
