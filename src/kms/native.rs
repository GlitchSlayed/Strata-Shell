//! Present composited shell frames on an active output or mirror group.
use super::{Card, Plane, Properties, Topology, frame};
use drm::control::{
    AtomicCommitFlags, Device as _, atomic::AtomicModeReq, dumbbuffer::DumbBuffer, framebuffer,
    plane,
};
use drm::{
    ClientCapability, Device as _,
    buffer::{Buffer, DrmFourcc},
};
use smithay::backend::allocator::Buffer as _;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::reexports::drm;
use smithay::utils::Rectangle;
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

mod adaptive_sync;
mod overlay_routes;
use overlay_routes::OverlayRoutes;
mod outputs;
pub(crate) mod output_profile;
pub(crate) use outputs::Selection;
use outputs::{Head, Outputs};
mod flip_events;
use flip_events::{FlipEvents, FlipRouter};

pub(crate) mod modes;
pub(crate) mod hotplug;
mod damage;
mod flip;
pub(crate) use flip::{PageFlip, Preparation};
mod direct;
pub(crate) use direct::Candidate;
mod gles;
pub(crate) use gles::Graphics;
type Error = Box<dyn std::error::Error>;

pub(crate) struct Connector {
    card: Arc<Card>,
    path: PathBuf,
    adaptive_sync: adaptive_sync::Controls,
    heads: Vec<Head>,
    flip_router: Option<Arc<FlipRouter>>,
    overlays: OverlayRoutes,
    pub(crate) name: String,
    pub(crate) physical: smithay::output::PhysicalProperties,
    pub(crate) mode: smithay::output::Mode,
    catalog: modes::Catalog,
    pub(crate) group_key: String,
    pub(crate) automatic_scale_120: u32,
}
impl Connector {
    pub(crate) fn open_session(selection: Selection) -> Result<Vec<Arc<Self>>, Error> {
        Self::open_groups(&selection.card, &selection.groups)
    }

    /// A group owns one image, a primary connector and optional mirrors.
    /// Independent groups use the same DRM master and disjoint scanout resources.
    fn open_groups(path: &Path, groups: &[Vec<String>]) -> Result<Vec<Arc<Self>>, Error> {
        let mut names = std::collections::HashSet::new();
        if groups.is_empty() || groups.iter().any(|group| group.is_empty()) {
            return Err("Each output group needs a primary connector".into());
        }
        for name in groups.iter().flatten() {
            if !names.insert(name) {
                return Err(format!("Duplicate connector {name}").into());
            }
        }
        let path = path.canonicalize()?;
        let card = Arc::new(Card::open(&path)?);
        card.acquire_master_lock()?;
        card.set_client_capability(ClientCapability::Atomic, true)?;
        let mut topology = Topology::read(&card, true)?;
        let outputs = groups.iter().map(|names| Outputs::select(&card, &mut topology, names))
            .collect::<Result<Vec<_>, _>>()?;
        let flip_router = (outputs.len() > 1).then(|| Arc::new(FlipRouter::new(
            outputs.iter().flat_map(|output| output.heads.iter().map(|head| head.crtc))
        )));
        Ok(outputs.into_iter().zip(groups).map(|(outputs, names)| {
            if names.len() > 1 {
                eprintln!("KMS mirror group: {} on {} CRTCs", names.join(", "), outputs.heads.len());
            }
            Arc::new(Self {
                adaptive_sync: outputs.adaptive_sync,
                overlays: outputs.overlays,
                automatic_scale_120: outputs::automatic_scale(outputs.mode.size.into(), outputs.physical.size.into()),
                physical: outputs.physical,
                heads: outputs.heads,
                mode: outputs.mode,
                catalog: outputs.catalog,
                group_key: strata_shell::native_display::placement::profile_key(names.iter().map(String::as_str)),
                name: names[0].clone(),
                path: path.clone(),
                card: card.clone(),
                flip_router: flip_router.clone(),
            })
        }).collect())
    }

    pub(crate) fn attach_display_status(&self, path: PathBuf, extended_groups: usize) {
        self.adaptive_sync.attach_status(path, self.automatic_scale_120, extended_groups);
    }

