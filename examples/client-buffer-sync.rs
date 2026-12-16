//! Native Wayland client for the nested SHM fallback and physical DMA-BUF timeline checks.
use smithay::reexports::drm::{
    Device,
    buffer::{Buffer, DrmFourcc},
    control::{Device as ControlDevice, syncobj},
};
use std::{
    error::Error,
    fs::{File, OpenOptions},
    io::Write,
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_callback, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::{
    wp::{
        linux_dmabuf::zv1::client::{
            zwp_linux_buffer_params_v1 as params, zwp_linux_dmabuf_v1 as dma,
        },
        linux_drm_syncobj::v1::client::{
            wp_linux_drm_syncobj_manager_v1 as manager,
            wp_linux_drm_syncobj_surface_v1 as sync_surface,
            wp_linux_drm_syncobj_timeline_v1 as timeline,
        },
    },
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};

#[path = "client-buffer-sync/churn.rs"]
mod churn;
#[path = "client-buffer-sync/overlay.rs"]
mod overlay;
#[path = "client-buffer-sync/scanout.rs"]
mod scanout;
#[path = "client-buffer-sync/tree.rs"]
mod tree;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[derive(Default)]
struct Client {
    configured: bool,
    preferred_scale: Option<u32>,
    child_scale: Option<u32>,
    output_mode: Option<(u32, u32)>,
    size: (u32, u32),
    frames: usize,
    last_callback_ms: u32,
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
    fn event(
        s: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            s.configured = true;
        }
    }
}
impl Dispatch<wl_callback::WlCallback, ()> for Client {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { callback_data } = event {
            s.frames += 1;
            s.last_callback_ms = callback_data;
        }
    }
}
delegate_noop!(Client: ignore wl_compositor::WlCompositor);
delegate_noop!(Client: ignore wl_surface::WlSurface);
delegate_noop!(Client: ignore wl_shm::WlShm);
delegate_noop!(Client: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Client: ignore wl_buffer::WlBuffer);
delegate_noop!(Client: ignore dma::ZwpLinuxDmabufV1);
delegate_noop!(Client: ignore params::ZwpLinuxBufferParamsV1);
delegate_noop!(Client: ignore manager::WpLinuxDrmSyncobjManagerV1);
delegate_noop!(Client: ignore sync_surface::WpLinuxDrmSyncobjSurfaceV1);
delegate_noop!(Client: ignore timeline::WpLinuxDrmSyncobjTimelineV1);

