//! Read back both output scenes and finish real frame callbacks in opposite orders.
use super::*;
use crate::{
    client_scene::PreparedClients,
    frame_callbacks::{
        pacing::OutputCallbacks,
        visibility::{PresentedWindows, SnapshotCallbacks},
    },
    output_timing::CallbackClock,
    render_thread::Scene,
};
use smithay::backend::{
    allocator::Fourcc,
    renderer::{Bind, ExportMem, Offscreen, damage::OutputDamageTracker, gles::GlesTexture},
};
use smithay::utils::{Physical, Rectangle};

fn snapshot(state: &Smallvil, output: &Output) -> (Scene, SnapshotCallbacks) {
    let viewport = OutputViewport::mapped(state, output).unwrap();
    let stack = state
        .space
        .elements()
        .rev()
        .map(|w| (w.clone(), state.window_location(w).unwrap()))
        .collect();
    let mut callbacks = SnapshotCallbacks::default();
    let scene = Scene::snapshot(
        state,
        viewport,
        None,
        Arc::new(state.shell.config.clone()),
        stack,
        None,
        &mut callbacks,
    );
    (scene, callbacks)
}

fn draw(mut scene: Scene, expected: Rectangle<i32, Physical>, label: &str) -> PresentedWindows {
    let mut gpu = crate::presentation::test_gpu(true);
    let size = (800, 600).into();
    let mut clients = PreparedClients::default();
    scene
        .clients
        .take()
        .unwrap()
        .prepare(&mut gpu, scene.scale, None, &mut clients);
    let elements: Vec<_> = scene
        .windows
        .iter()
        .flat_map(|(window, loc)| clients.elements(window, *loc, (0, 0).into(), scene.scale))
        .collect();
    let mut tracker = OutputDamageTracker::new((800, 600), scene.scale, Transform::Flipped180);
    let mut texture: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, size).unwrap();
    let mut buffer = gpu.bind(&mut texture).unwrap();
    let rendered = tracker
        .render_output(&mut gpu, &mut buffer, 0, &elements, [0., 0., 0., 1.])
        .unwrap();
    let states = rendered.states;
    drop(buffer);
    let map = gpu
        .copy_texture(
            &texture,
            Rectangle::from_size((800, 600).into()),
            Fourcc::Abgr8888,
        )
        .unwrap();
    let bytes = gpu.map_texture(&map).unwrap();
    // The GLES stage uses the shipping flipped framebuffer transform. Normalize
    // its bottom-up readback to the top-left coordinates reported by Wayland.
    let pixels: Vec<_> = bytes
        .chunks_exact(800 * 4)
        .rev()
        .flatten()
        .copied()
        .collect();
    let bytes = &pixels;
    if let Some(dir) = std::env::var_os("STRATA_TEST_SCENE_IMAGES") {
        image::save_buffer(
            std::path::Path::new(&dir).join(format!("{label}.png")),
            bytes,
            800,
            600,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
    for (i, pixel) in bytes.chunks_exact(4).enumerate() {
        let point = ((i % 800) as i32, (i / 800) as i32);
        let color = if expected.contains(point) {
            [43, 177, 104, 255]
        } else {
            [0, 0, 0, 255]
        };
        assert_eq!(pixel, color, "{label} at {point:?}");
    }
    PresentedWindows::Composited {
        desktop: states,
        previews: Default::default(),
    }
}

#[test]
#[ignore = "requires a private Wayland desktop with an actual SHM client"]
fn parked_client_peeks_only_in_the_exposed_part_of_the_controls_output() {
    with_desktop(|state, [primary, secondary], sample| {
        sample(state, None);
        let window = state.space.elements().next().unwrap().clone();
        // The generic fixture maps both monitors; the running output session
        // explicitly designates one of them as the shell-controls display.
        state.shell_output = Some(primary.clone());
        state.shell.overview = true;
        let size = (800, 600);
        let page = state
            .shell
            .workspace_peeks(size)
            .into_iter()
            .flatten()
            .next()
            .unwrap();
        let left = page.bounds.0 < 0;
        let near = if left { 640 } else { 0 };
        let far = if left { 0 } else { 640 };
        state.set_window_position(&window, (near, 40).into());
        state.move_window_to_workspace(&window, page.index);
        state.refresh_picker(size);
        assert!(state.space.element_location(&window).is_none());
        assert!(
            state.shell.tiles.is_empty(),
            "side cards are not picker targets"
        );
        let (scene, _) = snapshot(state, &primary);
        assert_eq!(scene.tiles.len(), 1);
        assert_eq!(scene.tiles[0].window, window);
        let (other, _) = snapshot(state, &secondary);
        assert!(other.workspace_peeks == [None; 2] && other.tiles.is_empty());
        // A parked client on the other side of the same desktop, or entirely
        // on the secondary output, must not be imported for a hidden region.
        for x in [far, -500] {
            state.shell.parked[page.index][0].1 = (x, 40).into();
            let (scene, _) = snapshot(state, &primary);
            assert!(scene.tiles.is_empty());
        }
        state.shell_output = Some(secondary.clone());
        let near_secondary = if left { -160 } else { -640 };
        state.shell.parked[page.index][0].1 = (near_secondary, -80).into();
        let (swapped, _) = snapshot(state, &secondary);
        assert_eq!(
            swapped.tiles.len(),
            1,
            "project from the negative output origin"
        );
        assert_eq!(swapped.scale, 1.25);
        state.shell_output = Some(primary.clone());
        state.shell.parked[page.index][0].1 = (near, 40).into();
        state.switch_workspace(page.index);
        assert_eq!(
            state.space.element_location(&window),
            Some((near, 40).into())
        );
        assert!(state.shell.parked[page.index].is_empty());
        assert_eq!(state.shell.tiles.len(), 1);
    });
}

fn wait_frames(state: &mut Smallvil, sample: &mut Sample<'_>, count: u32) -> Client {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        let client = sample(state, Some(Request::Sync));
        if client.frames.len() >= count as usize {
            assert!(client.frames.iter().copied().eq(1..=count));
            return client;
        }
        assert!(Instant::now() < end, "callback {count} stayed pending");
    }
}

