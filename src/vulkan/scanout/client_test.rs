//! A real private Wayland connection supplies the immutable scenes. Only the
//! render node is opened: GBM reads verify output images, not physical flips.
use super::*;
use crate::client_scene::SampledScene;

pub(in crate::vulkan) fn verify_client(
    gpu: &PhysicalDevice,
    scenes: Vec<[SampledScene; 2]>,
    seed: u8,
    pending: impl FnOnce() + Send,
) -> Result<(), Error> {
    assert_eq!(scenes.len(), 17);
    let (full, slower): (Vec<_>, Vec<_>) = scenes.into_iter().map(|[one, two]| (one, two)).unzip();
    // Different render workers retain different subsets of the same committed
    // attachments. A blank on one must not invalidate the other's textures.
    std::thread::scope(|scope| {
        let (retired, wait) = std::sync::mpsc::channel();
        let second = scope.spawn(move || {
            verify_output(gpu, slower, seed, true, || {
                wait.recv_timeout(std::time::Duration::from_secs(2))
                    .expect("primary renderer retired");
                // The primary worker, its last frame and all but this last
                // slower snapshot have gone away. The wire release must wait.
                pending();
            })
            .map_err(|e| e.to_string())
        });
        let first = verify_output(gpu, full, seed, false, || {});
        let _ = retired.send(());
        first?;
        second
            .join()
            .expect("secondary render worker")
            .map_err(Error::from)
    })
}

fn background(x: i32, y: i32, seed: u8, scale: f64) -> [u8; 4] {
    use super::super::offscreen::{SIZE, pattern};
    let axis = |coord: i32, len: u32| {
        let pos = ((f64::from(coord) + 0.5) / scale - 0.5).clamp(0., f64::from(len - 1));
        (pos as usize, pos.ceil() as usize, pos.fract())
    };
    let (left, right, dx) = axis(x, SIZE.width);
    let (top, bottom, dy) = axis(y, SIZE.height);
    std::array::from_fn(|i| {
        let row = |v| {
            f64::from(pattern(left, v, seed)[i]) * (1. - dx)
                + f64::from(pattern(right, v, seed)[i]) * dx
        };
        (row(top) * (1. - dy) + row(bottom) * dy).round() as u8
    })
}

