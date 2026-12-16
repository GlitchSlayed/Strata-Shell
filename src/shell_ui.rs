//! UI-thread storage for independently retained compositor-owned components.
pub mod caption;
pub(crate) mod entity;
pub mod icon;
pub mod menu;
pub mod overview;
pub mod semantics;
pub mod text;
pub mod text_geometry;
mod settings_inputs;
pub(crate) use settings_inputs::SettingsInputs;
pub mod snapshot;

use std::{
    cell::RefCell,
    fs::File,
    io::{self, Write},
    path::Path,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

/// Optional per-lookup tracing shared by nodes on the shell thread.
pub struct ComponentTrace {
    start: Instant,
    file: RefCell<Option<File>>,
}

impl ComponentTrace {
    pub fn from_env() -> Option<Rc<Self>> {
        let path = std::env::var_os("STRATA_PROFILE_COMPONENTS")?;
        Self::open(Path::new(&path))
            .inspect_err(|error| eprintln!("Could not start shell component trace: {error}"))
            .ok()
            .map(Rc::new)
    }

    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::create_new(path)?;
        writeln!(file, "elapsed_us,component,event,lookup_ns,raster_bytes")?;
        Ok(Self {
            start: Instant::now(),
            file: RefCell::new(Some(file)),
        })
    }

    pub(crate) fn record(&self, component: &str, event: &str, start: Instant, bytes: Option<usize>) {
        let end = Instant::now();
        let elapsed = (end - self.start).as_micros();
        let lookup = (end - start).as_nanos();
        let mut slot = self.file.borrow_mut();
        if let Some(file) = slot.as_mut()
            && let Err(error) = match bytes {
                Some(n) => writeln!(file, "{elapsed},{component},{event},{lookup},{n}"),
                None => writeln!(file, "{elapsed},{component},{event},{lookup},"),
            }
        {
            eprintln!("Stopping shell component trace: {error}");
            *slot = None;
        }
    }
}

/// Keeps the most recent value alive until its geometry inputs change.
/// Published snapshots stay readable when the UI thread replaces the value.
pub struct Memo<P, V> {
    value: RefCell<Option<(P, V)>>,
    name: &'static str,
    trace: Option<Rc<ComponentTrace>>,
}

impl<P: PartialEq, V: Clone> Memo<P, V> {
    pub fn new(name: &'static str, trace: Option<Rc<ComponentTrace>>) -> Self {
        Self {
            value: RefCell::new(None),
            name,
            trace,
        }
    }

    pub fn get(&self, props: P, build: impl FnOnce(&P) -> V) -> V {
        let trace = self.trace.as_ref().map(|trace| (trace, Instant::now()));
        let mut slot = self.value.borrow_mut();
        let (snapshot, event) = match slot.as_ref() {
            Some((old, value)) if old == &props => (value.clone(), "reuse"),
            _ => {
                let snapshot = build(&props);
                *slot = Some((props, snapshot.clone()));
                (snapshot, "build")
            }
        };
        if let Some((trace, start)) = trace {
            trace.record(self.name, event, start, None);
        }
        snapshot
    }
}

/// A node publishing an immutable, reference-counted geometry snapshot.
pub type Retained<P, V> = Memo<P, Arc<V>>;

impl<P: PartialEq, V> Retained<P, V> {
    pub fn snapshot(&self, props: P, build: impl FnOnce(&P) -> V) -> Arc<V> {
        self.get(props, |inputs| Arc::new(build(inputs)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_keeps_existing_recordings_and_only_builds_on_change() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.csv");
        let trace = Rc::new(ComponentTrace::open(&path).unwrap());
        let node = Retained::new("panel", Some(trace));
        let first = node.snapshot(1, |value| *value);
        let same = node.snapshot(1, |_| panic!("stable input should reuse the snapshot"));
        assert!(Arc::ptr_eq(&first, &same));
        assert_eq!(*node.snapshot(2, |value| *value), 2);
        assert_eq!(*first, 1);

        assert!(
            matches!(ComponentTrace::open(&path), Err(e) if e.kind() == io::ErrorKind::AlreadyExists)
        );
        let recording = std::fs::read_to_string(path).unwrap();
        let events: Vec<_> = recording
            .lines()
            .skip(1)
            .map(|line| line.split(',').nth(2).unwrap())
            .collect();
        assert_eq!(events, ["build", "reuse", "build"]);
    }
}
pub mod sprites;
pub mod raster_texture;
pub(crate) mod rounded;
