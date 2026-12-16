//! Exercise an isolated fullscreen surface across SHM source mappings and layer changes.
use super::*;
use wayland_client::protocol::{wl_output, wl_subcompositor};
use wayland_protocols::wp::viewporter::client::wp_viewporter;

pub(super) fn frame(
    s: &mut Session,
    surface: &wl_surface::WlSurface,
    source: &str,
    image: Option<(&wl_buffer::WlBuffer, i32, i32)>,
) -> Result<()> {
    let prior = s.state.frames;
    surface.frame(&s.queue.handle(), ());
    if let Some((wire, w, h)) = image {
        tree::show(surface, wire, w, h);
    } else {
        surface.commit();
    }
    s.until("fullscreen test frame", |state| {
        Ok(state.frames == prior + 1)
    })?;
    let (w, h) = s.state.size;
    println!("fullscreen {source} {w} {h}");
    std::io::stdout().flush()?;
    if std::io::stdin().read_line(&mut String::new())? == 0 {
        return Err("missing fullscreen frame confirmation".into());
    }
    Ok(())
}

pub(super) fn run(
    s: &mut Session,
    card: &Card,
    reader: syncobj::Handle,
    (w, h): (u32, u32),
    wm: &xdg_wm_base::XdgWmBase,
    parent: &xdg_surface::XdgSurface,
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
    use wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1;
    let alpha_manager: WpAlphaModifierV1 = s.globals.bind(&q, 1..=1, ())?;
    let multiplier = alpha_manager.get_surface(&s.surface, &q, ());
    alpha_manager.destroy();
    let region = comp.create_region(&q, ());
    for stage in (1u8..=20).chain(52..=58) {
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
        // Identical alpha semantics for all seven new attachments. The
        // committed opaque region and multiplier determine eligibility, not
        // an inspection of client pixels. Leave stages 56/57's region alone.
        if stage == 53 {
            let half = (w / 2) as i32;
            region.add(0, 0, half, h as i32);
            region.add(half, 0, w as i32 - half, h as i32);
            s.surface.set_opaque_region(Some(&region));
        } else if stage == 54 {
            region.subtract(41, 39, 1, 1);
            s.surface.set_opaque_region(Some(&region));
        } else if stage == 55 {
            region.add(41, 39, 1, 1);
            s.surface.set_opaque_region(Some(&region));
        } else if stage == 56 {
            multiplier.set_multiplier(u32::MAX - 1);
        } else if stage == 57 {
            multiplier.set_multiplier(u32::MAX);
        } else if stage == 58 {
            s.surface.set_opaque_region(None);
        }
        let (format, source) = if matches!(stage, 53 | 55 | 57) {
            (wl_shm::Format::Argb8888, "argb-opaque")
        } else if stage == 9 || stage >= 52 {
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
        let frame = s.state.frames + 1;
        s.attach(&next);
        s.until("SHM replacement and second release", |s| {
            Ok(s.frames == frame && card.point(reader)? == 2)
        })?;
        println!("fullscreen {source} {w} {h}");
        std::io::stdout().flush()?;
        std::io::stdin().read_line(&mut String::new())?;
        if stage == 20 {
            damage(s, (w, h))?;
            occlusion(s, (w, h))?;
            popups::run(s, wm, parent)?;
        }
        next.destroy();
    }
    region.destroy();
    multiplier.destroy();
    solid::run(s, parent)
}

/// Commit child-only changes over an unchanged root. A stale swapchain age
/// will leave trails at old positions or lose one of the small patches.
fn damage(s: &mut Session, (w, h): (u32, u32)) -> Result<()> {
    let q = s.queue.handle();
    let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 4..=5, ())?;
    let subs: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
    let child = comp.create_surface(&q, ());
    let role = subs.get_subsurface(&child, &s.surface, &q, ());
    let blue = tree::solid(s, 128, 96, 0xff104080)?;
    let first = tree::patched_tile(s, 0xff104080, 0xff77ee88, (4, 4, 12, 8))?;
    let second = tree::patched_tile(s, 0xff104080, 0xffee5299, (4, 4, 12, 8))?;
    for stage in 21..=34 {
        match stage {
            21..=27 => {
                role.set_position(32 + (stage - 21) * 176, 16);
                if stage == 21 {
                    child.attach(Some(&blue), 0, 0);
                    child.damage_buffer(0, 0, 128, 96);
                    child.commit();
                }
            }
            28 => role.set_position(w as i32 - 70, h as i32 - 60),
            29 => role.set_position(w as i32 + 10, 7),
            30 => role.set_position(87, 118),
            31 | 33 => {
                child.attach(Some(if stage == 31 { &first } else { &second }), 0, 0);
                child.damage_buffer(4, 4, 12, 8);
                child.commit();
            }
            32 => {
                child.set_buffer_transform(wl_output::Transform::_90);
                child.commit();
            }
            34 => {
                role.destroy();
                child.destroy();
            }
            _ => unreachable!(),
        }
        let previous = s.state.frames;
        s.surface.frame(&q, ());
        s.surface.commit();
        s.until("child-only SHM frame", |state| {
            Ok(state.frames == previous + 1)
        })?;
        let source = if matches!(stage, 29 | 34) {
            "shm"
        } else {
            "tree"
        };
        println!("fullscreen {source} {w} {h}");
        std::io::stdout().flush()?;
        if std::io::stdin().read_line(&mut String::new())? == 0 {
            return Err("missing SHM damage confirmation".into());
        }
    }
    blue.destroy();
    first.destroy();
    second.destroy();
    Ok(())
}

