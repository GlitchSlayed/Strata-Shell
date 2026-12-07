//! Private protocol client shared by the dispatch regression and native scanout replay.
use std::{collections::BTreeMap, io::Write, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_callback, wl_compositor, wl_output, wl_registry, wl_shm, wl_shm_pool,
        wl_surface,
    },
};
use wayland_protocols::{
    ext::session_lock::v1::client::{
        ext_session_lock_manager_v1 as manager, ext_session_lock_surface_v1 as role,
        ext_session_lock_v1 as lock,
    },
    wp::fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1 as scales, wp_fractional_scale_v1 as fractional,
    },
};

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct Events {
    pub locked: usize,
    pub finished: usize,
    pub sizes: BTreeMap<String, (u32, u32)>,
    pub scales: BTreeMap<String, u32>,
    pub frames: BTreeMap<String, usize>,
    names: BTreeMap<u32, String>,
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Events {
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
delegate_noop!(Events: ignore wl_compositor::WlCompositor);
delegate_noop!(Events: ignore wl_surface::WlSurface);
delegate_noop!(Events: ignore wl_shm::WlShm);
delegate_noop!(Events: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Events: ignore wl_buffer::WlBuffer);
delegate_noop!(Events: ignore manager::ExtSessionLockManagerV1);
delegate_noop!(Events: ignore scales::WpFractionalScaleManagerV1);
impl Dispatch<wl_output::WlOutput, ()> for Events {
    fn event(
        s: &mut Self,
        o: &wl_output::WlOutput,
        e: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = e {
            s.names.insert(o.id().protocol_id(), name);
        }
    }
}
impl Dispatch<lock::ExtSessionLockV1, ()> for Events {
    fn event(
        s: &mut Self,
        _: &lock::ExtSessionLockV1,
        e: lock::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            lock::Event::Locked => s.locked += 1,
            lock::Event::Finished => s.finished += 1,
            _ => {}
        }
    }
}
impl Dispatch<role::ExtSessionLockSurfaceV1, String> for Events {
    fn event(
        s: &mut Self,
        r: &role::ExtSessionLockSurfaceV1,
        e: role::Event,
        name: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let role::Event::Configure {
            serial,
            width,
            height,
        } = e
        {
            r.ack_configure(serial);
            s.sizes.insert(name.clone(), (width, height));
        }
    }
}
impl Dispatch<fractional::WpFractionalScaleV1, String> for Events {
    fn event(
        s: &mut Self,
        _: &fractional::WpFractionalScaleV1,
        e: fractional::Event,
        name: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let fractional::Event::PreferredScale { scale } = e {
            s.scales.insert(name.clone(), scale);
        }
    }
}
impl Dispatch<wl_callback::WlCallback, String> for Events {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        e: wl_callback::Event,
        name: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = e {
            *s.frames.entry(name.clone()).or_default() += 1;
        }
    }
}

