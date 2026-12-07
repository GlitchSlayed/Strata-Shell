//! SIGTERM and SIGINT wake Wayland dispatch even when every output is parked.
use crate::Smallvil;
use smithay::reexports::calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, OwnedFd},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

static REQUESTED: AtomicBool = AtomicBool::new(false);
// The handler can run on any thread. Keeping this nonblocking, CLOEXEC descriptor
// for the life of the process prevents writes to a closed or recycled descriptor.
static WAKE: OnceLock<SignalWake> = OnceLock::new();

struct SignalWake {
    fd: OwnedFd,
    pid: libc::pid_t,
}

impl SignalWake {
    fn new() -> io::Result<Self> {
        use rustix::event::{EventfdFlags, eventfd};
        Ok(Self {
            fd: eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?,
            pid: unsafe { libc::getpid() },
        })
    }

    fn notify(&self) {
        // A child inherits both the handler and the open file between fork and
        // exec. A signal directed to the child must leave its parent's loop asleep.
        if unsafe { libc::getpid() } != self.pid {
            return;
        }
        // write is async-signal-safe. EAGAIN means the descriptor is already readable.
        let value = 1_u64;
        unsafe {
            let errno = libc::__errno_location();
            let saved = *errno;
            while libc::write(
                self.fd.as_raw_fd(),
                (&raw const value).cast(),
                size_of_val(&value),
            ) < 0
                && *errno == libc::EINTR
            {}
            *errno = saved;
        }
    }
}

pub(crate) fn shutdown_requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}

extern "C" fn stop(_: libc::c_int) {
    REQUESTED.store(true, Ordering::Relaxed);
    if let Some(wake) = WAKE.get() {
        wake.notify();
    }
}

pub(crate) fn handle_shutdown_signals() -> io::Result<()> {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = stop as *const () as usize;
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    for signal in [libc::SIGTERM, libc::SIGINT] {
        if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(super) fn install(event_loop: &EventLoop<Smallvil>) -> Result<(), Box<dyn std::error::Error>> {
    let wake = SignalWake::new()?;
    let wake = WAKE.get_or_init(|| wake);
    event_loop.handle().insert_source(
        Generic::new(wake.fd.as_fd(), Interest::READ, Mode::Level),
        |_, _, state| {
            state.loop_signal.stop();
            Ok(PostAction::Remove)
        },
    )?;
    handle_shutdown_signals()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_before_exec_cannot_request_its_parents_shutdown() {
        let wake = SignalWake::new().unwrap();
        let child = unsafe { libc::fork() };
        if child == 0 {
            wake.notify();
            unsafe { libc::_exit(0) };
        }
        assert!(child > 0);
        let mut status = 0;
        loop {
            if unsafe { libc::waitpid(child, &mut status, 0) } == child {
                break;
            }
            assert_eq!(
                io::Error::last_os_error().kind(),
                io::ErrorKind::Interrupted
            );
        }
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
        let mut count = [0; 8];
        assert_eq!(
            rustix::io::read(&wake.fd, &mut count),
            Err(rustix::io::Errno::AGAIN)
        );
        wake.notify();
        assert_eq!(rustix::io::read(&wake.fd, &mut count).unwrap(), 8);
        assert_eq!(u64::from_ne_bytes(count), 1);
    }
}
