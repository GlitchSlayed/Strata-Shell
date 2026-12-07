//! Completion of GLES reads of a single explicitly synchronized attachment.
use super::SyncPoint;
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    sync::Arc,
};

#[derive(Debug, Default)]
pub(crate) struct BufferReadFences(Vec<(Arc<()>, SyncPoint)>);

impl BufferReadFences {
    pub(crate) fn record(&mut self, stream: &Arc<()>, completion: &SyncPoint) {
        // Commands from the same context execute in order. Other contexts
        // (including texture-sharing contexts) keep their own last reader.
        if let Some((_, last)) = self.0.iter_mut().find(|(id, _)| Arc::ptr_eq(id, stream)) {
            *last = completion.clone();
        } else {
            self.0.push((stream.clone(), completion.clone()));
        }
    }

    pub(crate) fn release(
        &mut self,
        import: impl FnOnce(BorrowedFd<'_>) -> io::Result<()>,
        signal: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        self.0.retain(|(_, point)| !point.is_reached());
        if let [(_, point)] = self.0.as_slice()
            && let Some(fd) = point.export()
            && import(fd.as_fd()).is_ok()
        {
            // The kernel signals the client's timeline when the GPU finishes.
            return Ok(());
        }
        for (_, point) in &self.0 {
            point.wait().map_err(io::Error::other)?;
        }
        signal()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Fence, Interrupted};
    use super::*;
    use std::{
        cell::Cell,
        os::{fd::OwnedFd, unix::net::UnixStream},
        sync::atomic::{AtomicUsize, Ordering},
    };

    #[derive(Debug)]
    struct TestFence {
        waits: Arc<AtomicUsize>,
        ready: bool,
        export: bool,
        fail: bool,
    }
    impl Fence for TestFence {
        fn is_signaled(&self) -> bool {
            self.ready
        }
        fn wait(&self) -> Result<(), Interrupted> {
            self.waits.fetch_add(1, Ordering::Relaxed);
            if self.fail { Err(Interrupted) } else { Ok(()) }
        }
        fn is_exportable(&self) -> bool {
            self.export
        }
        fn export(&self) -> Option<OwnedFd> {
            self.export.then(|| UnixStream::pair().unwrap().0.into())
        }
    }
    fn fence(ready: bool, export: bool, fail: bool) -> (SyncPoint, Arc<AtomicUsize>) {
        let waits = Arc::new(AtomicUsize::new(0));
        (
            TestFence {
                waits: waits.clone(),
                ready,
                export,
                fail,
            }
            .into(),
            waits,
        )
    }

    #[test]
    fn only_the_last_read_on_each_command_stream_needs_completion() {
        let mut reads = BufferReadFences::default();
        let stream = Arc::new(());
        let (first, early_waits) = fence(false, false, true);
        let (last, late_waits) = fence(false, true, false);
        reads.record(&stream, &first);
        reads.record(&stream, &last);
        let imported = Cell::new(false);
        reads
            .release(
                |_| {
                    imported.set(true);
                    Ok(())
                },
                || panic!("must not signal before GPU"),
            )
            .unwrap();
        assert!(imported.get());
        assert_eq!(
            early_waits.load(Ordering::Relaxed) + late_waits.load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn idle_and_unread_attachments_release_without_an_import_or_wait() {
        for with_read in [false, true] {
            let mut reads = BufferReadFences::default();
            let (done, waits) = fence(true, true, false);
            if with_read {
                reads.record(&Arc::new(()), &done);
            }
            let signaled = Cell::new(false);
            reads
                .release(
                    |_| panic!("unneeded fence"),
                    || {
                        signaled.set(true);
                        Ok(())
                    },
                )
                .unwrap();
            assert!(signaled.get());
            assert_eq!(waits.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn failed_transfers_and_independent_streams_wait_before_signaling() {
        for (exportable, streams) in [(true, 1), (false, 1), (true, 2)] {
            let mut reads = BufferReadFences::default();
            let mut counters = Vec::new();
            for _ in 0..streams {
                let (point, count) = fence(false, exportable, false);
                reads.record(&Arc::new(()), &point);
                counters.push(count);
            }
            let imports = Cell::new(0);
            let signaled = Cell::new(false);
            reads
                .release(
                    |_| {
                        imports.set(imports.get() + 1);
                        Err(io::Error::other("import failed"))
                    },
                    || {
                        assert!(counters.iter().all(|w| w.load(Ordering::Relaxed) == 1));
                        signaled.set(true);
                        Ok(())
                    },
                )
                .unwrap();
            assert!(signaled.get());
            assert_eq!(imports.get(), usize::from(exportable && streams == 1));
        }
    }

    #[test]
    fn a_failed_completion_never_signals_the_release_point() {
        let mut reads = BufferReadFences::default();
        let (point, _) = fence(false, false, true);
        reads.record(&Arc::new(()), &point);
        assert!(
            reads
                .release(|_| unreachable!(), || panic!("GPU completion unknown"))
                .is_err()
        );
    }
}
