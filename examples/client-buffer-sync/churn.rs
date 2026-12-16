//! Replace a private fullscreen client's GPU buffers at two raster sizes.
use super::*;
use smithay::backend::{
    allocator::{
        Buffer as _, Modifier,
        dmabuf::AsDmabuf,
        gbm::{GbmBuffer, GbmDevice},
    },
    drm::{DrmNode, NodeType},
};
use std::os::fd::AsRawFd;
use wayland_client::Proxy as _;
use wayland_protocols::wp::{
    alpha_modifier::v1::client::{
        wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1,
        wp_alpha_modifier_v1::WpAlphaModifierV1,
    },
    fractional_scale::v1::client::wp_fractional_scale_manager_v1 as fractional,
    viewporter::client::wp_viewporter,
};

/// Two synchronized SHM or PRIME children over an explicitly synchronized PRIME root.
/// Whole logical multiples of four keep all fixture scales texel-aligned.
struct Overlay {
    surface: wl_surface::WlSurface,
    role: wayland_client::protocol::wl_subsurface::WlSubsurface,
    viewport: wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport,
    buffer: wl_buffer::WlBuffer,
}

impl Overlay {
    fn new(
        s: &Session,
        vp: &wp_viewporter::WpViewporter,
        units: u32,
        alpha: bool,
        prime: Option<(&GbmDevice<std::fs::File>, &dma::ZwpLinuxDmabufV1)>,
        alias: Option<&mut Option<smithay::backend::allocator::dmabuf::Dmabuf>>,
    ) -> Result<Self> {
        use wayland_client::protocol::wl_subcompositor;
        let q = s.queue.handle();
        let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=5, ())?;
        let subs: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
        let surface = comp.create_surface(&q, ());
        let role = subs.get_subsurface(&surface, &s.surface, &q, ());
        let viewport = vp.get_viewport(&surface, &q, ());
        viewport.set_destination(64, 48);
        let (w, h) = overlay::scaled_size((64, 48), units)?;
        let (format, color) = if alpha {
            (wl_shm::Format::Argb8888, 0x80800000u32)
        } else {
            (wl_shm::Format::Xrgb8888, 0xff104080u32)
        };
        let buffer = if let Some((gbm, dma)) = prime {
            let fourcc = if alpha {
                DrmFourcc::Argb8888
            } else {
                DrmFourcc::Xrgb8888
            };
            let layout = if let Some(existing) = alias.as_deref().and_then(Option::as_ref) {
                // A second wl_buffer view, not a second allocation.
                existing.clone()
            } else {
                let bo = gbm.create_buffer_object_with_modifiers::<()>(
                    w,
                    h,
                    fourcc,
                    [Modifier::Linear].into_iter(),
                )?;
                let mut image = GbmBuffer::from_bo(bo, false);
                image.map_mut(0, 0, w, h, |map| {
                    let pitch = map.stride() as usize;
                    let row = color.to_ne_bytes().repeat(w as usize);
                    for dst in map.buffer_mut().chunks_exact_mut(pitch).take(h as usize) {
                        dst[..row.len()].copy_from_slice(&row);
                    }
                })?;
                let layout = image.export()?;
                if let Some(shared) = alias {
                    *shared = Some(layout.clone());
                }
                layout
            };
            if layout.format().code != fourcc
                || layout.format().modifier != Modifier::Linear
                || layout.num_planes() != 1
                || layout.offsets().next() != Some(0)
            {
                return Err("Unexpected PRIME child layout".into());
            }
            let params = dma.create_params(&q, ());
            params.add(
                layout.handles().next().unwrap(),
                0,
                0,
                layout.strides().next().unwrap(),
                0,
                0,
            );
            let buffer = params.create_immed(
                w as i32,
                h as i32,
                fourcc as u32,
                params::Flags::empty(),
                &q,
                (),
            );
            params.destroy();
            buffer
        } else {
            let shm: wl_shm::WlShm = s.globals.bind(&q, 1..=1, ())?;
            let mut file = tempfile::tempfile()?;
            file.write_all(&color.to_ne_bytes().repeat((w * h) as usize))?;
            let pool = shm.create_pool(file.as_fd(), (w * h * 4) as i32, &q, ());
            let buffer = pool.create_buffer(0, w as i32, h as i32, 4 * w as i32, format, &q, ());
            pool.destroy();
            buffer
        };
        Ok(Self {
            surface,
            role,
            viewport,
            buffer,
        })
    }
    fn destroy(self) {
        self.viewport.destroy();
        self.role.destroy();
        self.surface.destroy();
        self.buffer.destroy();
    }
}

