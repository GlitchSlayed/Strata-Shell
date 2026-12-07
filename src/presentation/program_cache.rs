//! Persistent storage for shell effect programs. GL objects stay on the render thread.
use gio::glib::{Checksum, ChecksumType};
use smithay::backend::renderer::gles::{GlesProgramBinaryCache, ffi};
use std::{
    cell::OnceCell,
    ffi::{CStr, OsStr},
    fs::{DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::mpsc::{SyncSender, sync_channel},
    thread::{self, JoinHandle},
};

// Both candidate slots share the same bounded directory. The first location
// also matches existing single-slot caches. Every read validates the full key.
const SLOTS: usize = 1024;
const MAX_BYTES: usize = 128 * 1024;
const HEADER: usize = 32 + 4 + 32;
type Key = [u8; 32];

fn digest(parts: &[&[u8]]) -> Key {
    let mut sum = Checksum::new(ChecksumType::Sha256).expect("GLib SHA-256");
    for part in parts {
        sum.update(&(part.len() as u64).to_le_bytes());
        sum.update(part);
    }
    sum.digest().try_into().expect("SHA-256 length")
}

fn primary_slot(key: &Key) -> usize {
    usize::from(u16::from_be_bytes([key[0], key[1]])) % SLOTS
}

fn location(root: &Path, key: &Key) -> PathBuf {
    root.join(format!("{:03x}.bin", primary_slot(key)))
}

fn alternate_location(root: &Path, key: &Key) -> PathBuf {
    let step = 1 + usize::from(u16::from_be_bytes([key[2], key[3]])) % (SLOTS - 1);
    root.join(format!("{:03x}.bin", (primary_slot(key) + step) % SLOTS))
}

fn open_slot(path: &Path) -> Option<(File, usize)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path).ok()?;
    let info = file.metadata().ok()?;
    (info.is_file() && (HEADER as u64 + 1..=(HEADER + MAX_BYTES) as u64).contains(&info.len())).then_some((file, info.len() as usize))
}

struct Entry {
    key: Key,
    format: u32,
    bytes: Vec<u8>,
}

impl Entry {
    fn write(&self, root: &Path) -> std::io::Result<()> {
        let format = self.format.to_le_bytes();
        let checksum = digest(&[&self.key, &format, &self.bytes]);
        let mut temp = tempfile::NamedTempFile::new_in(root)?;
        temp.write_all(&self.key)?;
        temp.write_all(&format)?;
        temp.write_all(&checksum)?;
        temp.write_all(&self.bytes)?;
        let primary = location(root, &self.key);
        let temp = match temp.persist_noclobber(&primary) {
            Ok(_) => return Ok(()),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => error.file,
            Err(error) => return Err(error.error),
        };
        let mut resident = [0; 32];
        let collision = open_slot(&primary).is_some_and(|(mut file, _)| file.read_exact(&mut resident).is_ok())
            && resident != self.key && primary_slot(&resident) == primary_slot(&self.key);
        temp.persist(if collision { alternate_location(root, &self.key) } else { primary })?;
        Ok(())
    }

    fn read(root: &Path, key: Key) -> Option<(u32, Vec<u8>)> {
        Self::read_slot(&location(root, &key), key)
            .or_else(|| Self::read_slot(&alternate_location(root, &key), key))
    }

    fn read_slot(path: &Path, key: Key) -> Option<(u32, Vec<u8>)> {
        let (file, length) = open_slot(path)?;
        let mut file = file.take((HEADER + MAX_BYTES + 1) as u64);
        let mut header = [0; HEADER];
        file.read_exact(&mut header).ok()?;
        if header[..32] != key {
            return None;
        }
        let format: [u8; 4] = header[32..36].try_into().ok()?;
        let mut bytes = Vec::with_capacity(length - HEADER);
        file.read_to_end(&mut bytes).ok()?;
        if bytes.is_empty()
            || bytes.len() > MAX_BYTES
            || digest(&[&key, &format, &bytes]) != header[36..]
        {
            return None;
        }
        Some((u32::from_le_bytes(format), bytes))
    }
}

