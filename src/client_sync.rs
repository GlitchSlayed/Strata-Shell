//! Client buffer readiness on dispatch, before a commit enters the renderable surface tree.
mod validation;
use crate::Smallvil;
use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, format::FormatSet},
        drm::{DrmDeviceFd, DrmNode, NodeType},
        egl::{EGLDevice, fence::EGLFence},
        renderer::{
            ImportDma,
            gles::{Capability, GlesRenderer},
            sync::Fence,
        },
    },
    reexports::{
        calloop::{EventSource, Interest, LoopHandle, RegistrationToken},
        drm::{Device, DriverCapability},
        wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags,
        wayland_server::{
            Client, DisplayHandle, Resource, backend::ObjectId, protocol::wl_surface::WlSurface,
        },
    },
    wayland::{
        compositor::{
            Barrier, BufferAssignment, CompositorHandler, SurfaceAttributes, add_blocker,
            add_pre_commit_hook, with_states,
        },
        dmabuf::{DmabufFeedbackBuilder, ImportNotifier, get_dmabuf},
        drm_syncobj::{
            DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState, supports_syncobj_eventfd,
        },
    },
};
use std::{collections::HashMap, fs::OpenOptions, io, os::fd::OwnedFd};
pub use validation::Import;
use validation::Validator;

/// Output startup data. EGL is still the fallback import authority; a
/// preferred sampling tranche may reorder the set, never enlarge it.
pub struct OutputImports {
    base: ImportCapabilities,
    preferred: FormatSet,
}

impl OutputImports {
    pub fn query(backend: &mut crate::presentation::Graphics, primary: bool) -> Self {
        let base = ImportCapabilities::query(backend.renderer());
        #[cfg(feature = "vulkan")]
        let preferred = match (primary, base.device, &base.timelines) {
            (true, Some(device), Some(_)) => backend.preferred_imports(device),
            _ => FormatSet::default(),
        };
        #[cfg(not(feature = "vulkan"))]
        let preferred = {
            let _ = primary;
            FormatSet::default()
        };
        Self { base, preferred }
    }

    pub fn advertise(self, state: &mut Smallvil, validate: impl Fn(Import) + 'static) {
        self.base.advertise(state, validate, self.preferred);
    }
}

pub struct ImportCapabilities {
    formats: FormatSet,
    device: Option<libc::dev_t>,
    timelines: Option<DrmDeviceFd>,
}

impl ImportCapabilities {
    pub fn query(gpu: &GlesRenderer) -> Self {
        let formats = gpu.dmabuf_formats();
        let egl_device = EGLDevice::device_for_display(gpu.egl_context().display()).ok();
        let node = egl_device
            .as_ref()
            .and_then(|device| device.try_get_render_node().ok().flatten());
        // EGL may expose a usable device path in a sandbox with limited sysfs.
        // Preserve DMA-BUF v4 feedback there even if the DRM node probe fails.
        let device = node.map(|node| node.dev_id()).or_else(|| {
            use std::os::unix::fs::{FileTypeExt, MetadataExt};
            let meta = egl_device?.render_device_path().ok()?.metadata().ok()?;
            meta.file_type().is_char_device().then_some(meta.rdev())
        });
        let timelines = if formats.iter().next().is_some() {
            node.and_then(|node| timeline_device(gpu, node))
        } else {
            None
        };
        Self {
            formats,
            device,
            timelines,
        }
    }

    fn advertise(
        self,
        state: &mut Smallvil,
        validate: impl Fn(Import) + 'static,
        preferred: FormatSet,
    ) {
        if self.formats.iter().next().is_none() {
            return;
        }
        let dh = &state.display_handle;
        let feedback = self.device.and_then(|device| {
            // Smithay removes duplicates from the fallback tranche; include
            // version 3 so legacy modifier events retain every original pair.
            DmabufFeedbackBuilder::new(device, self.formats.clone())
                .add_preference_tranche(
                    device,
                    TrancheFlags::Sampling,
                    self.formats.intersection(&preferred).copied(),
                    3..=6,
                )
                .build()
                .ok()
        });
        if let Some(feedback) = feedback {
            state
                .dmabuf_state
                .create_global_with_default_feedback::<Smallvil>(dh, &feedback);
        } else {
            state
                .dmabuf_state
                .create_global::<Smallvil>(dh, self.formats);
        }
        state.client_sync.validator = Some(Validator::new(validate, state.loop_signal.clone()));
        state.client_sync.timelines = self
            .timelines
            .map(|device| DrmSyncobjState::new::<Smallvil>(dh, device));
    }
}