delegate_noop!(Client: ignore WpAlphaModifierV1);
delegate_noop!(Client: ignore WpAlphaModifierSurfaceV1);

/// No buffer changes, explicit damage, frame callbacks, position or stacking requests.
/// The controller holds the client here until it has verified each host capture.
fn opacity_steps(s: &mut Session, blue: &Overlay, red: &Overlay) -> Result<()> {
    let q = s.queue.handle();
    let manager: WpAlphaModifierV1 = s.globals.bind(&q, 1..=1, ())?;
    let opaque = manager.get_surface(&blue.surface, &q, ());
    let translucent = manager.get_surface(&red.surface, &q, ());
    manager.destroy();
    for (name, layer, modifier, factor) in [
        ("clear", blue, &opaque, Some(0)),
        ("restore", blue, &opaque, None),
        ("half", red, &translucent, Some(0x8000_0000)),
        ("reset", red, &translucent, None),
    ] {
        match factor {
            Some(value) => modifier.set_multiplier(value),
            None => modifier.destroy(),
        }
        layer.surface.commit();
        s.surface.commit();
        s.queue.roundtrip(&mut s.state)?;
        println!("opacity {name}");
        std::io::stdout().flush()?;
        if std::io::stdin().read_line(&mut String::new())? == 0 {
            return Err("Missing opacity acknowledgement".into());
        }
    }
    Ok(())
}

