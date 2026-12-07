//! Hardware and media keys executed on the quick-settings service worker.
use crate::system_command::run;
use gio::prelude::*;

#[derive(Clone, Copy)]
pub enum DeviceKey {
    Repeat,
    KeyboardLight,
    RotationLock,
    Airplane(bool),
}

impl DeviceKey {
    pub fn apply(self, saved_light: &mut Option<u32>) -> Result<String, String> {
        match self {
            Self::Repeat => {
                let current = run("playerctl", &["loop"])?;
                let next = match current.as_str() {
                    "None" => "Playlist",
                    "Playlist" => "Track",
                    _ => "None",
                };
                run("playerctl", &["loop", next])
            }
            Self::KeyboardLight => {
                let get = |cmd| {
                    run("brightnessctl", &["--device=*::kbd_backlight", cmd])?
                        .parse::<u32>()
                        .map_err(|e| e.to_string())
                };
                let level = get("get")?;
                let target = if level > 0 {
                    *saved_light = Some(level);
                    0
                } else {
                    saved_light.unwrap_or(get("max")?)
                };
                run(
                    "brightnessctl",
                    &["--device=*::kbd_backlight", "set", &target.to_string()],
                )
            }
            Self::RotationLock => {
                let schema = gio::SettingsSchemaSource::default()
                    .and_then(|s| {
                        s.lookup("org.gnome.settings-daemon.peripherals.touchscreen", true)
                    })
                    .filter(|s| s.has_key("orientation-lock"))
                    .ok_or("Orientation settings unavailable")?;
                let s = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
                s.set_boolean("orientation-lock", !s.boolean("orientation-lock"))
                    .map_err(|e| e.to_string())?;
                Ok(String::new())
            }
            Self::Airplane(bluetooth) => crate::rfkill::toggle(bluetooth).map(|_| String::new()),
        }
    }
}