fn verify_output(
    gpu: &PhysicalDevice,
    scenes: Vec<SampledScene>,
    seed: u8,
    secondary: bool,
    before_last: impl FnOnce(),
) -> Result<(), Error> {
    use super::super::offscreen::SIZE;
    let scale = if secondary { 1.5 } else { 1.0 };
    let edge = |v: i32| (f64::from(v) * scale).round() as i32;
    let width = edge(SIZE.width as i32) as u32;
    let height = edge(SIZE.height as i32) as u32;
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
    let size = (width as i32, height as i32).into();
    let mut output = NativeOutput::for_primary(primary, &mut renderer, size)?;
    let whole = Region::from_size(size);
    let mut history = DamageHistory::default();
    let mut slot = 1;
    let mut populated = [false; 2];
    let mut partial = 0;
    let mut uploads = (0, 0);
    let patch = Region::new((edge(30), edge(23)).into(), (8, 8).into());
    let mut raster = crate::output_scale::Raster::new((8, 8), 1.);
    raster.fill(255);
    let page = crate::shell_ui::sprites::Page::raster(&raster.into_buffer(), patch).unwrap();
    let mut before_last = Some(before_last);
    for (frame, scene) in scenes
        .into_iter()
        .enumerate()
        .step_by(if secondary { 2 } else { 1 })
    {
        if frame == 16 {
            before_last.take().unwrap()();
        }
        assert_eq!(scene.output_size, size);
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
            output.submit(&mut renderer, slot, true, &[whole], false, false, None)?;
            output.slots[slot].map(0, 0, width, height, |map| {
                for y in 0..height as usize {
                    let row = y * map.stride() as usize;
                    assert!(
                        map.buffer()[row..row + 4 * width as usize]
                            .chunks_exact(4)
                            .all(|b| b[..3] == [0; 3])
                    );
                }
            })?;
            history.presented(whole.into());
            slot ^= 1;
        }
        let warm = !secondary && (3..9).contains(&frame);
        let color = if warm {
            Some(OutputColor::new(80, Some(4000)))
        } else if secondary {
            Some(OutputColor::new(80, None))
        } else {
            None
        };
        // The first run ends at the primary's black interlude. The second
        // ends over the client so both alternating slots must erase the page.
        let alpha = match frame {
            2..=8 | 10..=12 => Some(if frame % 4 == 0 { 128 } else { 255 }),
            _ => None,
        };
        let indicator = alpha.map(|_| patch);
        if let Some(alpha) = alpha {
            assert!(output.stage_sprites(std::iter::once(&page), alpha)?);
            let batch = &output.pair.foreground.as_ref().unwrap().batch;
            let fresh = frame == 2 || (!secondary && frame == 10);
            assert_eq!(batch.uploaded, if fresh { 256 } else { 0 });
        }
        let previous = output.client_indicator;
        let drawn = output
            .render_client(&scene, indicator, color, slot, populated[slot], &history)?
            .ok_or("a valid timeline scene fell back")?;
        assert_eq!(output.client_indicator, previous);
        if indicator.is_some() || previous.is_some() {
            assert!(drawn.damage.as_slice().iter().any(|r| r.contains_rect(patch)));
        }
        if matches!(frame, 0 | 3 | 9) {
            assert_eq!(drawn.damage.pixels(), i64::from(width * height));
        }
        if drawn.repair_pixels < i64::from(width * height) {
            partial += 1;
        }
        uploads.0 += drawn.upload.calls;
        uploads.1 += drawn.upload.bytes;
        let [r, g, b, _] = strata_shell::night_light::gains(4000);
        let step = frame as i32 - 1;
        let left = (step * 17) % 99 - 7;
        let top = (step * 13) % 67 - 4;
        output.slots[slot].map(0, 0, width, height, |map| {
            for y in 0..size.h {
                for x in 0..size.w {
                    let off = y as usize * map.stride() as usize + x as usize * 4;
                    let actual = &map.buffer()[off..off + 3];
                    let base = background(x, y, seed, scale);
                    let covered = frame > 0 && (edge(left)..edge(left + 17)).contains(&x)
                        && (edge(top)..edge(top + 11)).contains(&y);
                    for channel in 0..3 {
                        let expected = if covered {
                            [0, 30, 120][channel] + ((u16::from(base[channel]) * 127 + 127) / 255) as u8
                        } else { base[channel] };
                        let expected = if let Some(alpha) = alpha.filter(|_| patch.contains((x, y))) {
                            alpha + ((u16::from(expected) * u16::from(255 - alpha) + 127) / 255) as u8
                        } else { expected };
                        let adjusted = warm && channel != 2;
                        let expected = if adjusted {
                            (f32::from(expected) * [b, g, r][channel]).round() as u8
                        } else { expected };
                        let expected = if color.is_some() {
                            ((u16::from(expected) * 4 + 2) / 5) as u8
                        } else { expected };
                        assert!(actual[channel].abs_diff(expected) <= u8::from(covered) + u8::from(secondary) + u8::from(adjusted),
                            "frame {frame} pixel {x},{y} channel {channel}: {actual:?} expected {expected}");
                    }
                }
            }
        })?;
        history.presented(drawn.damage.clone());
        output.client_presented(&scene, drawn);
        assert_eq!(output.client_indicator, indicator);
        assert_eq!(output.holds_stack(&scene, Some(patch), color), indicator.is_some());
        assert!(!output.holds_stack(&scene, Some(whole), color));
        populated[slot] = true;
        slot ^= 1;
    }
    if secondary {
        assert_eq!(uploads, (1, 17 * 11 * 4));
        assert_eq!(partial, 7);
        eprintln!(
            "  verified 9 independent 150% output frames with foreground ({partial} partial, {} SHM bytes)",
            uploads.1
        );
        return Ok(());
    }
    assert_eq!(uploads, (2, 2 * 17 * 11 * 4));
    assert_eq!(partial, 11);
    eprintln!(
        "  verified 17 synchronized Wayland scenes with foreground and display adjustments in two native Vulkan output slots ({partial} partial, {} SHM bytes), and a black interlude without modesetting",
        uploads.1
    );
    Ok(())
}