/// Only open the render node belonging to the presentation context.
fn timeline_device(gpu: &GlesRenderer, node: DrmNode) -> Option<DrmDeviceFd> {
    if node.ty() != NodeType::Render
        || !gpu.capabilities().contains(&Capability::ExportFence)
        || !EGLFence::supports_importing(gpu.egl_context().display())
    {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(node.dev_path()?)
        .ok()?;
    if DrmNode::from_file(&file).ok()? != node {
        return None;
    }
    let device = DrmDeviceFd::new(OwnedFd::from(file).into());
    (device
        .get_driver_capability(DriverCapability::TimelineSyncObj)
        .ok()?
        != 0
        && supports_syncobj_eventfd(&device))
    .then_some(device)
}

struct SurfaceWaits {
    client: Client,
    sources: Vec<(RegistrationToken, Barrier)>,
}

pub struct ClientSync {
    validator: Option<Validator>,
    timelines: Option<DrmSyncobjState>,
    handle: LoopHandle<'static, Smallvil>,
    waiting: HashMap<ObjectId, SurfaceWaits>,
}

impl ClientSync {
    pub fn new(handle: LoopHandle<'static, Smallvil>) -> Self {
        Self {
            validator: None,
            timelines: None,
            handle,
            waiting: HashMap::new(),
        }
    }

    pub fn validate(&self, buffer: Dmabuf, notify: ImportNotifier) {
        if let Some(validator) = &self.validator {
            validator.validate(buffer, notify);
        } else {
            notify.failed();
        }
    }

    pub fn install(&self, surface: &WlSurface) {
        if self.validator.is_some() {
            add_pre_commit_hook::<Smallvil, _>(surface, wait_for_attachment);
        }
    }

    fn watch<S>(&mut self, surface: &WlSurface, client: &Client, source: S) -> io::Result<()>
    where
        S: EventSource<Event = (), Ret = io::Result<()>> + 'static,
    {
        let barrier = Barrier::new(false);
        let complete = barrier.clone();
        let id = surface.id();
        let token = self
            .handle
            .insert_source(source, move |_, _, state| {
                complete.signal();
                let pending = &mut state.client_sync.waiting;
                if let Some(waits) = pending.get_mut(&id) {
                    let client = waits.client.clone();
                    waits.sources.retain(|(_, b)| b != &complete);
                    if waits.sources.is_empty() {
                        pending.remove(&id);
                    }
                    unblock(state, &client);
                }
                Ok(())
            })
            .map_err(|e| io::Error::other(e.error))?;
        self.waiting
            .entry(surface.id())
            .or_insert_with(|| SurfaceWaits {
                client: client.clone(),
                sources: Vec::new(),
            })
            .sources
            .push((token, barrier.clone()));
        add_blocker(surface, barrier);
        Ok(())
    }

    pub fn destroyed(&mut self, surface: &WlSurface) {
        if let Some(waits) = self.waiting.remove(&surface.id()) {
            for (token, barrier) in waits.sources {
                self.handle.remove(token);
                barrier.signal();
            }
            // Destruction finishes before rechecking sibling/parent transactions.
            self.handle
                .insert_idle(move |state| unblock(state, &waits.client));
        }
    }
}

fn unblock(state: &mut Smallvil, client: &Client) {
    let display = state.display_handle.clone();
    state
        .client_compositor_state(client)
        .blocker_cleared(state, &display);
}

impl DrmSyncobjHandler for Smallvil {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.client_sync.timelines.as_mut()
    }
}

fn wait_for_attachment(state: &mut Smallvil, dh: &DisplayHandle, surface: &WlSurface) {
    let buffer = with_states(surface, |data| {
        let mut cache = data.cached_state.get::<SurfaceAttributes>();
        match &cache.pending().buffer {
            Some(BufferAssignment::NewBuffer(buffer)) => get_dmabuf(buffer).ok().cloned(),
            _ => None,
        }
    });
    let Some(buffer) = buffer else { return };
    let Some(client) = surface.client() else {
        return;
    };
    if state.client_sync.timelines.is_some()
        && let Some(acquire) = with_states(surface, |data| {
            data.cached_state
                .get_if_present::<DrmSyncobjCachedState>()
                .and_then(|mut cache| cache.pending().acquire_point.clone())
        })
    {
        if acquire.is_signaled() {
            return;
        }
        let wait = acquire
            .generate_blocker()
            .and_then(|(_, source)| state.client_sync.watch(surface, &client, source));
        if let Err(e) = wait {
            // An explicit client may supply no implicit fence. Prevent publishing
            // this attachment through the remainder of the failing commit.
            add_blocker(surface, Barrier::new(false));
            client.kill(
                dh,
                wayland_backend::protocol::ProtocolError {
                    code: wayland_client::protocol::wl_display::Error::Implementation.into(),
                    object_id: 1,
                    object_interface: "wl_display".into(),
                    message: format!("Cannot monitor DMA-BUF acquire point: {e}"),
                },
            );
        }
    } else if let Ok((_, source)) = buffer.generate_blocker(Interest::READ) {
        // The EGL DMA-BUF import path also honors implicit kernel fencing when
        // event registration fails. Ready buffers need no event-loop source.
        if let Err(e) = state.client_sync.watch(surface, &client, source) {
            eprintln!("Could not monitor implicit DMA-BUF fence: {e}");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