struct Writer {
    sender: Option<SyncSender<Entry>>,
    thread: Option<JoinHandle<()>>,
}
impl Writer {
    fn start(path: PathBuf) -> Option<Self> {
        let (sender, queue) = sync_channel::<Entry>(16);
        let worker = thread::Builder::new()
            .name("strata-gl-cache".into())
            .spawn(move || {
                if DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&path)
                    .is_err()
                {
                    return;
                }
                for entry in queue {
                    let _ = entry.write(&path);
                }
            })
            .ok()?;
        Some(Self {
            sender: Some(sender),
            thread: Some(worker),
        })
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

struct Store {
    root: PathBuf,
    driver: Key,
    writer: OnceCell<Option<Writer>>,
}
impl Store {
    fn key(&self, vertex: &str, fragment: &str) -> Key {
        digest(&[&self.driver, vertex.as_bytes(), fragment.as_bytes()])
    }
}
impl GlesProgramBinaryCache for Store {
    fn max_bytes(&self) -> usize {
        MAX_BYTES
    }
    fn load(&self, vertex: &str, fragment: &str) -> Option<(u32, Vec<u8>)> {
        Entry::read(&self.root, self.key(vertex, fragment))
    }
    fn store(&self, vertex: &str, fragment: &str, format: u32, bytes: Vec<u8>) {
        let writer = self.writer.get_or_init(|| Writer::start(self.root.clone()));
        if let Some(sender) = writer.as_ref().and_then(|w| w.sender.as_ref()) {
            let _ = sender.try_send(Entry {
                key: self.key(vertex, fragment),
                format,
                bytes,
            });
        }
    }
}

pub(super) fn open(gl: &ffi::Gles2) -> Option<Box<dyn GlesProgramBinaryCache>> {
    if std::env::var_os("STRATA_PROGRAM_CACHE").as_deref() == Some(OsStr::new("0")) {
        return None;
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".cache"))
        })?;
    let mut strings = vec![b"strata-gles-v1".as_slice()];
    for name in [
        ffi::VENDOR,
        ffi::RENDERER,
        ffi::VERSION,
        ffi::SHADING_LANGUAGE_VERSION,
    ] {
        let value = unsafe { gl.GetString(name) };
        if value.is_null() {
            return None;
        }
        strings.push(unsafe { CStr::from_ptr(value.cast()) }.to_bytes());
    }
    Some(Box::new(Store {
        root: base.join("strata-shell/gles-programs-v1"),
        driver: digest(&strings),
        writer: OnceCell::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_primary_collisions_survive_reopen_and_corrupt_overflow() {
        let tmp = tempfile::tempdir().unwrap();
        let first = Entry { key: [0; 32], format: 4, bytes: vec![1, 2] };
        let mut second = Entry { key: first.key, format: 5, bytes: vec![3, 4] };
        second.key[31] = 1;
        let root = tmp.path();
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for entry in [&first, &second] {
                let gate = &gate;
                scope.spawn(move || { gate.wait(); entry.write(root).unwrap(); });
            }
        });
        for entry in [&first, &second] {
            assert_eq!(Entry::read(root, entry.key), Some((entry.format, entry.bytes.clone())));
        }
        let primary = location(root, &first.key);
        let primary_bytes = std::fs::read(&primary).unwrap();
        let overflow = if primary_bytes[..32] == first.key { &second } else { &first };
        let path = alternate_location(root, &overflow.key);
        assert_ne!(primary, path);
        let mut bad = std::fs::read(&path).unwrap();
        bad[HEADER] ^= 1;
        std::fs::write(&path, bad).unwrap();
        assert!(Entry::read(root, overflow.key).is_none());
        overflow.write(root).unwrap();
        assert_eq!(Entry::read(root, overflow.key), Some((overflow.format, overflow.bytes.clone())));
        assert_eq!(std::fs::read(primary).unwrap(), primary_bytes);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
    }

    #[test]
    fn cache_slots_validate_driver_sources_format_and_binary_before_loading() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store {
            root: tmp.path().into(),
            driver: [7; 32],
            writer: OnceCell::new(),
        };
        let key = store.key("ab", "c");
        assert_ne!(key, store.key("a", "bc"));
        let entry = Entry {
            key,
            format: 19,
            bytes: vec![3, 1, 4],
        };
        entry.write(tmp.path()).unwrap();
        let path = location(tmp.path(), &key);
        let original = std::fs::read(&path).unwrap();
        assert_eq!(Entry::read(tmp.path(), key), Some((19, vec![3, 1, 4])));
        let mut collision = key;
        collision[31] ^= 1;
        assert!(Entry::read(tmp.path(), collision).is_none());
        for index in [0, 32, 36, HEADER] {
            let mut invalid = original.clone();
            invalid[index] ^= 1;
            std::fs::write(&path, invalid).unwrap();
            assert!(Entry::read(tmp.path(), key).is_none());
        }
        std::fs::write(&path, vec![0; HEADER + MAX_BYTES + 1]).unwrap();
        assert!(Entry::read(tmp.path(), key).is_none());
        store.store("ab", "c", 21, vec![7, 5]);
        drop(store); // drain the async writer, including a pending replacement
        assert_eq!(Entry::read(tmp.path(), key), Some((21, vec![7, 5])));
    }
}

#[cfg(test)]
mod gles_test;
