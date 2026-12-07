//! Opt-in profiling of actual committed DMA-BUFs against one KMS device.
use super::{Card, Check, Framebuffer, Outcome, Topology};
use crate::Smallvil;
use serde_json::{Value, json};
use smithay::{
    backend::allocator::{
        Buffer,
        dmabuf::{Dmabuf, WeakDmabuf},
    },
    reexports::{
        drm::{ClientCapability, Device as _, control::connector},
        wayland_server::protocol::wl_surface::WlSurface,
    },
    wayland::{
        compositor::{BufferAssignment, SurfaceAttributes, add_post_commit_hook, with_states},
        dmabuf::get_dmabuf,
    },
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Write},
    path::Path,
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::JoinHandle,
    time::Instant,
};

enum Message {
    Sample(Sample),
    Finish(u64),
}
struct Sample {
    buffer: Dmabuf,
    dropped: u64,
}
impl Sample {
    fn record(&self, card: &Card, producer: &Card, connector: Option<&str>) -> Value {
        let start = Instant::now();
        let buffer = &self.buffer;
        let result = inspect(card, producer, connector, buffer)
            .unwrap_or_else(|error| json!({"error":Outcome::from(Err(error))}));
        let format = buffer.format();
        let fourcc = (format.code as u32).to_le_bytes();
        json!({
            "event":"buffer", "width":buffer.width(), "height":buffer.height(),
            "fourcc":String::from_utf8_lossy(&fourcc), "modifier":u64::from(format.modifier),
            "flags":buffer.flags().bits(), "strides":buffer.strides().collect::<Vec<_>>(),
            "offsets":buffer.offsets().collect::<Vec<_>>(),"dropped_before":self.dropped,
            "worker_us":start.elapsed().as_micros(),"result":result
        })
    }
}
pub(crate) struct ClientProfile {
    sender: Option<SyncSender<Message>>,
    worker: Option<JoinHandle<()>>,
    recent: VecDeque<WeakDmabuf>,
    dropped: u64,
}
impl ClientProfile {
    pub(crate) fn configured(native: Option<&super::native::Connector>) -> Option<Self> {
        let output = std::env::var_os("STRATA_PROFILE_KMS")?;
        let path = std::env::var_os("STRATA_KMS_CARD")?;
        match Self::start(
            Path::new(&path),
            Path::new(&output),
            std::env::var("STRATA_KMS_CONNECTOR").ok(),
            native.and_then(|output| output.profiling_device(Path::new(&path))),
        ) {
            Ok(profile) => Some(profile),
            Err(error) => {
                eprintln!("KMS client profiling unavailable: {error}");
                None
            }
        }
    }
    pub(super) fn start(
        path: &Path,
        output: &Path,
        connector: Option<String>,
        master: Option<std::sync::Arc<Card>>,
    ) -> io::Result<Self> {
        let mut trace = File::create(output)?;
        let devices = (|| {
            let card = match master {
                Some(card) => card,
                None => {
                    let card = Card::open(path)?;
                    card.set_client_capability(ClientCapability::Atomic, true)?;
                    std::sync::Arc::new(card)
                }
            };
            Ok::<_, io::Error>((card, Card::open(path)?))
        })();
        let (card, producer) = match devices {
            Ok(devices) => devices,
            Err(e) => {
                write_line(
                    &mut trace,
                    json!({"event":"unavailable","card":path,"reason":e.to_string(),"errno":e.raw_os_error()}),
                )?;
                return Err(e);
            }
        };
        Self::from_devices(path, card, producer, trace, connector)
    }
    fn from_devices(
        path: &Path,
        card: std::sync::Arc<Card>,
        producer: Card,
        mut trace: File,
        connector: Option<String>,
    ) -> io::Result<Self> {
        write_line(
            &mut trace,
            json!({"event":"ready","card":path,"connector":connector,"driver":card.get_driver()?.name().to_string_lossy(),"test_only":true}),
        )?;
        let (sender, receiver) = mpsc::sync_channel::<Message>(4);
        let worker = std::thread::Builder::new()
            .name("strata-kms-prof".into())
            .spawn(move || {
                let mut sampled = 0u64;
                let mut dropped = 0u64;
                for message in receiver {
                    let record = match message {
                        Message::Sample(sample) => {
                            sampled += 1;
                            dropped = dropped.saturating_add(sample.dropped);
                            sample.record(&card, &producer, connector.as_deref())
                        }
                        Message::Finish(trailing) => json!({
                            "event": "summary",
                            "sampled": sampled,
                            "dropped": dropped.saturating_add(trailing),
                        }),
                    };
                    if let Err(error) = write_line(&mut trace, record) {
                        eprintln!("Could not write KMS client trace: {error}");
                        break;
                    }
                }
            })?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
            recent: VecDeque::with_capacity(32),
            dropped: 0,
        })
    }
    fn observe(&mut self, buffer: &Dmabuf) {
        let Some(sender) = &self.sender else { return };
        let key = buffer.weak();
        if self.recent.contains(&key) {
            return;
        }
        match sender.try_send(Message::Sample(Sample {
            buffer: buffer.clone(),
            dropped: self.dropped,
        })) {
            Ok(()) => {
                self.dropped = 0;
                if self.recent.len() == 32 {
                    self.recent.pop_front();
                }
                self.recent.push_back(key);
            }
            Err(TrySendError::Full(_)) => self.dropped = self.dropped.saturating_add(1),
            Err(TrySendError::Disconnected(_)) => self.sender = None,
        }
    }

    pub(crate) fn install_surface_hook(surface: &WlSurface) {
        add_post_commit_hook::<Smallvil, _>(surface, |state, _, surface| {
            if let Some(profile) = state.kms_profile.as_mut() {
                with_states(surface, |states| {
                    if let Some(BufferAssignment::NewBuffer(buffer)) = &states
                        .cached_state
                        .get::<SurfaceAttributes>()
                        .current()
                        .buffer
                        && let Ok(dma) = get_dmabuf(buffer)
                    {
                        profile.observe(dma);
                    }
                });
            }
        });
    }
}
impl Drop for ClientProfile {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Message::Finish(self.dropped));
        }
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
    }
}
fn write_line(file: &mut File, record: Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(&record)?;
    line.push(b'\n');
    file.write_all(&line)
}
fn inspect(
    card: &Card,
    producer: &Card,
    selected: Option<&str>,
    buffer: &Dmabuf,
) -> io::Result<Value> {
    let fb = Framebuffer::import(card, buffer)?;
    let topology = Topology::read(card, true)?;
    let check = Check {
        card,
        producer,
        topology: &topology,
    };
    let mut outputs = Vec::new();
    for connector in &topology.connectors {
        let name = connector.to_string();
        if selected.is_some_and(|s| s != name) || connector.state() != connector::State::Connected {
            continue;
        }
        let mut routes = Vec::new();
        for crtc in topology.routes(connector) {
            routes.push(match check.route(connector, crtc, Some(&fb)) {
                Ok(route) => serde_json::to_value(route)?,
                Err(error) => json!({"crtc":u32::from(crtc),"error":Outcome::from(Err(error))}),
            });
        }
        outputs.push(json!({"name":name,"tested_routes":routes}));
    }
    Ok(json!({"import":"accepted","outputs":outputs}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::allocator::{Fourcc, Modifier, dmabuf::DmabufFlags};
    use std::os::fd::OwnedFd;

    #[test]
    fn slow_probe_deduplicates_delivered_buffers_and_retries_dropped_observations() {
        let buffer = || {
            let mut b = Dmabuf::builder(
                (1, 1),
                Fourcc::Xrgb8888,
                Modifier::Linear,
                DmabufFlags::empty(),
            );
            b.add_plane(OwnedFd::from(tempfile::tempfile().unwrap()), 0, 4);
            b.build().unwrap()
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut profiler = ClientProfile {
            sender: Some(sender),
            worker: None,
            recent: VecDeque::new(),
            dropped: 0,
        };
        let a = buffer();
        let b = buffer();
        profiler.observe(&a);
        profiler.observe(&a);
        profiler.observe(&b);
        let Ok(Message::Sample(first)) = receiver.try_recv() else {
            panic!("expected first buffer")
        };
        assert_eq!(first.buffer, a);
        assert_eq!(first.dropped, 0);
        profiler.observe(&b);
        let Ok(Message::Sample(second)) = receiver.try_recv() else {
            panic!("expected retry")
        };
        assert_eq!(second.buffer, b);
        assert_eq!(second.dropped, 1);
        profiler.observe(&a);
        profiler.observe(&b);
        assert!(receiver.try_recv().is_err());
        drop(profiler);
        assert!(matches!(receiver.try_recv(), Ok(Message::Finish(0))));
    }
}
