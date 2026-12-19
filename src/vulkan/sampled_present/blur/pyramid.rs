use super::{
    Device, Error, PanelBlur, PhysicalDevice, Pipeline, Source, TEXTURE_STRIDE, render, vk,
};

pub(super) struct Pyramid {
    // Full logical extents determine tap spacing. Allocations contain just the
    // upper rows reachable from the panel and its sampling footprint.
    sizes: Vec<vk::Extent2D>,
    levels: Vec<Source>,
    fractional: Option<Source>,
}

impl Pyramid {
    pub(super) fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        strip: vk::Extent2D,
        count: usize,
        height: i32,
    ) -> Result<Self, Error> {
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
        let fractional = if count > 1 {
            Some(allocate(levels[count - 2].extent)?)
        } else {
            None
        };
        Ok(Self {
            sizes,
            levels,
            fractional,
        })
    }

    pub(super) fn matches(&self, count: usize, height: i32) -> bool {
        self.levels.len() == count && self.sizes[0].height == height as u32
    }

    pub(super) fn pack(&self, records: &mut [u8], panel: &PanelBlur, rows: i32) {
        let (count, blend) = panel.pyramid().unwrap();
        for (i, record) in records.chunks_exact_mut(TEXTURE_STRIDE).enumerate() {
            let down = i < count;
            let dst = if down { i + 1 } else { 2 * count - 1 - i };
            let from = self.sizes[if down { dst - 1 } else { dst + 1 }];
            let to = self.sizes[dst];
            let step = if down {
                1.
            } else if dst == 0 {
                0.
            } else {
                0.5
            };
            let fraction = if i == count { blend } else { 1. };
            let radii = if dst == 0 && panel.effects.is_empty() {
                panel.radii
            } else {
                [0.; 2]
            };
            let height = if dst == 0 {
                rows as f32
            } else {
                to.height as f32
            };
            crate::vulkan::quad::pack(
                record,
                [
                    [-1., -1., 1., 1.],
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
        pipeline: &Pipeline,
        raw: &Source,
        output: &Source,
        buffer: vk::Buffer,
        start: usize,
    ) {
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
        for level in &self.levels {
            pass(input, input, level);
            input = level;
        }
        let mut spare = self.fractional.as_ref();
        for parent in self.levels.iter().rev().skip(1) {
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
