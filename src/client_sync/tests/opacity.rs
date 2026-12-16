//! Exercise double-buffered opacity without replacing or damaging the attachment.
use super::*;
use smithay::{
    backend::renderer::element::{
        Element, Kind,
        surface::{SurfaceTreeSnapshot, WaylandSurfaceRenderElement},
    },
    wayland::compositor::{get_parent, give_role},
};
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_protocols::wp::alpha_modifier::v1::client::{
    wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1, wp_alpha_modifier_v1::WpAlphaModifierV1,
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

delegate_noop!(Peer: ignore WpAlphaModifierV1);
delegate_noop!(Peer: ignore WpSinglePixelBufferManagerV1);
delegate_noop!(Peer: ignore WpAlphaModifierSurfaceV1);

#[test]
#[ignore = "uses a private Wayland runtime and GLES renderer"]
fn synchronized_opacity_wakes_only_on_visible_change_without_dirtying_texels() {
    let expected = [
        (1., true),                  // map
        (1., false),                 // parent alone cannot commit pending child state
        (1., false),                 // child committed, still waiting for parent
        (0.5, true),                 // opacity-only change
        (0.5, false),                // repeat
        (1.0_f32.next_down(), true), // not proof of opacity despite rounding
        (0., true),                  // transparent
        (0., false),                 // destroy request is itself double-buffered
        (1., true),                  // restore unmodified opacity
        (1., false),                 // pending detach remains unapplied
    ];
    let mut step = 0;
    let mut gpu = crate::presentation::test_gpu(true);
    let mut first_commit = None;
    let mut original = None;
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
            if step == 0 {
                give_role(root, "alpha_fixture").unwrap();
            }
            let tree = SurfaceTreeSnapshot::capture(root);
            let (alpha, wake) = expected[step];
            let (child, view) = tree
                .surfaces()
                .zip(tree.buffer_views())
                .find(|(s, _)| *s != root)
                .unwrap();
            assert_eq!(view.opacity, alpha, "snapshot at {step}");
            let element = with_states(child, |data| {
                WaylandSurfaceRenderElement::from_surface(
                    &mut gpu,
                    child,
                    data,
                    (0., 0.).into(),
                    1.,
                    Kind::Unspecified,
                )
                .unwrap()
                .unwrap()
            });
            assert_eq!(element.alpha(), alpha);
            assert_eq!(element.opaque_regions(1.0.into()).is_empty(), alpha != 1.);
            assert_eq!(
                element.current_commit(),
                *first_commit.get_or_insert(element.current_commit())
            );
            let first = original.get_or_insert(tree);
            assert_eq!(
                first
                    .buffer_views()
                    .find(|v| v.dimensions == (8, 8).into())
                    .unwrap()
                    .opacity,
                1.
            );
            assert_eq!(state.take_client_redraw_request(), wake, "wake at {step}");
            step += 1;
        },
        |s| {
            let q = s.queue.handle();
            let root = s.surface();
            let child = s.surface();
            let sub: WlSubcompositor = s.globals.bind(&q, 1..=1, ()).unwrap();
            let role = sub.get_subsurface(&child, &root, &q, ());
            let manager: WpAlphaModifierV1 = s.globals.bind(&q, 1..=1, ()).unwrap();
            let modifier = manager.get_surface(&child, &q, ());
            manager.destroy();
            let buffer = s.shm_file_with_format(8, 8, wl_shm::Format::Xrgb8888).0;
            child.attach(Some(&buffer), 0, 0);
            child.commit();
            root.attach(Some(&s.shm_size(32, 32)), 0, 0);
            root.commit();
            s.check(0, 2);
            modifier.set_multiplier(0x8000_0000);
            root.commit();
            s.check(0, 2);
            child.commit();
            // The following request belongs to a later child commit.
            modifier.set_multiplier(0);
            s.check(0, 2);
            root.commit();
            s.check(0, 2);
            for factor in [0x8000_0000, u32::MAX - 1, 0] {
                modifier.set_multiplier(factor);
                child.commit();
                root.commit();
                s.check(0, 2);
            }
            modifier.destroy();
            root.commit();
            s.check(0, 2);
            child.commit();
            root.commit();
            s.check(0, 2);
            // A new attachment also remains pending until the child commits.
            child.attach(None, 0, 0);
            root.commit();
            s.check(0, 2);
            role.destroy();
            child.destroy();
            root.destroy();
        },
    );
    assert_eq!(step, expected.len());
}

/// A single XRGB or protocol color with no damage or callbacks after the initial map.
/// Exercise the same snapshots in the fallback compositor and the lock renderer.
pub(crate) fn with_opacity_surface(
    solid_alpha: Option<u32>,
    mut inspect: impl FnMut(&SurfaceTreeSnapshot, f32, bool),
) {
    let expected = [(1., true), (0.5, true), (0., true), (0., false), (1., true)];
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
            let surface = state.compositor_state.surfaces().next().unwrap();
            if step == 0 {
                give_role(surface, "opacity_root_fixture").unwrap();
            }
            let tree = SurfaceTreeSnapshot::capture(surface);
            let (opacity, changed) = expected[step];
            assert_eq!(tree.buffer_views().next().unwrap().opacity, opacity);
            #[cfg(feature = "vulkan")]
            assert_eq!(
                crate::client_scene::SampledScene::capture(
                    surface,
                    &tree,
                    (16, 12).into(),
                    (16, 12).into(),
                    1.,
                )
                .is_some(),
                opacity == 1. && solid_alpha.unwrap_or(u32::MAX) == u32::MAX,
                "a translucent root cannot bypass composition"
            );
            if step != 0 {
                assert_eq!(state.take_client_redraw_request(), changed);
            }
            inspect(&tree, opacity, changed);
            step += 1;
        },
        move |s| {
            let q = s.queue.handle();
            let root = s.surface();
            let manager: WpAlphaModifierV1 = s.globals.bind(&q, 1..=1, ()).unwrap();
            let modifier = manager.get_surface(&root, &q, ());
            manager.destroy();
            let buffer = if let Some(alpha) = solid_alpha {
                let vp: WpViewporter = s.globals.bind(&q, 1..=1, ()).unwrap();
                let view = vp.get_viewport(&root, &q, ());
                view.set_destination(16, 12);
                let palette: WpSinglePixelBufferManagerV1 = s.globals.bind(&q, 1..=1, ()).unwrap();
                let factor = if alpha == 0x8000_0000 { 2 } else { 1 };
                let [r, g, b] = [224u32, 64, 32].map(|v| (v / factor) * 0x0101_0101);
                palette.create_u32_rgba_buffer(r, g, b, alpha, &q, ())
            } else {
                let (buffer, mut file) = s.shm_file_with_format(16, 12, wl_shm::Format::Xrgb8888);
                file.write_all(&0x00e04020_u32.to_ne_bytes().repeat(16 * 12))
                    .unwrap();
                buffer
            };
            root.attach(Some(&buffer), 0, 0);
            root.damage(0, 0, 16, 12);
            root.commit();
            s.check(0, 1);
            for factor in [0x8000_0000, 0, 0] {
                modifier.set_multiplier(factor);
                root.commit();
                s.check(0, 1);
            }
            modifier.destroy();
            root.commit();
            s.check(0, 1);
            root.destroy();
        },
    );
    assert_eq!(step, expected.len());
}
