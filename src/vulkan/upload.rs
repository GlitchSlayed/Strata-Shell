//! Pack a wl_shm pool into mapped BGRA8 transfer memory without borrowing client bytes.
use super::Error;
use smithay::{reexports::wayland_server::protocol::wl_shm::Format, wayland::shm::BufferData};

/// The pool must be readable for `len` bytes throughout this call. For client mappings
/// invoke inside Smithay's SIGBUS-protected with_buffer_contents callback.
pub(super) unsafe fn pack(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_rows_preserve_alpha_and_reject_truncated_pools() {
        let mut data = BufferData {
            offset: 2,
            width: 1,
            height: 2,
            stride: 6,
            format: Format::Argb8888,
        };
        let pool = [0, 0, 1, 2, 3, 4, 0, 0, 5, 6, 7, 8];
        let mut staged = [0; 8];
        unsafe { pack(pool.as_ptr(), pool.len(), data, &mut staged) }.unwrap();
        assert_eq!(staged, [1, 2, 3, 4, 5, 6, 7, 8]);
        data.format = Format::Xrgb8888;
        unsafe { pack(pool.as_ptr(), pool.len(), data, &mut staged) }.unwrap();
        assert_eq!(staged, [1, 2, 3, 255, 5, 6, 7, 255]);
        assert!(unsafe { pack(pool.as_ptr(), pool.len() - 1, data, &mut staged) }.is_err());
        data.stride = -1;
        assert!(unsafe { pack(pool.as_ptr(), pool.len(), data, &mut staged) }.is_err());
    }
}
