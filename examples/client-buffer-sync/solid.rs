//! Full-precision Wayland solid colors, including mixed texture ordering.
use super::*;
use wayland_client::protocol::wl_subcompositor;
use wayland_protocols::wp::{
    alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1,
    single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
    viewporter::client::wp_viewporter::WpViewporter,
};

delegate_noop!(Client: ignore WpSinglePixelBufferManagerV1);

pub(super) fn run(s: &mut Session, xdg: &xdg_surface::XdgSurface) -> Result<()> {
    let q = s.queue.handle();
    let root = s.surface.clone();
    let (w, h) = s.state.size;
    let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 4..=5, ())?;
    let subs: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
    let palette: WpSinglePixelBufferManagerV1 = s.globals.bind(&q, 1..=1, ())?;
    let vp: WpViewporter = s.globals.bind(&q, 1..=1, ())?;
    let opacity: WpAlphaModifierV1 = s.globals.bind(&q, 1..=1, ())?;
    let byte = |value: u32| value * 0x0101_0101;
    let bg = palette.create_u32_rgba_buffer(byte(16), byte(64), byte(128), u32::MAX, &q, ());
    let half = palette.create_u32_rgba_buffer(byte(128), 0, 0, byte(128), &q, ());
    let blue = palette.create_u32_rgba_buffer(0, 0, u32::MAX, u32::MAX, &q, ());
    let almost =
        palette.create_u32_rgba_buffer(byte(34), byte(68), byte(136), u32::MAX - 1, &q, ());
    let precise =
        palette.create_u32_rgba_buffer(0x12e0_0000, 0x35e0_0000, 0x41e0_0000, u32::MAX, &q, ());
    palette.destroy();
    let base = vp.get_viewport(&root, &q, ());
    base.set_destination(w as i32, h as i32);
    root.set_opaque_region(None);
    root.set_buffer_transform(wayland_client::protocol::wl_output::Transform::Normal);
    fullscreen::frame(s, &root, "solid", Some((&bg, w as i32, h as i32)))?;

    let chip = comp.create_surface(&q, ());
    let role = subs.get_subsurface(&chip, &root, &q, ());
    let view = vp.get_viewport(&chip, &q, ());
    let alpha = opacity.get_surface(&chip, &q, ());
    view.set_destination(60, 38);
    role.set_position(-8, 18);
    tree::show(&chip, &half, 60, 38);
    fullscreen::frame(s, &root, "solid-tree", None)?;
    role.set_position(204, 90);
    fullscreen::frame(s, &root, "solid-tree", None)?;
    alpha.set_multiplier(0);
    chip.commit();
    fullscreen::frame(s, &root, "solid-tree", None)?;
    alpha.destroy();
    chip.commit();
    fullscreen::frame(s, &root, "solid-tree", None)?;

    let tile = comp.create_surface(&q, ());
    let cover = subs.get_subsurface(&tile, &root, &q, ());
    let yellow = tree::solid(s, 32, 18, 0xffe09020)?;
    cover.set_position(222, 95);
    tree::show(&tile, &yellow, 32, 18);
    fullscreen::frame(s, &root, "solid-tree", None)?;
    role.place_above(&tile);
    fullscreen::frame(s, &root, "solid-tree", None)?;
    cover.destroy();
    fullscreen::frame(s, &root, "solid-tree", None)?;
    tile.destroy();

    role.set_position(w as i32 - 10, h as i32 - 11);
    view.set_destination(84, 46);
    tree::show(&chip, &blue, 84, 46);
    fullscreen::frame(s, &root, "solid-tree", None)?;
    role.destroy();
    fullscreen::frame(s, &root, "solid", None)?;
    view.destroy();
    chip.destroy();

    // A non-maximal u32 can round to 1.0f32. Do not prove root coverage
    // from the rounded value even when the resulting RGB bytes look opaque.
    fullscreen::frame(s, &root, "argb", Some((&almost, w as i32, h as i32)))?;
    fullscreen::frame(s, &root, "solid", Some((&bg, w as i32, h as i32)))?;
    fullscreen::frame(s, &root, "solid", Some((&precise, w as i32, h as i32)))?;
    // A translucent root reveals the area we normally clear to black and
    // any subsurface placed between that backing and the root itself.
    fullscreen::frame(s, &root, "blended", Some((&half, w as i32, h as i32)))?;
    let lower = comp.create_surface(&q, ());
    let under = subs.get_subsurface(&lower, &root, &q, ());
    under.set_position(222, 95);
    under.place_below(&root);
    tree::show(&lower, &yellow, 32, 18);
    fullscreen::frame(s, &root, "blended", None)?;
    under.set_position(270, 120);
    fullscreen::frame(s, &root, "blended", None)?;
    let attenuation = opacity.get_surface(&root, &q, ());
    attenuation.set_multiplier(0);
    fullscreen::frame(s, &root, "blended", None)?;
    attenuation.set_multiplier(0x8000_0000);
    fullscreen::frame(s, &root, "blended", Some((&bg, w as i32, h as i32)))?;
    attenuation.destroy();
    fullscreen::frame(s, &root, "solid", None)?;

    let shm: wl_shm::WlShm = s.globals.bind(&q, 1..=1, ())?;
    let mut file = tempfile::tempfile()?;
    file.write_all(&0x8080_0000u32.to_ne_bytes().repeat(16 * 16))?;
    let pool = shm.create_pool(file.as_fd(), 16 * 16 * 4, &q, ());
    let red = pool.create_buffer(0, 16, 16, 64, wl_shm::Format::Argb8888, &q, ());
    pool.destroy();
    fullscreen::frame(s, &root, "blended", Some((&red, w as i32, h as i32)))?;
    under.set_position(w as i32 - 10, h as i32 - 11);
    fullscreen::frame(s, &root, "blended", None)?;
    under.place_above(&root);
    fullscreen::frame(s, &root, "blended", None)?;
    under.destroy();
    fullscreen::frame(s, &root, "blended", None)?;
    lower.destroy();

    // Sixteen visible children plus the root exceed the scene budget. Removing
    // one must recover the sampled path with space left for the black pass.
    let mut dots = Vec::new();
    for i in 0..16 {
        let dot = comp.create_surface(&q, ());
        let role = subs.get_subsurface(&dot, &root, &q, ());
        role.set_position(12 + 4 * i, 40);
        tree::show(&dot, &blue, 1, 1);
        dots.push((role, dot));
    }
    fullscreen::frame(s, &root, "overflow", None)?;
    let (last, dot) = dots.pop().unwrap();
    last.destroy();
    dot.destroy();
    fullscreen::frame(s, &root, "blended", None)?;
    for (role, dot) in dots {
        role.destroy();
        dot.destroy();
    }
    fullscreen::frame(s, &root, "blended", None)?;
    fullscreen::frame(s, &root, "solid", Some((&bg, w as i32, h as i32)))?;

    // A client can accept fullscreen while keeping a smaller window.
    // Geometry, not the surface tree's bounding box, controls centering.
    let (w, h) = (w as i32, h as i32);
    if w <= 166 || h <= 108 {
        return Err("Fullscreen geometry fixture needs a larger output".into());
    }
    let (width, height) = (w - 134, h - 90);
    xdg.set_window_geometry(0, 0, width, height);
    base.set_destination(width, height);
    fullscreen::frame(s, &root, "letterbox", None)?;
    let margin = comp.create_surface(&q, ());
    let role = subs.get_subsurface(&margin, &root, &q, ());
    role.set_position(-16, 9);
    role.place_below(&root);
    tree::show(&margin, &yellow, 32, 18);
    fullscreen::frame(s, &root, "letterbox", None)?;
    role.set_position(8, 9);
    fullscreen::frame(s, &root, "letterbox", None)?;
    role.set_position(-16, 9);
    fullscreen::frame(s, &root, "letterbox", None)?;
    role.place_above(&root);
    fullscreen::frame(s, &root, "letterbox", None)?;
    role.destroy();
    margin.destroy();
    fullscreen::frame(s, &root, "letterbox", None)?;
    // An asymmetric inset moves the unchanged buffer by (+5, +4).
    xdg.set_window_geometry(11, 5, width - 32, height - 18);
    fullscreen::frame(s, &root, "letterbox", None)?;

    // Verify real texel phase, not just uniform colors, across a negative
    // surface origin followed by a smaller surface and no new attachment.
    let scale = s.state.preferred_scale.unwrap_or(120);
    for (dw, dh, stage, mode) in [
        (w + 22, h + 14, 1, "cropped"),
        (width, height, 2, "letterbox"),
    ] {
        let (rw, rh) = overlay::scaled_size((dw as u32, dh as u32), scale)?;
        let pitch = 4 * rw as usize;
        let mut data = vec![0; pitch * rh as usize];
        scanout::paint(&mut data, pitch, (rw, rh), stage);
        let mut pixels = tempfile::tempfile()?;
        pixels.write_all(&data)?;
        let pool = shm.create_pool(pixels.as_fd(), data.len().try_into()?, &q, ());
        let image = pool.create_buffer(
            0,
            rw.try_into()?,
            rh.try_into()?,
            pitch.try_into()?,
            wl_shm::Format::Xrgb8888,
            &q,
            (),
        );
        pool.destroy();
        base.set_destination(dw, dh);
        if stage == 1 {
            xdg.set_window_geometry(11, 7, w, h);
        } else {
            xdg.set_window_geometry(0, 0, dw, dh);
        }
        fullscreen::frame(s, &root, mode, Some((&image, dw, dh)))?;
        if stage == 1 {
            xdg.set_window_geometry(3, 2, w, h);
        } else {
            xdg.set_window_geometry(11, 5, dw - 32, dh - 18);
        }
        fullscreen::frame(s, &root, mode, None)?;
        image.destroy();
    }
    base.set_destination(w, h);
    xdg.set_window_geometry(0, 0, w, h);
    fullscreen::frame(s, &root, "solid", Some((&bg, w, h)))?;
    base.destroy();
    opacity.destroy();
    vp.destroy();
    for buffer in [&yellow, &bg, &half, &almost, &blue, &precise, &red] {
        buffer.destroy();
    }
    Ok(())
}
