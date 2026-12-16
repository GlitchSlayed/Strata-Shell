//! Exercise the confirmation barrier with an authenticated, real Wayland protocol client.
#[path = "../../examples/lock-output-client/client.rs"]
mod fixture;
use super::*;
use crate::frame_callbacks::FrameCallbacks;
use smithay::{
    output::{Mode, PhysicalProperties, Scale, Subpixel},
    reexports::{calloop::EventLoop, wayland_server::Display},
    utils::Transform,
};
use std::sync::mpsc;

fn monitor(state: &mut Smallvil, name: &str, x: i32, scale: f64) -> Output {
    let output = Output::new(
        name.into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Strata".into(),
            model: "Test".into(),
            serial_number: name.into(),
        },
    );
    output.create_global::<Smallvil>(&state.display_handle);
    output.change_current_state(
        Some(Mode {
            size: (800, 600).into(),
            refresh: 60000,
        }),
        Some(Transform::Normal),
        Some(Scale::Fractional(scale)),
        Some((x, 0).into()),
    );
    state.space.map_output(&output, (x, 0));
    output
}

fn with_locker(
    state: &mut Smallvil,
    event_loop: &mut EventLoop<Smallvil>,
    run: impl FnOnce(&mut Smallvil, &mut dyn FnMut(&mut Smallvil, &'static str) -> fixture::Events),
) {
    let (server, client) = UnixStream::pair().unwrap();
    state
        .display_handle
        .insert_client(
            server,
            Arc::new(ClientState {
                locker: true,
                ..Default::default()
            }),
        )
        .unwrap();
    let (commands, requests) = mpsc::channel::<&'static str>();
    let (samples, results) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut client =
            fixture::Client::new(wayland_client::Connection::from_socket(client).unwrap()).unwrap();
        for line in requests {
            client.command(line).unwrap();
            samples.send(client.events.clone()).unwrap();
        }
    });
    let mut step = |state: &mut Smallvil, line| {
        commands.send(line).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(result) = results.try_recv() {
                return result;
            }
            assert!(Instant::now() < end, "timeout at {line}");
            event_loop
                .dispatch(Duration::from_millis(2), state)
                .unwrap();
            state.display_handle.flush_clients().unwrap();
        }
    };
    run(state, &mut step);
    drop(commands);
    worker.join().unwrap();
}

