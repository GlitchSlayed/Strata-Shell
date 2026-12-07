//! Fullscreen PRIME/SHM test workload. Wait for a line on stdin between frames.
use super::*;
use std::io::{self, BufRead};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use wayland_client::{
    Proxy,
    protocol::{wl_subcompositor, wl_subsurface},
};
delegate_noop!(Client: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(Client: ignore wl_subsurface::WlSubsurface);

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for Client {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        released: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            released.store(true, Ordering::Release);
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
    fn event(
        s: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure { width, height, .. } = event {
            if width > 0 && height > 0 {
                s.size = (width as u32, height as u32);
            }
        }
    }
}
pub(super) fn paint(dst: &mut [u8], pitch: usize, size: (u32, u32), stage: u8) {
    for (y, row) in dst
        .chunks_exact_mut(pitch)
        .take(size.1 as usize)
        .enumerate()
    {
        for (x, px) in row.chunks_exact_mut(4).take(size.0 as usize).enumerate() {
            px.copy_from_slice(&[(y % 251) as u8, (x % 239) as u8, 41 + stage * 27, 255]);
        }
    }
}
pub(super) fn prime_buffer(
    card: &Card,
    dma: &dma::ZwpLinuxDmabufV1,
    q: &QueueHandle<Client>,
    (w, h): (u32, u32),
    padded: bool,
    release: Arc<AtomicBool>,
    fill: impl FnOnce(&mut [u8], usize),
) -> Result<wl_buffer::WlBuffer> {
    let mut storage =
        card.create_dumb_buffer((w, h + u32::from(padded)), DrmFourcc::Xrgb8888, 32)?;
    let pitch = storage.pitch();
    let offset = if padded { pitch } else { 0 };
    fill(
        &mut card.map_dumb_buffer(&mut storage)?[offset as usize..],
        pitch as usize,
    );
    let fd = card.buffer_to_prime_fd(storage.handle(), libc::O_CLOEXEC as u32)?;
    card.destroy_dumb_buffer(storage)?;
    let params = dma.create_params(q, ());
    params.add(fd.as_fd(), 0, offset, pitch, 0, 0);
    let buffer = params.create_immed(
        w as i32,
        h as i32,
        DrmFourcc::Xrgb8888 as u32,
        params::Flags::empty(),
        q,
        release,
    );
    params.destroy();
    Ok(buffer)
}
pub(super) fn run(s: &mut Session, path: &std::ffi::OsStr) -> Result<()> {
    let q = s.queue.handle();
    let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ())?;
    let shm: wl_shm::WlShm = s.globals.bind(&q, 1..=1, ())?;
    let card = Card(OpenOptions::new().read(true).write(true).open(path)?);
    let (w, h) = s.state.size;
    if w == 0 || h == 0 {
        return Err("Missing fullscreen output dimensions".into());
    }
    let mut previous: Option<(wl_buffer::WlBuffer, Arc<AtomicBool>)> = None;
    let mut commands = io::stdin().lock().lines();
    let compositor: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=4, ())?;
    let subcompositor: wl_subcompositor::WlSubcompositor = s.globals.bind(&q, 1..=1, ())?;
    let mut child = None;
    for stage in 0..8 {
        if stage != 0 && commands.next().transpose()?.is_none() {
            return Err("Workload interrupted".into());
        }
        let submitted = matches!(stage, 0 | 2 | 3 | 4 | 7);
        let variant = match stage {
            1 => "unchanged",
            3 => "shm",
            5 => "subsurface",
            6 => "resumed",
            7 => "offset",
            _ => "prime",
        };
        let released = Arc::new(AtomicBool::new(false));
        let mut next = None;
        if stage == 5 {
            let surface = compositor.create_surface(&q, ());
            let role = subcompositor.get_subsurface(&surface, &s.surface, &q, ());
            role.set_position(37, 61);
            let mut file = tempfile::tempfile()?;
            let patch = [32, 115, 249, 255].repeat(64 * 32);
            file.write_all(&patch)?;
            let pool = shm.create_pool(file.as_fd(), patch.len() as i32, &q, ());
            let buffer = pool.create_buffer(0, 64, 32, 256, wl_shm::Format::Xrgb8888, &q, ());
            pool.destroy();
            surface.attach(Some(&buffer), 0, 0);
            surface.damage(0, 0, 64, 32);
            surface.commit();
            child = Some((surface, role, buffer));
        } else if stage == 6 {
            let (surface, role, buffer) = child.take().unwrap();
            role.destroy();
            surface.destroy();
            buffer.destroy();
        }
        if submitted {
            let buffer = if variant == "shm" {
                let pitch = w as usize * 4;
                let mut bytes = vec![0; pitch * h as usize];
                paint(&mut bytes, pitch, (w, h), stage);
                let mut file = tempfile::tempfile()?;
                file.write_all(&bytes)?;
                let pool = shm.create_pool(file.as_fd(), bytes.len().try_into()?, &q, ());
                let buffer = pool.create_buffer(
                    0,
                    w as i32,
                    h as i32,
                    pitch.try_into()?,
                    wl_shm::Format::Xrgb8888,
                    &q,
                    released.clone(),
                );
                pool.destroy();
                buffer
            } else {
                prime_buffer(
                    &card,
                    &dma,
                    &q,
                    (w, h),
                    stage == 7,
                    released.clone(),
                    |bytes, pitch| paint(bytes, pitch, (w, h), stage),
                )?
            };
            s.surface.attach(Some(&buffer), 0, 0);
            s.surface.damage(0, 0, w as i32, h as i32);
            next = Some((buffer, released));
        }
        s.surface.frame(&q, ());
        s.surface.commit();
        s.until_timeout("fullscreen client frame", Duration::from_secs(45), |s| {
            Ok(s.frames == usize::from(stage) + 1)
        })?;
        if let Some(next) = next
            && let Some((old, release)) = previous.replace(next)
        {
            s.until_timeout(
                "retired attachment release",
                Duration::from_secs(45),
                |_| Ok(release.load(Ordering::Acquire)),
            )?;
            old.destroy();
        }
        if variant != "shm" && previous.as_ref().unwrap().1.load(Ordering::Acquire) {
            return Err("Visible PRIME buffer released".into());
        }
        println!(
            "frame {stage} {variant} {w} {h} {}",
            previous.as_ref().unwrap().0.id().protocol_id()
        );
        io::stdout().flush()?;
    }
    if commands.next().transpose()?.is_none() {
        return Err("Workload interrupted".into());
    }
    s.surface.attach(None, 0, 0);
    s.surface.commit();
    let (last, released) = previous.unwrap();
    s.until_timeout(
        "last fullscreen attachment release",
        Duration::from_secs(45),
        |_| Ok(released.load(Ordering::Acquire)),
    )?;
    last.destroy();
    println!("all attachments released");
    Ok(())
}

