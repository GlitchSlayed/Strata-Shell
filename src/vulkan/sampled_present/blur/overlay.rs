//! Per-output overlays. Upload a decoded generation once, even when several
//! ordered image effects use the same file with different mapping parameters.
use super::{Device, Error, PanelBlur, PhysicalDevice, Source, vk};
use crate::{effects::PanelEffect, image_effect::Decoded, vulkan::frames::Frames};
use std::collections::HashMap;

struct Image {
    decoded: Decoded,
    source: Source,
    pending: Option<(Frames, vk::Buffer)>,
}

#[derive(Default)]
pub(super) struct Overlays(HashMap<String, Image>);

impl Overlays {
    pub(super) fn update(
        &mut self,
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        panel: &PanelBlur,
    ) -> Result<(), Error> {
        let requested = || {
            panel.effects.iter().filter_map(|stage| match stage {
                PanelEffect::Image {
                    config,
                    decoded: Some(image),
                    ..
                } => Some((&config.image_path, image)),
                _ => None,
            })
        };
        self.0.retain(|path, old| {
            requested().any(|(key, image)| path == key && old.decoded == *image)
        });
        for (path, decoded) in requested() {
            if self.0.contains_key(path) {
                continue;
            }
            let pixels = &decoded.0;
            let (w, h) = pixels.size;
            if w <= 0 || h <= 0 || pixels.bytes.len() != w as usize * h as usize * 4 {
                return Err("invalid decoded overlay".into());
            }
            let mut source = Source::rgba(
                gpu,
                device,
                vk::Extent2D {
                    width: w as u32,
                    height: h as u32,
                },
            )?;
            if !source.select_filter(gpu, true)? {
                return Err("overlay requires linear filtering".into());
            }
            let mut frames = Frames::single_upload(gpu, device, family, pixels.bytes.len())?;
            let slot = frames.staging()?;
            slot.mapped()?[..pixels.bytes.len()].copy_from_slice(&pixels.bytes);
            slot.flush(device)?;
            let buffer = slot.staging;
            self.0.insert(
                path.clone(),
                Image {
                    decoded: decoded.clone(),
                    source,
                    pending: Some((frames, buffer)),
                },
            );
        }
        Ok(())
    }

    pub(super) fn prepare(&self, cmd: vk::CommandBuffer) {
        for image in self.0.values() {
            if let Some((_, buffer)) = &image.pending {
                image.source.prepare(cmd, *buffer);
            }
        }
    }

    pub(super) fn descriptor(&self, stage: &PanelEffect, input: &Source) -> vk::DescriptorSet {
        if let PanelEffect::Image {
            config,
            decoded: Some(_),
            ..
        } = stage
        {
            self.0[&config.image_path].source.set
        } else {
            // The shared effect pipeline always declares the second set.
            input.set
        }
    }

    pub(super) fn presented(&mut self) {
        for image in self.0.values_mut() {
            image.pending = None;
        }
    }
}
