//! Check the core and fractional preferences over one real client connection.
use super::*;
use smithay::wayland::fractional_scale::FractionalScaleStateUserData;
use std::sync::Mutex;
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1 as fractional_manager, wp_fractional_scale_v1 as fractional,
};

#[derive(Default)]
struct ScaleEvents(Mutex<Vec<u32>>);

impl ScaleEvents {
    fn take(&self) -> Vec<u32> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl Dispatch<wl_surface::WlSurface, Arc<ScaleEvents>> for Peer {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        event: wl_surface::Event,
        events: &Arc<ScaleEvents>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event {
            events.0.lock().unwrap().push(factor.try_into().unwrap());
        }
    }
}

delegate_noop!(Peer: ignore fractional_manager::WpFractionalScaleManagerV1);
impl Dispatch<fractional::WpFractionalScaleV1, Arc<ScaleEvents>> for Peer {
    fn event(
        _: &mut Self,
        _: &fractional::WpFractionalScaleV1,
        event: fractional::Event,
        events: &Arc<ScaleEvents>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let fractional::Event::PreferredScale { scale } = event {
            events.0.lock().unwrap().push(scale);
        }
    }
}

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn integer_and_fractional_preferences_follow_the_bound_surface_version() {
    // The first check sets the output before the client creates any surface.
    let mut changes = [1.25, 1.5, 1.0, 2.25].into_iter();
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            let Some(scale) = changes.next() else {
                assert_eq!(state.compositor_state.surfaces().len(), 0);
                return;
            };
            state.output_scale = scale;
            for surface in state.compositor_state.surfaces() {
                crate::output_scale::notify(surface, scale);
            }
            if scale == 1.5 {
                // No surface has requested a fractional object yet.
                assert_eq!(state.compositor_state.surfaces().len(), 2);
                for surface in state.compositor_state.surfaces() {
                    assert!(with_states(surface, |s| s
                        .data_map
                        .get::<FractionalScaleStateUserData>()
                        .is_none()));
                }
            }
        },
        |session| {
            session.check(0, 0);
            let q = session.queue.handle();
            let modern: wl_compositor::WlCompositor = session.globals.bind(&q, 6..=6, ()).unwrap();
            let legacy: wl_compositor::WlCompositor = session.globals.bind(&q, 5..=5, ()).unwrap();
            let modern_events = Arc::new(ScaleEvents::default());
            let legacy_events = Arc::new(ScaleEvents::default());
            let root = modern.create_surface(&q, modern_events.clone());
            let other = legacy.create_surface(&q, legacy_events.clone());
            session.roundtrip();
            assert_eq!(modern_events.take(), [2]);
            session.check(0, 0);
            let manager: fractional_manager::WpFractionalScaleManagerV1 =
                session.globals.bind(&q, 1..=1, ()).unwrap();
            let events = Arc::new(ScaleEvents::default());
            let fractional = manager.get_fractional_scale(&other, &q, events.clone());
            session.roundtrip();
            assert_eq!(events.take(), [180]);
            assert!(modern_events.take().is_empty());

            fractional.destroy();
            session.check(0, 0);
            let rebound = manager.get_fractional_scale(&other, &q, events.clone());
            session.roundtrip();
            assert_eq!(events.take(), [120]);
            assert_eq!(modern_events.take(), [1]);

            session.check(0, 0);
            session.roundtrip();
            assert_eq!(events.take(), [270]);
            assert_eq!(modern_events.take(), [3]);
            assert!(legacy_events.take().is_empty());
            rebound.destroy();
            root.destroy();
            other.destroy();
            manager.destroy();
            session.check(0, 0);
        },
    );
}

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn disconnect_removes_only_the_departing_clients_surfaces() {
    use wayland_client::Proxy;

    let (server, client) = UnixStream::pair().unwrap();
    let mut server = Some(server);
    let mut counts = [0, 3, 1, 0].into_iter();
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            if let Some(socket) = server.take() {
                state
                    .display_handle
                    .insert_client(socket, Arc::new(crate::state::ClientState::default()))
                    .unwrap();
            }
            assert_eq!(
                state.compositor_state.surfaces().len(),
                counts.next().unwrap()
            );
        },
        move |session| {
            session.check(0, 0);
            let survivor = session.surface();
            let conn = Connection::from_socket(client.try_clone().unwrap()).unwrap();
            let (globals, queue) = registry_queue_init(&conn).unwrap();
            let second = Session {
                globals,
                queue,
                conn,
                checks: session.checks.clone(),
            };
            let abandoned = second.surface();
            assert_eq!(abandoned.id().protocol_id(), survivor.id().protocol_id());
            let _other = second.surface();
            let buffer = second.shm();
            abandoned.attach(Some(&buffer), 0, 0);
            abandoned.commit();
            second.conn.flush().unwrap();
            session.check(0, 1);
            client.shutdown(std::net::Shutdown::Both).unwrap();
            session.check(0, 0);
            survivor.destroy();
            session.check(0, 0);
        },
    );
}

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn unassigned_commits_and_destruction_keep_the_scene_reusable() {
    use crate::frame_callbacks::FrameCallbacks;

    let mut captured = FrameCallbacks::default();
    let mut first_revision = None;
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, mapped| {
            let revision = *first_revision.get_or_insert(state.client_scene_revision);
            assert_eq!(state.client_scene_revision, revision);
            if mapped == 1 {
                // Simulate a marker held by a previously queued render completion.
                captured.surface_tree(state.compositor_state.surfaces().next().unwrap());
            } else if state.compositor_state.surfaces().len() == 0 {
                assert!(!captured.presented(Duration::from_millis(123)));
            }
        },
        |session| {
            let surface = session.surface();
            session.check(0, 0);
            surface.commit();
            session.check(0, 0);
            let callback = Arc::new(AtomicU32::new(0));
            surface.frame(&session.queue.handle(), callback.clone());
            surface.attach(Some(&session.shm()), 0, 0);
            surface.damage(0, 0, 4, 4);
            surface.commit();
            session.check(0, 1);
            surface.destroy();
            session.check(0, 0);
            session.roundtrip();
            assert_eq!(callback.load(Ordering::Relaxed), 0);
        },
    );
}
