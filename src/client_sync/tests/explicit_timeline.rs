//! Private linux-drm-syncobj-v1 connection. No display or primary node.
use super::*;
use crate::client_scene::SampledScene;
use smithay::backend::renderer::element::surface::SurfaceTreeSnapshot;
use smithay::{
    backend::{
        allocator::Buffer as _,
        renderer::utils::{Buffer, with_renderer_surface_state},
    },
    reexports::drm::control::{Device as _, syncobj},
};

#[test]
#[ignore = "requires a matching Vulkan DRM render node with timeline syncobj and eventfd"]
fn samples_explicit_prime_buffer() {
    if std::env::var_os("STRATA_TEST_TIMELINE_STRESS").as_deref() != Some(std::ffi::OsStr::new("1"))
    {
        return crate::vulkan::verify_timeline_client().unwrap();
    }
    // Run in one test process, not a loop launching fresh binaries. Discard
    // device-loader warm-up and track every descriptor after worker teardown.
    let mut samples = Vec::new();
    for run in 0..16 {
        crate::vulkan::verify_timeline_client().unwrap();
        if run >= 2 {
            samples.push(std::fs::read_dir("/proc/self/fd").unwrap().count());
        }
    }
    let low = samples.iter().min().unwrap();
    let high = samples.iter().max().unwrap();
    eprintln!("  timeline stress: 16 cycles, {low}..{high} open descriptors after warm-up");
    assert!(
        high - low <= 2,
        "descriptor growth after teardown: {samples:?}"
    );
}

fn point(device: &DrmDeviceFd, handle: syncobj::Handle) -> u64 {
    let mut result = [0];
    device
        .syncobj_timeline_query(&[handle], &mut result, false)
        .unwrap();
    result[0]
}

pub(crate) fn with_timeline_buffer<R>(
    server: DrmDeviceFd,
    client: DrmDeviceFd,
    layout: Dmabuf,
    consume: impl FnOnce(Buffer, Vec<[SampledScene; 2]>, Box<dyn FnOnce() + Send>) -> R,
) -> R {
    let format = layout.format();
    let size = layout.size();
    let offset = layout.offsets().next().unwrap();
    let stride = layout.strides().next().unwrap();
    assert_eq!(layout.num_planes(), 1);
    assert_eq!(format.modifier, Modifier::Linear);
    let reader = client.create_syncobj(false).unwrap();
    let observer = client.clone();
    let mut result = None;
    let mut attachment = None;
    let mut scenes = Vec::new();
    let shared = format.code == Fourcc::Xrgb8888;
    let mut consume = Some(consume);
    serve_configured(
        ImportCapabilities {
            formats: [format].into_iter().collect(),
            device: None,
            timelines: Some(server),
        },
        move |import| {
            let b = &import.buffer;
            let valid = b.format() == format
                && b.size() == size
                && b.flags().is_empty()
                && b.offsets().eq([offset])
                && b.strides().eq([stride]);
            import.finish(valid);
        },
        None,
        |state, mapped| {
            assert_eq!(point(&observer, reader), 0, "release before Vulkan read");
            if shared && mapped > 0 {
                let root = state
                    .compositor_state
                    .surfaces()
                    .find(|s| smithay::wayland::compositor::get_parent(s).is_none())
                    .unwrap();
                let tree = SurfaceTreeSnapshot::capture(root);
                let dims = (size.w, size.h);
                let capture = |scale: f64| {
                    let extent = (
                        (size.w as f64 * scale) as i32,
                        (size.h as f64 * scale) as i32,
                    );
                    let scene =
                        SampledScene::capture(root, &tree, dims.into(), extent.into(), scale)
                            .expect("eligible synchronized scene");
                    assert_eq!(scene.layers.len(), mapped);
                    scene
                };
                scenes.push([capture(1.), capture(1.5)]);
            }
            match (mapped, attachment.take()) {
                (0, None) => {} // The explicit acquire is still pending.
                (1, None) => {
                    attachment = state.compositor_state.surfaces().find_map(|s| {
                        with_renderer_surface_state(s, |data| data.buffer().cloned()).flatten()
                    });
                    assert!(attachment.is_some());
                }
                (2, Some(held)) if shared => attachment = Some(held),
                (0, Some(held)) => {
                    let final_reader = observer.clone();
                    result = Some(consume.take().expect("one sampled attachment")(
                        held,
                        std::mem::take(&mut scenes),
                        Box::new(move || {
                            assert_eq!(
                                point(&final_reader, reader),
                                0,
                                "release before the last worker's read"
                            );
                        }),
                    ));
                }
                _ => panic!("unexpected explicit attachment transition"),
            }
        },
        move |session| {
            let q = session.queue.handle();
            let dmabuf: dma::ZwpLinuxDmabufV1 = session.globals.bind(&q, 3..=3, ()).unwrap();
            let sync: manager::WpLinuxDrmSyncobjManagerV1 =
                session.globals.bind(&q, 1..=1, ()).unwrap();
            let producer = client.create_syncobj(false).unwrap();
            let import = |handle| {
                let fd = client.syncobj_to_fd(handle, false).unwrap();
                sync.import_timeline(fd.as_fd(), &q, ())
            };
            let acquire = import(producer);
            let release = import(reader);
            let params = dmabuf.create_params(&q, ());
            params.add(layout.handles().next().unwrap(), 0, offset, stride, 0, 0);
            let wire = params.create_immed(
                size.w,
                size.h,
                format.code as u32,
                params::Flags::empty(),
                &q,
                (),
            );
            params.destroy();
            let surface = session.surface();
            let binding = sync.get_surface(&surface, &q, ());
            binding.set_acquire_point(&acquire, 0, 1);
            binding.set_release_point(&release, 0, 2);
            surface.attach(Some(&wire), 0, 0);
            surface.commit();
            session.check(1, 0);
            assert_eq!(point(&client, reader), 0);
            client.syncobj_timeline_signal(&[producer], &[1]).unwrap();
            session.check(0, 1);
            assert_eq!(point(&client, reader), 0);
            let overlay = shared.then(|| {
                use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
                let sub: WlSubcompositor = session.globals.bind(&q, 1..=1, ()).unwrap();
                let child = session.surface();
                let role = sub.get_subsurface(&child, &surface, &q, ());
                let (wire, mut pixels) = session.shm_file(17, 11);
                pixels
                    .write_all(&[0, 30, 120, 128].repeat(17 * 11))
                    .unwrap();
                child.attach(Some(&wire), 0, 0);
                child.commit();
                for step in 0..16 {
                    role.set_position((step * 17) % 99 - 7, (step * 13) % 67 - 4);
                    surface.commit();
                    session.check(0, 2);
                    assert_eq!(point(&client, reader), 0);
                }
                child.attach(None, 0, 0);
                child.commit();
                (role, child, wire)
            });
            surface.attach(None, 0, 0);
            surface.commit();
            session.check(0, 0);
            // The render worker compared every pixel after submission. By
            // now both the application and GPU have released the attachment.
            assert_eq!(point(&client, reader), 2);
            if let Some((role, child, wire)) = overlay {
                role.destroy();
                child.destroy();
                wire.destroy();
            }
            binding.destroy();
            surface.destroy();
            wire.destroy();
            acquire.destroy();
            release.destroy();
            session.roundtrip();
            client.destroy_syncobj(producer).unwrap();
            client.destroy_syncobj(reader).unwrap();
        },
    );
    result.expect("missing explicit buffer read")
}
