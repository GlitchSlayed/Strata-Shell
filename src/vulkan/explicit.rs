//! Hand a Vulkan read to the same ordered release tracker used by GLES.
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay::backend::renderer::{
    sync::{Fence, Interrupted, SyncPoint},
    utils::Buffer,
};
use std::{os::fd::OwnedFd, sync::Arc};

#[derive(Debug)]
struct ReadFence(OwnedFd);

impl ReadFence {
    fn ready(&self, timeout: Option<&Timespec>) -> bool {
        let mut fds = [PollFd::new(&self.0, PollFlags::IN)];
        loop {
            match poll(&mut fds, timeout) {
                Err(rustix::io::Errno::INTR) => continue,
                Ok(1) => return fds[0].revents() == PollFlags::IN,
                _ => return false,
            }
        }
    }
}

impl Fence for ReadFence {
    fn is_signaled(&self) -> bool {
        self.ready(Some(&Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        }))
    }

    fn wait(&self) -> Result<(), Interrupted> {
        self.ready(None).then_some(()).ok_or(Interrupted)
    }

    fn is_exportable(&self) -> bool {
        true
    }

    fn export(&self) -> Option<OwnedFd> {
        self.0.try_clone().ok()
    }
}

pub(super) fn release(attachment: Buffer, fence: Option<OwnedFd>) {
    let completion = fence.map_or_else(SyncPoint::signaled, |f| ReadFence(f).into());
    // This fixture submits exactly one read on its own queue. Never alias
    // unrelated command streams even when they share a physical device.
    attachment.record_read(&Arc::new(()), &completion);
    eprintln!(
        "  handed Vulkan read to Wayland release tracker (sync_file: {})",
        completion.contains_fence()
    );
}

#[test]
fn completion_poll_does_not_consume_or_close_the_export() {
    use std::{io::Write, os::unix::net::UnixStream};
    let (read, mut write) = UnixStream::pair().unwrap();
    let fence = ReadFence(read.into());
    assert!(!fence.is_signaled());
    let duplicate = ReadFence(fence.export().unwrap());
    write.write_all(&[1]).unwrap();
    assert!(fence.is_signaled());
    drop(fence);
    assert!(duplicate.is_signaled());
    duplicate.wait().unwrap();
}

#[test]
fn hung_up_descriptor_is_not_a_signaled_gpu_read() {
    use std::os::unix::net::UnixStream;
    let (read, write) = UnixStream::pair().unwrap();
    let fence = ReadFence(read.into());
    drop(write);
    assert!(!fence.is_signaled());
    assert!(fence.wait().is_err());
}
