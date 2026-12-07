//! WirePlumber volume changes shared by media keys and Quick Settings.
use crate::system_command::run;
use gio::prelude::SettingsExt;
use strata_shell::sound_preferences;

pub const SPEAKERS: &str = "@DEFAULT_AUDIO_SINK@";
pub const MICROPHONE: &str = "@DEFAULT_AUDIO_SOURCE@";

#[derive(Clone, Copy, Debug, PartialEq)]
struct Level {
    percent: u32,
    muted: bool,
}
impl Level {
    fn parse(text: &str) -> Option<Self> {
        let value: f32 = text
            .strip_prefix("Volume:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        if !value.is_finite() || value < 0. {
            return None;
        }
        Some(Self {
            percent: (value * 100.).round() as u32,
            muted: text.contains("[MUTED]"),
        })
    }

    fn step(self, up: bool, amount: u32, maximum: u8) -> Self {
        if up {
            let percent = if self.muted && self.percent > 0 {
                self.percent
            } else {
                self.percent.saturating_add(amount).min(maximum.into())
            };
            Self {
                percent,
                muted: false,
            }
        } else {
            let percent = self.percent.saturating_sub(amount);
            Self {
                percent,
                muted: self.muted || percent == 0,
            }
        }
    }

    fn read(target: &str) -> Result<Self, String> {
        Self::parse(&run("wpctl", &["get-volume", target])?)
            .ok_or_else(|| "Unrecognized WirePlumber volume".into())
    }

    fn apply(self, target: &str, previous: Self) -> Result<String, String> {
        if self.percent != previous.percent {
            run(
                "wpctl",
                &["set-volume", target, &format!("{}%", self.percent)],
            )?;
        }
        if self.muted != previous.muted {
            run(
                "wpctl",
                &["set-mute", target, if self.muted { "1" } else { "0" }],
            )?;
        }
        Ok(String::new())
    }
}

pub fn display_level(text: &str) -> Option<(u8, bool)> {
    Level::parse(text).map(|v| {
        (
            v.percent.min(u32::from(sound_preferences::BOOST_LIMIT)) as u8,
            v.muted,
        )
    })
}

fn desktop_step() -> Option<u32> {
    let schema = gio::SettingsSchemaSource::default()?
        .lookup("org.gnome.settings-daemon.plugins.media-keys", true)?;
    if !schema.has_key("volume-step") {
        return None;
    }
    let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
    Some(settings.int("volume-step").clamp(1, 20) as u32)
}

pub fn step(up: bool, precise: bool) -> Result<String, String> {
    let previous = Level::read(SPEAKERS)?;
    let amount = if precise {
        2
    } else {
        desktop_step().unwrap_or(6)
    };
    previous
        .step(
            up,
            amount,
            sound_preferences::maximum(sound_preferences::settings().as_ref()),
        )
        .apply(SPEAKERS, previous)
}

pub fn snap_percent(value: u8, maximum: u8) -> u8 {
    if maximum > 100 && value.abs_diff(100) < 4 { 100 } else { value }
}

/// Retain motion inside the normal-volume mark so successive small steps can leave it.
#[derive(Default)]
pub struct ScrollGain {
    unsnapped: Option<u8>,
}
impl ScrollGain {
    fn adjust(&mut self, current: u32, delta: i16, maximum: u8) -> u8 {
        let base = match self.unsnapped.take() {
            Some(raw) if current == 100 && maximum > 100 => u32::from(raw),
            _ => current,
        };
        let raw = base.saturating_add_signed(i32::from(delta)).min(maximum.into()) as u8;
        let percent = snap_percent(raw, maximum);
        self.unsnapped = (raw != percent).then_some(raw);
        percent
    }

    pub fn apply(&mut self, target: &str, delta: i16) -> Result<String, String> {
        if delta == 0 { return Ok(String::new()); }
        let previous = Level::read(target)?;
        let start = if previous.muted { 0 } else { previous.percent };
        let maximum = sound_preferences::maximum(sound_preferences::settings().as_ref());
        let percent = self.adjust(start, delta, maximum);
        let result = Level { percent: percent.into(), muted: percent == 0 }.apply(target, previous);
        if result.is_err() { self.unsnapped = None; }
        result
    }
}

pub fn slider(target: &str, value: u8) -> Result<String, String> {
    let previous = Level::read(target)?;
    Level {
        percent: value
            .min(sound_preferences::maximum(
                sound_preferences::settings().as_ref(),
            ))
            .into(),
        muted: value == 0,
    }
    .apply(target, previous)
}

pub fn toggle(target: &str, from_slider_icon: bool) -> Result<String, String> {
    if !from_slider_icon {
        return run("wpctl", &["set-mute", target, "toggle"]);
    }
    let previous = Level::read(target)?;
    let percent = if previous.muted && previous.percent == 0 {
        25
    } else {
        previous.percent
    };
    Level {
        percent,
        muted: !previous.muted,
    }
    .apply(target, previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_snaps_to_normal_and_can_escape_in_either_direction() {
        let mut gain = ScrollGain::default();
        let mut current = 96;
        for (delta, expected) in [(2, 100), (2, 100), (2, 100), (2, 104),
                                  (-2, 100), (-2, 100), (-2, 100), (-2, 96)] {
            current = gain.adjust(current.into(), delta, 153);
            assert_eq!(current, expected);
        }
        assert_eq!(gain.adjust(96, 2, 100), 98);
        assert_eq!(gain.adjust(99, 2, 153), 100);
        assert_eq!(gain.adjust(60, 2, 153), 62);
    }

    #[test]
    fn key_steps_preserve_muted_gain_and_mute_at_zero() {
        let level = |percent, muted| Level { percent, muted };
        assert_eq!(level(50, true).step(true, 6, 100), level(50, false));
        assert_eq!(level(50, true).step(false, 6, 100), level(44, true));
        assert_eq!(level(2, false).step(false, 2, 100), level(0, true));
        assert_eq!(level(0, true).step(true, 6, 100), level(6, false));
        assert_eq!(level(99, false).step(true, 6, 100), level(100, false));
        assert_eq!(level(150, false).step(true, 6, 153), level(153, false));
        assert_eq!(level(120, false).step(false, 6, 100), level(114, false));
    }
}