fn cadence_timeout(seconds: Option<&std::ffi::OsStr>) -> Result<Duration> {
    match seconds {
        None => Ok(Duration::from_secs(45)),
        Some(value) => {
            let seconds: std::num::NonZeroU64 = value
                .to_str()
                .ok_or("Scanout cadence timeout must be a positive number of seconds")?
                .parse()?;
            Ok(Duration::from_secs(seconds.get()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadence_deadline_defaults_to_45_seconds_and_accepts_an_explicit_vm_timeout() {
        assert_eq!(cadence_timeout(None).unwrap(), Duration::from_secs(45));
        assert_eq!(
            cadence_timeout(Some("180".as_ref())).unwrap(),
            Duration::from_secs(180)
        );
        assert!(cadence_timeout(Some("0".as_ref())).is_err());
        assert!(cadence_timeout(Some("invalid".as_ref())).is_err());
    }
}

/// Alternate prepainted PRIME attachments so the workload measures presentation
/// without allocating or repainting the client's buffers between frames.
pub(super) fn cadence(session: &mut Session, path: &std::ffi::OsStr) -> Result<()> {
    let q = session.queue.handle();
    let dma: dma::ZwpLinuxDmabufV1 = session.globals.bind(&q, 3..=3, ())?;
    let card = Card(OpenOptions::new().read(true).write(true).open(path)?);
    let size @ (w, h) = session.state.size;
    if w == 0 || h == 0 {
        return Err("Missing fullscreen output dimensions".into());
    }
    let buffer = |color| -> Result<_> {
        let free = Arc::new(AtomicBool::new(true));
        let buffer = prime_buffer(
            &card,
            &dma,
            &q,
            size,
            false,
            free.clone(),
            |bytes, pitch| {
                paint(bytes, pitch, size, color);
            },
        )?;
        Ok((buffer, free))
    };
    let buffers = [buffer(0)?, buffer(1)?];
    let mut commands = io::stdin().lock().lines();
    let timeout = cadence_timeout(std::env::var_os("STRATA_TEST_CADENCE_TIMEOUT_SECS").as_deref())?;
    let mut events = std::env::var_os("STRATA_PROFILE_CLIENT_EVENTS")
        .map(File::create_new).transpose()?;
    if let Some(file) = &mut events {
        writeln!(file, "frame,event,monotonic_us,server_ms")?;
    }
    let clock = smithay::utils::Clock::<smithay::utils::Monotonic>::new();
    let mut index = 0;
    let mut repaint = true;
    for frame in 0_usize.. {
        let (buffer, free) = &buffers[index];
        if repaint {
            if !free.load(Ordering::Acquire) {
                session.until_timeout("reusable scanout buffer", timeout, |_| {
                    Ok(free.load(Ordering::Acquire))
                })?;
            }
            free.store(false, Ordering::Release);
            session.surface.attach(Some(buffer), 0, 0);
            session.surface.damage(0, 0, w as i32, h as i32);
        }
        session.surface.frame(&q, ());
        session.surface.commit();
        if let Some(file) = &mut events {
            writeln!(file, "{frame},queued,{},", clock.now().as_micros())?;
        }
        session.until_timeout("scanout cadence frame", timeout, |s| {
            Ok(s.frames == frame + 1)
        })?;
        if let Some(file) = &mut events {
            writeln!(file, "{frame},done,{},{}", clock.now().as_micros(), session.state.last_callback_ms)?;
        }
        let kind = if repaint { "prime" } else { "unchanged" };
        println!("frame {frame} {kind} {w} {h} {}", buffer.id().protocol_id());
        io::stdout().flush()?;
        let Some(command) = commands.next().transpose()? else { break };
        repaint = command != "callback";
        if repaint {
            index ^= 1;
        }
    }
    session.surface.attach(None, 0, 0);
    session.surface.commit();
    for (buffer, free) in buffers {
        session.until_timeout("final scanout buffer release", timeout, |_| {
            Ok(free.load(Ordering::Acquire))
        })?;
        buffer.destroy();
    }
    println!("all attachments released");
    Ok(())
}