pub(super) fn run(
    s: &mut Session,
    xdg: &xdg_surface::XdgSurface,
    path: &std::ffi::OsStr,
    manager: &manager::WpLinuxDrmSyncobjManagerV1,
) -> Result<()> {
    let q = s.queue.handle();
    let manager_scale: fractional::WpFractionalScaleManagerV1 = s.globals.bind(&q, 1..=1, ())?;
    let hint = manager_scale.get_fractional_scale(&s.surface, &q, overlay::ScaleTarget::Root);
    s.until("preferred scale", |state| {
        Ok(state.preferred_scale.is_some())
    })?;
    let units = s.state.preferred_scale.unwrap();
    let logical = s.state.size;
    let (w, h) = overlay::scaled_size(logical, units)?;
    if !(2..=8192).contains(&w) || !(2..=8192).contains(&h) || !(60..=480).contains(&units) {
        return Err("Expected bounded fullscreen dimensions".into());
    }
    let node = DrmNode::from_path(std::path::Path::new(path))?;
    if node.ty() != NodeType::Render {
        return Err("Expected a DRM render node".into());
    }
    let card = Card(OpenOptions::new().read(true).write(true).open(path)?);
    if DrmNode::from_file(&card.0)? != node {
        return Err("Render device changed".into());
    }
    let gbm = GbmDevice::new(card.0.try_clone()?)?;
    let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ())?;
    if let Ok(mode) = std::env::var("STRATA_TEST_PRESENTER") {
        feedback::verify(s, node.dev_id(), mode == "sampled")?;
    }
    let test_view = std::env::var("STRATA_TEST_PRIME_VIEW").as_deref() == Ok("1");
    let partial = std::env::var("STRATA_TEST_PRIME_DAMAGE").as_deref() == Ok("1");
    if test_view && (partial || s.surface.version() < 4) {
        return Err("PRIME view needs wl_surface v4 and a separate run from partial damage".into());
    }
    if partial && (w < 1280 || h < 800 || s.surface.version() < 4) {
        return Err("Partial PRIME requires a 1280×800 or larger raster and wl_surface v4".into());
    }
    let xbgr = std::env::var("STRATA_TEST_XBGR").as_deref() == Ok("1");
    let alpha_mode = std::env::var("STRATA_TEST_ARGB");
    let blended = alpha_mode.as_deref() == Ok("blend");
    let argb = blended || alpha_mode.as_deref() == Ok("1");
    if argb && (test_view || (xbgr && !blended)) {
        return Err("Alpha roots cannot use a filtered crop; XBGR requires blend mode here".into());
    }
    let format = if blended && xbgr {
        DrmFourcc::Abgr8888
    } else if blended {
        DrmFourcc::Argb8888
    } else if argb {
        let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=5, ())?;
        let region = comp.create_region(&q, ());
        region.add(0, 0, logical.0 as i32, logical.1 as i32);
        s.surface.set_opaque_region(Some(&region));
        region.destroy();
        DrmFourcc::Argb8888
    } else if xbgr {
        DrmFourcc::Xbgr8888
    } else {
        DrmFourcc::Xrgb8888
    };
    let vary_modifiers = std::env::var("STRATA_TEST_MODIFIERS").as_deref() == Ok("1");
    let mut layouts = vec![Modifier::Linear];
    if vary_modifiers || xbgr || argb {
        s.queue.roundtrip(&mut s.state)?;
        layouts = s
            .state
            .legacy
            .iter()
            .filter_map(|&(code, m)| (code == format as u32).then_some(Modifier::from(m)))
            .filter(|m| *m != Modifier::Invalid)
            .collect();
        if !layouts.contains(&Modifier::Linear) || (vary_modifiers && layouts.len() < 2) {
            return Err(format!("Required explicit {format:?} modifiers not advertised").into());
        }
        if !vary_modifiers {
            layouts = vec![Modifier::Linear];
        }
        layouts.sort_by_key(|m| u64::from(*m));
        if layouts.len() > 12 {
            return Err("More explicit layouts than complete churn cycles".into());
        }
    }
    let vp: wp_viewporter::WpViewporter = s.globals.bind(&q, 1..=1, ())?;
    let view = vp.get_viewport(&s.surface, &q, ());
    view.set_destination(logical.0 as i32, logical.1 as i32);
    let children_mode = std::env::var("STRATA_TEST_PRIME_CHILDREN");
    let alias = children_mode.as_deref() == Ok("alias");
    if alias && partial {
        return Err("Aliased children require fallback, not a partial-repair run".into());
    }
    let child_count = match children_mode.as_deref() {
        Err(_) | Ok("0") => 0,
        Ok("1") => 1,
        Ok("2" | "alias") => 2,
        _ => return Err("Expected 0, 1, 2 or alias for PRIME children".into()),
    };
    let child_tag = if alias {
        " children=alias".to_string()
    } else if child_count > 0 {
        format!(" children={child_count}")
    } else {
        String::new()
    };
    let tag = if blended && xbgr {
        " ABGR-blend"
    } else if blended {
        " ARGB-blend"
    } else if argb {
        " ARGB"
    } else if xbgr {
        " XBGR"
    } else {
        ""
    };
    println!(
        "geometry {} {} {w} {h} {units}{tag}{child_tag}",
        logical.0, logical.1
    );
    let timeline = || -> Result<_> {
        let handle = card.create_syncobj(false)?;
        let fd = card.syncobj_to_fd(handle, false)?;
        Ok((handle, manager.import_timeline(fd.as_fd(), &q, ())))
    };
    let (producer, acquire) = timeline()?;
    let (reader, release) = timeline()?;
    let binding = manager.get_surface(&s.surface, &q, ());
    let mut child_points = Vec::new();
    let mut shared = None;
    let mut make_child = |alpha, prime: bool| -> Result<Overlay> {
        let layer = Overlay::new(
            s,
            &vp,
            units,
            alpha,
            prime.then_some((&gbm, &dma)),
            alias.then_some(&mut shared),
        )?;
        if prime {
            let (write, ready) = timeline()?;
            let (read, done) = timeline()?;
            let binding = manager.get_surface(&layer.surface, &q, ());
            binding.set_acquire_point(&ready, 0, 1);
            binding.set_release_point(&done, 0, 1);
            child_points.push((write, ready, read, done, binding));
        }
        tree::show(&layer.surface, &layer.buffer, 64, 48);
        Ok(layer)
    };
    let children = if child_count > 0 || std::env::var("STRATA_TEST_MIXED").as_deref() == Ok("1") {
        Some((
            make_child(false, child_count == 2)?,
            make_child(!alias, child_count >= 1)?,
        ))
    } else {
        None
    };
    if blended && (children.is_none() || alias) {
        return Err("A blended root needs one distinct layer on each side".into());
    }
    let opacity = std::env::var("STRATA_TEST_OPACITY").as_deref() == Ok("1");
    let mut last: Option<wl_buffer::WlBuffer> = None;
    for point in 1..=36u32 {
        // Same logical window, alternating groups of GPU frames and viewport
        // scaling. Every frame owns a fresh allocation and release point.
        let (width, height) = if test_view {
            use wayland_client::protocol::wl_output::Transform::*;
            let transforms = [
                Normal, _90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270,
            ];
            let group = (point - 1) as usize / 3;
            let index = group % transforms.len();
            s.surface.set_buffer_transform(transforms[index]);
            // Viewport coordinates follow the buffer transformation. On each
            // third frame magnify a fractional crop or reduce a twofold raster.
            // Preserve any scale-rounding overhang until output clipping.
            let oriented = if point % 3 != 0 {
                view.set_source(7., 11., f64::from(w), f64::from(h));
                (w + 17, h + 23)
            } else if group < 8 {
                view.set_source(2.25, 3.25, f64::from(w) / 2., f64::from(h) / 2.);
                (w / 2 + 6, h / 2 + 8)
            } else {
                // Reduce both axes at 0/180°, only Y at 90/270°. This also
                // avoids a 2566-row allocation which GBM refused for an
                // advertised two-plane modifier on NAVI10.
                let src_w = if index % 2 == 0 { 2 * w } else { w };
                view.set_source(2., 3., f64::from(src_w), f64::from(2 * h));
                (src_w + 6, 2 * h + 8)
            };
            if index % 2 == 0 {
                oriented
            } else {
                (oriented.1, oriented.0)
            }
        } else if !partial && point % 3 == 0 {
            (w / 2, h / 2)
        } else {
            (w, h)
        };
        // Each layout gets three fresh allocations. Only the ordinary test
        // scales the third one; partial damage needs uninterrupted history.
        let modifier = layouts[((point - 1) / 3) as usize % layouts.len()];
        let bo = gbm
            .create_buffer_object_with_modifiers::<()>(
                width,
                height,
                format,
                [modifier].into_iter(),
            )
            .map_err(|e| {
                format!("Frame {point} {width}x{height} {modifier:?} GBM allocate: {e}")
            })?;
        let mut input = GbmBuffer::from_bo(bo, false);
        input
            .map_mut(0, 0, width, height, |map| {
                let pitch = map.stride() as usize;
                if partial {
                    // The new allocation has the same background, but the patch
                    // in the last visible row and column changes on every commit.
                    scanout::paint(map.buffer_mut(), pitch, (width, height), 0);
                    let pixel = [point as u8, 127, 241 - point as u8, 255];
                    for row in map.buffer_mut().chunks_exact_mut(pitch).skip(771).take(29) {
                        for px in row[1243 * 4..1280 * 4].chunks_exact_mut(4) {
                            px.copy_from_slice(&pixel);
                        }
                    }
                } else if point % 3 != 0 {
                    // An erroneously stretched last row/column cannot hide in a
                    // solid image. Vary the red channel between successive frames.
                    scanout::paint(map.buffer_mut(), pitch, (width, height), (point % 7) as u8);
                } else if test_view {
                    filtered::paint(map.buffer_mut(), pitch, (width, height), point as u8);
                } else {
                    // A genuinely scaled control remains uniform so this test does
                    // not encode a driver-specific reconstruction filter.
                    let pixel = [point as u8, 127, 241 - point as u8, 255];
                    let row = pixel.repeat(width as usize);
                    for dst in map
                        .buffer_mut()
                        .chunks_exact_mut(pitch)
                        .take(height as usize)
                    {
                        dst[..row.len()].copy_from_slice(&row);
                    }
                }
                if blended || xbgr {
                    // Feed the same RGB reference in each byte order. ABGR
                    // retains premultiplied alpha; XBGR's X is ignored.
                    for row in map
                        .buffer_mut()
                        .chunks_exact_mut(pitch)
                        .take(height as usize)
                    {
                        for pixel in row.chunks_exact_mut(4).take(width as usize) {
                            if xbgr {
                                pixel.swap(0, 2);
                            }
                            if blended {
                                for byte in &mut pixel[..3] {
                                    *byte = ((u16::from(*byte) * 128 + 127) / 255) as u8;
                                }
                                pixel[3] = 128;
                            } else {
                                pixel[3] = 0;
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("Frame {point} {width}x{height} {modifier:?} GBM map: {e}"))?;
        let layout = input
            .export()
            .map_err(|e| format!("Frame {point} {width}x{height} {modifier:?} GBM export: {e}"))?;
        if layout.format().code != format
            || layout.format().modifier != modifier
            || layout.offsets().next() != Some(0)
            || !(1..=4).contains(&layout.num_planes())
        {
            return Err("GBM returned an unexpected layout".into());
        }
        let id = u64::from(modifier);
        let params = dma.create_params(&q, ());
        for (i, ((handle, offset), pitch)) in layout
            .handles()
            .zip(layout.offsets())
            .zip(layout.strides())
            .enumerate()
        {
            if vary_modifiers {
                // A map of tiled memory may perform a GPU copy on unmap. Finish
                // producer writes before manually advancing the test timeline.
                let mut wait = libc::pollfd {
                    fd: handle.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one pollfd with a descriptor borrowed from this layout.
                if unsafe { libc::poll(&mut wait, 1, 3000) } != 1 || wait.revents != libc::POLLIN {
                    return Err("Timed out waiting for GBM producer writes".into());
                }
            }
            params.add(
                handle,
                i as u32,
                offset,
                pitch,
                (id >> 32) as u32,
                id as u32,
            );
        }
        if vary_modifiers && (point - 1) % 3 == 0 {
            eprintln!(
                "Churn {format:?} {id:#018x} ({} planes) starting at {point}",
                layout.num_planes()
            );
        }
        let wire = params.create_immed(
            width as i32,
            height as i32,
            format as u32,
            params::Flags::empty(),
            &q,
            (),
        );
        params.destroy();
        if let Some((blue, red)) = &children {
            blue.role
                .set_position(if point % 2 == 0 { -8 } else { 12 }, 40);
            red.role.set_position(24, 52);
            if point % 4 == 0 {
                blue.role.place_above(&red.surface);
            } else if blended {
                blue.role.place_below(&s.surface);
            } else {
                red.role.place_above(&blue.surface);
            }
        }
        binding.set_acquire_point(&acquire, 0, point);
        binding.set_release_point(&release, 0, point);
        if partial && point > 1 {
            s.surface.attach(Some(&wire), 0, 0);
            s.surface.damage_buffer(1243, 771, 37, 29);
            s.surface.frame(&q, ());
            s.surface.commit();
        } else {
            s.surface.damage(0, 0, logical.0 as i32, logical.1 as i32);
            s.attach(&wire);
        }
        s.queue.roundtrip(&mut s.state)?;
        if s.state.frames != point as usize - 1 || card.point(reader)? >= u64::from(point) {
            return Err("Unsignaled attachment advanced".into());
        }
        card.syncobj_timeline_signal(&[producer], &[u64::from(point)])?;
        if point == 1 {
            // A signaled root must not bypass an unready synchronized child.
            for (write, _, read, _, _) in &child_points {
                s.queue.roundtrip(&mut s.state)?;
                if s.state.frames != 0 || card.point(*read)? != 0 {
                    return Err("Unsignaled PRIME child advanced the tree".into());
                }
                card.syncobj_timeline_signal(&[*write], &[1])?;
            }
        }
        if point == 2 && std::env::var_os("STRATA_TEST_PENDING_LOCK").is_some() {
            // Keep the client deliberately pending while a private session
            // locker maps, repaints, and removes its own surfaces.
            s.queue.roundtrip(&mut s.state)?;
            println!("queued behind lock");
            std::io::stdout().flush()?;
            if std::io::stdin().read_line(&mut String::new())? == 0 {
                return Err("Missing lock checkpoint".into());
            }
            s.queue.roundtrip(&mut s.state)?;
            if s.state.frames != 1 || card.point(reader)? >= u64::from(point) {
                return Err(
                    "Background callback or current buffer release advanced under lock".into(),
                );
            }
            println!("still pending");
            std::io::stdout().flush()?;
        }
        s.until("frame and prior attachment release", |state| {
            Ok(state.frames == point as usize && card.point(reader)? == u64::from(point - 1))
        })?;
        if let Some(old) = last.replace(wire) {
            old.destroy();
        }
        println!("frame {point} {width} {height}");
        std::io::stdout().flush()?;
        if std::io::stdin().read_line(&mut String::new())? == 0 {
            // A closed controller pipe intentionally tests disconnect while
            // this attachment is still mapped. No further protocol requests.
            return Ok(());
        }
        if opacity && point == 1 {
            let (blue, red) = children.as_ref().ok_or("Opacity requires child surfaces")?;
            opacity_steps(s, blue, red)?;
        }
    }
    binding.destroy();
    for (_, _, read, _, _) in &child_points {
        if card.point(*read)? != 0 {
            return Err("Mapped PRIME child released too early".into());
        }
    }
    if let Some((blue, red)) = children {
        blue.destroy();
        red.destroy();
    }
    if test_view {
        view.set_source(-1., -1., -1., -1.);
    }
    fullscreen::rotated(s, (w, h), &card, reader)?;
    if test_view {
        filtered::run(s, &view, (w, h))?;
    }
    view.destroy();
    if std::env::var("STRATA_TEST_SOLIDS").as_deref() == Ok("1") {
        solid::run(s, xdg)?;
    }
    s.surface.attach(None, 0, 0);
    s.surface.commit();
    s.until("final release", |_| Ok(card.point(reader)? == 36))?;
    for (write, ready, read, done, binding) in child_points {
        s.until("retired PRIME child attachment", |_| {
            Ok(card.point(read)? == 1)
        })?;
        binding.destroy();
        ready.destroy();
        done.destroy();
        card.destroy_syncobj(write)?;
        card.destroy_syncobj(read)?;
    }
    last.unwrap().destroy();
    hint.destroy();
    acquire.destroy();
    release.destroy();
    s.queue.roundtrip(&mut s.state)?;
    card.destroy_syncobj(producer)?;
    card.destroy_syncobj(reader)?;
    println!("36 releases verified");
    Ok(())
}
