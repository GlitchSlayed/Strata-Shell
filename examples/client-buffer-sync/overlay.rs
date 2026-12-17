//! Fullscreen parent and synchronized child replay for VKMS plane assignment.
use super::*;
use wayland_client::protocol::wl_subsurface;
use std::{
    io::{self, BufRead},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use wayland_client::{
    WEnum,
    protocol::{wl_output, wl_subcompositor},
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1 as fractional_manager, wp_fractional_scale_v1 as fractional,
};
delegate_noop!(Client: ignore fractional_manager::WpFractionalScaleManagerV1);
pub(super) enum ScaleTarget {
    Root,
    Child,
}
impl Dispatch<fractional::WpFractionalScaleV1, ScaleTarget> for Client {
    fn event(
        state: &mut Self,
        _: &fractional::WpFractionalScaleV1,
        event: fractional::Event,
        target: &ScaleTarget,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let fractional::Event::PreferredScale { scale } = event {
            match target {
                ScaleTarget::Root => state.preferred_scale = Some(scale),
                ScaleTarget::Child => state.child_scale = Some(scale),
            }
        }
    }
}
impl Dispatch<wl_output::WlOutput, ()> for Client {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Mode {
            flags: WEnum::Value(flags),
            width,
            height,
            ..
        } = event
            && flags.contains(wl_output::Mode::Current)
            && width > 0
            && height > 0
        {
            state.output_mode = Some((width as u32, height as u32));
        }
    }
}
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
delegate_noop!(Client: ignore wp_viewporter::WpViewporter);
delegate_noop!(Client: ignore wp_viewport::WpViewport);
struct Attachment {
    buffer: wl_buffer::WlBuffer,
    released: Arc<AtomicBool>,
}
impl Attachment {
    fn retire(self, s: &mut Session) -> Result<()> {
        s.until_timeout("retired plane attachment", Duration::from_secs(45), |_| {
            Ok(self.released.load(Ordering::Acquire))
        })?;
        self.buffer.destroy();
        Ok(())
    }
}
pub(super) fn scaled_size((w, h): (u32, u32), units: u32) -> Result<(u32, u32)> {
    let px = |v| u32::try_from((u64::from(v) * u64::from(units) + 60) / 120);
    Ok((px(w)?, px(h)?))
}

fn present(s: &mut Session) -> Result<()> {
    let previous = s.state.frames;
    s.surface.frame(&s.queue.handle(), ());
    s.surface.commit();
    s.until_timeout("overlay workload frame", Duration::from_secs(45), |state| {
        Ok(state.frames > previous)
    })
}

