//! Freedesktop notification sound hints and asynchronous libcanberra playback.
use gio::prelude::*;
use std::{
    ffi::{CString, c_char, c_int, c_void},
    path::Path,
    ptr,
    sync::mpsc::{self, SyncSender},
};

#[derive(Debug, PartialEq)]
pub enum Sound {
    Event(String),
    File(String),
}

impl Sound {
    pub fn from_hints(hints: &gio::glib::VariantDict) -> Option<Self> {
        if hints.lookup::<bool>("suppress-sound").ok().flatten() == Some(true) {
            return None;
        }
        if let Some(name) = hints
            .lookup::<String>("sound-name")
            .ok()
            .flatten()
            .filter(|s| !s.is_empty() && !s.contains('/'))
        {
            return Some(Self::Event(name));
        }
        hints
            .lookup::<String>("sound-file")
            .ok()
            .flatten()
            .filter(|s| Path::new(s).is_absolute())
            .map(Self::File)
    }
}

type Create = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
type Play = unsafe extern "C" fn(*mut c_void, u32, *const c_char, ...) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void) -> c_int;

pub struct Player {
    queue: SyncSender<(Sound, String)>,
    settings: Option<gio::Settings>,
}

impl Player {
    pub fn new() -> Option<Self> {
        // libcanberra copies the property strings and plays asynchronously. Keep the
        // library loaded until its context has stopped every outstanding stream.
        let library = unsafe { libloading::Library::new("libcanberra.so.0") }.ok()?;
        let create: Create = unsafe { *library.get(b"ca_context_create\0").ok()? };
        let play: Play = unsafe { *library.get(b"ca_context_play\0").ok()? };
        let destroy: Destroy = unsafe { *library.get(b"ca_context_destroy\0").ok()? };
        let (queue, requests) = mpsc::sync_channel::<(Sound, String)>(8);
        std::thread::Builder::new()
            .name("strata-event-sound".into())
            .spawn(move || {
                let _library = library;
                let mut context: *mut c_void = ptr::null_mut();
                for (sound, theme) in requests {
                    let (property, value) = match sound {
                        Sound::Event(name) => (c"event.id", name),
                        Sound::File(file) if Path::new(&file).is_file() => {
                            (c"media.filename", file)
                        }
                        Sound::File(_) => continue,
                    };
                    let (Ok(value), Ok(theme)) = (CString::new(value), CString::new(theme)) else {
                        continue;
                    };
                    if context.is_null() && unsafe { create(&mut context) } < 0 {
                        continue;
                    }
                    unsafe {
                        play(
                            context,
                            0,
                            property.as_ptr(),
                            value.as_ptr(),
                            c"canberra.xdg-theme.name".as_ptr(),
                            theme.as_ptr(),
                            c"application.name".as_ptr(),
                            c"Strata Shell".as_ptr(),
                            c"media.role".as_ptr(),
                            c"event".as_ptr(),
                            ptr::null::<c_char>(),
                        );
                    }
                }
                if !context.is_null() {
                    unsafe {
                        destroy(context);
                    }
                }
            })
            .ok()?;
        let settings = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup("org.gnome.desktop.sound", true))
            .filter(|schema| schema.has_key("event-sounds") && schema.has_key("theme-name"))
            .map(|schema| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None));
        Some(Self { queue, settings })
    }

    pub fn play(&self, sound: Sound) {
        if self
            .settings
            .as_ref()
            .is_some_and(|s| !s.boolean("event-sounds"))
        {
            return;
        }
        let theme = self
            .settings
            .as_ref()
            .map(|s| s.string("theme-name").to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "freedesktop".into());
        let _ = self.queue.try_send((sound, theme));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_event_takes_precedence_and_suppression_overrides_both_hints() {
        let hints = gio::glib::VariantDict::new(None);
        assert_eq!(Sound::from_hints(&hints), None);
        hints.insert("sound-file", "relative.wav");
        assert_eq!(Sound::from_hints(&hints), None);
        hints.insert("sound-file", "/tmp/notify.wav");
        assert_eq!(
            Sound::from_hints(&hints),
            Some(Sound::File("/tmp/notify.wav".into()))
        );
        hints.insert("sound-name", "message-new-instant");
        assert_eq!(
            Sound::from_hints(&hints),
            Some(Sound::Event("message-new-instant".into()))
        );
        hints.insert("suppress-sound", true);
        assert_eq!(Sound::from_hints(&hints), None);
    }
}
