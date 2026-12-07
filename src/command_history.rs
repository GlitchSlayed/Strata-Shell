//! Alt+F2 history shared by Strata sessions under the same XDG state directory.
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

const LIMIT: usize = 512;

pub struct History {
    pub entries: Vec<String>,
    directory: PathBuf,
    writer: Option<(mpsc::Sender<String>, thread::JoinHandle<()>)>,
}

fn remember(entries: &mut Vec<String>, line: &str) {
    if entries.last().is_some_and(|last| last == line) {
        return;
    }
    entries.retain(|entry| entry != line);
    entries.push(line.to_owned());
    entries.drain(..entries.len().saturating_sub(LIMIT));
}

fn read(directory: &Path) -> io::Result<Vec<String>> {
    match fs::File::open(directory.join("command-history.json")) {
        Ok(file) => Ok(serde_json::from_reader(io::BufReader::new(file))?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn store(directory: &Path, line: &str) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(directory.join("command-history.lock"))?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)?;
    let mut entries = read(directory)?;
    if entries.last().is_some_and(|last| last == line) {
        return Ok(());
    }
    remember(&mut entries, line);
    let tmp = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(tmp.as_file(), &entries)?;
    tmp.persist(directory.join("command-history.json"))?;
    Ok(())
}

impl History {
    pub fn load() -> Self {
        let root = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| gio::glib::home_dir().join(".local/state"));
        Self::open(crate::config::state_directory(&root))
    }

    fn open(directory: PathBuf) -> Self {
        let entries = read(&directory).unwrap_or_else(|error| {
            eprintln!("Could not read Run Command history: {error}");
            Vec::new()
        });
        Self {
            entries,
            directory,
            writer: None,
        }
    }

    pub fn record(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        remember(&mut self.entries, line);
        let (sender, _) = self.writer.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel::<String>();
            let directory = self.directory.clone();
            let worker = thread::spawn(move || {
                for line in receiver {
                    if let Err(error) = store(&directory, &line) {
                        eprintln!("Could not save Run Command history: {error}");
                    }
                }
            });
            (sender, worker)
        });
        let _ = sender.send(line.to_owned());
    }
}

impl Drop for History {
    fn drop(&mut self) {
        if let Some((sender, worker)) = self.writer.take() {
            drop(sender);
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sessions_merge_submissions_and_restart_in_recency_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = History::open(dir.path().to_owned());
        let mut b = History::open(dir.path().to_owned());
        a.record(" first ");
        b.record("second");
        drop(a);
        drop(b);
        let mut c = History::open(dir.path().to_owned());
        assert_eq!(c.entries.len(), 2);
        c.record("first");
        c.record("  ");
        drop(c);
        assert_eq!(read(dir.path()).unwrap(), ["second", "first"]);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(dir.path().join("command-history.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn evicts_the_oldest_after_512_distinct_entries() {
        let mut entries = Vec::new();
        for i in 0..=LIMIT {
            remember(&mut entries, &i.to_string());
        }
        assert_eq!(entries.len(), LIMIT);
        assert_eq!(entries[0], "1");
    }
}