pub(super) fn run(
    s: &mut Session,
    xdg: &xdg_surface::XdgSurface,
    path: &std::ffi::OsStr,
) -> Result<()> {
    let q = s.queue.handle();
    let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ())?;
    let card = Card(OpenOptions::new().read(true).write(true).open(path)?);
    let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=4, ())?;
    let subs: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
    let vp: wp_viewporter::WpViewporter = s.globals.bind(&q, 1..=1, ())?;
    let _output: wl_output::WlOutput = s.globals.bind(&q, 1..=2, ())?;
    let manager: fractional_manager::WpFractionalScaleManagerV1 = s.globals.bind(&q, 1..=1, ())?;
    let scale_hint = manager.get_fractional_scale(&s.surface, &q, ScaleTarget::Root);
    s.until("preferred scale and active output mode", |state| {
        Ok(state.preferred_scale.is_some() && state.output_mode.is_some())
    })?;
    let output = s.state.output_mode.unwrap();
    let root_view = vp.get_viewport(&s.surface, &q, ());
    if output.0 < 320 || output.1 < 200 {
        return Err("overlay workload needs 320 × 200 pixels".into());
    }
    let make = |size, stage, solid| -> Result<Attachment> {
        let released = Arc::new(AtomicBool::new(false));
        let buffer = scanout::prime_buffer(
            &card,
            &dma,
            &q,
            size,
            false,
            released.clone(),
            |bytes, pitch| {
                if solid {
                    for px in bytes.chunks_exact_mut(4) {
                        px.copy_from_slice(&[32, 115, 249, 255]);
                    }
                } else {
                    scanout::paint(bytes, pitch, size, stage);
                }
            },
        )?;
        Ok(Attachment { buffer, released })
    };
    let mut commands = io::stdin().lock().lines();
    // Keep a configurable mapped tree behind the fullscreen primary throughout
    // the replay. Distinct buffer resources can share the same immutable pixel.
    let count = std::env::var("STRATA_TEST_OCCLUDED_CHILDREN")
        .map_or(Ok(0usize), |value| value.parse())?;
    if count > 1024 {
        return Err("expected at most 1024 occluded children".into());
    }
    let mut hidden = Vec::with_capacity(count);
    if count > 0 {
        let shm: wl_shm::WlShm = s.globals.bind(&q, 1..=1, ())?;
        let mut file = tempfile::tempfile()?;
        file.write_all(&[0, 0, 255, 255])?;
        let pool = shm.create_pool(file.as_fd(), 4, &q, ());
        for _ in 0..count {
            let surface = comp.create_surface(&q, ());
            let role = subs.get_subsurface(&surface, &s.surface, &q, ());
            role.place_below(&s.surface);
            let buffer = pool.create_buffer(0, 1, 1, 4, wl_shm::Format::Xrgb8888, &q, ());
            surface.attach(Some(&buffer), 0, 0);
            surface.damage(0, 0, 1, 1);
            surface.commit();
            hidden.push((role, surface, buffer));
        }
        pool.destroy();
    }
    let mut parent = None;
    let mut patch = None;
    // A mapped SHM parent outside the mode is not a clipping boundary. The
    // visible DMA-BUF grandchild should sample exactly the ordinary replay.
    let branch_origin = (-101, -57);
    let branch = if std::env::var_os("STRATA_TEST_OFFSCREEN_PARENT").is_some() {
        let surface = comp.create_surface(&q, ());
        let role = subs.get_subsurface(&surface, &s.surface, &q, ());
        role.set_position(branch_origin.0, branch_origin.1);
        let buffer = tree::solid(s, 1, 1, 0xffff0000)?;
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, 1, 1);
        surface.commit();
        Some((surface, role, buffer))
    } else {
        None
    };
    let position = |role: &wl_subsurface::WlSubsurface, x, y| {
        let (px, py) = if branch.is_some() { branch_origin } else { (0, 0) };
        role.set_position(x - px, y - py);
    };
    let mut child = None;
    for stage in 0..12 {
        let command = if stage == 0 {
            String::new()
        } else {
            commands.next().transpose()?.ok_or("workload interrupted")?
        };
        let corner = if stage == 10 { command.strip_prefix("clip ") } else { None };
        let rescaled = !command.is_empty() && corner.is_none();
        if rescaled {
            let units: u32 = command
                .strip_prefix("scale ")
                .ok_or("expected scale or newline")?
                .parse()?;
            if units == 0 {
                return Err("preferred scale must be positive".into());
            }
            let logical = |v: u32| (u64::from(v) * 120).div_ceil(u64::from(units)) as u32;
            s.until_timeout(
                "live preferred scale and fullscreen configure",
                Duration::from_secs(45),
                |state| {
                    Ok(state.preferred_scale == Some(units)
                        && (child.is_none() || state.child_scale == Some(units))
                        && state.size == (logical(output.0), logical(output.1)))
                },
            )?;
            present(s)?;
            println!("transition {stage} {units}");
            io::stdout().flush()?;
            if commands.next().transpose()?.is_none() {
                return Err("workload interrupted".into());
            }
        }
        let scale = s.state.preferred_scale.unwrap();
        let logical = s.state.size;
        let mut old_parent = None;
        let mut old_child = None;
        if matches!(stage, 0 | 5) || rescaled {
            let size = scaled_size(logical, scale)?;
            let next = make(size, if stage < 5 { 0 } else { 3 }, false)?;
            xdg.set_window_geometry(0, 0, logical.0 as i32, logical.1 as i32);
            root_view.set_destination(logical.0 as i32, logical.1 as i32);
            s.surface.attach(Some(&next.buffer), 0, 0);
            s.surface.damage(0, 0, logical.0 as i32, logical.1 as i32);
            old_parent = parent.replace(next);
        }
        if stage == 1 {
            let surface = comp.create_surface(&q, ());
            let owner = branch.as_ref().map_or(&s.surface, |(surface, _, _)| surface);
            let role = subs.get_subsurface(&surface, owner, &q, ());
            let view = vp.get_viewport(&surface, &q, ());
            view.set_destination(96, 48);
            position(&role, 37, 61);
            let hint = manager.get_fractional_scale(&surface, &q, ScaleTarget::Child);
            child = Some((surface, role, view, hint));
        }
        if let Some((surface, role, view, _)) = &child {
            if matches!(stage, 1 | 4) || corner.is_some() || (rescaled && stage != 11) {
                let next = make(scaled_size((96, 48), scale)?, 4, stage >= 4 && corner.is_none())?;
                surface.attach(Some(&next.buffer), 0, 0);
                surface.damage(0, 0, 96, 48);
                surface.commit();
                old_child = patch.replace(next);
            }
            let stack_role = branch.as_ref().map_or(role, |(_, role, _)| role);
            match stage {
                3 => position(role, 119, 87),
                6 => {
                    view.set_destination(192, 96);
                    surface.commit();
                }
                7 => {
                    view.set_destination(96, 48);
                    surface.commit();
                }
                8 => stack_role.place_below(&s.surface),
                9 => stack_role.place_above(&s.surface),
                10 => match corner {
                    None => position(role, -12, 37),
                    Some("top-left") => position(role, -12, -8),
                    Some("bottom-right") => position(role, logical.0 as i32 - 17, logical.1 as i32 - 11),
                    Some(_) => return Err("expected clip top-left or clip bottom-right".into()),
                },
                _ => {}
            }
        }
        if stage == 11 {
            let (surface, role, view, hint) = child.take().unwrap();
            hint.destroy();
            view.destroy();
            role.destroy();
            surface.destroy();
            old_child = patch.take();
        }
        if let Some((surface, _, _)) = &branch {
            surface.commit();
        }
        present(s)?;
        if child.is_some() && s.state.child_scale != Some(scale) {
            return Err("subsurface received a different preferred scale".into());
        }
        for old in old_parent.into_iter().chain(old_child) {
            old.retire(s)?;
        }
        if parent
            .iter()
            .chain(&patch)
            .any(|a| a.released.load(Ordering::Acquire))
        {
            return Err("attached plane buffer released prematurely".into());
        }
        println!(
            "frame {stage} {} {} {} {} {scale}",
            output.0, output.1, logical.0, logical.1
        );
        io::stdout().flush()?;
    }
    if commands.next().transpose()?.is_none() {
        return Err("workload interrupted".into());
    }
    s.surface.attach(None, 0, 0);
    s.surface.commit();
    parent.unwrap().retire(s)?;
    for (role, surface, buffer) in hidden {
        role.destroy();
        surface.destroy();
        buffer.destroy();
    }
    if let Some((surface, role, buffer)) = branch {
        role.destroy();
        surface.destroy();
        buffer.destroy();
    }
    root_view.destroy();
    scale_hint.destroy();
    manager.destroy();
    println!("all plane attachments released");
    Ok(())
}
