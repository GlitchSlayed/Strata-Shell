//! A real private Wayland connection supplies the immutable scenes. Only the
//! render node is opened: GBM reads verify output images, not physical flips.
use super::*;
use crate::client_scene::SampledScene;

pub(in crate::vulkan) fn verify_client(
    gpu: &PhysicalDevice,
    scenes: Vec<SampledScene>,
    seed: u8,
) -> Result<(), Error> {
    use super::super::offscreen::{SIZE, pattern};
    let Some(primary) = gpu.primary_node()? else {
        eprintln!("  skipped native client test: no associated primary node");
        return Ok(());
    };
    let node = gpu
        .render_node()?
        .and_then(|n| n.dev_path())
        .ok_or("no render node")?;
    let gbm = GbmDevice::new(File::options().read(true).write(true).open(node)?)?;
    let display = unsafe { EGLDisplay::new(gbm)? };
    let mut renderer = crate::presentation::renderer(EGLContext::new(&display)?)?;
    let size = (SIZE.width as i32, SIZE.height as i32).into();
    let mut output = NativeOutput::for_primary(primary, &mut renderer, size)?;
    let whole = Region::from_size(size);
    let mut history = DamageHistory::default();
    let mut slot = 1;
    let mut populated = [false; 2];
    let mut partial = 0;
    let mut uploads = (0, 0);
    assert_eq!(scenes.len(), 17);
    for (frame, scene) in scenes.iter().enumerate() {
        if frame == 9 {
            // Leave one mixed scene for a full black stage; the next client
            // must not inherit its previous damage history or stale texels.
            assert!(output.client_active());
            output.leave_client();
            {
                let mut fb = output.bind(&mut renderer)?;
                let mut pass = renderer.render(&mut fb, size, Transform::Flipped180)?;
                pass.clear([0., 0., 0., 1.].into(), &[whole])?;
                drop(pass.finish()?);
            }
            output.submit(&mut renderer, slot, true, &[whole], false)?;
            output.slots[slot].map(0, 0, SIZE.width, SIZE.height, |map| {
                for y in 0..SIZE.height as usize {
                    let row = y * map.stride() as usize;
                    assert!(
                        map.buffer()[row..row + 4 * SIZE.width as usize]
                            .chunks_exact(4)
                            .all(|b| b[..3] == [0; 3])
                    );
                }
            })?;
            history.presented(whole.into());
            slot ^= 1;
        }
        let drawn = output
            .render_client(scene, slot, populated[slot], &history)?
            .ok_or("a valid timeline scene fell back")?;
        if frame == 0 || frame == 9 {
            assert_eq!(drawn.damage.pixels(), i64::from(SIZE.width * SIZE.height));
        }
        if drawn.repair_pixels < i64::from(SIZE.width * SIZE.height) {
            partial += 1;
        }
        uploads.0 += drawn.upload.calls;
        uploads.1 += drawn.upload.bytes;
        let step = frame as i32 - 1;
        let left = (step * 17) % 99 - 7;
        let top = (step * 13) % 67 - 4;
        output.slots[slot].map(0, 0, SIZE.width, SIZE.height, |map| {
            for y in 0..size.h {
                for x in 0..size.w {
                    let off = y as usize * map.stride() as usize + x as usize * 4;
                    let actual = &map.buffer()[off..off + 3];
                    let base = pattern(x as usize, y as usize, seed);
                    let covered = frame > 0 && (left..left + 17).contains(&x)
                        && (top..top + 11).contains(&y);
                    for channel in 0..3 {
                        let expected = if covered {
                            [0, 30, 120][channel] + ((u16::from(base[channel]) * 127 + 127) / 255) as u8
                        } else { base[channel] };
                        assert!(actual[channel].abs_diff(expected) <= u8::from(covered),
                            "frame {frame} pixel {x},{y} channel {channel}: {actual:?} expected {expected}");
                    }
                }
            }
        })?;
        history.presented(drawn.damage.clone());
        output.client_presented(scene, drawn);
        populated[slot] = true;
        slot ^= 1;
    }
    assert_eq!(uploads, (2, 2 * 17 * 11 * 4));
    assert_eq!(partial, 13);
    eprintln!(
        "  verified 17 synchronized Wayland scenes in two native Vulkan output slots ({partial} partial, {} SHM bytes), and a black interlude without modesetting",
        uploads.1
    );
    Ok(())
}
