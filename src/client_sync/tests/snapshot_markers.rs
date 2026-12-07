//! Compare collection of the same per-surface boundaries on a real, applied tree.
use super::*;
use crate::frame_callbacks::FrameCallbacks;
use smithay::backend::renderer::element::{Id, surface::SurfaceTreeSnapshot};
use smithay::desktop::utils::with_surfaces_surface_tree;
use smithay::wayland::compositor::get_parent;
use std::hint::black_box;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn collect_callbacks_from_a_mapped_snapshot() {
    const CHILDREN: usize = 144;
    const SAMPLES: usize = 80;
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
                .find(|s| get_parent(s).is_none())
                .unwrap();
            let mut elapsed = [Vec::new(), Vec::new()];
            for i in 0..SAMPLES {
                for combined in [i % 2 == 0, i % 2 != 0] {
                    let start = Instant::now();
                    let mut markers = FrameCallbacks::default();
                    let (tree, ids) = if combined {
                        let tree = markers.capture(root);
                        let ids = tree.element_ids().collect::<Vec<_>>();
                        (tree, ids)
                    } else {
                        let tree = SurfaceTreeSnapshot::capture(root);
                        markers.surface_tree(root);
                        let mut ids = Vec::new();
                        with_surfaces_surface_tree(root, |s, _| {
                            ids.push(Id::from_wayland_resource(s))
                        });
                        (tree, ids)
                    };
                    assert_eq!(ids.len(), CHILDREN + 1);
                    assert_eq!(tree.mapped_count(), ids.len());
                    drop(black_box((tree, ids, markers)));
                    elapsed[usize::from(combined)].push(start.elapsed());
                }
            }
            for (mode, mut samples) in ["separate", "combined"].into_iter().zip(elapsed) {
                samples.sort_unstable();
                println!(
                    "{mode} tree capture and callback collection median_ns={}",
                    samples[SAMPLES / 2].as_nanos()
                );
            }
            let mut markers = FrameCallbacks::default();
            let tree = markers.capture(root);
            let mut expected = Vec::new();
            with_surfaces_surface_tree(root, |s, _| expected.push(Id::from_wayland_resource(s)));
            assert!(tree.element_ids().eq(expected));
            assert!(markers.presented(Duration::from_millis(37)));
            assert!(!markers.presented(Duration::from_millis(38)));
        },
        |session| {
            let q = session.queue.handle();
            let subs: WlSubcompositor = session.globals.bind(&q, 1..=1, ()).unwrap();
            let root = session.surface();
            let buffer = session.shm();
            let mut stamps = Vec::new();
            for _ in 0..CHILDREN {
                let child = session.surface();
                subs.get_subsurface(&child, &root, &q, ());
                let stamp = Arc::new(AtomicU32::new(0));
                child.frame(&q, stamp.clone());
                child.attach(Some(&buffer), 0, 0);
                child.commit();
                stamps.push(stamp);
            }
            root.attach(Some(&buffer), 0, 0);
            root.commit();
            session.check(0, CHILDREN + 1);
            session.roundtrip();
            assert!(
                stamps
                    .iter()
                    .all(|stamp| stamp.load(Ordering::Relaxed) == 37)
            );
        },
    );
}

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn pending_child_redraw_waits_for_parent_and_buffer_readiness() {
    let mut step = 0;
    serve_configured(
        ImportCapabilities {
            formats: [Format {
                code: Fourcc::Nv12,
                modifier: Modifier::Linear,
            }]
            .into_iter()
            .collect(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            let root = state
                .compositor_state
                .surfaces()
                .find(|s| get_parent(s).is_none())
                .unwrap()
                .clone();
            if step == 0 {
                smithay::wayland::compositor::give_role(&root, "test_window").unwrap();
                state.take_client_redraw_request();
                step += 1;
                return;
            }
            // Cached callback, applied callback, blocked DMA-BUF, then ready DMA-BUF.
            assert_eq!(
                state.take_client_redraw_request(),
                matches!(step, 2 | 4),
                "step {step}"
            );
            assert!(!state.take_client_redraw_request());
            if step == 2 {
                let mut markers = FrameCallbacks::default();
                markers.capture(&root);
                assert!(markers.presented(Duration::from_millis(23)));
            }
            step += 1;
        },
        |session| {
            let q = session.queue.handle();
            let subs: WlSubcompositor = session.globals.bind(&q, 1..=1, ()).unwrap();
            let root = session.surface();
            let child = session.surface();
            subs.get_subsurface(&child, &root, &q, ());
            child.attach(Some(&session.shm()), 0, 0);
            child.commit();
            root.attach(Some(&session.shm()), 0, 0);
            root.commit();
            session.check(0, 2);

            let stamp = Arc::new(AtomicU32::new(0));
            child.frame(&q, stamp.clone());
            child.commit();
            session.check(0, 2);
            root.commit();
            session.check(0, 2);
            session.roundtrip();
            assert_eq!(stamp.load(Ordering::Relaxed), 23);

            let dma: dma::ZwpLinuxDmabufV1 = session.globals.bind(&q, 3..=3, ()).unwrap();
            let params = dma.create_params(&q, ());
            let (plane, mut writer) = UnixStream::pair().unwrap();
            params.add(plane.as_fd(), 0, 0, 4, 0, 0);
            params.add(plane.as_fd(), 1, 16, 4, 0, 0);
            let buffer =
                params.create_immed(4, 4, Fourcc::Nv12 as u32, params::Flags::empty(), &q, ());
            params.destroy();
            child.attach(Some(&buffer), 0, 0);
            child.commit();
            root.commit();
            session.check(1, 2);
            writer.write_all(&[1]).unwrap();
            session.check(0, 2);
        },
    );
    assert_eq!(step, 5);
}

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn callback_capture_waits_for_the_entire_branch_to_be_mapped() {
    let mut step = 0;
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
                .find(|s| get_parent(s).is_none())
                .unwrap();
            let mut markers = FrameCallbacks::default();
            let tree = markers.capture(root);
            let branch_visible = step == 1;
            assert_eq!(tree.mapped_count(), if branch_visible { 3 } else { 1 });
            assert_eq!(markers.presented(Duration::from_millis(53)), branch_visible);
            step += 1;
        },
        |session| {
            let q = session.queue.handle();
            let subs: WlSubcompositor = session.globals.bind(&q, 1..=1, ()).unwrap();
            let root = session.surface();
            let middle = session.surface();
            let leaf = session.surface();
            subs.get_subsurface(&middle, &root, &q, ());
            subs.get_subsurface(&leaf, &middle, &q, ());
            let stamp = Arc::new(AtomicU32::new(0));
            leaf.frame(&q, stamp.clone());
            let buffer = session.shm();
            leaf.attach(Some(&buffer), 0, 0);
            leaf.commit();
            middle.commit();
            root.attach(Some(&buffer), 0, 0);
            root.commit();
            session.check(0, 2);
            session.roundtrip();
            assert_eq!(stamp.load(Ordering::Relaxed), 0);

            middle.attach(Some(&buffer), 0, 0);
            middle.commit();
            root.commit();
            session.check(0, 3);
            session.roundtrip();
            assert_eq!(stamp.load(Ordering::Relaxed), 53);
        },
    );
    assert_eq!(step, 2);
}
