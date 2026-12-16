//! Geometry, clipping and lifetime of real XDG popups over the fullscreen root.
use super::*;
use wayland_client::protocol::wl_subcompositor;
use wayland_protocols::xdg::shell::client::{
    xdg_popup::XdgPopup,
    xdg_positioner::{Anchor, Gravity},
};

struct Menu {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    role: XdgPopup,
}

fn open(
    s: &mut Session,
    wm: &xdg_wm_base::XdgWmBase,
    parent: &xdg_surface::XdgSurface,
    at: (i32, i32),
    size: (i32, i32),
    inset: (i32, i32),
) -> Result<Menu> {
    let q = s.queue.handle();
    let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=5, ())?;
    let surface = comp.create_surface(&q, ());
    let xdg = wm.get_xdg_surface(&surface, &q, ());
    let pos = wm.create_positioner(&q, ());
    pos.set_anchor_rect(at.0, at.1, 1, 1);
    pos.set_anchor(Anchor::TopLeft);
    pos.set_gravity(Gravity::BottomRight);
    pos.set_size(size.0, size.1);
    let role = xdg.get_popup(Some(parent), &pos, &q, ());
    pos.destroy();
    s.state.configured = false;
    surface.commit();
    s.until("popup configure", |state| Ok(state.configured))?;
    xdg.set_window_geometry(inset.0, inset.1, size.0, size.1);
    Ok(Menu { surface, xdg, role })
}

fn frame(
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
    s.until("fullscreen menu frame", |state| {
        Ok(state.frames == prior + 1)
    })?;
    let (w, h) = s.state.size;
    println!("fullscreen {source} {w} {h}");
    std::io::stdout().flush()?;
    if std::io::stdin().read_line(&mut String::new())? == 0 {
        return Err("missing popup frame confirmation".into());
    }
    Ok(())
}

pub(super) fn run(
    s: &mut Session,
    wm: &xdg_wm_base::XdgWmBase,
    parent: &xdg_surface::XdgSurface,
) -> Result<()> {
    let root = s.surface.clone();
    let q = s.queue.handle();
    let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=5, ())?;
    let subs: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
    let menu = open(s, wm, parent, (300, 199), (76, 46), (4, 3))?;
    let paper = tree::solid(s, 84, 52, 0xff104080)?;
    frame(s, &menu.surface, "tree", Some((&paper, 84, 52)))?;

    let child = comp.create_surface(&q, ());
    let role = subs.get_subsurface(&child, &menu.surface, &q, ());
    let button = tree::solid(s, 24, 18, 0xfffd640b)?;
    role.set_position(-8, 8);
    tree::show(&child, &button, 24, 18);
    frame(s, &menu.surface, "tree", None)?;
    role.set_position(12, 24);
    frame(s, &menu.surface, "tree", None)?;

    let submenu = open(s, wm, &menu.xdg, (18, 20), (42, 25), (0, 0))?;
    let shm: wl_shm::WlShm = s.globals.bind(&q, 1..=1, ())?;
    let mut alpha = tempfile::tempfile()?;
    alpha.write_all(&0x80800000u32.to_ne_bytes().repeat(42 * 25))?;
    let pool = shm.create_pool(alpha.as_fd(), 42 * 25 * 4, &q, ());
    let half = pool.create_buffer(0, 42, 25, 42 * 4, wl_shm::Format::Argb8888, &q, ());
    pool.destroy();
    frame(s, &submenu.surface, "tree", Some((&half, 42, 25)))?;
    // A destroyed role is no longer part of the stack, even before the
    // corresponding wl_surface and wl_buffer are destroyed.
    submenu.role.destroy();
    frame(s, &menu.surface, "tree", None)?;
    submenu.xdg.destroy();
    submenu.surface.destroy();
    role.destroy();
    frame(s, &menu.surface, "tree", None)?;
    child.destroy();
    menu.role.destroy();
    frame(s, &root, "shm", None)?;
    menu.xdg.destroy();
    menu.surface.destroy();

    let (w, h) = s.state.size;
    let clipped = open(
        s,
        wm,
        parent,
        (w as i32 - 10, h as i32 - 10),
        (48, 32),
        (0, 0),
    )?;
    let edge = tree::solid(s, 48, 32, 0xff4ab880)?;
    frame(s, &clipped.surface, "tree", Some((&edge, 48, 32)))?;
    clipped.role.destroy();
    frame(s, &root, "shm", None)?;
    clipped.xdg.destroy();
    clipped.surface.destroy();
    for wire in [&paper, &button, &half, &edge] {
        wire.destroy();
    }
    Ok(())
}
