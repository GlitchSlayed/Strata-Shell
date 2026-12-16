//! Full-precision Wayland solid colors, including mixed texture ordering.
use super::*;
use wayland_client::protocol::wl_subcompositor;
use wayland_protocols::wp::{
    alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1,
    single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
    viewporter::client::wp_viewporter::WpViewporter,
};

delegate_noop!(Client: ignore WpSinglePixelBufferManagerV1);

pub(super) fn run(s: &mut Session) -> Result<()> {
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
    base.destroy();
    opacity.destroy();
    vp.destroy();
    for buffer in [&yellow, &bg, &half, &almost, &blue] {
        buffer.destroy();
    }
    Ok(())
}