#[test]
#[ignore = "requires an isolated Wayland session"]
fn independent_lock_surfaces_wait_for_every_current_output() {
    let mut event_loop = EventLoop::try_new().unwrap();
    let mut state = Smallvil::new(
        &mut event_loop,
        Display::new().unwrap(),
        true,
        "lock-outputs-test",
    );
    let primary = monitor(&mut state, "primary", 0, 1.);
    let secondary = monitor(&mut state, "secondary", -640, 1.25);
    with_locker(&mut state, &mut event_loop, |state, step| {
        let prep = |state: &mut Smallvil, output: &Output| {
            state
                .lock
                .prepare(output, false, &mut FrameCallbacks::default())
                .unwrap()
        };
        use smithay::input::pointer::CursorImageStatus;
        state.set_cursor_request(CursorImageStatus::Hidden);
        assert_eq!(step(state, "lock").locked, 0);
        assert!(state.lock.active);
        assert_eq!(state.cursor_request, CursorImageStatus::default_named());
        state.set_cursor_request(CursorImageStatus::Hidden);
        assert_eq!(state.cursor_request, CursorImageStatus::default_named());
        assert!(state.output_needs_scene_redraw(&primary));
        assert!(state.output_needs_scene_redraw(&secondary));
        let (a, _, tree) = prep(state, &primary);
        assert!(tree.is_none());
        let (b, _, tree) = prep(state, &secondary);
        assert!(tree.is_none());
        assert!(state.confirm_lock_frame(&primary, a, true));
        assert_eq!(step(state, "sync").locked, 0);
        state.configure_locker(&secondary);
        assert!(!state.confirm_lock_frame(&secondary, b, true));
        assert_eq!(step(state, "sync").locked, 0);
        let (b, _, _) = prep(state, &secondary);
        let transient = monitor(state, "transient", 800, 1.);
        assert!(state.confirm_lock_frame(&secondary, b, true));
        assert_eq!(step(state, "sync").locked, 0);
        let (departed, _, _) = prep(state, &transient);
        state.space.unmap_output(&transient);
        state.sync_lock_outputs();
        assert!(!state.confirm_lock_frame(&transient, departed, true));
        assert_eq!(step(state, "sync").locked, 1);

        let left = step(state, "map secondary");
        assert_eq!(
            (left.sizes["secondary"], left.scales["secondary"]),
            ((640, 480), 150)
        );
        let both = step(state, "map primary");
        assert_eq!(
            (both.sizes["primary"], both.scales["primary"]),
            ((800, 600), 120)
        );
        step(state, "paint primary f09320");
        step(state, "paint secondary 2299d4");
        for output in [&primary, &secondary] {
            let root = state.lock.surface(output).unwrap();
            let peer = if output == &primary {
                &secondary
            } else {
                &primary
            };
            let other = state.lock.surface(peer).unwrap();
            let mut callbacks = FrameCallbacks::default();
            let (generation, _, tree) = state.lock.prepare(output, false, &mut callbacks).unwrap();
            let tree = tree.unwrap();
            assert!(tree.contains(&root) && !tree.contains(&other));
            assert!(state.confirm_lock_frame(output, generation, true));
            assert!(callbacks.presented(state.start_time.elapsed()));
        }
        assert!(!state.output_needs_scene_redraw(&primary));
        assert!(!state.output_needs_scene_redraw(&secondary));
        // Coalesced client commits and periodic service use the same output visibility.
        state.take_client_redraw_request();
        state.offline_outputs.push(secondary.clone());
        step(state, "paint secondary 2299d4");
        assert!(state.take_client_redraw_request());
        assert!(state.output_needs_scene_redraw(&secondary));
        assert!(!state.output_needs_scene_redraw(&primary));
        let mut callbacks = FrameCallbacks::default();
        let (generation, _, _) = state.lock.prepare(&secondary, false, &mut callbacks).unwrap();
        assert!(state.confirm_lock_frame(&secondary, generation, true));
        assert!(callbacks.presented(state.start_time.elapsed()));
        state.offline_outputs.clear();
        state.shell.config.night_light.enabled = true;
        state.shell.config.night_light.scheduled = false;
        state.shell.config.night_light.kelvin = 4000;
        assert_eq!(state.refresh_night_light(), Some(4000));
        for output in [&primary, &secondary] {
            assert!(state.output_needs_scene_redraw(output));
            let (generation, update, _) = prep(state, output);
            assert!(matches!(update, LockUpdate::Full));
            assert!(state.confirm_lock_frame(output, generation, true));
        }
        state.refresh_night_light();
        assert!(!state.output_needs_scene_redraw(&primary));
        assert!(!state.output_needs_scene_redraw(&secondary));
        let both = step(state, "sync");
        assert_eq!((both.frames["primary"], both.frames["secondary"]), (1, 2));
        secondary.change_current_state(None, None, Some(Scale::Fractional(2.)), None);
        state.configure_locker(&secondary);
        assert!(state.output_needs_scene_redraw(&secondary));
        assert!(!state.output_needs_scene_redraw(&primary));
        let reconfigured = step(state, "sync");
        assert_eq!(
            (
                reconfigured.sizes["secondary"],
                reconfigured.scales["secondary"]
            ),
            ((400, 300), 240)
        );
        assert_eq!(
            (
                reconfigured.sizes["primary"],
                reconfigured.scales["primary"]
            ),
            ((800, 600), 120)
        );
        step(state, "retire secondary");
        state.poll_locker();
        let (_, update, tree) = prep(state, &secondary);
        assert!(matches!(update, LockUpdate::Full) && tree.is_none());
        assert!(
            state
                .lock
                .prepare(&primary, false, &mut FrameCallbacks::default())
                .is_none()
        );

        step(state, "remove secondary");
        step(state, "remove primary");
        assert!(state.lock.active);
        assert_eq!(step(state, "unlock").locked, 1);
        assert!(!state.lock.active);
    });
}

#[test]
#[ignore = "requires an isolated Wayland session"]
fn a_replacement_locker_waits_for_new_frames_on_both_outputs() {
    let mut event_loop = EventLoop::try_new().unwrap();
    let mut state = Smallvil::new(
        &mut event_loop,
        Display::new().unwrap(),
        true,
        "lock-recovery-test",
    );
    let primary = monitor(&mut state, "primary", 0, 1.);
    let secondary = monitor(&mut state, "secondary", 800, 1.);
    let mut previous = 0;
    with_locker(&mut state, &mut event_loop, |state, step| {
        assert_eq!(step(state, "lock").locked, 0);
        step(state, "map primary");
        step(state, "paint primary f09320");
        previous = state.lock.outputs[&primary].generation;
        assert!(state.confirm_lock_frame(&primary, previous, true));
        assert_eq!(step(state, "sync").locked, 0);
    });
    // Simulate the process supervisor's retry interval while the fixture supplies the replacement.
    state.lock.retry = Some(Instant::now() + Duration::from_secs(60));
    let end = Instant::now() + Duration::from_secs(5);
    while state.lock.owner.is_some() {
        assert!(Instant::now() < end);
        event_loop
            .dispatch(Duration::from_millis(2), &mut state)
            .unwrap();
        state.poll_locker();
    }
    assert!(state.lock.active);
    assert!(state.lock.surface(&primary).is_none());
    with_locker(&mut state, &mut event_loop, |state, step| {
        assert_eq!(step(state, "lock").locked, 0);
        assert!(!state.confirm_lock_frame(&primary, previous, true));
        let left = state.lock.outputs[&primary].generation;
        let right = state.lock.outputs[&secondary].generation;
        // The submitted black fallback protects a monitor even on a texture import failure.
        assert!(!state.confirm_lock_frame(&primary, left, false));
        assert_eq!(step(state, "sync").locked, 0);
        assert!(state.confirm_lock_frame(&secondary, right, true));
        assert_eq!(step(state, "sync").locked, 1);
        step(state, "unlock");
    });
    assert!(!state.lock.active);
}
