//! Two output clocks on one dispatch loop, with real wl_surface.frame resources.
use super::{FrameCallbacks, pacing::OutputCallbacks};
use crate::output_timing::CallbackClock;
use crate::{Smallvil, output_timing::update_nested_mode};
use smithay::{
    output::{Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::EventLoop,
        wayland_server::{Display, protocol::wl_surface::WlSurface},
    },
    wayland::compositor::{SurfaceAttributes, with_states},
};
use std::{
    os::unix::net::UnixStream,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_callback, wl_compositor, wl_registry, wl_surface},
};

struct Listener(Vec<(usize, u32)>);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Listener {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Listener: ignore wl_compositor::WlCompositor);
delegate_noop!(Listener: ignore wl_surface::WlSurface);
impl Dispatch<wl_callback::WlCallback, usize> for Listener {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        id: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { callback_data } = event {
            state.0.push((*id, callback_data));
        }
    }
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn independent_outputs_release_only_completed_markers_in_the_current_lock_epoch() {
    const MARKERS: usize = 6;
    let mut event_loop = EventLoop::try_new().unwrap();
    let mut state = Smallvil::new(
        &mut event_loop,
        Display::new().unwrap(),
        true,
        "callback-test",
    );
    let (server, client_socket) = UnixStream::pair().unwrap();
    let client = state
        .display_handle
        .insert_client(server, Arc::new(crate::state::ClientState::default()))
        .unwrap();
    let (ids_tx, ids_rx) = mpsc::channel();
    let (events_tx, events_rx) = mpsc::channel();
    let listener = std::thread::spawn(move || {
        let connection = Connection::from_socket(client_socket).unwrap();
        let (globals, mut queue) = registry_queue_init::<Listener>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let surfaces: Vec<_> = (0..2)
            .map(|output| {
                let surface = compositor.create_surface(&handle, ());
                for n in 0..MARKERS {
                    surface.frame(&handle, output * MARKERS + n);
                }
                surface.commit();
                surface
            })
            .collect();
        let mut events = Listener(Vec::new());
        queue.roundtrip(&mut events).unwrap();
        ids_tx
            .send(
                surfaces
                    .iter()
                    .map(|s| s.id().protocol_id())
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        while events.0.len() < 2 * MARKERS {
            queue.blocking_dispatch(&mut events).unwrap();
        }
        events_tx.send(events.0).unwrap();
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let ids = loop {
        if let Ok(ids) = ids_rx.try_recv() {
            break ids;
        }
        assert!(
            Instant::now() < deadline,
            "client did not commit both surfaces"
        );
        event_loop
            .dispatch(Duration::from_millis(2), &mut state)
            .unwrap();
        state.display_handle.flush_clients().unwrap();
    };
    let surfaces: Vec<WlSurface> = ids
        .iter()
        .map(|id| {
            client
                .object_from_protocol_id(&state.display_handle, *id)
                .unwrap()
        })
        .collect();
    let markers: Vec<_> = surfaces
        .iter()
        .map(|s| {
            with_states(s, |states| {
                states
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .frame_callbacks
                    .clone()
            })
        })
        .collect();
    let completed = |output: usize, n: usize| {
        FrameCallbacks(vec![(surfaces[output].clone(), markers[output][n].clone())])
    };
    let remaining = |output: usize| {
        with_states(&surfaces[output], |states| {
            states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .frame_callbacks
                .len()
        })
    };
    let make = |name: &str, rate| {
        let out = Output::new(
            name.into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: String::new(),
                model: String::new(),
                serial_number: String::new(),
            },
        );
        update_nested_mode(&out, (800, 600).into(), Some(rate));
        let clock = OutputCallbacks::new(&out);
        (out, clock)
    };
    let (slow_output, slow) = make("slow", 1000);
    let (fast_output, fast) = make("fast", 144000);
    for (index, clock) in [&slow, &fast].into_iter().enumerate() {
        clock.completed(completed(index, 0), &state, CallbackClock::Timer);
    }
    slow.completed(completed(0, 1), &state, CallbackClock::Timer);
    slow.completed(completed(0, 2), &state, CallbackClock::Timer);
    fast.completed(completed(1, 1), &state, CallbackClock::Timer);
    let until = Instant::now() + Duration::from_millis(800);
    while remaining(1) == MARKERS - 1 {
        assert!(Instant::now() < until);
        event_loop
            .dispatch(Duration::from_millis(5), &mut state)
            .unwrap();
    }
    assert_eq!((remaining(0), remaining(1)), (MARKERS - 1, MARKERS - 2));
    update_nested_mode(&slow_output, (800, 600).into(), Some(120000));
    slow.mode_changed(&state);
    while remaining(0) == MARKERS - 1 {
        assert!(
            Instant::now() < until,
            "old one-second deadline stayed armed"
        );
        event_loop
            .dispatch(Duration::from_millis(5), &mut state)
            .unwrap();
    }
    assert_eq!(
        remaining(0),
        MARKERS - 3,
        "a later commit was acknowledged without completion"
    );

    // Arm a slow release then invalidate that snapshot, as happens during lock.
    update_nested_mode(&slow_output, (800, 600).into(), Some(30000));
    slow.completed(completed(0, 3), &state, CallbackClock::Timer);
    state.lock.epoch += 1;
    let end = Instant::now() + Duration::from_millis(80);
    while Instant::now() < end {
        event_loop
            .dispatch(Duration::from_millis(5), &mut state)
            .unwrap();
    }
    assert_eq!(remaining(0), MARKERS - 3);
    slow.completed(completed(0, 3), &state, CallbackClock::Timer);
    fast.completed(completed(1, 3), &state, CallbackClock::Timer);
    // A confirmed flip consumes the queued timer boundary for its own output.
    // Keep the nominal period long enough to make timer vs flip deterministic.
    for out in [&slow_output, &fast_output] {
        update_nested_mode(out, (800, 600).into(), Some(1000));
    }
    slow.completed(completed(0, 4), &state, CallbackClock::Timer);
    fast.completed(completed(1, 4), &state, CallbackClock::Timer);
    assert_eq!((remaining(0), remaining(1)), (2, 2));
    slow.completed(completed(0, 5), &state, CallbackClock::PageFlip);
    assert_eq!((remaining(0), remaining(1)), (0, 2));
    fast.completed(completed(1, 4), &state, CallbackClock::PageFlip);
    assert_eq!(remaining(1), 1);
    fast.completed(completed(1, 5), &state, CallbackClock::Timer);
    assert_eq!(
        remaining(1),
        1,
        "an unchanged snapshot still uses the timer"
    );
    fast.completed(completed(1, 5), &state, CallbackClock::PageFlip);
    assert_eq!(remaining(1), 0);
    state.display_handle.flush_clients().unwrap();
    let events = events_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the client did not receive all completed callbacks");
    listener.join().unwrap();
    for window in 0..2 {
        assert_eq!(
            events
                .iter()
                .filter(|(id, _)| id / MARKERS == window)
                .map(|(id, _)| id % MARKERS)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5]
        );
    }
    assert_eq!(
        events.iter().find(|e| e.0 == 1).unwrap().1,
        events.iter().find(|e| e.0 == 2).unwrap().1
    );
}