/// A hidden replacement must appear in a one-pixel gap and under alpha.
/// Reuse the same toplevel so the output history also spans these updates.
fn occlusion(s: &mut Session, (w, h): (u32, u32)) -> Result<()> {
    let q = s.queue.handle();
    let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 4..=5, ())?;
    let subs: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
    let tile = comp.create_surface(&q, ());
    let left = comp.create_surface(&q, ());
    let right = comp.create_surface(&q, ());
    let tile_role = subs.get_subsurface(&tile, &s.surface, &q, ());
    let left_role = subs.get_subsurface(&left, &s.surface, &q, ());
    let right_role = subs.get_subsurface(&right, &s.surface, &q, ());
    let green = tree::solid(s, 128, 96, 0xff308030)?;
    let purple = tree::solid(s, 128, 96, 0xff6430d0)?;
    let cyan = tree::solid(s, 64, 96, 0xff42a1e5)?;
    let teal = tree::solid(s, 64, 96, 0xff18baab)?;
    let orange = tree::solid(s, 64, 96, 0xfff07454)?;
    let shm: wl_shm::WlShm = s.globals.bind(&q, 1..=1, ())?;
    let mut alpha = tempfile::tempfile()?;
    alpha.write_all(&0x80800000u32.to_ne_bytes().repeat(64 * 96))?;
    let pool = shm.create_pool(alpha.as_fd(), 64 * 96 * 4, &q, ());
    let half = pool.create_buffer(0, 64, 96, 256, wl_shm::Format::Argb8888, &q, ());
    pool.destroy();
    let position = |x, y| {
        tile_role.set_position(x, y);
        left_role.set_position(x, y);
        right_role.set_position(x + 64, y);
    };
    for stage in 35..=42 {
        match stage {
            35 => {
                position(256, 128);
                tree::show(&tile, &green, 128, 96);
                tree::show(&left, &cyan, 64, 96);
                tree::show(&right, &orange, 64, 96);
            }
            36 => {
                tree::show(&tile, &purple, 128, 96);
                tree::show(&left, &teal, 64, 96);
            }
            37 => right_role.set_position(321, 128),
            38 => left_role.place_below(&tile),
            39 => {
                left_role.place_above(&tile);
                position(256, 128);
            }
            40 => position(w as i32 - 96, 368),
            41 => tree::show(&right, &half, 64, 96),
            42 => {
                for role in [&tile_role, &left_role, &right_role] {
                    role.destroy();
                }
                for surface in [&tile, &left, &right] {
                    surface.destroy();
                }
            }
            _ => unreachable!(),
        }
        let previous = s.state.frames;
        s.surface.frame(&q, ());
        s.surface.commit();
        s.until("SHM occlusion frame", |state| {
            Ok(state.frames == previous + 1)
        })?;
        let source = if stage == 42 { "shm" } else { "tree" };
        println!("fullscreen {source} {w} {h}");
        std::io::stdout().flush()?;
        if std::io::stdin().read_line(&mut String::new())? == 0 {
            return Err("missing SHM occlusion confirmation".into());
        }
    }
    for buffer in [&green, &purple, &cyan, &teal, &orange, &half] {
        buffer.destroy();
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