    // DRM master belongs to an open file description. An independent card open
    // cannot TEST_ONLY the output that this session is driving.
    pub(super) fn profiling_device(&self, path: &Path) -> Option<Arc<Card>> {
        (path.canonicalize().ok().as_deref() == Some(&self.path)).then(|| self.card.clone())
    }
    pub(crate) fn validate_mode(
        &self,
        mode: strata_shell::native_display::mode::Mode,
        usage: modes::ModeUse,
    ) -> io::Result<()> {
        self.catalog.validate(&self.card, mode, usage)
    }
    fn commit_mode(&self, mut req: AtomicModeReq, index: usize) -> io::Result<()> {
        let _blobs = self
            .catalog
            .bind(&self.card, &self.heads, &mut req, index)?;
        self.card.atomic_commit(
            AtomicCommitFlags::TEST_ONLY | AtomicCommitFlags::ALLOW_MODESET,
            req.clone(),
        )?;
        self.card
            .atomic_commit(AtomicCommitFlags::ALLOW_MODESET, req)?;
        self.catalog.publish(index);
        self.adaptive_sync.update_scale(self.recommended_scale());
        Ok(())
    }
    pub(crate) fn current_mode(&self) -> smithay::output::Mode {
        self.catalog.current()
    }
    pub(crate) fn recommended_scale(&self) -> u32 {
        let mode = self.current_mode();
        if mode.size == self.mode.size {
            self.automatic_scale_120
        } else {
            outputs::automatic_scale(mode.size.into(), self.physical.size.into())
        }
    }
    pub(crate) fn supported_modes(&self) -> impl Iterator<Item = smithay::output::Mode> + '_ {
        self.catalog.list().map(modes::logical)
    }
    fn request(&self, fb: framebuffer::Handle) -> io::Result<AtomicModeReq> {
        let size = self.current_mode().size;
        self.request_size(fb, (size.w as u32, size.h as u32))
    }
    fn request_size(&self, fb: framebuffer::Handle, size: (u32, u32)) -> io::Result<AtomicModeReq> {
        let mut req = AtomicModeReq::new();
        for head in &self.heads {
            frame::attach_id(
                &mut req,
                head.plane,
                &head.props,
                head.crtc,
                fb,
                Rectangle::from_size(size.into()),
                (0, 0),
                size,
            )?;
        }
        Ok(req)
    }
    fn original(&self) -> io::Result<AtomicModeReq> {
        let mut req = AtomicModeReq::new();
        for head in &self.heads {
            Self::restore_plane(&mut req, head.plane, &head.props)?;
        }
        Ok(req)
    }
    fn restore_overlay(&self, req: &mut AtomicModeReq, index: usize) -> io::Result<()> {
        for plane in self.overlays.members(index) {
            Self::restore_plane(req, plane.info.handle(), &plane.props)?;
        }
        Ok(())
    }
    fn restore_plane(
        req: &mut AtomicModeReq,
        plane: plane::Handle,
        props: &Properties,
    ) -> io::Result<()> {
        for name in [
            "FB_ID",
            "CRTC_ID",
            "SRC_X",
            "SRC_Y",
            "SRC_W",
            "SRC_H",
            "CRTC_X",
            "CRTC_Y",
            "CRTC_W",
            "CRTC_H",
            "rotation",
            "alpha",
            "FB_DAMAGE_CLIPS",
        ] {
            if let Some(&(_, v)) = props.get(name) {
                frame::set(
                    req,
                    plane,
                    props,
                    name,
                    if name == "FB_DAMAGE_CLIPS" { 0 } else { v },
                )?;
            }
        }
        Ok(())
    }
}

struct Slot {
    card: Arc<Card>,
    storage: Option<DumbBuffer>,
    framebuffer: framebuffer::Handle,
}
impl Slot {
    fn new(output: &Connector) -> io::Result<Self> {
        let size = output.current_mode().size;
        let slot = Self::allocate(output, (size.w as u32, size.h as u32))?;
        output.card.atomic_commit(
            AtomicCommitFlags::TEST_ONLY,
            output.request(slot.framebuffer)?,
        )?;
        Ok(slot)
    }
    fn allocate(output: &Connector, size: (u32, u32)) -> io::Result<Self> {
        let card = &output.card;
        let storage = card.create_dumb_buffer(size, DrmFourcc::Xrgb8888, 32)?;
        let framebuffer = match card.add_framebuffer(&storage, 24, 32) {
            Ok(id) => id,
            Err(e) => {
                let _ = card.destroy_dumb_buffer(storage);
                return Err(e);
            }
        };
        let slot = Self {
            card: card.clone(),
            storage: Some(storage),
            framebuffer,
        };
        Ok(slot)
    }
    #[cfg(feature = "vulkan")]
    fn import(
        output: &Connector,
        image: &Dmabuf,
        mode: Option<usize>,
    ) -> io::Result<Self> {
        // The FB retains the PRIME allocation. There is no dumb handle here:
        // import_id closes its temporary GEM handles after ADDFB2.
        let slot = Self {
            card: output.card.clone(),
            storage: None,
            framebuffer: super::import::import_id(&output.card, image)?,
        };
        let mut req = output.request_size(slot.framebuffer, (image.width(), image.height()))?;
        let mut flags = AtomicCommitFlags::TEST_ONLY;
        let _blobs = if let Some(index) = mode {
            flags |= AtomicCommitFlags::ALLOW_MODESET;
            output.catalog.bind(&output.card, &output.heads, &mut req, index)?
        } else {
            Vec::new()
        };
        output.card.atomic_commit(flags, req)?;
        Ok(slot)
    }
    fn export(&self) -> io::Result<Dmabuf> {
        let storage = self.storage.as_ref().ok_or_else(|| io::Error::other("not a dumb slot"))?;
        let fd = self
            .card
            .buffer_to_prime_fd(storage.handle(), drm::CLOEXEC | drm::RDWR)?;
        frame::rgb_layout(fd, storage.size(), storage.pitch(), 0)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        let _ = self.card.destroy_framebuffer(self.framebuffer);
        if let Some(storage) = self.storage.take() {
            let _ = self.card.destroy_dumb_buffer(storage);
        }
    }
}

