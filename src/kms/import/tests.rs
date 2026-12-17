use super::*;
use smithay::{
    backend::allocator::{Fourcc, dmabuf::DmabufFlags},
    reexports::drm::{self, Device as _, buffer::Buffer as _},
};
use std::{ffi::OsStr, os::fd::OwnedFd, path::Path};

fn exported(producer: &Card) -> io::Result<OwnedFd> {
    let storage = producer.create_dumb_buffer((64, 96), Fourcc::Xrgb8888, 32)?;
    let fd = producer.buffer_to_prime_fd(storage.handle(), drm::CLOEXEC | drm::RDWR);
    producer.destroy_dumb_buffer(storage)?;
    fd
}
#[test]
fn rejects_unknown_flags_and_invalid_dimensions_before_import() {
    let card = Card {
        file: tempfile::tempfile().unwrap(),
        imports: Default::default(),
    };
    for (size, flags, kind) in [
        ((-1, 32), DmabufFlags::empty(), io::ErrorKind::InvalidInput),
        ((32, -1), DmabufFlags::empty(), io::ErrorKind::InvalidInput),
        ((0, 32), DmabufFlags::empty(), io::ErrorKind::InvalidInput),
        ((32, 0), DmabufFlags::empty(), io::ErrorKind::InvalidInput),
        ((32, 32), DmabufFlags::Y_INVERT, io::ErrorKind::Unsupported),
        (
            (32, 32),
            DmabufFlags::from_bits_retain(1 << 31),
            io::ErrorKind::Unsupported,
        ),
    ] {
        // Simulate malformed input without tripping Size::new's debug assertion
        // before the importer's validation can run.
        let mut dimensions = smithay::utils::Size::default();
        (dimensions.w, dimensions.h) = size;
        let mut layout = Dmabuf::builder(dimensions, Fourcc::Argb8888, Modifier::Linear, flags);
        layout.add_plane(OwnedFd::from(tempfile::tempfile().unwrap()), 0, 128);
        let error = Framebuffer::import(&card, &layout.build().unwrap())
            .err()
            .expect("invalid layout was imported");
        assert_eq!(error.kind(), kind);
    }
}

#[test]
#[ignore = "requires real PRIME ioctls on a dedicated VKMS device"]
fn closes_shared_distinct_and_partially_imported_gem_handles()
-> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::var_os("STRATA_VKMS_TEST_CARD").ok_or("Missing VKMS test card")?;
    let import = Card::open(Path::new(&path))?;
    assert_eq!(import.get_driver()?.name(), OsStr::new("vkms"));
    import.set_client_capability(drm::ClientCapability::Atomic, true)?;
    let supports_nv12 = import.plane_handles()?.iter().any(|p| {
        import
            .get_plane(*p)
            .unwrap()
            .formats()
            .contains(&(Fourcc::Nv12 as u32))
    });
    let producer = Card::open(Path::new(&path))?;
    for separate in [false, true] {
        let first = exported(&producer)?;
        let second = if separate {
            exported(&producer)?
        } else {
            first.try_clone()?
        };
        let mut builder = Dmabuf::builder(
            (64, 64),
            Fourcc::Nv12,
            Modifier::Linear,
            DmabufFlags::empty(),
        );
        builder.add_plane(first, 0, 64);
        builder.add_plane(second, 4096, 64);
        let buffer = builder.build().unwrap();
        let mut planes = Planes::new(&import, &buffer);
        planes.import_handles()?;
        let [Some(y), Some(uv), None, None] = planes.handles() else {
            panic!("invalid plane set")
        };
        assert_eq!(y != uv, separate);
        assert_eq!(planes.offsets(), [0, 4096, 0, 0]);
        assert_eq!(planes.pitches(), [64, 64, 0, 0]);
        drop(planes);
        for handle in [y, uv] {
            assert_eq!(
                import.close_buffer(handle).unwrap_err().raw_os_error(),
                Some(libc::EINVAL)
            );
        }
        if supports_nv12 {
            let fb = Framebuffer::import(&import, &buffer)?;
            verify_framebuffer(&import, &fb, &buffer)?;
        }
        eprintln!("NV12 PRIME planes separate={separate}, plane format available={supports_nv12}");
    }
    let mut bad = Dmabuf::builder(
        (64, 64),
        Fourcc::Nv12,
        Modifier::Linear,
        DmabufFlags::empty(),
    );
    bad.add_plane(exported(&producer)?, 0, 64);
    bad.add_plane(OwnedFd::from(tempfile::tempfile()?), 4096, 64);
    let buffer = bad.build().unwrap();
    let mut planes = Planes::new(&import, &buffer);
    assert!(planes.import_handles().is_err());
    let first = planes.handles()[0].expect("first plane must have been imported");
    drop(planes);
    assert_eq!(
        import.close_buffer(first).unwrap_err().raw_os_error(),
        Some(libc::EINVAL)
    );

    let good = super::super::frame::rgb_layout(exported(&producer)?, (64, 64), 256, 0)?;
    let mut tiled = Dmabuf::builder(
        (64, 64),
        Fourcc::Xrgb8888,
        Modifier::I915_x_tiled,
        DmabufFlags::empty(),
    );
    tiled.add_plane(exported(&producer)?, 0, 256);
    assert!(Framebuffer::import(&import, &tiled.build().unwrap()).is_err());
    // Repeated concurrent imports of the same buffer must not close another thread's handle.
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                start.wait();
                for _ in 0..16 {
                    Framebuffer::import(&import, &good).unwrap();
                }
            });
        }
    });
    Ok(())
}
