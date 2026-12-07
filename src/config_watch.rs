//! Read and validate live preferences away from the Wayland and GLES threads.
use crate::config::Config;
use gio::prelude::SettingsExt;
use smithay::reexports::calloop::{
    LoopHandle,
    ping::{Ping, make_ping},
};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    sync::{Arc, mpsc::{self, Receiver, SyncSender}},
};

/// Compare actual file contents so in-place writes, coarse timestamps and missed
/// directory notifications all use the same validation path.
#[derive(Default)]
struct ConfigReader {
    bytes: Option<Vec<u8>>,
    parsed: Option<Arc<Config>>,
    scratch: Vec<u8>,
}

impl ConfigReader {
    // Cap the capacity of each retained byte buffer. Larger profiles still load normally.
    const BUFFER_BUDGET: usize = 256 * 1024;

    fn read(&mut self, path: &Path) -> Result<Arc<Config>, Box<dyn std::error::Error>> {
        self.scratch.clear();
        let contents = match File::open(path) {
            Ok(mut file) => {
                let read = file.read_to_end(&mut self.scratch);
                if self.scratch.capacity() > Self::BUFFER_BUDGET {
                    let transient = std::mem::take(&mut self.scratch);
                    read?;
                    return Ok(Arc::new(Config::parse(&transient)?));
                }
                read?;
                Some(self.scratch.as_slice())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        if let Some(parsed) = &self.parsed && self.bytes.as_deref() == contents {
            return Ok(parsed.clone());
        }
        let next = match contents {
            Some(bytes) => {
                let config = Config::parse(bytes)?;
                std::mem::swap(self.bytes.get_or_insert_with(Vec::new), &mut self.scratch);
                config
            }
            None => {
                self.bytes = None;
                Config::default()
            }
        };
        let next = Arc::new(next);
        self.parsed = Some(next.clone());
        Ok(next)
    }
}

/// On startup the shared desktop wins. Afterward either settings UI may change a preference.
#[derive(Clone, Copy)]
enum Preference {
    Light,
    Quiet,
}
struct SharedPreference {
    kind: Preference,
    settings: gio::Settings,
    key: &'static str,
    last: Option<bool>,
}
impl SharedPreference {
    fn open(kind: Preference) -> Option<Self> {
        let (schema, key) = match kind {
            Preference::Light => ("org.gnome.desktop.interface", "color-scheme"),
            Preference::Quiet => ("org.gnome.desktop.notifications", "show-banners"),
        };
        let schema = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
        schema.has_key(key).then(|| Self {
            kind,
            key,
            last: None,
            settings: gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None),
        })
    }

    fn sync(&mut self, config: Arc<Config>) -> Result<Arc<Config>, String> {
        let (local, desktop) = match self.kind {
            Preference::Light => (
                config.light,
                self.settings.string(self.key) != "prefer-dark",
            ),
            Preference::Quiet => (config.do_not_disturb, !self.settings.boolean(self.key)),
        };
        if local == desktop {
            self.last = Some(desktop);
            return Ok(config);
        }
        if self.last == Some(desktop) && self.settings.is_writable(self.key) {
            match self.kind {
                Preference::Light => self
                    .settings
                    .set_string(self.key, if local { "default" } else { "prefer-dark" }),
                Preference::Quiet => self.settings.set_boolean(self.key, !local),
            }
            .map_err(|e| e.to_string())?;
            self.last = Some(local);
            return Ok(config);
        }
        let mut updated = (*config).clone();
        match self.kind {
            Preference::Light => updated.light = desktop,
            Preference::Quiet => updated.do_not_disturb = desktop,
        }
        let saved = updated.save_changes(&config).map_err(|e| e.to_string())?;
        self.last = Some(desktop);
        Ok(Arc::new(saved))
    }
}
/// File events request validation on the existing reader. Its reply wakes the
/// dispatch loop even when the output has no damage. The periodic desktop
/// preference check also reconciles files on mounts without inotify delivery.
pub fn install(handle: &LoopHandle<'static, crate::state::Smallvil>) -> Option<Ping> {
    crate::directory_watch::watch_file(handle, Config::path(), |state| {
        state.shell.settings_file_changed();
    });
    let (ping, source) = make_ping().ok()?;
    handle
        .insert_source(source, |_, _, state| {
            if state.apply_output_settings() {
                state.redraw_outputs();
            }
        })
        .ok()?;
    Some(ping)
}

pub struct Watch {
    request: SyncSender<()>,
    result: Receiver<Result<Arc<Config>, String>>,
    last_read: Arc<Config>,
    baseline: Option<Arc<Config>>,
    changed_during_read: bool,
}

impl Watch {
    pub fn start(shared: bool, ready: Option<Ping>) -> (Self, Config) {
        let (tx, rx) = mpsc::sync_channel(1);
        let (send, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("strata-config".into())
            .spawn(move || {
                let mut preferences: Vec<_> = [Preference::Light, Preference::Quiet]
                    .into_iter()
                    .filter(|_| shared)
                    .filter_map(SharedPreference::open)
                    .collect();
                let mut reader = ConfigReader::default();
                loop {
                    let loaded = reader.read(&Config::path())
                        .map_err(|e| e.to_string())
                        .and_then(|config| {
                            preferences.iter_mut().try_fold(config, |c, p| p.sync(c))
                        });
                    if send.send(loaded).is_err() {
                        break;
                    }
                    if let Some(ready) = &ready {
                        ready.ping();
                    }
                    if rx.recv().is_err() {
                        break;
                    }
                }
            })
            .expect("Start configuration reader");
        let initial = result
            .recv()
            .expect("Read initial configuration")
            .unwrap_or_else(|error| {
                eprintln!("Cannot load Strata settings: {error}");
                Arc::new(Config::default())
            });
        (
            Self {
                request: tx,
                result,
                last_read: initial.clone(),
                baseline: None,
                changed_during_read: false,
            },
            (*initial).clone(),
        )
    }

    pub fn refresh(&mut self, current: &Config) {
        if self.baseline.is_none() && self.request.try_send(()).is_ok() {
            self.baseline = Some(if self.last_read.as_ref() == current {
                self.last_read.clone()
            } else {
                // A local action may have changed the shell since the last reply.
                Arc::new(current.clone())
            });
        }
    }
    pub fn file_changed(&mut self, current: &Config) {
        if self.baseline.is_some() {
            self.changed_during_read = true;
        } else {
            self.refresh(current);
        }
    }

    pub fn poll(&mut self, current: &Config) -> Option<Result<Arc<Config>, String>> {
        let loaded = self.result.try_recv().ok()?;
        // A local action can save a newer configuration during a disk read.
        let baseline = self.baseline.take();
        if std::mem::take(&mut self.changed_during_read) || baseline.as_deref() != Some(current) {
            self.refresh(current);
            return None;
        }
        if let Ok(next) = &loaded {
            self.last_read = next.clone();
        }
        Some(loaded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_reads_compare_bytes_and_only_publish_valid_snapshots() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let mut reader = ConfigReader::default();
        let missing = reader.read(&file).unwrap();
        assert!(Arc::ptr_eq(&missing, &reader.read(&file).unwrap()));

        let legacy = br#"{"clock_date":true,"text_scale":1.25}"#;
        fs::write(&file, legacy).unwrap();
        let first = reader.read(&file).unwrap();
        assert_eq!(first.clock_weekday, Some(true));
        assert_eq!(first.text_scale, 1.25);
        assert!(Arc::ptr_eq(&first, &reader.read(&file).unwrap()));

        // Replace the inode without changing the content.
        let pending = dir.path().join("pending");
        fs::write(&pending, legacy).unwrap();
        fs::rename(&pending, &file).unwrap();
        assert!(Arc::ptr_eq(&first, &reader.read(&file).unwrap()));
        // Same-length bytes and mtime can still represent a different preference.
        let mtime = fs::metadata(&file).unwrap().modified().unwrap();
        fs::write(&file, br#"{"clock_date":true,"text_scale":1.75}"#).unwrap();
        File::options().write(true).open(&file).unwrap().set_modified(mtime).unwrap();
        let edited = reader.read(&file).unwrap();
        assert_eq!(edited.text_scale, 1.75);
        assert_eq!(first.text_scale, 1.25);

        for invalid in [&b""[..], b"{", br#"{"nested_resolution":[0,0]}"#] {
            fs::write(&file, invalid).unwrap();
            assert!(reader.read(&file).is_err());
            assert!(reader.read(&file).is_err());
        }
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(reader.read(&file).is_err());
        fs::remove_dir(&file).unwrap();
        assert_eq!(*reader.read(&file).unwrap(), Config::default());
        fs::write(&file, legacy).unwrap();
        assert_eq!(*reader.read(&file).unwrap(), *first);

        // An unusually large document remains valid without pinning its source buffers.
        let mut large = legacy.to_vec();
        large.resize(ConfigReader::BUFFER_BUDGET + 1, b' ');
        fs::write(&file, &large).unwrap();
        assert_eq!(*reader.read(&file).unwrap(), *first);
        large[0] = b'!';
        fs::write(&file, &large).unwrap();
        assert!(reader.read(&file).is_err());
        assert!(reader.scratch.capacity() <= ConfigReader::BUFFER_BUDGET);
        assert!(reader.bytes.as_ref().unwrap().capacity() <= ConfigReader::BUFFER_BUDGET);
        fs::write(&file, legacy).unwrap();
        assert_eq!(*reader.read(&file).unwrap(), *first);
    }

    #[test]
    fn file_events_during_validation_and_newer_local_saves_request_one_fresh_read() {
        let (request, requests) = mpsc::sync_channel(1);
        let (worker, result) = mpsc::sync_channel(1);
        let initial = Config::default();
        let mut watch = Watch {
            request,
            result,
            last_read: Arc::new(initial.clone()),
            baseline: None,
            changed_during_read: false,
        };
        let mut local = initial.clone();
        local.output_scale = Some(1.25);
        let mut final_value = local.clone();
        final_value.output_scale = Some(1.75);

        watch.file_changed(&initial);
        assert!(Arc::ptr_eq(watch.baseline.as_ref().unwrap(), &watch.last_read));
        requests.try_recv().unwrap();
        watch.file_changed(&initial);
        watch.file_changed(&initial);
        assert!(requests.try_recv().is_err());
        worker.send(Ok(Arc::new(initial.clone()))).unwrap();
        assert!(watch.poll(&initial).is_none());
        requests.try_recv().unwrap();

        // A local action saves while the follow-up read is in progress.
        worker.send(Ok(Arc::new(initial))).unwrap();
        assert!(watch.poll(&local).is_none());
        requests.try_recv().unwrap();
        worker.send(Ok(Arc::new(final_value.clone()))).unwrap();
        assert_eq!(*watch.poll(&local).unwrap().unwrap(), final_value);
        assert!(requests.try_recv().is_err());

        watch.refresh(&local);
        requests.try_recv().unwrap();
        worker.send(Err("invalid JSON".into())).unwrap();
        assert!(watch.poll(&local).unwrap().is_err());
        watch.file_changed(&local);
        requests.try_recv().unwrap();
    }
}
