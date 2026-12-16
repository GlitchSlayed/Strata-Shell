//! Negotiate internal shared buffers, not client protocol formats.
use super::{Error, PhysicalDevice, external_image, vk};
use smithay::backend::{
    allocator::{
        Buffer, Format, Fourcc, Modifier,
        dmabuf::{AsDmabuf, Dmabuf},
        format::FormatSet,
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

/// Ask for concrete client allocations on the same render node as EGL.
/// A sampleability bit alone does not check GBM plane layout, external memory
/// binding or fallback import. These small probes never access client pixels.
pub(super) fn client_formats(
    gpu: &PhysicalDevice,
    device: &smithay::reexports::ash::Device,
    renderer: &mut GlesRenderer,
    main_device: libc::dev_t,
) -> FormatSet {
    use smithay::backend::renderer::{ImportDma, Renderer};
    let probe = || -> Result<_, Error> {
        let node = gpu.render_node()?.ok_or("no Vulkan render node")?;
        if node.dev_id() != main_device {
            return Err("Vulkan and EGL render nodes differ".into());
        }
        let path = node.dev_path().ok_or("no Vulkan render path")?;
        Ok(GbmDevice::new(
            std::fs::File::options().read(true).write(true).open(path)?,
        )?)
    };
    let gbm = match probe() {
        Ok(device) => device,
        Err(error) => {
            eprintln!("No preferred client layouts; preserving EGL feedback: {error}");
            return FormatSet::default();
        }
    };
    let formats = renderer.dmabuf_formats();
    let preferred = probe_layouts(&formats, |candidate| {
        let mut check = || -> Result<(), Error> {
            let object = gbm.create_buffer_object_with_modifiers::<()>(
                256,
                256,
                candidate.code,
                [candidate.modifier].into_iter(),
            )?;
            let allocation = GbmBuffer::from_bo(object, false);
            let buffer = allocation.export()?;
            if buffer.format() != candidate || buffer.offsets().next() != Some(0) {
                return Err("unexpected layout".into());
            }
            let image = super::dmabuf::Imported::new(
                gpu,
                device,
                buffer.clone(),
                vk::ImageUsageFlags::SAMPLED,
            )?;
            if !image
                .tiling_features
                .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR)
            {
                return Err("missing linear filtering".into());
            }
            drop(renderer.import_dmabuf(&buffer, None)?);
            Ok(())
        };
        if let Err(error) = check() {
            eprintln!(
                "Not preferring client layout {:?} {:#018x}: {error}",
                candidate.code,
                u64::from(candidate.modifier)
            );
            return false;
        }
        true
    });
    if let Err(error) = renderer.cleanup_texture_cache() {
        eprintln!("Unable to retire client layout probes: {error}");
        return FormatSet::default();
    }
    eprintln!(
        "Vulkan client feedback: {} preferred sampling layouts, {} total EGL layouts",
        preferred.iter().count(),
        formats.iter().count()
    );
    preferred
}

fn probe_layouts(formats: &FormatSet, mut verify: impl FnMut(Format) -> bool) -> FormatSet {
    // Bound startup work even on drivers with a long modifier list. Anything
    // we did not test stays available in the regular fallback tranche.
    crate::client_scene::SAMPLED_PRIME_FORMATS
        .into_iter()
        .flat_map(|code| {
            formats
                .iter()
                .copied()
                .filter(move |f| f.code == code && f.modifier != Modifier::Invalid)
                .take(8)
        })
        .filter(|format| verify(*format))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_preferences_require_probed_explicit_sampling_layouts() {
        let candidates = [
            Fourcc::Xrgb8888,
            Fourcc::Argb8888,
            Fourcc::Xbgr8888,
            Fourcc::Abgr8888,
            Fourcc::Nv12,
        ];
        let all: FormatSet = candidates
            .into_iter()
            .flat_map(|code| {
                [Modifier::Invalid, Modifier::Linear]
                    .into_iter()
                    .map(move |modifier| Format { code, modifier })
            })
            .collect();
        let mut tried = Vec::new();
        let chosen = probe_layouts(&all, |f| {
            tried.push(f);
            f.code != Fourcc::Xbgr8888
        });
        assert_eq!(tried.len(), 4);
        assert!(tried.iter().all(|f| f.modifier == Modifier::Linear));
        assert_eq!(chosen.iter().count(), 3);
        assert!(
            chosen
                .iter()
                .all(|f| all.contains(f) && f.code != Fourcc::Xbgr8888)
        );
        assert_eq!(probe_layouts(&all, |_| false).iter().count(), 0);
    }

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