#[test]
#[ignore = "requires an isolated Wayland desktop and GLES readback"]
fn spanning_client_is_projected_and_presented_on_independent_outputs() {
    with_desktop(|state, [primary, secondary], sample| {
        sample(state, None);
        let window = state.space.elements().next().unwrap().clone();
        let mut fast_mode = primary.current_mode().unwrap();
        fast_mode.refresh = 144000;
        primary.change_current_state(Some(fast_mode), None, None, None);
        let slow = OutputCallbacks::new(&secondary);
        let fast = OutputCallbacks::new(&primary);

        state.set_window_position(&window, (-80, 40).into());
        sample(state, Some(Request::Frame(1)));
        let (a, a_callbacks) = snapshot(state, &primary);
        let (b, b_callbacks) = snapshot(state, &secondary);
        assert_eq!(a.windows[0].1, (-80, 40).into());
        assert_eq!(b.windows[0].1, (560, 160).into());
        // Changing the dispatch position after capture must not move either retained image.
        state.set_window_position(&window, (-200, 40).into());
        let primary_draw = std::thread::spawn(move || {
            draw(
                a,
                Rectangle::new((0, 40).into(), (80, 100).into()),
                "primary-seam",
            )
        });
        let secondary_draw = draw(
            b,
            Rectangle::new((700, 200).into(), (100, 125).into()),
            "secondary-seam",
        );
        let primary_draw = primary_draw.join().unwrap();
        a_callbacks.complete(Some(&primary_draw), &fast, state, CallbackClock::PageFlip);
        assert_eq!(sample(state, Some(Request::Frame(2))).frames, [1]);
        b_callbacks.complete(Some(&secondary_draw), &slow, state, CallbackClock::PageFlip);
        assert_eq!(sample(state, Some(Request::Sync)).frames, [1]);

        let (a, markers) = snapshot(state, &primary);
        assert!(a.windows.is_empty() && !markers.needs_visibility());
        draw(a, Rectangle::default(), "primary-empty");
        let (b, markers) = snapshot(state, &secondary);
        let presented = draw(
            b,
            Rectangle::new((550, 200).into(), (200, 125).into()),
            "secondary-only",
        );
        markers.complete(Some(&presented), &slow, state, CallbackClock::PageFlip);
        wait_frames(state, sample, 2);

        // The window geometry stays on the left monitor, but the popup crosses the seam.
        let popup = sample(state, Some(Request::MapPopup));
        assert_eq!(popup.popup, Some((160, 0, 160, 100)));
        sample(state, Some(Request::Frame(3)));
        let (a, markers_a) = snapshot(state, &primary);
        let (b, markers_b) = snapshot(state, &secondary);
        let shown_a = draw(
            a,
            Rectangle::new((0, 40).into(), (120, 100).into()),
            "primary-popup",
        );
        let shown_b = draw(
            b,
            Rectangle::new((550, 200).into(), (250, 125).into()),
            "secondary-popup",
        );
        markers_b.complete(Some(&shown_b), &slow, state, CallbackClock::PageFlip);
        markers_a.complete(Some(&shown_a), &fast, state, CallbackClock::PageFlip);
        assert_eq!(sample(state, Some(Request::Sync)).frames, [1, 2, 3]);
        // A callback on the root can be served by the output that displays just its popup.
        sample(state, Some(Request::Frame(4)));
        let (a, markers) = snapshot(state, &primary);
        let shown = draw(
            a,
            Rectangle::new((0, 40).into(), (120, 100).into()),
            "primary-popup-only",
        );
        markers.complete(Some(&shown), &fast, state, CallbackClock::PageFlip);
        wait_frames(state, sample, 4);

        // Two independently completed snapshots can reach the shared queue newest first.
        // Slow the second output so the timer cannot fire before we deliver its older marker.
        let mut mode = secondary.current_mode().unwrap();
        mode.refresh = 1000;
        secondary.change_current_state(Some(mode), None, None, None);
        sample(state, Some(Request::Frame(5)));
        let (_, older) = snapshot(state, &secondary);
        sample(state, Some(Request::Frame(6)));
        let (_, newer) = snapshot(state, &secondary);
        newer.complete(Some(&shown_b), &slow, state, CallbackClock::PageFlip);
        older.complete(Some(&shown_b), &slow, state, CallbackClock::PageFlip);
        assert_eq!(sample(state, Some(Request::Sync)).frames, [1, 2, 3, 4]);
        mode.refresh = 60000;
        secondary.change_current_state(Some(mode), None, None, None);
        slow.mode_changed(state);
        let released = wait_frames(state, sample, 6);
        assert_eq!(released.timestamps[4], released.timestamps[5]);
        assert!(released.timestamps[5] - released.timestamps[3] < 900);

        // Reuse the verified visibility result for identical content, as the retained
        // renderer does on callback-only commits. Alternate worker completion order.
        for tag in 7..=30 {
            sample(state, Some(Request::Frame(tag)));
            let (_, a) = snapshot(state, &primary);
            let (_, b) = snapshot(state, &secondary);
            if tag % 2 == 0 {
                a.complete(Some(&shown_a), &fast, state, CallbackClock::Timer);
                b.complete(Some(&shown_b), &slow, state, CallbackClock::Timer);
            } else {
                b.complete(Some(&shown_b), &slow, state, CallbackClock::Timer);
                a.complete(Some(&shown_a), &fast, state, CallbackClock::Timer);
            }
            let delivered = wait_frames(state, sample, tag);
            if tag == 30 {
                let periods: Vec<_> = delivered.timestamps[5..]
                    .windows(2)
                    .map(|t| t[1] - t[0])
                    .collect();
                assert!(periods.iter().all(|dt| *dt >= 6), "{periods:?}");
                println!("Spanning window callback intervals (ms) {periods:?}");
            }
        }
        // Drop the second output with a completed, unreported snapshot still in flight.
        sample(state, Some(Request::Frame(31)));
        let (_, removed) = snapshot(state, &secondary);
        state.space.unmap_output(&secondary);
        removed.complete(Some(&shown_b), &slow, state, CallbackClock::PageFlip);
        assert_eq!(sample(state, Some(Request::Sync)).frames.len(), 30);
        let (_, surviving) = snapshot(state, &primary);
        surviving.complete(Some(&shown_a), &fast, state, CallbackClock::PageFlip);
        wait_frames(state, sample, 31);
    });
}
