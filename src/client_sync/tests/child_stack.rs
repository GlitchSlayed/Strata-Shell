//! Paint order and pointer targeting use the same applied parent transaction.
use super::*;
use smithay::{
    backend::renderer::element::surface::SurfaceTreeSnapshot,
    desktop::{WindowSurfaceType, utils::under_from_surface_tree},
    wayland::compositor::get_parent,
};
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn sibling_order_is_parent_committed_for_snapshots_and_pointer_hits() {
    // Widths identify surfaces in front-to-back paint order. They overlap at (1, 1).
    let expected: &[(&[i32], bool)] = &[
        (&[30, 20, 10, 64, 96], true),
        (&[30, 20, 10, 64, 96], false), // child and grandparent alone
        (&[30, 20, 10, 64, 96], false), // parent commit cached
        (&[10, 30, 64, 20, 96], true),  // earlier parent commit, later request pending
        (&[30, 64, 20, 10, 96], true),
        (&[30, 64, 20, 10, 96], false), // canceled pair plus adjacency no-op
        (&[30, 64, 20, 10, 96], false), // parent blocked on DMA-BUF acquire
        (&[40, 30, 64, 20, 10, 96], true), // new topmost sibling during wait
        (&[10, 40, 30, 64, 20, 96], true), // same surface given a fresh role
        (&[10, 40, 20, 30, 64, 96], true), // released order excludes retired role
        (&[40, 20, 30, 64, 10, 96], true), // reorder the replacement
    ];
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
                .unwrap();
            if step == 0 {
                smithay::wayland::compositor::give_role(root, "stack_fixture").unwrap();
            }
            let tree = SurfaceTreeSnapshot::capture(root);
            let order: Vec<_> = tree.destinations().map(|r| r.size.w).collect();
            assert_eq!(order, expected[step].0, "render order at step {step}");
            for x in [1, 15, 25, 35, 50, 70] {
                let hit = under_from_surface_tree(
                    root,
                    (x as f64, 1.).into(),
                    (0, 0),
                    WindowSurfaceType::ALL,
                )
                .unwrap();
                let visible = tree
                    .surfaces()
                    .zip(&order)
                    .find(|(_, width)| x < **width)
                    .unwrap()
                    .0;
                assert_eq!(&hit.0, visible, "pointer at x={x}, step {step}");
            }
            assert_eq!(
                state.take_client_redraw_request(),
                expected[step].1,
                "redraw at step {step}"
            );
            step += 1;
        },
        |s| {
            let q = s.queue.handle();
            let subs: WlSubcompositor = s.globals.bind(&q, 1..=1, ()).unwrap();
            let root = s.surface();
            let mid = s.surface();
            let parent = subs.get_subsurface(&mid, &root, &q, ());
            let [a, b, c] = std::array::from_fn(|_| s.surface());
            let first = subs.get_subsurface(&a, &mid, &q, ());
            let second = subs.get_subsurface(&b, &mid, &q, ());
            let _third = subs.get_subsurface(&c, &mid, &q, ());
            for (surface, width) in [(&a, 10), (&b, 20), (&c, 30), (&mid, 64), (&root, 96)] {
                surface.attach(Some(&s.shm_size(width, 8)), 0, 0);
                surface.commit();
            }
            s.check(0, 5);
            first.place_above(&c);
            second.place_below(&mid);
            a.commit();
            root.commit();
            s.check(0, 5);
            mid.commit();
            s.check(0, 5);
            first.place_below(&b);
            root.commit();
            s.check(0, 5);
            mid.commit();
            root.commit();
            s.check(0, 5);
            parent.set_desync();
            first.place_above(&b);
            first.place_below(&b);
            first.place_below(&b);
            mid.commit();
            s.check(0, 5);

            let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ()).unwrap();
            let params = dma.create_params(&q, ());
            let (plane, mut writer) = UnixStream::pair().unwrap();
            params.add(plane.as_fd(), 0, 0, 64, 0, 0);
            params.add(plane.as_fd(), 1, 512, 64, 0, 0);
            let buffer =
                params.create_immed(64, 8, Fourcc::Nv12 as u32, params::Flags::empty(), &q, ());
            params.destroy();
            second.place_above(&c);
            first.place_above(&b);
            mid.attach(Some(&buffer), 0, 0);
            mid.commit();
            s.check(1, 5);
            let d = s.surface();
            let fourth = subs.get_subsurface(&d, &mid, &q, ());
            fourth.set_desync();
            d.attach(Some(&s.shm_size(40, 8)), 0, 0);
            d.commit();
            s.check(1, 6);
            first.destroy();
            let replacement = subs.get_subsurface(&a, &mid, &q, ());
            replacement.place_below(&mid);
            s.check(1, 6);
            writer.write_all(&[1]).unwrap();
            s.check(0, 6);
            mid.commit();
            s.check(0, 6);
        },
    );
    assert_eq!(step, expected.len());
}
