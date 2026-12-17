//! Step a real SHM window through child and popup changes, including role-only removal.
use super::*;
use std::io;
use wayland_client::protocol::wl_subcompositor;
use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner};

delegate_noop!(Client: ignore xdg_positioner::XdgPositioner);
delegate_noop!(Client: ignore xdg_popup::XdgPopup);

pub(super) fn solid(session: &Session, width: i32, height: i32, color: u32) -> Result<wl_buffer::WlBuffer> {
    let pixels = color.to_ne_bytes().repeat((width * height) as usize);
    pixel_buffer(session, width, height, &pixels)
}

pub(super) fn pixel_buffer(
    session: &Session,
    width: i32,
    height: i32,
    pixels: &[u8],
) -> Result<wl_buffer::WlBuffer> {
    let q = session.queue.handle();
    let shm: wl_shm::WlShm = session.globals.bind(&q, 1..=1, ())?;
    let mut file = tempfile::tempfile()?;
    file.write_all(pixels)?;
    let pool = shm.create_pool(file.as_fd(), pixels.len() as i32, &q, ());
    let buffer = pool.create_buffer(
        0,
        width,
        height,
        width * 4,
        wl_shm::Format::Xrgb8888,
        &q,
        (),
    );
    pool.destroy();
    Ok(buffer)
}

pub(super) fn show(surface: &wl_surface::WlSurface, buffer: &wl_buffer::WlBuffer, width: i32, height: i32) {
    surface.attach(Some(buffer), 0, 0);
    surface.damage(0, 0, width, height);
    surface.commit();
}

fn checkpoint(session: &mut Session, name: &str) -> Result<()> {
    // A round trip confirms protocol processing without requesting another frame.
    session.queue.roundtrip(&mut session.state)?;
    println!("tree {name}");
    io::stdout().flush()?;
    if io::stdin().read_line(&mut String::new())? == 0 {
        return Err("fixture input closed".into());
    }
    Ok(())
}

pub(super) fn run(
    session: &mut Session,
    wm: &xdg_wm_base::XdgWmBase,
    parent: &xdg_surface::XdgSurface,
    precommit_child: bool,
) -> Result<()> {
    let q = session.queue.handle();
    let comp: wl_compositor::WlCompositor = session.globals.bind(&q, 1..=1, ())?;
    let subs: wl_subcompositor::WlSubcompositor = session.globals.bind(&q, 1..=1, ())?;
    let root_buffer = solid(session, 480, 320, 0xff181a30)?;
    let green = solid(session, 80, 40, 0xff307030)?;
    let orange = solid(session, 60, 40, 0xffff5000)?;
    session.surface.frame(&q, ());
    show(&session.surface, &root_buffer, 480, 320);
    session.until("mapped parent", |s| Ok(s.frames == 1))?;
    checkpoint(session, "parent")?;

    let child = comp.create_surface(&q, ());
    if precommit_child {
        child.frame(&q, ());
        show(&child, &green, 80, 40);
        checkpoint(session, "unassigned")?;
        session.queue.roundtrip(&mut session.state)?;
        if session.state.frames != 1 {
            return Err("unassigned surface received a presentation callback".into());
        }
    }
    let role = subs.get_subsurface(&child, &session.surface, &q, ());
    role.set_position(24, 32);
    if !precommit_child {
        show(&child, &green, 80, 40);
    }
    session.surface.commit();
    if precommit_child {
        session.until("previously committed child", |s| Ok(s.frames == 2))?;
    }
    checkpoint(session, "child")?;
    role.set_position(144, 112);
    session.surface.commit();
    checkpoint(session, "moved")?;
    role.destroy();
    checkpoint(session, "child-role-removed")?;

    let positioner = wm.create_positioner(&q, ());
    positioner.set_anchor_rect(40, 30, 10, 8);
    positioner.set_size(60, 40);
    let popup_surface = comp.create_surface(&q, ());
    let popup_xdg = wm.get_xdg_surface(&popup_surface, &q, ());
    let popup = popup_xdg.get_popup(Some(parent), &positioner, &q, ());
    session.state.configured = false;
    popup_surface.commit();
    session.until("popup configure", |s| Ok(s.configured))?;
    popup_surface.frame(&q, ());
    show(&popup_surface, &orange, 60, 40);
    session.until("mapped popup", |s| {
        Ok(s.frames == 2 + usize::from(precommit_child))
    })?;
    checkpoint(session, "popup")?;
    popup.destroy();
    checkpoint(session, "popup-role-removed")?;

    popup_xdg.destroy();
    popup_surface.destroy();
    positioner.destroy();
    child.destroy();
    green.destroy();
    orange.destroy();
    root_buffer.destroy();
    Ok(())
}

