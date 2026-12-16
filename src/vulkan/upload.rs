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

/// Copy one validated buffer-space rectangle into a contiguous staging
/// prefix. The destination image offset is applied by the transfer command.
/// The original pool must be guarded as required by [pack].
pub(super) unsafe fn pack_region(
    pool: *const u8,
    len: usize,
    mut data: BufferData,
    region: smithay::utils::Rectangle<i32, smithay::utils::Buffer>,
    target: &mut [u8],
) -> Result<usize, Error> {
    let (x, y) = (region.loc.x, region.loc.y);
    let (w, h) = (region.size.w, region.size.h);
    if data.offset < 0
        || x < 0
        || y < 0
        || w <= 0
        || h <= 0
        || x.checked_add(w).is_none_or(|right| right > data.width)
        || y.checked_add(h).is_none_or(|bottom| bottom > data.height)
        || data
            .width
            .checked_mul(4)
            .is_none_or(|row| data.stride < row)
    {
        return Err("invalid SHM upload region".into());
    }
    let offset = y
        .checked_mul(data.stride)
        .and_then(|row| row.checked_add(data.offset))
        .and_then(|start| start.checked_add(x.checked_mul(4)?))
        .ok_or("SHM region offset overflow")?;
    let bytes = (w as usize)
        .checked_mul(h as usize)
        .and_then(|area| area.checked_mul(4))
        .ok_or("SHM region size overflow")?;
    data.offset = offset;
    data.width = w;
    data.height = h;
    let target = target
        .get_mut(..bytes)
        .ok_or("SHM region exceeds staging range")?;
    unsafe {
        pack(pool, len, data, target)?;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_upload_offsets_rows_and_never_touches_the_staging_tail() {
        use smithay::utils::Rectangle;
        let data = BufferData {
            offset: 3,
            width: 3,
            height: 3,
            stride: 16,
            format: Format::Xrgb8888,
        };
        let pool = (0u8..51).collect::<Vec<_>>();
        let region = Rectangle::new((1, 1).into(), (1, 2).into());
        let mut target = [0xa5; 12];
        let bytes =
            unsafe { pack_region(pool.as_ptr(), pool.len(), data, region, &mut target) }.unwrap();
        assert_eq!(bytes, 8);
        assert_eq!(&target[..8], &[23, 24, 25, 255, 39, 40, 41, 255]);
        assert_eq!(&target[8..], &[0xa5; 4]);
        for loc in [(-1, 0), (0, -1), (3, 0), (0, 2), (i32::MAX, 0)] {
            let invalid = Rectangle::new(loc.into(), region.size);
            assert!(
                unsafe { pack_region(pool.as_ptr(), pool.len(), data, invalid, &mut target) }
                    .is_err()
            );
        }
        assert!(unsafe { pack_region(pool.as_ptr(), 42, data, region, &mut target) }.is_err());
        assert!(
            unsafe { pack_region(pool.as_ptr(), pool.len(), data, region, &mut target[..4]) }
                .is_err()
        );
    }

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
