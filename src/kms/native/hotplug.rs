//! Kernel DRM hotplug events wake one off-thread connector probe for the selected card.
use super::Connector;
use crate::Smallvil;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    sync::{Arc, mpsc},
};

fn listen() -> io::Result<OwnedFd> {
    let raw = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            libc::NETLINK_KOBJECT_UEVENT,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    address.nl_family = libc::AF_NETLINK as _;
    address.nl_groups = 1;
    let rc = unsafe {
        libc::bind(
            raw,
            (&raw const address).cast(),
            std::mem::size_of_val(&address) as _,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

fn concerns_card(bytes: &[u8], devpath: &[u8]) -> bool {
    let fields = bytes.split(|&b| b == 0);
    fields.clone().any(|f| f == b"ACTION=change")
        && fields.clone().any(|f| f == b"SUBSYSTEM=drm")
        && fields.clone().any(|f| f == b"HOTPLUG=1")
        && fields.filter_map(|f| f.strip_prefix(b"DEVPATH=")).any(|p| {
            p == devpath
                || p.strip_prefix(devpath)
                    .is_some_and(|tail| tail.starts_with(b"/"))
        })
}

fn receive(fd: &OwnedFd, devpath: &[u8]) -> io::Result<bool> {
    let mut bytes = [0u8; 8192];
    let mut sender: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of_val(&sender) as libc::socklen_t;
    let n = unsafe {
        libc::recvfrom(
            fd.as_raw_fd(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            libc::MSG_TRUNC,
            (&raw mut sender).cast(),
            &mut len,
        )
    };
    if n < 0 {
        let err = io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENOBUFS) => Ok(true), // Recover current state after a lost notification.
            Some(libc::EAGAIN | libc::EINTR) => Ok(false),
            _ => Err(err),
        };
    }
    Ok(sender.nl_pid == 0
        && (n as usize > bytes.len() || concerns_card(&bytes[..n as usize], devpath)))
}

struct Probe {
    signal: Option<mpsc::SyncSender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Probe {
    fn wake(&self) {
        if let Some(signal) = &self.signal {
            let _ = signal.try_send(());
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.signal.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) fn install(
    handle: &LoopHandle<'_, Smallvil>,
    groups: Vec<Arc<Connector>>,
) -> io::Result<()> {
    let card = groups[0]
        .path
        .file_name()
        .ok_or_else(|| io::Error::other("Missing DRM card name"))?;
    let sysfs = Path::new("/sys/class/drm").join(card).canonicalize()?;
    let devpath = sysfs.strip_prefix("/sys").map_err(io::Error::other)?;
    let mut name = vec![b'/'];
    name.extend_from_slice(devpath.as_os_str().as_encoded_bytes());
    let fd = listen()?;
    let (send, events) = mpsc::sync_channel(1);
    let (notify, changes) = smithay::reexports::calloop::channel::channel();
    handle
        .insert_source(changes, |event, _, state| {
            if let smithay::reexports::calloop::channel::Event::Msg(offline) = event {
                let outputs = state
                    .output_hosts
                    .iter()
                    .zip(offline)
                    .filter_map(
                        |((output, _), absent)| if absent { Some(output.clone()) } else { None },
                    )
                    .collect();
                state.recover_outputs(outputs);
            }
        })
        .map_err(|e| io::Error::other(e.to_string()))?;
    let thread = std::thread::Builder::new()
        .name("strata-hotplug".into())
        .spawn(move || {
            let mut offline = vec![false; groups.len()];
            while events.recv().is_ok() {
                let mut changed = false;
                for (slot, group) in offline.iter_mut().zip(&groups) {
                    match group.catalog.disconnected(&group.card) {
                        Ok(absent) => {
                            let lost = absent.len() == group.catalog.connector_count();
                            changed |= *slot != lost;
                            *slot = lost;
                            group.adaptive_sync.connectors_changed(absent);
                        }
                        Err(e) => eprintln!("Could not probe {}: {e}", group.name),
                    }
                }
                if changed && notify.send(offline.clone()).is_err() {
                    break;
                }
            }
        })?;
    // Read once after subscribing to cover changes during compositor startup.
    let probe = Probe {
        signal: Some(send),
        thread: Some(thread),
    };
    probe.wake();
    handle
        .insert_source(
            Generic::new(fd, Interest::READ, Mode::Level),
            move |_, fd, _| {
                match receive(fd, &name) {
                    Ok(true) => probe.wake(),
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!("DRM hotplug listener stopped: {error}");
                        return Ok(PostAction::Remove);
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_kernel_events_for_the_card_and_its_connectors() {
        let props = b"ACTION=change\0SUBSYSTEM=drm\0HOTPLUG=1\0DEVPATH=/devices/pci/drm/card1";
        let card = b"/devices/pci/drm/card1";
        assert!(concerns_card(props, card));
        assert!(concerns_card(
            &[props.as_slice(), b"/card1-DP-1\0"].concat(),
            card
        ));
        assert!(!concerns_card(&[props.as_slice(), b"0\0"].concat(), card));
        assert!(!concerns_card(&props[b"ACTION=change\0".len()..], card));
    }
}
