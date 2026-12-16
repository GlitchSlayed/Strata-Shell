//! Exercise an isolated fullscreen surface across SHM source mappings and layer changes.
use super::*;
use wayland_client::protocol::{wl_output, wl_subcompositor};
use wayland_protocols::wp::viewporter::client::wp_viewporter;

pub(super) fn run(
    s: &mut Session,
    card: &Card,
    reader: syncobj::Handle,
    (w, h): (u32, u32),
) -> Result<()> {
    let q = s.queue.handle();
    let shm: wl_shm::WlShm = s.globals.bind(&q, 1..=1, ())?;

    let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=5, ())?;
    let subs: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
    let blue = comp.create_surface(&q, ());
    let red = comp.create_surface(&q, ());
    let blue_role = subs.get_subsurface(&blue, &s.surface, &q, ());
    let red_role = subs.get_subsurface(&red, &s.surface, &q, ());
    let opaque = tree::solid(s, 96, 96, 0xff104080)?;
    let mut alpha = tempfile::tempfile()?;
    alpha.write_all(&0x80800000u32.to_ne_bytes().repeat(64 * 80))?;
    let pool = shm.create_pool(alpha.as_fd(), 64 * 80 * 4, &q, ());
    let half = pool.create_buffer(0, 64, 80, 256, wl_shm::Format::Argb8888, &q, ());
    pool.destroy();
    use wl_output::Transform::*;
    let transforms = [
        Normal, _90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270,
    ];
    let manager: wp_viewporter::WpViewporter = s.globals.bind(&q, 1..=1, ())?;
    let viewport = manager.get_viewport(&s.surface, &q, ());
    for stage in 1u8..=20 {
        match stage {
            4 => {
                blue_role.set_position(-13, 17);
                red_role.set_position(24, 48);
                blue.attach(Some(&opaque), 0, 0);
                blue.damage(0, 0, 96, 96);
                blue.commit();
                red.attach(Some(&half), 0, 0);
                red.damage(0, 0, 64, 80);
                red.commit();
            }
            5 => {
                blue_role.set_position(47, 42);
                blue_role.place_above(&red);
            }
            6 => {
                blue_role.place_below(&s.surface);
                red_role.set_position(w as i32 - 31, h as i32 - 17);
            }
            7 => red_role.place_below(&s.surface),
            8 => {
                blue_role.place_above(&s.surface);
                blue.set_buffer_transform(wl_output::Transform::_90);
                blue.commit();
            }
            9 => {
                blue_role.destroy();
                red_role.destroy();
                blue.destroy();
                red.destroy();
                opaque.destroy();
                half.destroy();
            }
            _ => {}
        }
        let transform = if (10..=17).contains(&stage) {
            transforms[usize::from(stage - 10)]
        } else {
            Normal
        };
        s.surface.set_buffer_transform(transform);
        let (width, height) = match stage {
            18 => {
                viewport.set_source(5., 9., f64::from(w), f64::from(h));
                viewport.set_destination(w as i32, h as i32);
                (w + 13, h + 15)
            }
            19 => {
                viewport.set_source(0., 0., f64::from(w / 2), f64::from(h / 2));
                (w, h)
            }
            20 => {
                viewport.destroy();
                (w, h)
            }
            _ if matches!(transform, _90 | _270 | Flipped90 | Flipped270) => (h, w),
            _ => (w, h),
        };
        let offset = 32usize;
        let pitch = width as usize * 4 + 64;
        let mut pixels = tempfile::tempfile()?;
        let mut data = vec![0xA5; offset + pitch * height as usize];
        scanout::paint(&mut data[offset..], pitch, (width, height), stage % 7);
        let (format, source) = if stage == 9 {
            (wl_shm::Format::Argb8888, "argb")
        } else {
            // Padding is not alpha, even when the X byte is zero.
            for row in data[offset..].chunks_exact_mut(pitch) {
                for pixel in row[..width as usize * 4].chunks_exact_mut(4) {
                    if stage == 19 {
                        pixel.copy_from_slice(&[89, 164, 33, 0]);
                    } else {
                        pixel[3] = 0;
                    }
                }
            }
            let source = match stage {
                4..=6 | 8 => "tree",
                19 => "resized",
                _ => "shm",
            };
            (wl_shm::Format::Xrgb8888, source)
        };
        pixels.write_all(&data)?;
        let pool = shm.create_pool(pixels.as_fd(), data.len().try_into()?, &q, ());
        let next = pool.create_buffer(
            offset.try_into()?,
            width as i32,
            height as i32,
            pitch.try_into()?,
            format,
            &q,
            (),
        );
        pool.destroy();
        s.surface.damage(0, 0, w as i32, h as i32);
        s.attach(&next);
        s.until("SHM replacement and second release", |s| {
            Ok(s.frames == 2 + usize::from(stage) && card.point(reader)? == 2)
        })?;
        println!("fullscreen {source} {w} {h}");
        std::io::stdout().flush()?;
        std::io::stdin().read_line(&mut String::new())?;
        next.destroy();
    }

    Ok(())
}

pub(super) fn rotated(
    s: &mut Session,
    (w, h): (u32, u32),
    card: &Card,
    reader: syncobj::Handle,
) -> Result<()> {
    use wl_output::Transform::*;
    for (i, transform) in [Normal, _90, _180, _270].into_iter().enumerate() {
        let (width, height) = if i % 2 == 0 { (w, h) } else { (h, w) };
        let pitch = width as usize * 4;
        let mut data = vec![0; pitch * height as usize];
        scanout::paint(&mut data, pitch, (width, height), i as u8);
        let buffer = tree::pixel_buffer(s, width as i32, height as i32, &data)?;
        s.surface.set_buffer_transform(transform);
        s.surface
            .damage(0, 0, s.state.size.0 as i32, s.state.size.1 as i32);
        s.attach(&buffer);
        s.until("SHM rotation and final PRIME release", |state| {
            Ok(state.frames == 37 + i && card.point(reader)? == 36)
        })?;
        println!("rotated {i} {width} {height}");
        std::io::stdout().flush()?;
        if std::io::stdin().read_line(&mut String::new())? == 0 {
            return Err("missing rotated frame confirmation".into());
        }
        buffer.destroy();
    }
    Ok(())
}
