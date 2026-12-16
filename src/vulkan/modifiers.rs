//! Negotiate internal shared buffers, not client protocol formats.
use super::{Error, PhysicalDevice, external_image, vk};
use smithay::backend::{
    allocator::{
        Buffer, Fourcc, Modifier,
        dmabuf::{AsDmabuf, Dmabuf},
        gbm::{GbmBuffer, GbmDevice},
    },
    renderer::{Bind, gles::GlesRenderer},
};

/// Preserve the existing linear path when available. A non-linear choice is
/// valid only if both the producer and consumer advertise the same layout.
fn ordered(producer: &[Modifier], consumer: impl IntoIterator<Item = Modifier>) -> Vec<Modifier> {
    let mut shared = Vec::new();
    for value in consumer {
        if value != Modifier::Invalid && producer.contains(&value) && !shared.contains(&value) {
            shared.push(value);
        }
    }
    shared.sort_by_key(|m| *m != Modifier::Linear);
    shared
}

pub(super) fn allocate_stage(
    gbm: &GbmDevice<std::fs::File>,
    renderer: &mut GlesRenderer,
    extent: vk::Extent2D,
    modifier: Modifier,
) -> Result<Dmabuf, Error> {
    let bo = gbm.create_buffer_object_with_modifiers::<()>(
        extent.width,
        extent.height,
        Fourcc::Argb8888,
        [modifier].into_iter(),
    )?;
    let mut stage = GbmBuffer::from_bo(bo, false).export()?;
    if stage.format().modifier != modifier {
        return Err("GBM returned a different modifier than requested".into());
    }
    drop(renderer.bind(&mut stage)?);
    Ok(stage)
}

pub(super) fn sampled(
    gpu: &PhysicalDevice,
    renderer: &GlesRenderer,
) -> Result<Vec<Modifier>, Error> {
    let formats = <GlesRenderer as Bind<Dmabuf>>::supported_formats(renderer)
        .ok_or("EGL cannot enumerate renderable DMA-BUF layouts")?;
    let egl: Vec<_> = formats
        .iter()
        .filter(|f| f.code == Fourcc::Argb8888)
        .map(|f| f.modifier)
        .collect();
    let shared = ordered(&egl, sampled_imports(gpu)?);
    if shared.is_empty() {
        return Err("no explicit ARGB8888 layout is EGL-renderable and Vulkan-sampleable".into());
    }
    Ok(shared)
}

/// Each end imports a separate image with its own usage. Asking for the
/// combined usage could incorrectly filter valid producer/consumer pairs.
pub(super) fn fenced(gpu: &PhysicalDevice) -> Result<Vec<Modifier>, Error> {
    let targets = imports(
        gpu,
        vk::ImageUsageFlags::TRANSFER_DST,
        vk::FormatFeatureFlags::TRANSFER_DST,
    )?;
    let shared = ordered(&targets, sampled_imports(gpu)?);
    if !shared.contains(&Modifier::Linear) {
        return Err("fenced DMA-BUF check requires a linear control image".into());
    }
    Ok(shared)
}

fn sampled_imports(gpu: &PhysicalDevice) -> Result<Vec<Modifier>, Error> {
    imports(
        gpu,
        vk::ImageUsageFlags::SAMPLED,
        vk::FormatFeatureFlags::SAMPLED_IMAGE,
    )
}

fn imports(
    gpu: &PhysicalDevice,
    usage: vk::ImageUsageFlags,
    feature: vk::FormatFeatureFlags,
) -> Result<Vec<Modifier>, Error> {
    let bgra = vk::Format::B8G8R8A8_UNORM;
    let mut vulkan = Vec::new();
    for caps in gpu.get_format_modifier_properties(bgra)? {
        let id = caps.drm_format_modifier;
        if (1..=4).contains(&caps.drm_format_modifier_plane_count)
            && caps.drm_format_modifier_tiling_features.contains(feature)
            && external_image(gpu, bgra, id, usage)?
                .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        {
            vulkan.push(Modifier::from(id));
        }
    }
    Ok(vulkan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_common_explicit_layouts_with_a_stable_linear_preference() {
        let linear = Modifier::Linear;
        let implicit = Modifier::Invalid;
        let a = Modifier::from(0x0200_0000_0000_0001u64);
        let b = Modifier::from(0x0200_0000_0000_0002u64);
        let c = Modifier::from(0x0200_0000_0000_0003u64);
        let egl = [linear, b, implicit, a];
        assert_eq!(
            ordered(&egl, [a, a, c, implicit, b, linear]),
            [linear, a, b]
        );
        assert_eq!(ordered(&egl, [b, c, a]), [b, a]);
        assert!(ordered(&egl, [c, implicit]).is_empty());
        assert!(ordered(&[implicit], [linear]).is_empty());
    }
}