/// Drive individual placement requests without issuing a frame callback on each step.
pub(super) fn positions(session: &mut Session) -> Result<()> {
    use io::BufRead;
    let q = session.queue.handle();
    let comp: wl_compositor::WlCompositor = session.globals.bind(&q, 1..=1, ())?;
    let subs: wl_subcompositor::WlSubcompositor = session.globals.bind(&q, 1..=1, ())?;
    let root_buffer = solid(session, 480, 320, 0xff181a30)?;
    let green = solid(session, 80, 40, 0xff307030)?;
    let child = comp.create_surface(&q, ());
    let role = subs.get_subsurface(&child, &session.surface, &q, ());
    role.set_position(24, 32);
    show(&child, &green, 80, 40);
    session.surface.frame(&q, ());
    show(&session.surface, &root_buffer, 480, 320);
    session.until_timeout(
        "mapped tree",
        Duration::from_secs(45),
        |s| Ok(s.frames == 1),
    )?;
    println!("positions ready");
    io::stdout().flush()?;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["position", x, y] => role.set_position(x.parse()?, y.parse()?),
            ["sync"] => role.set_sync(),
            ["desync"] => role.set_desync(),
            ["parent"] => session.surface.commit(),
            ["child"] => child.commit(),
            _ => return Err(format!("Unexpected position fixture command: {line}").into()),
        }
        session.queue.roundtrip(&mut session.state)?;
        println!("positions ok");
        io::stdout().flush()?;
    }
    role.destroy();
    child.destroy();
    green.destroy();
    root_buffer.destroy();
    Ok(())
}

pub(super) fn patched_tile(
    session: &Session,
    color: u32,
    patch_color: u32,
    patch: (usize, usize, usize, usize),
) -> Result<wl_buffer::WlBuffer> {
    let (x, y, w, h) = patch;
    let mut pixels = color.to_ne_bytes().repeat(128 * 96);
    let run = patch_color.to_ne_bytes().repeat(w);
    for row in pixels.chunks_exact_mut(128 * 4).skip(y).take(h) {
        row[x * 4..(x + w) * 4].copy_from_slice(&run);
    }
    pixel_buffer(session, 128, 96, &pixels)
}

/// Overlapping colored siblings expose the result of parent-committed restacks.
pub(super) fn stacking(session: &mut Session) -> Result<()> {
    use io::BufRead;
    let q = session.queue.handle();
    let comp: wl_compositor::WlCompositor = session.globals.bind(&q, 1..=1, ())?;
    let subs: wl_subcompositor::WlSubcompositor = session.globals.bind(&q, 1..=1, ())?;
    let root = solid(session, 480, 320, 0xff181a30)?;
    let green = comp.create_surface(&q, ());
    let orange = comp.create_surface(&q, ());
    let probe = comp.create_surface(&q, ());
    let green_role = subs.get_subsurface(&green, &session.surface, &q, ());
    let orange_role = subs.get_subsurface(&orange, &session.surface, &q, ());
    let probe_role = subs.get_subsurface(&probe, &session.surface, &q, ());
    green_role.set_position(32, 32);
    orange_role.set_position(80, 64);
    probe_role.set_position(350, 235);
    probe_role.set_desync();
    let green_buffer = solid(session, 128, 96, 0xff307030)?;
    let orange_buffer = solid(session, 128, 96, 0xffff5000)?;
    let probe_buffer = solid(session, 4, 4, 0xff0072bb)?;
    let patched_green = patched_tile(session, 0xff307030, 0xff70c0ef, (4, 4, 12, 8))?;
    let patched_orange = patched_tile(session, 0xffff5000, 0xffa060a0, (105, 74, 10, 6))?;
    show(&green, &green_buffer, 128, 96);
    show(&orange, &orange_buffer, 128, 96);
    show(&probe, &probe_buffer, 4, 4);
    session.surface.frame(&q, ());
    show(&session.surface, &root, 480, 320);
    session.until_timeout("mapped stack", Duration::from_secs(45), |s| {
        Ok(s.frames == 1)
    })?;
    println!("stack ready");
    io::stdout().flush()?;
    for line in io::stdin().lock().lines() {
        match line?.trim() {
            "above" => green_role.place_above(&orange),
            "below" => green_role.place_below(&orange),
            "under-parent" => green_role.place_below(&session.surface),
            "above-parent" => green_role.place_above(&session.surface),
            "desync" => green_role.set_desync(),
            "sync" => green_role.set_sync(),
            "separate" => orange_role.set_position(250, 64),
            "join" => orange_role.set_position(80, 64),
            "patch" => {
                green.attach(Some(&patched_green), 0, 0);
                green.damage(4, 4, 12, 8);
                green.commit();
                orange.attach(Some(&patched_orange), 0, 0);
                orange.damage(105, 74, 10, 6);
                orange.commit();
            }
            "child" => green.commit(),
            "parent" => session.surface.commit(),
            "probe" => {
                let previous = session.state.frames;
                probe.frame(&q, ());
                probe.commit();
                session.until_timeout("probe callback", Duration::from_secs(45), |s| {
                    Ok(s.frames > previous)
                })?;
            }
            command => return Err(format!("Unexpected stack fixture command: {command}").into()),
        }
        session.queue.roundtrip(&mut session.state)?;
        println!("stack ok");
        io::stdout().flush()?;
    }
    Ok(())
}