pub(crate) enum Direct {
    Compose,
    Current,
    Flipped(Instant, Duration),
}
struct Scanout {
    refresh_policy: adaptive_sync::Policy,
    output: Arc<Connector>,
    restore: AtomicModeReq,
    damage: damage::Clips,
    events: FlipEvents,
    changed: bool,
    next: usize,
    plane_tests: u32,
    plane_rejections: u32,
    slots: [Slot; 2],
    imports: direct::Imports,
    rejected_overlay: Option<direct::OverlayLayout>,
    active: Option<direct::Active>,
    pending: Option<direct::Active>,
}
impl Scanout {
    #[cfg(test)]
    fn new(output: Arc<Connector>) -> io::Result<Self> {
        let slots = [Slot::new(&output)?, Slot::new(&output)?];
        Self::with_slots(output, slots)
    }
    fn with_slots(output: Arc<Connector>, slots: [Slot; 2]) -> io::Result<Self> {
        Ok(Self {
            refresh_policy: Default::default(),
            restore: output.original()?,
            damage: damage::Clips::new(&output.card, &output.heads)?,
            slots,
            output,
            events: FlipEvents::default(),
            changed: false,
            next: 0,
            plane_tests: 0,
            plane_rejections: 0,
            imports: Default::default(),
            rejected_overlay: None,
            active: None,
            pending: None,
        })
    }
    // Pre-submit failures leave the active image intact and allow composition.
    // Once a commit succeeds, the new buffer may already be scanned out even
    // when the event fails. Keep both attachments through shutdown restoration.
    fn direct(&mut self, client: &Candidate) -> io::Result<Direct> {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.client.unchanged(client))
        {
            return Ok(Direct::Current);
        }
        // A missing overlay must not cause PRIME imports on every composited frame.
        if let Some(layer) = &client.overlay
            && self
                .output
                .overlays
                .for_format(layer.layout.format().code as u32)
                .next()
                .is_none()
        {
            return Ok(Direct::Compose);
        }
        let overlay_layout = client
            .overlay
            .as_ref()
            .map(|child| direct::OverlayLayout::new(&client.primary, child));
        if overlay_layout.is_some() && self.rejected_overlay == overlay_layout {
            return Ok(Direct::Compose);
        }
        self.rejected_overlay = None;
        let Ok(fb) = self.imports.get(&self.output, &client.primary.layout) else {
            return Ok(Direct::Compose);
        };
        let previous = self
            .active
            .as_ref()
            .and_then(|a| a.overlay.as_ref().map(|v| v.0));
        let mut assignment = None;
        let mut req = self.output.request(fb.id)?;
        if let Some(child) = &client.overlay {
            let Ok(child_fb) = self.imports.get(&self.output, &child.layout) else {
                return Ok(Direct::Compose);
            };
            let mut invalid_layout = true;
            for index in self
                .output
                .overlays
                .for_format(child.layout.format().code as u32)
            {
                let mut pair = req.clone();
                if let Some(old) = previous.filter(|old| *old != index) {
                    self.output.restore_overlay(&mut pair, old)?;
                }
                let r = child.geometry.destination;
                for (head, plane) in self
                    .output
                    .heads
                    .iter()
                    .zip(self.output.overlays.members(index))
                {
                    frame::attach_id(
                        &mut pair,
                        plane.info.handle(),
                        &plane.props,
                        head.crtc,
                        child_fb.id,
                        child.geometry.source,
                        (r.loc.x as u32, r.loc.y as u32),
                        (r.size.w as u32, r.size.h as u32),
                    )?;
                }
                self.plane_tests = self.plane_tests.saturating_add(1);
                match self
                    .output
                    .card
                    .atomic_commit(AtomicCommitFlags::TEST_ONLY, pair.clone())
                {
                    Ok(()) => {
                        req = pair;
                        assignment = Some((index, child_fb.clone()));
                        break;
                    }
                    Err(error) => {
                        self.plane_rejections = self.plane_rejections.saturating_add(1);
                        // Resource pressure, contention and interrupted checks can
                        // change without the client replacing or moving either buffer.
                        invalid_layout &=
                            matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ERANGE));
                    }
                }
            }
            if assignment.is_none() {
                if invalid_layout {
                    self.rejected_overlay = overlay_layout;
                }
                return Ok(Direct::Compose);
            }
        } else {
            if let Some(old) = previous {
                self.output.restore_overlay(&mut req, old)?;
            }
            if previous.is_some() || !fb.primary_tested.get() {
                self.plane_tests = self.plane_tests.saturating_add(1);
                if self
                    .output
                    .card
                    .atomic_commit(AtomicCommitFlags::TEST_ONLY, req.clone())
                    .is_err()
                {
                    self.plane_rejections = self.plane_rejections.saturating_add(1);
                    return Ok(Direct::Compose);
                }
                fb.primary_tested.set(true);
            }
        }
        let started = Instant::now();
        if self
            .output
            .card
            .atomic_commit(
                AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT,
                req,
            )
            .is_err()
        {
            self.plane_rejections = self.plane_rejections.saturating_add(1);
            return Ok(Direct::Compose);
        }
        self.pending = Some(direct::Active {
            client: client.clone(),
            fb,
            overlay: assignment,
        });
        self.changed = true;
        self.events.reset();
        let waiting = Instant::now();
        self.output.wait_flip(&mut self.events)?;
        let wait = waiting.elapsed();
        self.active = self.pending.take();
        Ok(Direct::Flipped(started, wait))
    }
    fn submit_composited(
        &mut self,
        acquire: Option<&std::os::fd::OwnedFd>,
        changes: &crate::output_damage::DamageSet,
    ) -> io::Result<damage::Report> {
        use std::os::fd::AsRawFd;
        let output = &self.output;
        let fb = self.slots[self.next].framebuffer;
        let overlay = self.active.as_ref().and_then(|a| a.overlay.as_ref());
        let report = self.damage.prepare(
            changes,
            crate::output_damage::Region::from_size(output.current_mode().size),
            self.changed && self.active.is_none(),
        );
        let report = self.damage.submit(report, |clips, blob| {
            let mut req = output.request(fb)?;
            if let Some((index, _)) = overlay {
                output.restore_overlay(&mut req, *index)?;
            }
            if let Some(fd) = acquire {
                for head in &output.heads {
                    frame::set(
                        &mut req,
                        head.plane,
                        &head.props,
                        "IN_FENCE_FD",
                        fd.as_raw_fd() as u64,
                    )?;
                }
            }
            clips.apply(&mut req, blob);
            output.card.atomic_commit(
                AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT,
                req,
            )
        })?;
        self.events.reset();
        self.changed = true;
        Ok(report)
    }

    fn take_plane_counts(&mut self) -> [u32; 2] {
        [std::mem::take(&mut self.plane_tests), std::mem::take(&mut self.plane_rejections)]
    }

    fn retire_composited(&mut self) {
        self.active = None;
        self.imports.clear();
        self.next ^= 1;
    }
}
impl Drop for Scanout {
    fn drop(&mut self) {
        self.refresh_policy.restore(&self.output.adaptive_sync, &self.output.card);
        if !self.changed {
            return;
        }
        let restore = || -> io::Result<()> {
            let mut req = self.restore.clone();
            for a in self.active.iter().chain(self.pending.iter()) {
                if let Some((index, _)) = &a.overlay {
                    self.output.restore_overlay(&mut req, *index)?;
                }
            }
            let mode_changed=self.output.current_mode()!=self.output.mode;
            let _blobs = if mode_changed {
                self.output.catalog.bind(&self.output.card,&self.output.heads,&mut req,0)?
            } else { Vec::new() };
            self.output.card.atomic_commit(if mode_changed {AtomicCommitFlags::ALLOW_MODESET} else {AtomicCommitFlags::empty()},req)
        };
        if let Err(e) = restore() {
            eprintln!("Could not restore {}: {e}", self.output.name);
            for attachment in self.active.take().into_iter().chain(self.pending.take()) {
                attachment.retire_after_restore_failure();
            }
        } else if let Err(e) = self.damage.restore_metadata() {
            eprintln!("Could not restore KMS damage hints: {e}");
        }
    }
}
