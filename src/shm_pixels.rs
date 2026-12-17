//! Copy packed 32-bit client pixels inside Smithay's guarded mapping.
use smithay::{reexports::wayland_server::protocol::wl_shm::Format, wayland::shm::BufferData};

type Error = Box<dyn std::error::Error>;

/// The pool must be readable for `len` bytes throughout this call. For client mappings
/// invoke inside Smithay's SIGBUS-protected with_buffer_contents callback.
pub(crate) unsafe fn pack(
    pool: *const u8,
    len: usize,
    data: BufferData,
    target: &mut [u8],
) -> Result<(), Error> {
    let offset = usize::try_from(data.offset)?;
    let stride = usize::try_from(data.stride)?;
    let height = usize::try_from(data.height)?;
    let row = usize::try_from(data.width)?
        .checked_mul(4)
        .ok_or("SHM row overflow")?;
    if height == 0 || row == 0 || stride < row || row.checked_mul(height) != Some(target.len()) {
        return Err("invalid SHM dimensions, stride or staging length".into());
    }
    let end = stride
        .checked_mul(height - 1)
        .and_then(|last| offset.checked_add(last))
        .and_then(|start| start.checked_add(row));
    if end.is_none_or(|end| end > len) {
        return Err("SHM attachment exceeds its pool".into());
    }
    let opaque = match data.format {
        Format::Xrgb8888 => true,
        Format::Argb8888 => false,
        _ => return Err(format!("unsupported SHM format {:?}", data.format).into()),
    };
    for (y, dst) in target.chunks_exact_mut(row).enumerate() {
        // Copy inside the guarded access window. Never form a shared Rust reference
        // to memory that a client process may mutate.
        unsafe {
            std::ptr::copy_nonoverlapping(pool.add(offset + y * stride), dst.as_mut_ptr(), row)
        };
        if opaque {
            for pixel in dst.chunks_exact_mut(4) {
                pixel[3] = 255;
            }
        }
    }
    Ok(())
}