type Error = Box<dyn std::error::Error>;
struct View {
    buffer: Option<wl_buffer::WlBuffer>,
    surface: wl_surface::WlSurface,
    role: Option<role::ExtSessionLockSurfaceV1>,
    scale: fractional::WpFractionalScaleV1,
}
pub struct Client {
    queue: EventQueue<Events>,
    pub events: Events,
    outputs: BTreeMap<String, wl_output::WlOutput>,
    views: BTreeMap<String, View>,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    scales: scales::WpFractionalScaleManagerV1,
    manager: manager::ExtSessionLockManagerV1,
    lock: Option<lock::ExtSessionLockV1>,
}
impl Client {
    pub fn new(connection: Connection) -> Result<Self, Error> {
        let (globals, mut queue) = registry_queue_init::<Events>(&connection)?;
        let q = queue.handle();
        let manager = globals.bind(&q, 1..=1, ())?;
        let scales = globals.bind(&q, 1..=1, ())?;
        let compositor = globals.bind(&q, 4..=6, ())?;
        let shm = globals.bind(&q, 1..=1, ())?;
        let outputs: Vec<wl_output::WlOutput> = globals.contents().with_list(|list| {
            list.iter()
                .filter(|g| g.interface == wl_output::WlOutput::interface().name)
                .map(|g| globals.registry().bind(g.name, g.version.min(4), &q, ()))
                .collect()
        });
        let mut events = Events::default();
        queue.roundtrip(&mut events)?;
        let outputs = outputs
            .into_iter()
            .map(|o| (events.names[&o.id().protocol_id()].clone(), o))
            .collect();
        Ok(Self {
            queue,
            events,
            outputs,
            views: Default::default(),
            compositor,
            shm,
            scales,
            manager,
            lock: None,
        })
    }
    pub fn command(&mut self, line: &str) -> Result<(), Error> {
        let q = self.queue.handle();
        let args = line.split_whitespace().collect::<Vec<_>>();
        match args.as_slice() {
            ["sync"] => {}
            ["lock"] => self.lock = Some(self.manager.lock(&q, ())),
            ["map", name] => {
                let surface = self.compositor.create_surface(&q, ());
                let role = self.lock.as_ref().ok_or("no lock")?.get_lock_surface(
                    &surface,
                    &self.outputs[*name],
                    &q,
                    name.to_string(),
                );
                let scale = self
                    .scales
                    .get_fractional_scale(&surface, &q, name.to_string());
                self.views.insert(
                    name.to_string(),
                    View {
                        buffer: None,
                        surface,
                        role: Some(role),
                        scale,
                    },
                );
            }
            ["paint", name, color, region @ ..] => {
                let (w, h) = self.events.sizes[*name];
                let mut bytes = u32::from_str_radix(color, 16)?
                    .to_ne_bytes()
                    .repeat((w * h) as usize);
                let damage = match region {
                    [] => (0, 0, w, h),
                    [x, y, width, height, patch] => {
                        let (x, y) = (x.parse::<u32>()?, y.parse::<u32>()?);
                        let (width, height) = (width.parse::<u32>()?, height.parse::<u32>()?);
                        if width == 0 || height == 0 || x > w || y > h || width > w - x || height > h - y {
                            return Err("paint rectangle outside the lock surface".into());
                        }
                        let row = u32::from_str_radix(patch, 16)?.to_ne_bytes().repeat(width as usize);
                        for line in y..y + height {
                            let offset = (line as usize * w as usize + x as usize) * 4;
                            bytes[offset..offset + row.len()].copy_from_slice(&row);
                        }
                        (x, y, width, height)
                    }
                    _ => return Err("expected paint NAME RGB [X Y WIDTH HEIGHT RGB]".into()),
                };
                let mut file = tempfile::tempfile()?;
                file.write_all(&bytes)?;
                let pool = self
                    .shm
                    .create_pool(file.as_fd(), bytes.len() as i32, &q, ());
                let buf = pool.create_buffer(
                    0,
                    w as i32,
                    h as i32,
                    4 * w as i32,
                    wl_shm::Format::Xrgb8888,
                    &q,
                    (),
                );
                let surface = &self.views[*name].surface;
                surface.attach(Some(&buf), 0, 0);
                surface.damage(damage.0 as i32, damage.1 as i32, damage.2 as i32, damage.3 as i32);
                surface.frame(&q, name.to_string());
                surface.commit();
                if let Some(old) = self.views.get_mut(*name).unwrap().buffer.replace(buf) {
                    old.destroy();
                }
                pool.destroy();
            }
            ["damage", name, x, y, width, height] => {
                let surface = &self.views.get(*name).ok_or("no surface")?.surface;
                surface.damage(x.parse()?, y.parse()?, width.parse()?, height.parse()?);
                surface.frame(&q, name.to_string());
                surface.commit();
            }
            ["retire", name] => self
                .views
                .get_mut(*name)
                .ok_or("no surface")?
                .role
                .take()
                .ok_or("role retired")?
                .destroy(),
            ["remove", name] => {
                let view = self.views.remove(*name).ok_or("no surface")?;
                if let Some(r) = view.role {
                    r.destroy();
                }
                view.scale.destroy();
                view.surface.destroy();
                if let Some(buffer) = view.buffer {
                    buffer.destroy();
                }
            }
            ["unlock"] => self.lock.take().ok_or("no lock")?.unlock_and_destroy(),
            _ => return Err(format!("unknown command {line}").into()),
        }
        self.queue.roundtrip(&mut self.events)?;
        Ok(())
    }
}
