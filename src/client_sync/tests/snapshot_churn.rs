use super::*;
use smithay::{
    backend::renderer::{
        ExportMem,
        element::{
            Kind,
            surface::{SurfaceTreeSnapshot, WaylandSurfaceTexture},
        },
        gles::{GlesRenderer, GlesTexture},
    },
    utils::Rectangle,
};

const WIDTH: i32 = 640;
const HEIGHT: i32 = 360;
const STEPS: usize = 32;

fn materialize(tree: &SurfaceTreeSnapshot, gpu: &mut GlesRenderer) -> (GlesTexture, Duration) {
    let start = Instant::now();
    let elements = tree.render_elements(gpu, (0, 0).into(), 1.0.into(), 1., Kind::Unspecified);
    assert_eq!(elements.len(), 1);
    let WaylandSurfaceTexture::Texture(texture) = elements[0].texture() else {
        panic!("expected a client texture")
    };
    (texture.clone(), start.elapsed())
}

fn verify_pixels(gpu: &mut GlesRenderer, texture: &GlesTexture, step: usize) {
    let rect = Rectangle::from_size((WIDTH, HEIGHT).into());
    let map = gpu.copy_texture(texture, rect, Fourcc::Abgr8888).unwrap();
    let data = gpu.map_texture(&map).unwrap();
    assert_eq!(data.len(), (WIDTH * HEIGHT * 4) as usize);
    for (i, pixel) in data.chunks_exact(4).enumerate() {
        let expected = if i <= step {
            [238, 170, 51, 255]
        } else {
            [17, 34, 51, 255]
        };
        assert_eq!(pixel, expected, "attachment {step}, texel {i}");
    }
}

#[test]
#[ignore = "requires a private Wayland runtime directory and GLES renderer"]
fn retained_shm_textures_preserve_their_pixels_during_sparse_client_churn() {
    let mut gpu = crate::presentation::test_gpu(true);
    let mut retained = None;
    let mut deferred = None;
    let mut last_id = None;
    let mut step = 0;
    let mut timings = [Vec::new(), Vec::new(), Vec::new()];
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            let root = state.compositor_state.surfaces().next().unwrap();
            let tree = SurfaceTreeSnapshot::capture(root);
            match step % 4 {
                0 => {
                    let (texture, time) = materialize(&tree, &mut gpu);
                    verify_pixels(&mut gpu, &texture, step);
                    if let Some(id) = last_id {
                        assert_eq!(
                            texture.tex_id(),
                            id,
                            "unshared SHM storage should be reused"
                        );
                        timings[0].push(time);
                    }
                    retained = Some(texture);
                }
                1 => deferred = Some(tree),
                2 => {
                    let (texture, time) = materialize(&tree, &mut gpu);
                    timings[1].push(time);
                    let first = retained.take().unwrap();
                    verify_pixels(&mut gpu, &first, step - 2);
                    verify_pixels(&mut gpu, &texture, step);
                    let (older, time) = materialize(&deferred.take().unwrap(), &mut gpu);
                    timings[2].push(time);
                    verify_pixels(&mut gpu, &older, step - 1);
                    verify_pixels(&mut gpu, &texture, step);
                    last_id = Some(texture.tex_id());
                }
                _ => {
                    let (texture, time) = materialize(&tree, &mut gpu);
                    assert_eq!(Some(texture.tex_id()), last_id);
                    timings[0].push(time);
                    verify_pixels(&mut gpu, &texture, step);
                }
            }
            step += 1;
        },
        |s| {
            let surface = s.surface();
            let mut image = 0xff112233u32
                .to_ne_bytes()
                .repeat((WIDTH * HEIGHT) as usize);
            for step in 0..STEPS {
                image[step * 4..step * 4 + 4].copy_from_slice(&0xffeeaa33u32.to_ne_bytes());
                let (buffer, mut file) = s.shm_file(WIDTH, HEIGHT);
                file.write_all(&image).unwrap();
                surface.attach(Some(&buffer), 0, 0);
                if step == 0 {
                    surface.damage_buffer(0, 0, WIDTH, HEIGHT);
                } else {
                    surface.damage_buffer(step as i32, 0, 1, 1);
                }
                surface.commit();
                s.check(0, 1);
                buffer.destroy();
            }
        },
    );
    assert_eq!(step, STEPS);
    for (route, samples) in ["unshared", "held", "superseded"].into_iter().zip(timings) {
        eprintln!(
            "SHM preparation {route} ns: {:?}",
            samples.iter().map(Duration::as_nanos).collect::<Vec<_>>()
        );
    }
}

#[test]
#[ignore = "requires a private Wayland runtime directory and GLES renderer"]
fn unshared_shm_storage_changes_format_and_alpha_with_the_attachment() {
    use smithay::backend::renderer::Texture;
    let mut gpu = crate::presentation::test_gpu(true);
    let mut expected = [Fourcc::Argb8888, Fourcc::Xrgb8888, Fourcc::Argb8888].into_iter();
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            let root = state.compositor_state.surfaces().next().unwrap();
            let tree = SurfaceTreeSnapshot::capture(root);
            let (texture, _) = materialize(&tree, &mut gpu);
            assert_eq!(texture.format(), expected.next());
        },
        |s| {
            let surface = s.surface();
            for format in [
                wl_shm::Format::Argb8888,
                wl_shm::Format::Xrgb8888,
                wl_shm::Format::Argb8888,
            ] {
                let (buffer, _) = s.shm_file_with_format(32, 32, format);
                surface.attach(Some(&buffer), 0, 0);
                surface.damage_buffer(0, 0, 32, 32);
                surface.commit();
                s.check(0, 1);
                buffer.destroy();
            }
        },
    );
    assert!(expected.next().is_none());
}

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn growing_and_unmapping_a_tree_preserves_older_snapshots() {
    use smithay::wayland::compositor::get_parent;
    use wayland_client::protocol::wl_subcompositor::WlSubcompositor;

    let mut snapshots = Vec::new();
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            let root = state
                .compositor_state
                .surfaces()
                .find(|surface| get_parent(surface).is_none())
                .unwrap();
            snapshots.push(SurfaceTreeSnapshot::capture(root));
        },
        |session| {
            let q = session.queue.handle();
            let subs: WlSubcompositor = session.globals.bind(&q, 1..=1, ()).unwrap();
            let root = session.surface();
            let buffer = session.shm();
            let children: Vec<_> = (0..64)
                .map(|_| {
                    let child = session.surface();
                    let role = subs.get_subsurface(&child, &root, &q, ());
                    (child, role)
                })
                .collect();
            for visible in [64, 64, 1, 0, 31] {
                for (index, (child, _)) in children.iter().enumerate() {
                    child.attach((index < visible).then_some(&buffer), 0, 0);
                    child.commit();
                }
                root.attach((visible > 0).then_some(&buffer), 0, 0);
                root.commit();
                session.check(0, visible + usize::from(visible > 0));
            }
        },
    );
    let sizes: Vec<_> = snapshots
        .iter()
        .map(SurfaceTreeSnapshot::mapped_count)
        .collect();
    assert_eq!(sizes, [65, 65, 2, 0, 32]);
    assert!(snapshots[0].element_ids().eq(snapshots[1].element_ids()));
    for tree in &snapshots[2..] {
        assert!(
            tree.element_ids()
                .all(|id| snapshots[0].element_ids().any(|old| old == id))
        );
    }
}
