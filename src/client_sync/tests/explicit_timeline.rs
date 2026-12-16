//! Private linux-drm-syncobj-v1 connection. No display or primary node.
use super::*;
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
    crate::vulkan::verify_timeline_client().unwrap();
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
    consume: impl FnOnce(Buffer) -> R,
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
            match (mapped, attachment.take()) {
                (0, None) => {} // The explicit acquire is still pending.
                (1, None) => {
                    attachment = state.compositor_state.surfaces().find_map(|s| {
                        with_renderer_surface_state(s, |data| data.buffer().cloned()).flatten()
                    });
                    assert!(attachment.is_some());
                }
                (0, Some(held)) => {
                    result = Some(consume.take().expect("one sampled attachment")(held));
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
            surface.attach(None, 0, 0);
            surface.commit();
            session.check(0, 0);
            // The render worker compared every pixel after submission. By
            // now both the application and GPU have released the attachment.
            assert_eq!(point(&client, reader), 2);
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
