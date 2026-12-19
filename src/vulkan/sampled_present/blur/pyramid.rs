use super::{
    Device, Error, PanelBlur, PhysicalDevice, Pipeline, Source, TEXTURE_STRIDE, render, vk,
};

pub(super) struct Pyramid {
    // Full logical extents determine tap spacing. Allocations contain just the
    // upper rows reachable from the panel and its sampling footprint.
    sizes: Vec<vk::Extent2D>,
    levels: Vec<Source>,
    fractional: Vec<Option<Source>>,
    pipeline: Pipeline,
}

impl Pyramid {
    pub(super) fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        strip: vk::Extent2D,
        count: usize,
        panel: &PanelBlur,
        layout: vk::DescriptorSetLayout,
    ) -> Result<Self, Error> {
        let height = panel.output_height;
        let mut full = vk::Extent2D {
            height: height as u32,
            ..strip
        };
        let mut sizes = vec![full];
        let mut levels = Vec::with_capacity(count);
        let allocate = |extent| Source::attachment(gpu, device, extent, vk::Format::R8G8B8A8_UNORM);
        for _ in 0..count {
            full = vk::Extent2D {
                width: full.width.div_ceil(2),
                height: full.height.div_ceil(2),
            };
            let rows = (u64::from(strip.height) * u64::from(full.height)).div_ceil(height as u64);
            levels.push(allocate(vk::Extent2D {
                height: rows as u32,
                ..full
            })?);
            sizes.push(full);
        }
        // The first return pass still needs its destination's original pixels.
        let fractional = levels
            .iter()
            .take(count.saturating_sub(1))
            .enumerate()
            .map(|(i, level)| {
                panel
                    .pyramid_depths()
                    .any(|depth| depth == i + 2)
                    .then(|| allocate(level.extent))
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            pipeline: Pipeline::kawase(device, vk::Format::R8G8B8A8_UNORM, layout)?,
            sizes,
            levels,
            fractional,
        })
    }

    pub(super) fn matches(&self, count: usize, panel: &PanelBlur) -> bool {
        self.levels.len() == count
            && self.sizes[0].height == panel.output_height as u32
            && panel
                .pyramid_depths()
                .all(|depth| depth < 2 || self.fractional[depth - 2].is_some())
    }

    pub(super) fn pack(
        &self,
        records: &mut [u8],
        panel: &PanelBlur,
        rows: i32,
        stage: Option<&crate::effects::PanelKawase>,
        last: bool,
    ) {
        let (count, blend) = stage
            .map(|p| (p.levels, p.blend))
            .or_else(|| panel.pyramid())
            .unwrap();
        for (i, record) in records.chunks_exact_mut(TEXTURE_STRIDE).enumerate() {
            let down = i < count;
            let dst = if count == 0 {
                0
            } else if down {
                i + 1
            } else {
                2 * count - 1 - i
            };
            let from = self.sizes[if count == 0 {
                0
            } else if down {
                dst - 1
            } else {
                dst + 1
            }];
            let to = self.sizes[dst];
            let step = if down {
                1.
            } else if dst == 0 {
                0.
            } else {
                0.5
            };
            let fraction = if i == count { blend } else { 1. };
            let radii = if dst == 0 && last {
                panel.filter_radii()
            } else {
                [0.; 2]
            };
            let mut params = [-1., 0., 0., 0.];
            let mut height = if dst == 0 {
                rows as f32
            } else {
                to.height as f32
            };
            if dst == 0
                && let Some(p) = stage
                && p.brightness >= 0.
            {
                params = [p.brightness, p.opacity, p.radii[0], p.radii[1]];
                height = panel.height as f32;
            }
            crate::vulkan::quad::pack(
                record,
                [
                    params,
                    [
                        from.width as f32 / to.width as f32,
                        from.height as f32 / to.height as f32,
                        step,
                        fraction,
                    ],
                    [to.width as f32, height, radii[0], radii[1]],
                ],
            );
        }
    }

    pub(super) fn record(
        &self,
        device: &Device,
        cmd: vk::CommandBuffer,
        count: usize,
        raw: &Source,
        output: &Source,
        buffer: vk::Buffer,
        start: usize,
    ) {
        let pipeline = &self.pipeline;
        let mut offset = start;
        let mut pass = |src: &Source, original: &Source, dst: &Source| {
            let clip = vk::Rect2D::default().extent(dst.extent);
            render(device, cmd, dst, || {
                pipeline.bind_sources(cmd, &[src.set, original.set]);
                pipeline.draw(cmd, dst.extent, clip, buffer, offset as u64, 1);
            });
            offset += TEXTURE_STRIDE;
        };
        let mut input = raw;
        let levels = &self.levels[..count];
        for level in levels {
            pass(input, input, level);
            input = level;
        }
        let mut spare = count
            .checked_sub(2)
            .map(|i| self.fractional[i].as_ref().unwrap());
        for parent in levels.iter().rev().skip(1) {
            if let Some(dst) = spare.take() {
                pass(input, parent, dst);
                input = dst;
            } else {
                pass(input, input, parent);
                input = parent;
            }
        }
        pass(input, raw, output);
    }
}
