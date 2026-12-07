//! Parent-owned placement is independent of synchronized client buffer state.
use super::*;
use smithay::{
    backend::renderer::element::surface::SurfaceTreeSnapshot, wayland::compositor::get_parent,
};
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn child_positions_follow_the_explicit_parent_commit_through_sync_and_acquire_barriers() {
    let mut step = 0;
    let expected = [
        ((0, 0), true),   // initial map
        ((0, 0), false),  // only the leaf and its grandparent committed
        ((0, 0), false),  // synchronized middle surface cached its commit
        ((-4, 5), true),  // apply the latched location, not the next pending request
        ((9, -3), true),  // next middle commit applies with the root
        ((9, -3), false), // desynchronized leaf committed its own state
        ((14, 2), true),  // desynchronized parent applies immediately
        ((14, 2), false), // repeated position
        ((14, 2), false), // DMA-BUF acquire blocks the parent
        ((14, 2), true),  // retire original role and attach a replacement (unapplied position)
        ((0, 0), true),   // release blocked parent, stale role cannot move the replacement
        ((-7, 4), true),  // next parent commit picks up the replacement request
        ((-7, 4), true),  // viewport-only geometry change on the mapped leaf
        ((-7, 4), false), // same viewport
        ((-7, 4), true),  // restore the buffer's original view
    ];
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
                smithay::wayland::compositor::give_role(root, "position_fixture").unwrap();
            }
            let tree = SurfaceTreeSnapshot::capture(root);
            let size = if matches!(step, 12 | 13) {
                (18, 12)
            } else {
                (12, 8)
            };
            let leaf = tree
                .destinations()
                .find(|rect| rect.size == size.into())
                .unwrap();
            assert_eq!(leaf.loc, expected[step].0.into(), "leaf location at {step}");
            assert_eq!(
                state.take_client_redraw_request(),
                expected[step].1,
                "wake at {step}"
            );
            step += 1;
        },
        |s| {
            let q = s.queue.handle();
            let subs: WlSubcompositor = s.globals.bind(&q, 1..=1, ()).unwrap();
            let root = s.surface();
            let middle = s.surface();
            let leaf = s.surface();
            let parent_role = subs.get_subsurface(&middle, &root, &q, ());
            let role = subs.get_subsurface(&leaf, &middle, &q, ());
            role.set_desync();
            leaf.attach(Some(&s.shm_size(12, 8)), 0, 0);
            leaf.commit();
            middle.attach(Some(&s.shm_size(36, 24)), 0, 0);
            middle.commit();
            root.attach(Some(&s.shm_size(96, 96)), 0, 0);
            root.commit();
            s.check(0, 3);

            role.set_position(3, 4);
            role.set_position(-4, 5);
            leaf.commit();
            root.commit();
            s.check(0, 3);
            middle.commit();
            s.check(0, 3);
            role.set_position(9, -3);
            root.commit();
            s.check(0, 3);
            middle.commit();
            root.commit();
            s.check(0, 3);

            parent_role.set_desync();
            role.set_position(14, 2);
            leaf.commit();
            s.check(0, 3);
            middle.commit();
            s.check(0, 3);
            role.set_position(14, 2);
            middle.commit();
            s.check(0, 3);

            let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ()).unwrap();
            let params = dma.create_params(&q, ());
            let (plane, mut writer) = UnixStream::pair().unwrap();
            params.add(plane.as_fd(), 0, 0, 36, 0, 0);
            params.add(plane.as_fd(), 1, 864, 36, 0, 0);
            let buffer =
                params.create_immed(36, 24, Fourcc::Nv12 as u32, params::Flags::empty(), &q, ());
            params.destroy();
            role.set_position(77, 66);
            middle.attach(Some(&buffer), 0, 0);
            middle.commit();
            s.check(1, 3);
            role.destroy();
            let replacement = subs.get_subsurface(&leaf, &middle, &q, ());
            replacement.set_position(-7, 4);
            s.check(1, 3);
            writer.write_all(&[1]).unwrap();
            s.check(0, 3);
            middle.commit();
            s.check(0, 3);

            replacement.set_desync();
            let vp: wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter =
                s.globals.bind(&q, 1..=1, ()).unwrap();
            let viewport = vp.get_viewport(&leaf, &q, ());
            for _ in 0..2 {
                viewport.set_destination(18, 12);
                leaf.commit();
                s.check(0, 3);
            }
            viewport.destroy();
            leaf.commit();
            s.check(0, 3);
        },
    );
    assert_eq!(step, expected.len());
}
