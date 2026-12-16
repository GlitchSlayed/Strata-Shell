//! Negotiate the internal composition buffer, not client protocol formats.
use super::{Error, PhysicalDevice, external_image, vk};
use smithay::backend::{
    allocator::{Fourcc, Modifier, dmabuf::Dmabuf},
    renderer::{Bind, gles::GlesRenderer},
};

/// Preserve the existing linear path when available. A non-linear choice is
/// valid only if both the producer and consumer advertise the same layout.
fn ordered(egl: &[Modifier], vulkan: impl IntoIterator<Item = Modifier>) -> Vec<Modifier> {
    let mut shared = Vec::new();
    for value in vulkan {
        if value != Modifier::Invalid && egl.contains(&value) && !shared.contains(&value) {
            shared.push(value);
        }
    }
    shared.sort_by_key(|m| *m != Modifier::Linear);
    shared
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
    let bgra = vk::Format::B8G8R8A8_UNORM;
    let mut vulkan = Vec::new();
    for caps in gpu.get_format_modifier_properties(bgra)? {
        let id = caps.drm_format_modifier;
        if (1..=4).contains(&caps.drm_format_modifier_plane_count)
            && caps
                .drm_format_modifier_tiling_features
                .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE)
            && external_image(gpu, bgra, id, vk::ImageUsageFlags::SAMPLED)?
                .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        {
            vulkan.push(Modifier::from(id));
        }
    }
    let shared = ordered(&egl, vulkan);
    if shared.is_empty() {
        return Err("no explicit ARGB8888 layout is EGL-renderable and Vulkan-sampleable".into());
    }
    Ok(shared)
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
