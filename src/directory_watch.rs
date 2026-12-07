use rustix::fs::inotify::{self, ReadFlags, WatchFlags};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    None,
    Content,
    Rearm,
}

pub struct DirectoryWatch {
    pub fd: rustix::fd::OwnedFd,
    // Missing directories are tracked through their nearest existing ancestor.
    names: HashMap<i32, Option<HashSet<OsString>>>,
}
impl DirectoryWatch {
    pub fn new() -> Option<Self> {
        Some(Self {
            fd: inotify::init(inotify::CreateFlags::CLOEXEC | inotify::CreateFlags::NONBLOCK)
                .ok()?,
            names: HashMap::new(),
        })
    }
    pub fn add(&mut self, dir: &Path) {
        self.register(dir, None);
    }
    /// Returns true when attached to the file's immediate parent.
    pub fn add_file(&mut self, file: &Path) -> bool {
        match (file.parent(), file.file_name()) {
            (Some(parent), Some(name)) => self.register(parent, Some(name.to_owned())),
            _ => false,
        }
    }
    fn register(&mut self, dir: &Path, mut missing: Option<OsString>) -> bool {
        let flags = WatchFlags::ONLYDIR
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::MOVE_SELF
            | WatchFlags::DELETE_SELF;
        let mut path = dir;
        loop {
            if let Ok(id) = inotify::add_watch(&self.fd, path, flags) {
                if let Some(name) = missing {
                    if let Some(names) =
                        self.names.entry(id).or_insert_with(|| Some(HashSet::new()))
                    {
                        names.insert(name);
                    }
                } else {
                    self.names.insert(id, None);
                }
                return path == dir;
            }
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return false;
            };
            missing = Some(name.to_owned());
            path = parent;
        }
    }
    pub fn relevant(&self, accepts: impl Fn(&Path) -> bool) -> bool {
        self.change(accepts) != Change::None
    }

    fn change(&self, accepts: impl Fn(&Path) -> bool) -> Change {
        let mut buffer = [std::mem::MaybeUninit::uninit(); 8192];
        let mut reader = inotify::Reader::new(&self.fd, &mut buffer);
        let mut change = Change::None;
        loop {
            let event = match reader.next() {
                Ok(e) => e,
                Err(rustix::io::Errno::AGAIN) => return change,
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => return Change::Rearm,
            };
            // Directory moves/deletion and queue overflow have no filename.
            let Some(name) = event.file_name() else {
                return Change::Rearm;
            };
            let name = std::ffi::OsStr::from_bytes(name.to_bytes());
            let relevant = match self.names.get(&event.wd()) {
                Some(Some(names)) => names.contains(name),
                Some(None) => event.events().contains(ReadFlags::ISDIR) || accepts(Path::new(name)),
                None => false,
            };
            if relevant {
                change = Change::Content;
            }
            // Inspect the entire batch before keeping the descriptor. A move of
            // its parent can follow a close-write in the same kernel read.
            if change == Change::Content && reader.is_buffer_empty() {
                return change;
            }
        }
    }
}

impl AsFd for DirectoryWatch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

/// Watch a path through atomic saves, deletion and recreation of its parent.
/// Install the replacement watch before telling the caller to reread the file.
/// Releasing the old descriptor also releases watches on moved-away directories.
pub fn watch_file<D: 'static>(
    handle: &smithay::reexports::calloop::LoopHandle<'static, D>,
    path: PathBuf,
    changed: fn(&mut D),
) -> bool {
    use smithay::reexports::calloop::{Interest, Mode, PostAction, generic::Generic};
    let Some(mut watch) = DirectoryWatch::new() else {
        return false;
    };
    let direct = watch.add_file(&path);
    if watch.names.is_empty() {
        return false;
    }
    let weak = handle.downgrade();
    handle
        .insert_source(
            Generic::new(watch, Interest::READ, Mode::Level),
            move |_, watch, data| {
                let action = match watch.change(|_| false) {
                    Change::None => return Ok(PostAction::Continue),
                    Change::Content if direct => PostAction::Continue,
                    _ => {
                        if let Some(handle) = weak.upgrade() {
                            watch_file(&handle, path.clone(), changed);
                        }
                        PostAction::Remove
                    }
                };
                changed(data);
                Ok(action)
            },
        )
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::calloop::EventLoop;
    use std::{fs, time::Duration};

    #[test]
    fn file_source_follows_directory_creation_atomic_replacement_and_relocation() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("strata-shell");
        let file = dir.join("settings.json");
        let mut events = EventLoop::<usize>::try_new().unwrap();
        assert!(watch_file(&events.handle(), file.clone(), |n| *n += 1));
        let mut count = 0;
        let mut dispatch = |expected| {
            events
                .dispatch(Duration::from_millis(75), &mut count)
                .unwrap();
            assert_eq!(count, expected);
        };
        fs::write(root.path().join("other"), b"unrelated").unwrap();
        dispatch(0);
        fs::create_dir(&dir).unwrap();
        dispatch(1);
        fs::write(dir.join("pending"), b"first").unwrap();
        dispatch(1);
        fs::rename(dir.join("pending"), &file).unwrap();
        dispatch(2);
        fs::write(&file, b"second").unwrap();
        dispatch(3);
        fs::remove_file(&file).unwrap();
        dispatch(4);
        let old = root.path().join("old");
        fs::rename(&dir, &old).unwrap();
        dispatch(5);
        fs::write(old.join("settings.json"), b"moved away").unwrap();
        dispatch(5);
        fs::create_dir(&dir).unwrap();
        fs::write(&file, b"restored").unwrap();
        dispatch(6);
        fs::write(&file, b"latest").unwrap();
        dispatch(7);
    }
}
