//! Sample committed Wayland attachments into the same shared targets as the
//! stage transfer. The caller still owns the atomic commit and flip boundary.
use super::{Error, NativeOutput, OutputColor};
use crate::{
    client_scene::{LayerStamp, SampledScene},
    output_damage::{DamageHistory, DamageSet, Region},
    shell_ui::raster_texture::Upload,
    vulkan::client::InvalidShm,
};

pub(crate) struct ClientFrame {
    pub damage: DamageSet,
    pub repair_pixels: i64,
    pub upload: Upload,
    next: Vec<LayerStamp>,
    color: Option<OutputColor>,
}

impl NativeOutput {
    pub(crate) fn client_active(&self) -> bool {
        self.clients.active()
    }

    pub(crate) fn leave_client(&mut self) {
        self.clients = Default::default();
        self.client_color = None;
    }

    /// A successful recording is not a presentation. Use these stamps only
    /// after the replacing flip has completed on every head in the group.
    pub(crate) fn client_presented(&mut self, scene: &SampledScene, frame: ClientFrame) {
        self.client_color = frame.color;
        self.clients.presented(scene, frame.next);
    }

    pub(crate) fn render_client(
        &mut self,
        scene: &SampledScene,
        color: Option<OutputColor>,
        index: usize,
        preserved: bool,
        history: &DamageHistory,
    ) -> Result<Option<ClientFrame>, Error> {
        if scene.output_size != self.size {
            return Ok(None);
        }
        let device = &self.device.0;
        let gpu = &self.gpu;
        let pair = &mut self.pair;
        let Some(mut draw) = self.clients.prepare(gpu, device, pair.family, scene)? else {
            return Ok(None);
        };
        let (mut damage, next) = self.clients.changes(scene);
        // A gain change affects both alternating slots, but leaves retained
        // client texels valid. The next flip carries this damage into history.
        if color != self.client_color {
            damage = Region::from_size(self.size).into();
        }
        let repair = history.repair(
            &damage,
            preserved.then_some(2),
            Region::from_size(self.size),
        );
        let acquires = std::mem::take(&mut draw.acquires);
        let (layers, slot) = match self.clients.stage(gpu, &draw, &mut pair.frames) {
            Ok(staged) => staged,
            Err(e) if e.is::<InvalidShm>() => return Ok(None),
            Err(e) => return Err(e),
        };
        pair.targets[index].record(
            &pair.sampled,
            pair.family,
            slot,
            Some(&layers),
            None,
            color,
            preserved,
            repair.as_slice(),
        )?;
        let waits = slot.producer_waits(gpu, device, acquires)?;
        let queue = unsafe { device.get_device_queue(pair.family, 0) };
        slot.submit(device, queue, &waits, &[])?;
        // The displayed image is ours, not the client's. Complete every
        // access and FOREIGN release before dropping the imported views.
        // This conservative path needs no IN_FENCE_FD on the atomic commit.
        slot.wait(device)?;
        Ok(Some(ClientFrame {
            damage,
            repair_pixels: repair.pixels(),
            upload: self.clients.upload,
            next,
            color,
        }))
    }
}
