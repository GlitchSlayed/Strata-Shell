//! Select the final transfer for a newly allocated pair of scanout slots.
use super::{Dmabuf, Error, ExportMem, Fourcc, GlesRenderer, GlesTexture, Slot};
use smithay::backend::{
    egl::Error as EglError,
    renderer::{Bind, gles::GlesError},
};
use smithay::reexports::drm::control::Device;
use smithay::utils::Rectangle;

pub(super) enum Transfer {
    Gpu([Dmabuf; 2]),
    // Keep exported buffers for CPU cache synchronization after a live GPU handoff.
    Readback(Option<[Dmabuf; 2]>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TransferPolicy {
    Readback,
    PreferDmabuf,
    RequireDmabuf,
}

impl TransferPolicy {
    pub(super) fn new(software_renderer: bool, force_gles: bool) -> Self {
        if force_gles {
            Self::RequireDmabuf
        } else if software_renderer {
            Self::Readback
        } else {
            Self::PreferDmabuf
        }
    }

    pub(super) fn can_recover(self, error: &Error) -> bool {
        self == Self::PreferDmabuf && unsupported_target(error)
    }

    pub(super) fn prepare(
        self,
        renderer: &mut GlesRenderer,
        stage: &GlesTexture,
        slots: &mut [Slot; 2],
    ) -> Result<Transfer, Error> {
        if self == Self::Readback {
            return Ok(Transfer::Readback(None));
        }
        match import_slots(renderer, slots) {
            Ok(buffers) => Ok(Transfer::Gpu(buffers)),
            Err(error) if self.can_recover(&error) => {
                // Test both sides of the transfer before publishing a replacement mode.
                if let Err(probe) = check_readback(renderer, stage, slots) {
                    return Err(format!(
                        "Scanout DMA-BUF import failed ({error}); readback probe failed ({probe})"
                    )
                    .into());
                }
                eprintln!(
                    "Scanout DMA-BUF unavailable ({error}); using GLES readback for these slots"
                );
                Ok(Transfer::Readback(None))
            }
            Err(error) => Err(error),
        }
    }
}

fn import_slots(renderer: &mut GlesRenderer, slots: &[Slot; 2]) -> Result<[Dmabuf; 2], Error> {
    let mut buffers = [slots[0].export()?, slots[1].export()?];
    for buffer in &mut buffers {
        drop(renderer.bind(buffer)?);
    }
    Ok(buffers)
}

fn unsupported_target(error: &Error) -> bool {
    if let Some(io) = error.downcast_ref::<std::io::Error>() {
        return matches!(
            io.raw_os_error(),
            Some(libc::EINVAL | libc::ENOTTY | libc::EOPNOTSUPP | libc::ENOSYS)
        );
    }
    matches!(
        error.downcast_ref::<GlesError>(),
        Some(
            GlesError::FramebufferBindingError
                | GlesError::GLExtensionNotSupported(_)
                | GlesError::EGLExtensionNotSupported(_)
                | GlesError::UnsupportedPixelFormat(_)
                | GlesError::BindBufferEGLError(
                    EglError::EGLImageCreationFailed | EglError::EglExtensionNotSupported(_)
                )
        )
    )
}

fn check_readback(
    renderer: &mut GlesRenderer,
    stage: &GlesTexture,
    slots: &mut [Slot; 2],
) -> Result<(), Error> {
    let probe =
        renderer.copy_texture(stage, Rectangle::from_size((1, 1).into()), Fourcc::Abgr8888)?;
    renderer.map_texture(&probe)?;
    for slot in slots {
        let storage = slot.storage.as_mut().ok_or("readback requires dumb storage")?;
        drop(slot.card.map_dumb_buffer(storage)?);
    }
    Ok(())
}

/// An imported scanout slot can move from GPU to CPU writes without changing
/// its backing store. Bracket writes to that shared storage even on error.
pub(super) fn write_slot(
    shared: Option<&Dmabuf>,
    write: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    use smithay::backend::allocator::dmabuf::{DmabufSyncFailed, DmabufSyncFlags as Sync};
    let Some(buffer) = shared else { return write() };
    let sync = |phase| loop {
        match buffer.sync_plane(0, phase | Sync::WRITE) {
            Err(DmabufSyncFailed::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            result => break result,
        }
    };
    sync(Sync::START)?;
    let written = write();
    let ended = sync(Sync::END);
    written?;
    ended?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_cpu_access_skips_the_scanout_write() {
        use smithay::backend::allocator::{Modifier, dmabuf::DmabufFlags};
        use std::os::fd::OwnedFd;
        let mut slot = Dmabuf::builder(
            (1, 1),
            Fourcc::Xrgb8888,
            Modifier::Linear,
            DmabufFlags::empty(),
        );
        let fd = OwnedFd::from(tempfile::tempfile().unwrap());
        assert!(slot.add_plane(fd, 0, 4));
        let buffer = slot.build().unwrap();
        let result = write_slot(Some(&buffer), || {
            panic!("a regular file cannot begin DMA-BUF CPU access")
        });
        assert!(result.is_err());
    }

    #[test]
    fn unshared_readback_propagates_the_write_result() {
        let error = write_slot(None, || Err("readback failed".into())).unwrap_err();
        assert_eq!(error.to_string(), "readback failed");
    }

    #[test]
    fn renderer_and_explicit_profiling_request_select_the_transfer_policy() {
        assert!(TransferPolicy::new(true, false) == TransferPolicy::Readback);
        assert!(TransferPolicy::new(false, false) == TransferPolicy::PreferDmabuf);
        for software in [false, true] {
            assert!(TransferPolicy::new(software, true) == TransferPolicy::RequireDmabuf);
        }
    }

    #[test]
    fn target_incompatibility_is_distinct_from_device_and_resource_errors() {
        for (errno, recoverable) in [
            (libc::ENOTTY, true),
            (libc::EOPNOTSUPP, true),
            (libc::EINVAL, true),
            (libc::ENOMEM, false),
            (libc::EMFILE, false),
            (libc::ENODEV, false),
            (libc::EACCES, false),
        ] {
            let error: Error = std::io::Error::from_raw_os_error(errno).into();
            assert_eq!(unsupported_target(&error), recoverable, "errno {errno}");
        }
        assert!(unsupported_target(
            &GlesError::BindBufferEGLError(EglError::EGLImageCreationFailed).into()
        ));
        assert!(!unsupported_target(&GlesError::SyncInterrupted.into()));
    }
}