struct Card(File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl Device for Card {}
impl ControlDevice for Card {}

impl Card {
    fn point(&self, handle: syncobj::Handle) -> Result<u64> {
        let mut result = [0];
        self.syncobj_timeline_query(&[handle], &mut result, false)?;
        Ok(result[0])
    }
}

struct Session {
    queue: EventQueue<Client>,
    globals: GlobalList,
    state: Client,
    surface: wl_surface::WlSurface,
}
impl Session {
    fn until(&mut self, label: &str, condition: impl Fn(&Client) -> Result<bool>) -> Result<()> {
        self.until_timeout(label, Duration::from_secs(5), condition)
    }
    fn until_timeout(
        &mut self,
        label: &str,
        timeout: Duration,
        condition: impl Fn(&Client) -> Result<bool>,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            self.queue.roundtrip(&mut self.state)?;
            if condition(&self.state)? {
                return Ok(());
            }
            if start.elapsed() > timeout {
                return Err(format!("Timed out waiting for {label}").into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn attach(&self, buffer: &wl_buffer::WlBuffer) {
        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage(0, 0, 64, 64);
        self.surface.frame(&self.queue.handle(), ());
        self.surface.commit();
    }
    fn shm(&mut self) -> Result<()> {
        let q = self.queue.handle();
        let shm: wl_shm::WlShm = self.globals.bind(&q, 1..=1, ())?;
        let mut pixels = tempfile::tempfile()?;
        pixels.write_all(&[0x30, 0x80, 0xf0, 0xff].repeat(64 * 64))?;
        let pool = shm.create_pool(pixels.as_fd(), 64 * 64 * 4, &q, ());
        let buffer = pool.create_buffer(0, 64, 64, 256, wl_shm::Format::Argb8888, &q, ());
        pool.destroy();
        self.attach(&buffer);
        self.until("SHM frame callback", |s| Ok(s.frames == 1))?;
        self.surface.attach(None, 0, 0);
        self.surface.commit();
        buffer.destroy();
        println!("SHM window configured and frame callback received");
        Ok(())
    }

    fn timelines(
        &mut self,
        path: &std::ffi::OsStr,
        render_node: bool,
        fullscreen: bool,
        manager: &manager::WpLinuxDrmSyncobjManagerV1,
    ) -> Result<()> {
        use smithay::backend::drm::{DrmNode, NodeType};
        if render_node && DrmNode::from_path(std::path::Path::new(path))?.ty() != NodeType::Render {
            return Err("--render-node requires a DRM render node".into());
        }
        let card = Card(OpenOptions::new().read(true).write(true).open(path)?);
        let q = self.queue.handle();
        let dma: dma::ZwpLinuxDmabufV1 = self.globals.bind(&q, 3..=3, ())?;
        let mut storage = None;
        let (w, h) = if fullscreen {
            let (w, h) = self.state.size;
            if !render_node || w == 0 || h == 0 || w > 8192 || h > 8192 {
                return Err("Expected bounded fullscreen dimensions and a render node".into());
            }
            (w, h)
        } else {
            (64, 64)
        };
        let (fd, offset, pitch) = if render_node {
            use smithay::backend::allocator::{
                Modifier,
                dmabuf::AsDmabuf,
                gbm::{GbmBuffer, GbmDevice},
            };
            if DrmNode::from_file(&card.0)?.ty() != NodeType::Render {
                return Err("opened descriptor is not a DRM render node".into());
            }
            let gbm = GbmDevice::new(card.0.try_clone()?)?;
            let bo = gbm.create_buffer_object_with_modifiers::<()>(
                w,
                h,
                DrmFourcc::Xrgb8888,
                [Modifier::Linear].into_iter(),
            )?;
            let mut input = GbmBuffer::from_bo(bo, false);
            input.map_mut(0, 0, w, h, |map| {
                if fullscreen {
                    let stride = map.stride() as usize;
                    scanout::paint(map.buffer_mut(), stride, (w, h), 0);
                } else {
                    for pixel in map.buffer_mut().chunks_exact_mut(4) {
                        pixel.copy_from_slice(&[0xf0, 0x80, 0x30, 0xff]);
                    }
                }
            })?;
            let layout = input.export()?;
            use smithay::backend::allocator::Buffer as _;
            if layout.num_planes() != 1 || layout.format().modifier != Modifier::Linear {
                return Err("expected a single linear GBM plane".into());
            }
            let fd = layout
                .handles()
                .next()
                .ok_or("missing PRIME plane")?
                .try_clone_to_owned()?;
            let offset = layout.offsets().next().ok_or("missing PRIME offset")?;
            let pitch = layout.strides().next().ok_or("missing PRIME stride")?;
            (fd, offset, pitch)
        } else {
            let mut dumb = card.create_dumb_buffer((64, 64), DrmFourcc::Xrgb8888, 32)?;
            for pixel in card.map_dumb_buffer(&mut dumb)?.chunks_exact_mut(4) {
                pixel.copy_from_slice(&[0xf0, 0x80, 0x30, 0xff]);
            }
            let fd = card.buffer_to_prime_fd(dumb.handle(), libc::O_CLOEXEC as u32)?;
            let pitch = dumb.pitch();
            storage = Some(dumb);
            (fd, 0, pitch)
        };
        let params = dma.create_params(&q, ());
        params.add(fd.as_fd(), 0, offset, pitch, 0, 0);
        let buffer = params.create_immed(
            w as i32,
            h as i32,
            DrmFourcc::Xrgb8888 as u32,
            params::Flags::empty(),
            &q,
            (),
        );
        params.destroy();
        let make_timeline = || -> Result<_> {
            let handle = card.create_syncobj(false)?;
            let fd = card.syncobj_to_fd(handle, false)?;
            Ok((handle, manager.import_timeline(fd.as_fd(), &q, ())))
        };
        let (producer, acquire) = make_timeline()?;
        let (reader, release) = make_timeline()?;
        let binding = manager.get_surface(&self.surface, &q, ());
        binding.set_acquire_point(&acquire, 0, 1);
        binding.set_release_point(&release, 0, 1);
        self.attach(&buffer);
        self.queue.roundtrip(&mut self.state)?;
        std::thread::sleep(Duration::from_millis(150));
        self.queue.roundtrip(&mut self.state)?;
        if self.state.frames != 0 || card.point(reader)? != 0 {
            return Err("Pending attachment advanced before acquire".into());
        }
        card.syncobj_timeline_signal(&[producer], &[1])?;
        self.until("first DMA-BUF frame", |s| Ok(s.frames == 1))?;
        if fullscreen {
            println!("fullscreen prime {w} {h}");
            std::io::stdout().flush()?;
            std::io::stdin().read_line(&mut String::new())?;
        }
        // A second attachment of the same wl_buffer has its own release point.
        binding.set_acquire_point(&acquire, 0, 1);
        binding.set_release_point(&release, 0, 2);
        self.attach(&buffer);
        self.until("second frame and first release", |s| {
            Ok(s.frames == 2 && card.point(reader)? == 1)
        })?;
        binding.destroy();
        if fullscreen {
            // Replace the DMA-BUF with padded XRGB rows. Reuse the staging
            // slots, then switch to ARGB, which still requires composition.
            let shm: wl_shm::WlShm = self.globals.bind(&q, 1..=1, ())?;
            use wayland_client::protocol::{wl_output, wl_subcompositor};
            let comp: wl_compositor::WlCompositor = self.globals.bind(&q, 1..=5, ())?;
            let subs: wl_subcompositor::WlSubcompositor = self.globals.bind(&q, 1..=1, ())?;
            let blue = comp.create_surface(&q, ());
            let red = comp.create_surface(&q, ());
            let blue_role = subs.get_subsurface(&blue, &self.surface, &q, ());
            let red_role = subs.get_subsurface(&red, &self.surface, &q, ());
            let opaque = tree::solid(self, 96, 96, 0xff104080)?;
            let mut alpha = tempfile::tempfile()?;
            alpha.write_all(&0x80800000u32.to_ne_bytes().repeat(64 * 80))?;
            let pool = shm.create_pool(alpha.as_fd(), 64 * 80 * 4, &q, ());
            let half = pool.create_buffer(0, 64, 80, 256, wl_shm::Format::Argb8888, &q, ());
            pool.destroy();
            for stage in 1u8..=10 {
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
                        blue_role.place_below(&self.surface);
                        red_role.set_position(w as i32 - 31, h as i32 - 17);
                    }
                    7 => red_role.place_below(&self.surface),
                    8 => {
                        blue_role.place_above(&self.surface);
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
                let offset = 32usize;
                let pitch = w as usize * 4 + 64;
                let mut pixels = tempfile::tempfile()?;
                let mut data = vec![0xA5; offset + pitch * h as usize];
                scanout::paint(&mut data[offset..], pitch, (w, h), stage % 7);
                let (format, source) = if stage == 9 {
                    (wl_shm::Format::Argb8888, "argb")
                } else {
                    // Padding is not alpha, even when the X byte is zero.
                    for row in data[offset..].chunks_exact_mut(pitch) {
                        for pixel in row[..w as usize * 4].chunks_exact_mut(4) {
                            pixel[3] = 0;
                        }
                    }
                    let source = match stage {
                        4..=6 => "tree",
                        8 => "transformed",
                        _ => "shm",
                    };
                    (wl_shm::Format::Xrgb8888, source)
                };
                pixels.write_all(&data)?;
                let pool = shm.create_pool(pixels.as_fd(), data.len().try_into()?, &q, ());
                let next = pool.create_buffer(
                    offset.try_into()?,
                    w as i32,
                    h as i32,
                    pitch.try_into()?,
                    format,
                    &q,
                    (),
                );
                pool.destroy();
                self.surface.damage(0, 0, w as i32, h as i32);
                self.attach(&next);
                self.until("SHM replacement and second release", |s| {
                    Ok(s.frames == 2 + usize::from(stage) && card.point(reader)? == 2)
                })?;
                println!("fullscreen {source} {w} {h}");
                std::io::stdout().flush()?;
                std::io::stdin().read_line(&mut String::new())?;
                next.destroy();
            }
        }
        self.surface.attach(None, 0, 0);
        self.surface.commit();
        self.until("second release", |_| Ok(card.point(reader)? >= 2))?;
        // Destroy a different surface with a committed, unsignaled attachment.
        // The client can recycle that buffer even if its producer never signals.
        let comp: wl_compositor::WlCompositor = self.globals.bind(&q, 1..=5, ())?;
        let discarded = comp.create_surface(&q, ());
        let pending = manager.get_surface(&discarded, &q, ());
        pending.set_acquire_point(&acquire, 0, 2);
        pending.set_release_point(&release, 0, 3);
        discarded.attach(Some(&buffer), 0, 0);
        discarded.commit();
        self.queue.roundtrip(&mut self.state)?;
        discarded.destroy();
        self.until("discarded attachment release", |_| {
            Ok(card.point(reader)? == 3)
        })?;
        if card.point(producer)? != 1 {
            return Err("Acquire timeline unexpectedly advanced".into());
        }
        pending.destroy();
        buffer.destroy();
        acquire.destroy();
        release.destroy();
        self.queue.roundtrip(&mut self.state)?;
        card.destroy_syncobj(producer)?;
        card.destroy_syncobj(reader)?;
        if let Some(storage) = storage {
            card.destroy_dumb_buffer(storage)?;
        }
        println!(
            "Delayed acquire, repeated DMA-BUF attachment and release on surface destruction verified"
        );
        Ok(())
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    let mode = mode.as_deref().and_then(|v| v.to_str());
    let card = match mode {
        Some(
            "--shm" | "--idle" | "--tree" | "--precommit-tree" | "--position-tree" | "--stack-tree",
        ) => None,
        Some("--render-node" | "--fullscreen-render-node" | "--fullscreen-churn") => {
            Some(args.next().ok_or("Expected a DRM render node")?)
        }
        Some("--card" | "--scanout-card" | "--scanout-cadence" | "--overlay-card") => {
            Some(args.next().ok_or("Expected a DRM primary-node path")?)
        }
        _ => {
            return Err(
                "Usage: client-buffer-sync --idle | --shm | --tree | --precommit-tree | --position-tree | --stack-tree | --render-node RENDER_NODE | --fullscreen-render-node RENDER_NODE | --fullscreen-churn RENDER_NODE | --card CARD | --scanout-card CARD | --scanout-cadence CARD | --overlay-card CARD"
                    .into(),
            );
        }
    };
    if args.next().is_some() {
        return Err("Unexpected extra arguments".into());
    }
    let conn = Connection::connect_to_env()?;
    if mode == Some("--idle") {
        let start = Instant::now();
        for _ in 0..32 {
            conn.roundtrip()?;
        }
        println!(
            "32 Wayland round trips without creating a surface in {:.2} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
        return Ok(());
    }
    let (globals, queue) = registry_queue_init(&conn)?;
    let q = queue.handle();
    let comp: wl_compositor::WlCompositor = globals.bind(&q, 1..=5, ())?;
    let wm: xdg_wm_base::XdgWmBase = globals.bind(&q, 1..=1, ())?;
    let surface = comp.create_surface(&q, ());
    let xdg = wm.get_xdg_surface(&surface, &q, ());
    let top = xdg.get_toplevel(&q, ());
    top.set_title("Strata buffer synchronization test".into());
    if matches!(
        mode,
        Some(
            "--scanout-card"
                | "--scanout-cadence"
                | "--overlay-card"
                | "--fullscreen-render-node"
                | "--fullscreen-churn"
        )
    ) {
        top.set_fullscreen(None);
    }
    surface.commit();
    let mut session = Session {
        globals,
        queue,
        surface,
        state: Client::default(),
    };
    session.until("initial xdg configure", |s| Ok(s.configured))?;
    let timelines = session
        .globals
        .bind::<manager::WpLinuxDrmSyncobjManagerV1, _, _>(&q, 1..=1, ())
        .ok();
    println!("linux-drm-syncobj-v1 advertised: {}", timelines.is_some());
    if mode == Some("--fullscreen-churn") {
        return churn::run(
            &mut session,
            card.as_deref().unwrap(),
            &timelines.ok_or("Compositor did not advertise linux-drm-syncobj-v1")?,
        );
    }
    if mode == Some("--stack-tree") {
        tree::stacking(&mut session)?;
    } else if mode == Some("--position-tree") {
        tree::positions(&mut session)?;
    } else if matches!(mode, Some("--tree" | "--precommit-tree")) {
        tree::run(&mut session, &wm, &xdg, mode == Some("--precommit-tree"))?;
    } else if mode == Some("--overlay-card") {
        overlay::run(&mut session, &xdg, card.as_deref().unwrap())?;
    } else if mode == Some("--scanout-cadence") {
        scanout::cadence(&mut session, card.as_deref().unwrap())?;
    } else if mode == Some("--scanout-card") {
        scanout::run(&mut session, card.as_deref().unwrap())?;
    } else if let Some(card) = card {
        if mode == Some("--fullscreen-render-node") {
            // A child extending beyond the output must not change the
            // toplevel's XDG window geometry or move the fullscreen root.
            let (w, h) = session.state.size;
            xdg.set_window_geometry(0, 0, w.try_into()?, h.try_into()?);
        }
        session.timelines(
            &card,
            matches!(mode, Some("--render-node" | "--fullscreen-render-node")),
            mode == Some("--fullscreen-render-node"),
            &timelines.ok_or("Compositor did not advertise linux-drm-syncobj-v1")?,
        )?;
    } else {
        session.shm()?;
    }
    top.destroy();
    xdg.destroy();
    session.surface.destroy();
    session.queue.roundtrip(&mut session.state)?;
    Ok(())
}
