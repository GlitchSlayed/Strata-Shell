//! Exercise the production commit hooks over a private Wayland connection.
//! Socket-backed planes model poll readiness. This fixture never imports them into GLES.
mod child_position;
mod child_stack;
mod cursor;
mod opacity;
pub(crate) use opacity::with_opacity_surface;
mod snapshot_churn;
mod snapshot_markers;
mod surface_scale;
#[cfg(feature = "vulkan")]
mod explicit_timeline;
#[cfg(feature = "vulkan")]
pub(crate) use explicit_timeline::with_timeline_buffer;

use super::*;
use smithay::{
    backend::{
        allocator::{Format, Fourcc, Modifier},
        renderer::utils::RendererSurfaceStateUserData,
    },
    reexports::{calloop::EventLoop, wayland_server::Display},
};
use std::{
    io::{Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::wp::{
    linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1 as params, zwp_linux_dmabuf_v1 as dma},
    linux_drm_syncobj::v1::client::{
        wp_linux_drm_syncobj_manager_v1 as manager,
        wp_linux_drm_syncobj_surface_v1 as sync_surface,
        wp_linux_drm_syncobj_timeline_v1 as timeline,
    },
};

struct Peer;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Peer {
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
delegate_noop!(Peer: ignore wl_compositor::WlCompositor);
delegate_noop!(Peer: ignore wl_surface::WlSurface);
delegate_noop!(Peer: ignore wl_shm::WlShm);
delegate_noop!(Peer: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Peer: ignore wl_buffer::WlBuffer);
delegate_noop!(Peer: ignore dma::ZwpLinuxDmabufV1);
delegate_noop!(Peer: ignore params::ZwpLinuxBufferParamsV1);
delegate_noop!(Peer: ignore manager::WpLinuxDrmSyncobjManagerV1);
delegate_noop!(Peer: ignore sync_surface::WpLinuxDrmSyncobjSurfaceV1);
delegate_noop!(Peer: ignore timeline::WpLinuxDrmSyncobjTimelineV1);

type Check = ((usize, usize), mpsc::Sender<()>);

struct Session {
    globals: GlobalList,
    queue: EventQueue<Peer>,
    conn: Connection,
    checks: mpsc::Sender<Check>,
}
impl Session {
    fn roundtrip(&mut self) {
        self.queue.roundtrip(&mut Peer).unwrap();
    }
    fn check(&mut self, pending: usize, mapped: usize) {
        self.roundtrip();
        let (send, recv) = mpsc::channel();
        self.checks.send(((pending, mapped), send)).unwrap();
        recv.recv_timeout(Duration::from_secs(4))
            .expect("expected pending and mapped buffer counts");
    }
    fn surface(&self) -> wl_surface::WlSurface {
        let q = self.queue.handle();
        let comp: wl_compositor::WlCompositor = self.globals.bind(&q, 1..=5, ()).unwrap();
        comp.create_surface(&q, ())
    }
    fn rgb(
        &self,
        dma: &dma::ZwpLinuxDmabufV1,
        (w, h): (i32, i32),
        format: Fourcc,
    ) -> wl_buffer::WlBuffer {
        let fd = tempfile::tempfile().unwrap();
        fd.set_len((w * h * 4) as u64).unwrap();
        let q = self.queue.handle();
        let params = dma.create_params(&q, ());
        params.add(fd.as_fd(), 0, 0, (w * 4) as u32, 0, 0);
        let b = params.create_immed(w, h, format as u32, params::Flags::empty(), &q, ());
        params.destroy();
        b
    }
    fn shm(&self) -> wl_buffer::WlBuffer {
        self.shm_size(4, 4)
    }
    fn shm_size(&self, width: i32, height: i32) -> wl_buffer::WlBuffer {
        self.shm_file(width, height).0
    }
    fn shm_file(&self, width: i32, height: i32) -> (wl_buffer::WlBuffer, std::fs::File) {
        self.shm_file_with_format(width, height, wl_shm::Format::Argb8888)
    }
    fn shm_file_with_format(
        &self,
        width: i32,
        height: i32,
        format: wl_shm::Format,
    ) -> (wl_buffer::WlBuffer, std::fs::File) {
        let q = self.queue.handle();
        let shm: wl_shm::WlShm = self.globals.bind(&q, 1..=1, ()).unwrap();
        let pixels = tempfile::tempfile().unwrap();
        let bytes = width * height * 4;
        pixels.set_len(bytes as u64).unwrap();
        let pool = shm.create_pool(pixels.as_fd(), bytes, &q, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, format, &q, ());
        pool.destroy();
        (buffer, pixels)
    }
}

fn serve(mock_timelines: bool, run: impl FnOnce(&mut Session) + Send + 'static) {
    serve_with_validator(mock_timelines, |import| import.finish(true), run);
}

fn serve_with_validator(
    mock_timelines: bool,
    validate: impl Fn(Import) + 'static,
    run: impl FnOnce(&mut Session) + Send + 'static,
) {
    let timelines = mock_timelines
        .then(|| DrmDeviceFd::new(OwnedFd::from(tempfile::tempfile().unwrap()).into()));
    let capabilities = ImportCapabilities {
        formats: [Format {
            code: Fourcc::Nv12,
            modifier: Modifier::Linear,
        }]
        .into_iter()
        .collect(),
        device: None,
        timelines,
    };
    serve_configured(capabilities, validate, None, |_, _| {}, run);
}

fn serve_configured(
    capabilities: ImportCapabilities,
    validate: impl Fn(Import) + 'static,
    profile: Option<crate::kms::client_profile::ClientProfile>,
    mut checked: impl FnMut(&mut Smallvil, usize),
    run: impl FnOnce(&mut Session) + Send + 'static,
) {
    let mut events = EventLoop::try_new().unwrap();
    let display = Display::<Smallvil>::new().unwrap();
    let mut dh = display.handle();
    let mut state = Smallvil::new(&mut events, display, false, "test");
    state.enable_nested_cursors();
    state.kms_profile = profile;
    capabilities.advertise(&mut state, validate, Default::default());
    let (server, client) = UnixStream::pair().unwrap();
    dh.insert_client(server, Arc::new(crate::state::ClientState::default()))
        .unwrap();
    let (checks, requests) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let conn = Connection::from_socket(client).unwrap();
        let (globals, queue) = registry_queue_init(&conn).unwrap();
        run(&mut Session {
            globals,
            queue,
            conn,
            checks,
        });
    });
    let start = Instant::now();
    let mut request = None;
    while !thread.is_finished() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "private client timed out"
        );
        events
            .dispatch(Duration::from_millis(2), &mut state)
            .unwrap();
        dh.flush_clients().unwrap();
        if request.is_none() {
            request = requests.try_recv().ok();
        }
        if let Some((expected, ack)) = &request {
            let pending = state
                .client_sync
                .waiting
                .values()
                .map(|w| w.sources.len())
                .sum();
            let mapped = state
                .compositor_state
                .surfaces()
                .filter(|s| {
                    with_states(s, |data| {
                        // Check both populated and absent optional state on real surfaces.
                        for (installed, found) in [
                            (
                                data.cached_state.has::<SurfaceAttributes>(),
                                data.cached_state
                                    .get_if_present::<SurfaceAttributes>()
                                    .is_some(),
                            ),
                            (
                                data.cached_state.has::<DrmSyncobjCachedState>(),
                                data.cached_state
                                    .get_if_present::<DrmSyncobjCachedState>()
                                    .is_some(),
                            ),
                        ] {
                            assert_eq!(installed, found);
                        }
                        data.data_map
                            .get::<RendererSurfaceStateUserData>()
                            .is_some_and(|v| v.lock().unwrap().buffer().is_some())
                    })
                })
                .count();
            if *expected == (pending, mapped) {
                checked(&mut state, mapped);
                ack.send(()).unwrap();
                request = None;
            }
        }
    }
    thread.join().unwrap();
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn synchronized_siblings_keep_both_blockers_and_later_parent_commits_in_order() {
    let expected: &[&[i32]] = &[&[], &[], &[4], &[4], &[4, 12, 16, 40]];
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
            let mut widths = state
                .compositor_state
                .surfaces()
                .filter_map(|surface| {
                    with_states(surface, |states| {
                        let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
                        data.lock().unwrap().view().map(|view| view.dst.w)
                    })
                })
                .collect::<Vec<_>>();
            widths.sort_unstable();
            assert_eq!(
                widths, expected[step],
                "applied surfaces at checkpoint {step}"
            );
            step += 1;
        },
        |s| {
            use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
            let q = s.queue.handle();
            let subs: WlSubcompositor = s.globals.bind(&q, 1..=1, ()).unwrap();
            let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ()).unwrap();
            let root = s.surface();
            let attach_blocked_child = |width| {
                let child = s.surface();
                let role = subs.get_subsurface(&child, &root, &q, ());
                let (plane, writer) = UnixStream::pair().unwrap();
                let params = dma.create_params(&q, ());
                params.add(plane.as_fd(), 0, 0, width as u32, 0, 0);
                params.add(plane.as_fd(), 1, (width * 8) as u32, width as u32, 0, 0);
                let buffer = params.create_immed(
                    width,
                    8,
                    Fourcc::Nv12 as u32,
                    params::Flags::empty(),
                    &q,
                    (),
                );
                params.destroy();
                child.attach(Some(&buffer), 0, 0);
                child.commit();
                (child, role, writer)
            };
            let (_first, _first_role, mut a) = attach_blocked_child(12);
            let (_second, _second_role, mut b) = attach_blocked_child(16);
            root.attach(Some(&s.shm_size(32, 8)), 0, 0);
            root.commit();
            s.check(2, 0);
            root.attach(Some(&s.shm_size(40, 8)), 0, 0);
            root.commit();
            s.check(2, 0);
            let independent = s.surface();
            independent.attach(Some(&s.shm()), 0, 0);
            independent.commit();
            s.check(2, 1);
            b.write_all(&[1]).unwrap();
            s.check(1, 1);
            a.write_all(&[1]).unwrap();
            s.check(0, 4);
        },
    );
    assert_eq!(step, expected.len());
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn delayed_planes_gate_only_their_surface_and_destroy_removes_pending_waits() {
    serve(false, |s| {
        let q = s.queue.handle();
        assert!(
            s.globals
                .bind::<manager::WpLinuxDrmSyncobjManagerV1, _, _>(&q, 1..=1, ())
                .is_err()
        );
        let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ()).unwrap();
        let params = dma.create_params(&q, ());
        let (mut y, mut y_writer) = UnixStream::pair().unwrap();
        let (mut uv, mut uv_writer) = UnixStream::pair().unwrap();
        params.add(y.as_fd(), 0, 0, 4, 0, 0);
        params.add(uv.as_fd(), 1, 0, 4, 0, 0);
        let buffer = params.create_immed(4, 4, Fourcc::Nv12 as u32, params::Flags::empty(), &q, ());
        params.destroy();
        s.roundtrip();
        let delayed = s.surface();
        delayed.attach(Some(&buffer), 0, 0);
        delayed.commit();
        let other = s.surface();
        other.attach(Some(&s.shm()), 0, 0);
        other.commit();
        s.check(1, 1);
        y_writer.write_all(&[1]).unwrap();
        s.check(1, 1);
        uv_writer.write_all(&[1]).unwrap();
        s.check(0, 2);

        delayed.attach(None, 0, 0);
        delayed.commit();
        s.check(0, 1);
        delayed.attach(Some(&buffer), 0, 0);
        delayed.commit();
        s.check(0, 2);
        // The next attachment of the same buffer gets a fresh readiness check.
        y.read_exact(&mut [0]).unwrap();
        uv.read_exact(&mut [0]).unwrap();
        delayed.attach(Some(&buffer), 0, 0);
        delayed.commit();
        s.check(1, 2);
        delayed.destroy();
        s.check(0, 1);
    });
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn syncobj_binding_recreation_and_missing_points_follow_the_wire_protocol() {
    serve(true, |s| {
        let q = s.queue.handle();
        let m: manager::WpLinuxDrmSyncobjManagerV1 = s.globals.bind(&q, 1..=1, ()).unwrap();
        let surf = s.surface();
        let first = m.get_surface(&surf, &q, ());
        surf.commit();
        s.roundtrip();
        first.destroy();
        surf.attach(Some(&s.shm()), 0, 0);
        surf.commit();
        s.check(0, 1);
        let _recreated = m.get_surface(&surf, &q, ());
        surf.attach(Some(&s.shm()), 0, 0);
        surf.commit();
        assert!(s.queue.roundtrip(&mut Peer).is_err());
        let error = s.conn.protocol_error().unwrap();
        assert_eq!(error.object_interface, "wp_linux_drm_syncobj_surface_v1");
        assert_eq!(error.code, u32::from(sync_surface::Error::NoAcquirePoint));
    });
    serve(true, |s| {
        let q = s.queue.handle();
        let m: manager::WpLinuxDrmSyncobjManagerV1 = s.globals.bind(&q, 1..=1, ()).unwrap();
        let _timeline = m.import_timeline(tempfile::tempfile().unwrap().as_fd(), &q, ());
        assert!(s.queue.roundtrip(&mut Peer).is_err());
        assert_eq!(
            s.conn.protocol_error().unwrap().code,
            u32::from(manager::Error::InvalidTimeline)
        );
    });
}

// User data for Wayland objects can be used across client queues.
#[derive(Default)]
struct ImportCounts {
    created: std::sync::atomic::AtomicUsize,
    failed: std::sync::atomic::AtomicUsize,
}
impl Dispatch<params::ZwpLinuxBufferParamsV1, Arc<ImportCounts>> for Peer {
    fn event(
        _: &mut Self,
        _: &params::ZwpLinuxBufferParamsV1,
        event: params::Event,
        counts: &Arc<ImportCounts>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use std::sync::atomic::Ordering::Relaxed;
        match event {
            params::Event::Created { buffer } => {
                counts.created.fetch_add(1, Relaxed);
                buffer.destroy();
            }
            params::Event::Failed => {
                counts.failed.fetch_add(1, Relaxed);
            }
            _ => {}
        }
    }
    wayland_client::event_created_child!(Peer, params::ZwpLinuxBufferParamsV1, [
        params::EVT_CREATED_OPCODE => (wl_buffer::WlBuffer, ())
    ]);
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn validation_without_frames_bounds_work_and_replies_to_abandoned_requests() {
    use std::sync::atomic::Ordering::Relaxed;
    let (send, pending) = mpsc::channel();
    serve_with_validator(
        false,
        move |import| send.send(import).unwrap(),
        move |s| {
            let q = s.queue.handle();
            let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ()).unwrap();
            let counts = Arc::new(ImportCounts::default());
            let plane = tempfile::tempfile().unwrap();
            plane.set_len(64).unwrap();
            let request = || {
                let params = dma.create_params(&q, counts.clone());
                params.add(plane.as_fd(), 0, 0, 4, 0, 0);
                params.add(plane.as_fd(), 1, 0, 4, 0, 0);
                params.create(4, 4, Fourcc::Nv12 as u32, params::Flags::empty());
                params
            };
            let mut params: Vec<_> = (0..130).map(|_| request()).collect();
            s.roundtrip();
            let mut queued: Vec<_> = pending.try_iter().collect();
            assert_eq!(queued.len(), 128);
            assert_eq!(counts.failed.load(Relaxed), 2);
            queued.pop().unwrap().finish(true);
            queued.pop().unwrap().finish(false);
            drop(queued);
            s.roundtrip();
            assert_eq!(
                (counts.created.load(Relaxed), counts.failed.load(Relaxed)),
                (1, 129)
            );
            params.push(request());
            s.roundtrip();
            pending.try_recv().unwrap().finish(true);
            s.roundtrip();
            assert_eq!(
                (counts.created.load(Relaxed), counts.failed.load(Relaxed)),
                (2, 129)
            );
            for param in params {
                param.destroy();
            }
        },
    );
}

#[cfg(feature = "vulkan")]
#[test]
#[ignore = "requires an isolated Wayland runtime and a matching Vulkan DRM render node"]
fn samples_detached_prime_buffers() {
    crate::vulkan::verify_detached_clients().unwrap();
}

/// Deliver real PRIME fds via linux-dmabuf. Retain the applied attachments through
/// the consumer callback, including while the client detaches every surface.
pub(crate) fn with_client_buffers<R>(
    layouts: Vec<Dmabuf>,
    profile: Option<crate::kms::client_profile::ClientProfile>,
    validate: impl Fn(Import) + 'static,
    consume: impl FnOnce(&[smithay::backend::renderer::utils::Buffer]) -> R,
) -> R {
    use smithay::backend::{allocator::Buffer as _, renderer::utils::with_renderer_surface_state};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let formats = layouts.iter().map(|b| b.format()).collect();
    let mut held = Vec::new();
    let mut consume = Some(consume);
    let mut consumed = None;
    serve_configured(
        ImportCapabilities {
            formats,
            device: None,
            timelines: None,
        },
        validate,
        profile,
        |state, mapped| {
            if mapped == 0 {
                // Finish all TEST_ONLY requests before changing this fixture’s CRTC routing.
                drop(state.kms_profile.take());
                consumed = Some(consume.take().expect("one retired batch")(&held));
                held.clear();
            } else {
                for surface in state.compositor_state.surfaces() {
                    if let Some(Some(b)) =
                        with_renderer_surface_state(surface, |s| s.buffer().cloned())
                        && !held
                            .iter()
                            .any(|old: &smithay::backend::renderer::utils::Buffer| **old == *b)
                    {
                        held.push(b);
                    }
                }
                assert_eq!(held.len(), mapped);
            }
        },
        move |session| {
            let q = session.queue.handle();
            let dma: dma::ZwpLinuxDmabufV1 = session.globals.bind(&q, 3..=3, ()).unwrap();
            let mut windows = Vec::new();
            for buffer in layouts {
                let releases = Arc::new(AtomicUsize::new(0));
                let params = dma.create_params(&q, ());
                let modifier = u64::from(buffer.format().modifier);
                for (i, ((fd, offset), stride)) in buffer
                    .handles()
                    .zip(buffer.offsets())
                    .zip(buffer.strides())
                    .enumerate()
                {
                    params.add(
                        fd,
                        i as u32,
                        offset,
                        stride,
                        (modifier >> 32) as u32,
                        modifier as u32,
                    );
                }
                let wire = params.create_immed(
                    buffer.size().w,
                    buffer.size().h,
                    buffer.format().code as u32,
                    params::Flags::empty(),
                    &q,
                    releases.clone(),
                );
                params.destroy();
                let surface = session.surface();
                surface.attach(Some(&wire), 0, 0);
                surface.commit();
                windows.push((surface, wire, releases));
                session.check(0, windows.len());
                // A repeated state-only commit must not enqueue another KMS test.
                windows.last().unwrap().0.commit();
                session.roundtrip();
            }
            for (surface, _, _) in &windows {
                surface.attach(None, 0, 0);
                surface.commit();
            }
            session.roundtrip();
            for (_, _, releases) in &windows {
                assert_eq!(releases.load(Ordering::Relaxed), 0);
            }
            session.check(0, 0);
            session.roundtrip();
            for (surface, buffer, releases) in windows {
                assert_eq!(releases.load(Ordering::Relaxed), 1);
                buffer.destroy();
                surface.destroy();
            }
        },
    );
    consumed.expect("client detached the batch")
}
impl Dispatch<wl_buffer::WlBuffer, Arc<std::sync::atomic::AtomicUsize>> for Peer {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        count: &Arc<std::sync::atomic::AtomicUsize>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

use std::sync::atomic::{AtomicU32, Ordering};
use wayland_client::protocol::wl_callback;
impl Dispatch<wl_callback::WlCallback, Arc<AtomicU32>> for Peer {
    fn event(
        _: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        stamp: &Arc<AtomicU32>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { callback_data } = event {
            stamp.store(callback_data, Ordering::Relaxed);
        }
    }
}

#[test]
#[ignore = "uses a private Wayland runtime directory"]
fn frame_feedback_acknowledges_only_callbacks_committed_before_submission() {
    use crate::frame_callbacks::FrameCallbacks;
    let mut snapshots = Vec::new();
    let mut step = 0;
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |i| i.finish(true),
        None,
        |state, _| {
            let take = || {
                let mut callbacks = FrameCallbacks::default();
                let root = state.compositor_state.surfaces().next().unwrap();
                let tree = callbacks.capture(root);
                assert_eq!(tree.element_ids().collect::<Vec<_>>(), [
                    smithay::backend::renderer::element::Id::from_wayland_resource(root)
                ]);
                callbacks
            };
            match step {
                0 => {
                    snapshots.push(take());
                    snapshots.push(take());
                }
                1 => {
                    assert!(snapshots[0].presented(Duration::from_millis(11)));
                    assert!(!snapshots[1].presented(Duration::from_millis(22)));
                    snapshots.push(take());
                }
                2 => assert!(snapshots[2].presented(Duration::from_millis(33))),
                _ => unreachable!(),
            }
            step += 1;
        },
        |s| {
            let surface = s.surface();
            let q = s.queue.handle();
            let first = Arc::new(AtomicU32::new(0));
            let second = Arc::new(AtomicU32::new(0));
            surface.attach(Some(&s.shm()), 0, 0);
            surface.frame(&q, first.clone());
            surface.commit();
            s.check(0, 1);
            surface.frame(&q, second.clone());
            surface.commit();
            s.check(0, 1);
            s.roundtrip();
            assert_eq!(first.load(Ordering::Relaxed), 11);
            assert_eq!(second.load(Ordering::Relaxed), 0);
            s.check(0, 1);
            s.roundtrip();
            assert_eq!(second.load(Ordering::Relaxed), 33);
        },
    );
}

#[cfg(feature = "vulkan")]
#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn fullscreen_shm_filters_scaled_and_fractional_views_but_rejects_translucent_roots() {
    use crate::client_scene::SampledScene;
    use smithay::backend::renderer::element::surface::SurfaceTreeSnapshot;
    use smithay::wayland::compositor::get_parent;
    use wayland_client::protocol::{wl_output, wl_subcompositor::WlSubcompositor};
    use wayland_protocols::wp::viewporter::client::wp_viewporter;
    let mut step = 0;
    serve_configured(
        ImportCapabilities {
            formats: [Format { code: Fourcc::Xrgb8888, modifier: Modifier::Linear }]
                .into_iter().collect(),
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            let root = state.compositor_state.surfaces()
                .find(|s| get_parent(s).is_none()).unwrap();
            let tree = SurfaceTreeSnapshot::capture(root);
            let candidate = |pixels| SampledScene::capture(root, &tree, (64, 64).into(), pixels, 1.);
            let scene = candidate((64, 64).into());
            let layers = scene.as_ref().map_or(0, |scene| scene.layers.len());
            assert_eq!(layers, [1, 2, 1, 1, 1, 1, 1, 1, 0][step], "step {step}");
            if let Some(scene) = scene {
                assert_eq!(scene.layers[0].filtered(), matches!(step, 4 | 6), "step {step}");
            }
            assert!(candidate((63, 64).into()).is_none());
            let scaled = SampledScene::capture(root, &tree, (64, 64).into(), (80, 80).into(), 1.25);
            assert_eq!(scaled.as_ref().is_some_and(|s| s.layers[0].filtered()), step != 8);
            step += 1;
        },
        |s| {
            let q = s.queue.handle();
            let root = s.surface();
            let child = s.surface();
            let sub: WlSubcompositor = s.globals.bind(&q, 1..=1, ()).unwrap();
            let role = sub.get_subsurface(&child, &root, &q, ());
            let vp: wp_viewporter::WpViewporter = s.globals.bind(&q, 1..=1, ()).unwrap();
            let viewport = vp.get_viewport(&root, &q, ());
            let rgb = s.shm_file_with_format(64, 64, wl_shm::Format::Xrgb8888).0;
            let alpha = s.shm_size(64, 64);
            let overlay = s.shm();
            root.attach(Some(&rgb), 0, 0);
            root.commit();
            s.check(0, 1);
            child.attach(Some(&overlay), 0, 0);
            child.commit();
            root.commit();
            s.check(0, 2);
            role.set_position(64, 0);
            root.commit();
            s.check(0, 2);
            root.set_buffer_transform(wl_output::Transform::_90);
            root.commit();
            s.check(0, 2);
            root.set_buffer_transform(wl_output::Transform::Normal);
            viewport.set_source(0., 0., 32., 32.);
            viewport.set_destination(64, 64);
            root.commit();
            s.check(0, 2);
            let larger = s.shm_file_with_format(72, 80, wl_shm::Format::Xrgb8888).0;
            root.attach(Some(&larger), 0, 0);
            viewport.set_source(1., 2., 64., 64.);
            root.commit();
            s.check(0, 2);
            viewport.set_source(1.5, 2., 64., 64.);
            root.commit();
            s.check(0, 2);
            viewport.destroy();
            root.attach(Some(&rgb), 0, 0);
            root.commit();
            s.check(0, 2);
            root.attach(Some(&alpha), 0, 0);
            root.commit();
            s.check(0, 2);
            role.destroy();
            child.destroy();
            root.destroy();
            rgb.destroy();
            alpha.destroy();
            overlay.destroy();
            larger.destroy();
        },
    );
    assert_eq!(step, 9);
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn fullscreen_scanout_requires_an_untransformed_uncropped_opaque_attachment() {
    use crate::kms::native::Candidate;
    use wayland_client::protocol::wl_output;
    use wayland_protocols::wp::viewporter::client::wp_viewporter;
    let mut step = 0;
    let formats = [Fourcc::Xrgb8888, Fourcc::Argb8888]
        .map(|code| Format {
            code,
            modifier: Modifier::Linear,
        })
        .into_iter()
        .collect();
    serve_configured(
        ImportCapabilities {
            formats,
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, _| {
            let root = state.compositor_state.surfaces().next().unwrap();
            let valid = Candidate::surface(root, (64, 64).into(), (64, 64).into(), 1.).is_some();
            assert_eq!(valid, matches!(step, 0 | 3 | 6 | 7), "step {step}");
            assert!(Candidate::surface(root, (64, 64).into(), (63, 64).into(), 1.).is_none());
            if valid {
                assert!(Candidate::surface(root, (64, 64).into(), (64, 64).into(), 1.5).is_none());
            }
            step += 1;
        },
        |session| {
            let root = session.surface();
            let q = session.queue.handle();
            let dma: dma::ZwpLinuxDmabufV1 = session.globals.bind(&q, 3..=3, ()).unwrap();
            let vp: wp_viewporter::WpViewporter = session.globals.bind(&q, 1..=1, ()).unwrap();
            let viewport = vp.get_viewport(&root, &q, ());
            let rgb = session.rgb(&dma, (64, 64), Fourcc::Xrgb8888);
            let rgba = session.rgb(&dma, (64, 64), Fourcc::Argb8888);
            let attach = |b| {
                root.attach(Some(b), 0, 0);
                root.damage(0, 0, 64, 64);
                root.commit();
            };
            attach(&rgb);
            session.check(0, 1);
            // Eligibility follows applied mapping even when the DMA-BUF stays attached.
            root.set_buffer_transform(wl_output::Transform::_90);
            root.commit();
            session.check(0, 1);
            root.set_buffer_transform(wl_output::Transform::Normal);
            viewport.set_source(0., 0., 32., 32.);
            viewport.set_destination(64, 64);
            root.commit();
            session.check(0, 1);
            viewport.destroy();
            root.commit();
            session.check(0, 1);
            use wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1;
            let manager: WpAlphaModifierV1 = session.globals.bind(&q, 1..=1, ()).unwrap();
            let modifier = manager.get_surface(&root, &q, ());
            for factor in [0x8000_0000, u32::MAX - 1, u32::MAX] {
                modifier.set_multiplier(factor);
                root.commit();
                session.check(0, 1);
            }
            modifier.destroy();
            root.commit();
            session.check(0, 1);
            manager.destroy();
            attach(&rgba);
            session.check(0, 1);
            root.destroy();
            rgb.destroy();
            rgba.destroy();
        },
    );
    assert_eq!(step, 9);
}
delegate_noop!(Peer: ignore wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter);
delegate_noop!(Peer: ignore wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport);

delegate_noop!(Peer: ignore wayland_client::protocol::wl_subcompositor::WlSubcompositor);
delegate_noop!(Peer: ignore wayland_client::protocol::wl_subsurface::WlSubsurface);

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn overlay_candidate_respects_parent_stacking_and_the_entire_surface_tree() {
    use crate::kms::native::Candidate;
    use smithay::wayland::compositor::get_parent;
    use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
    let formats = [Fourcc::Xrgb8888, Fourcc::Argb8888]
        .map(|code| Format {
            code,
            modifier: Modifier::Linear,
        })
        .into_iter()
        .collect();
    #[derive(Debug, PartialEq)]
    enum Route {
        Compose,
        Primary,
        Overlay,
    }
    use Route::*;
    let (cases, expected) = mpsc::channel();
    serve_configured(
        ImportCapabilities {
            formats,
            device: None,
            timelines: None,
        },
        |import| import.finish(true),
        None,
        |state, mapped| {
            let (name, extent, route) = expected.try_recv().unwrap();
            let root = state
                .compositor_state
                .surfaces()
                .find(|s| get_parent(s).is_none())
                .unwrap();
            let scale = f64::from(extent) / 64.;
            let cand = Candidate::surface(root, (64, 64).into(), (extent, extent).into(), scale);
            #[cfg(feature = "vulkan")]
            let sampled = |pixels| {
                use smithay::backend::renderer::element::surface::SurfaceTreeSnapshot;
                crate::client_scene::SampledScene::capture(
                    root, &SurfaceTreeSnapshot::capture(root), (64, 64).into(), pixels, scale,
                )
            };
            #[cfg(feature = "vulkan")]
            if cand.is_some() {
                let pixels = (extent, extent).into();
                let scene = sampled(pixels);
                if route == Primary {
                    let scene = scene.expect("visible PRIME root");
                    assert_eq!(scene.output_size, pixels);
                    assert_eq!(scene.layers.len(), 1);
                    assert!(matches!(scene.layers[0].storage, crate::client_scene::LayerStorage::Prime(_)));
                } else if let Some(scene) = scene {
                    // A sampled tree must include the overlay, even when scaled.
                    assert_eq!(scene.layers.len(), 2, "{name}");
                    assert_eq!(scene.staged().count(), 0, "{name}");
                }
            }
            if mapped == 1 && extent == 80 {
                for mode in [(79, 79), (79, 80), (80, 79)] {
                    let clipped = Candidate::surface(root, (64, 64).into(), mode.into(), scale);
                    assert_eq!(clipped.is_some(), route == Primary, "{name}, mode {mode:?}");
                    #[cfg(feature = "vulkan")]
                    {
                        let scene = sampled(mode.into()).expect("clipped PRIME root");
                        assert_eq!(scene.output_size, mode.into());
                        assert_ne!(scene.output_size, (80, 80).into());
                        assert_eq!(scene.layers[0].filtered(), clipped.is_none(), "{name}");
                    }
                }
                assert!(
                    Candidate::surface(root, (64, 64).into(), (78, 80).into(), scale).is_none()
                );
            }
            let actual = match cand {
                Some(candidate) if candidate.has_overlay() => Overlay,
                Some(_) => Primary,
                None => Compose,
            };
            assert_eq!(actual, route, "{name}");
        },
        move |s| {
            let extent = std::cell::Cell::new(64);
            let check = |s: &mut Session, name, mapped, route| {
                cases.send((name, extent.get(), route)).unwrap();
                s.check(0, mapped);
            };
            let q = s.queue.handle();
            let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, 3..=3, ()).unwrap();
            let sub: WlSubcompositor = s.globals.bind(&q, 1..=1, ()).unwrap();
            let root = s.surface();
            let child = s.surface();
            let role = sub.get_subsurface(&child, &root, &q, ());
            let full = s.rgb(&dma, (64, 64), Fourcc::Xrgb8888);
            let opaque = s.rgb(&dma, (12, 8), Fourcc::Xrgb8888);
            let alpha = s.rgb(&dma, (12, 8), Fourcc::Argb8888);
            root.attach(Some(&full), 0, 0);
            child.attach(Some(&opaque), 0, 0);
            child.commit();
            root.commit();
            check(s, "opaque child", 2, Overlay);
            role.set_position(54, 0); // Two pixels extend beyond the right edge.
            root.commit();
            check(s, "cropped right edge", 2, Overlay);
            role.set_position(-5, -3);
            root.commit();
            check(s, "cropped top left corner", 2, Overlay);
            role.set_position(-12, 37);
            root.commit();
            check(s, "child touches left edge from outside", 2, Primary);
            role.set_position(60, 63);
            root.commit();
            check(s, "cropped bottom right corner", 2, Overlay);
            role.set_position(52, 56);
            role.place_below(&root);
            root.commit();
            check(s, "occluded child", 2, Primary);
            role.place_above(&root);
            root.commit();
            check(s, "raised child", 2, Overlay);
            child.attach(Some(&alpha), 0, 0);
            child.commit();
            root.commit();
            check(s, "alpha child", 2, Compose);
            child.attach(Some(&s.shm()), 0, 0);
            child.commit();
            root.commit();
            check(s, "SHM child", 2, Compose);
            child.attach(Some(&opaque), 0, 0);
            let extra = s.surface();
            let grand = sub.get_subsurface(&extra, &child, &q, ());
            child.commit();
            root.commit();
            check(s, "unmapped grandchild", 2, Overlay);
            grand.destroy();
            extra.destroy();
            let sibling = s.surface();
            let sib = sub.get_subsurface(&sibling, &root, &q, ());
            root.commit();
            check(s, "unmapped sibling", 2, Overlay);
            sib.destroy();
            sibling.destroy();
            root.commit();
            check(s, "destroyed sibling", 2, Overlay);
            // A fractional-scale client supplies a physical-size root and
            // uses a viewport to retain its logical window geometry.
            let vp: wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter =
                s.globals.bind(&q, 1..=1, ()).unwrap();
            let view = vp.get_viewport(&root, &q, ());
            extent.set(80);
            view.set_destination(64, 64);
            root.attach(Some(&s.rgb(&dma, (80, 80), Fourcc::Xrgb8888)), 0, 0);
            root.commit();
            check(s, "fractional output", 2, Overlay);
            role.set_position(53, 56);
            root.commit();
            check(s, "fractional overhang", 2, Compose);
            role.destroy();
            child.destroy();
            root.commit();
            check(s, "fullscreen root only", 1, Primary);
            // A 79-pixel input on an 80-pixel grid needs filtering, not direct scanout.
            root.attach(Some(&s.rgb(&dma, (79, 79), Fourcc::Xrgb8888)), 0, 0);
            root.commit();
            check(s, "undersized raster", 1, Compose);

            // A mapped subtree is ineligible above the root, wholly occluded
            // below it, and hidden again when its immediate parent unmaps.
            root.attach(Some(&s.rgb(&dma, (80, 80), Fourcc::Xrgb8888)), 0, 0);
            let branch = s.surface();
            let branch_role = sub.get_subsurface(&branch, &root, &q, ());
            let leaf = s.surface();
            let leaf_role = sub.get_subsurface(&leaf, &branch, &q, ());
            leaf.attach(Some(&s.shm()), 0, 0);
            leaf.commit();
            branch.attach(Some(&opaque), 0, 0);
            branch.commit();
            root.commit();
            check(s, "mapped subtree", 3, Compose);
            branch_role.place_below(&root);
            root.commit();
            check(s, "occluded subtree", 3, Primary);
            let front = s.surface();
            let _front_role = sub.get_subsurface(&front, &root, &q, ());
            front.attach(Some(&opaque), 0, 0);
            front.commit();
            root.commit();
            check(s, "overlay with occluded subtree", 4, Overlay);
            branch_role.place_above(&root);
            branch.attach(None, 0, 0);
            branch.commit();
            root.commit();
            check(s, "mapped leaf with unmapped parent", 3, Overlay);
            branch.attach(Some(&opaque), 0, 0);
            branch.commit();
            root.commit();
            check(s, "remapped branch", 4, Compose);
            leaf.attach(None, 0, 0);
            leaf.commit();
            branch.commit();
            root.commit();
            check(s, "two mapped siblings", 3, Compose); // Two mapped siblings still need composition.
            front.attach(None, 0, 0);
            front.commit();
            root.commit();
            check(s, "remaining visible sibling", 2, Overlay);

            branch_role.set_position(-101, -57);
            branch.attach(Some(&s.shm()), 0, 0);
            branch.commit();
            root.commit();
            check(s, "offscreen SHM parent", 2, Primary);
            front.attach(Some(&opaque), 0, 0);
            front.commit();
            root.commit();
            check(s, "visible sibling with offscreen SHM branch", 3, Overlay);

            leaf_role.set_position(102, 58);
            leaf.attach(Some(&opaque), 0, 0);
            leaf.commit();
            branch.commit();
            root.commit();
            check(s, "intersecting sibling and grandchild", 4, Compose);
            front.attach(None, 0, 0);
            front.commit();
            root.commit();
            check(s, "intersecting opaque grandchild", 3, Overlay);
            leaf.attach(Some(&s.shm()), 0, 0);
            leaf.commit();
            branch.commit();
            root.commit();
            check(s, "intersecting SHM grandchild", 3, Compose);
            leaf_role.set_position(-12, 0);
            branch.commit();
            root.commit();
            check(s, "mapped SHM subtree entirely outside output", 3, Primary);
            // The SHM parent has a negative origin in both cases. At 125% the
            // first position exposes one column and the second touches the edge.
            branch_role.set_position(-3, 0);
            root.commit();
            check(s, "offscreen origin with visible SHM pixels", 3, Compose);
            branch_role.set_position(-4, 0);
            root.commit();
            check(s, "SHM parent touching the output edge", 3, Primary);
        },
    );
}

delegate_noop!(Peer: ignore wayland_client::protocol::wl_region::WlRegion);

#[test]
#[ignore = "requires a private Wayland runtime directory and GLES renderer"]
fn fractional_opaque_regions_clip_and_round_inward_on_state_only_commits() {
    use smithay::backend::renderer::element::{
        Element, Kind, surface::WaylandSurfaceRenderElement,
    };
    use smithay::utils::Rectangle;
    use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

    let mut gpu = crate::presentation::test_gpu(true);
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
            let location = if step == 3 { (24., 21.) } else { (0.25, 0.75) };
            let el = with_states(surface, |data| {
                WaylandSurfaceRenderElement::from_surface(
                    &mut gpu,
                    surface,
                    data,
                    location.into(),
                    1.,
                    Kind::Unspecified,
                )
                .unwrap()
                .unwrap()
            });
            let expected: Vec<_> = match step {
                // The 4 × 4 buffer is magnified into 14 × 11 pixels. The narrow
                // island contains no opaque texel center on both axes.
                0 => vec![Rectangle::new((0, 2).into(), (2, 5).into())],
                1 => vec![],
                2 => vec![Rectangle::from_size((14, 11).into())],
                3 => vec![Rectangle::new((96, 69).into(), (1186, 874).into())],
                4 => vec![Rectangle::new((1, 0).into(), (9, 7).into())],
                _ => unreachable!(),
            };
            let mut actual = el.opaque_regions(1.25.into()).to_vec();
            actual.sort_by_key(|r| r.loc.x);
            assert_eq!(actual, expected, "step {step}");
            if step == 0 {
                // The single-logical-pixel island has no completely opaque
                // device pixels at half scale.
                assert_eq!(
                    &*el.opaque_regions(0.5.into()),
                    &[Rectangle::new((0, 1).into(), (1, 2).into())]
                );
            }
            step += 1;
        },
        |s| {
            let root = s.surface();
            let q = s.queue.handle();
            let comp: wl_compositor::WlCompositor = s.globals.bind(&q, 1..=4, ()).unwrap();
            let vp: WpViewporter = s.globals.bind(&q, 1..=1, ()).unwrap();
            let viewport = vp.get_viewport(&root, &q, ());
            viewport.set_destination(11, 9);
            let partial = comp.create_region(&q, ());
            partial.add(-3, 1, 7, 6);
            partial.add(10, 8, 1, 1);
            root.set_opaque_region(Some(&partial));
            root.attach(Some(&s.shm()), 0, 0);
            root.commit();
            s.check(0, 1);
            root.set_opaque_region(None);
            root.commit();
            s.check(0, 1);
            let whole = comp.create_region(&q, ());
            whole.add(0, 0, 11, 9);
            root.set_opaque_region(Some(&whole));
            root.commit();
            s.check(0, 1);
            // Actual Settings window at 125%. GTK rasterizes at 1.25 and
            // rounds its backing allocation up in both dimensions.
            root.attach(Some(&s.shm_size(1378, 1028)), 0, 0);
            viewport.set_destination(1102, 822);
            let window = comp.create_region(&q, ());
            window.add(76, 55, 950, 700);
            root.set_opaque_region(Some(&window));
            root.commit();
            s.check(0, 1);
            // A view cropped inside a texture samples texels outside its edges.
            root.attach(Some(&s.shm()), 0, 0);
            viewport.set_source(0.25, 0.5, 3.25, 3.0);
            viewport.set_destination(11, 9);
            root.set_opaque_region(Some(&whole));
            root.commit();
            s.check(0, 1);
        },
    );
    assert_eq!(step, 5);
}

#[test]
#[ignore = "requires a private Wayland runtime directory and GLES renderer"]
fn desktop_damage_covers_neighboring_samples_only_on_resampled_surfaces() {
    use smithay::backend::renderer::element::{
        Element, Kind, surface::WaylandSurfaceRenderElement,
    };
    use smithay::utils::Rectangle;
    use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

    let mut gpu = crate::presentation::test_gpu(true);
    let mut previous = None;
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
            let element = with_states(surface, |data| {
                WaylandSurfaceRenderElement::from_surface(
                    &mut gpu,
                    surface,
                    data,
                    (0., 0.).into(),
                    1.,
                    Kind::Unspecified,
                )
                .unwrap()
                .unwrap()
            });
            assert!(
                element
                    .damage_since(1.25.into(), Some(element.current_commit()))
                    .is_empty()
            );
            if step == 1 {
                assert_eq!(
                    &*element.damage_since(1.0.into(), previous),
                    &[Rectangle::new((8, 8).into(), (4, 4).into())]
                );
                // At 125%, centers at 9.5 and 15.5 both sample changed texels.
                let footprint = Rectangle::new((9, 9).into(), (7, 7).into());
                let dirty = element.damage_since(1.25.into(), previous);
                assert_eq!(dirty.len(), 1);
                assert!(dirty[0].contains_rect(footprint));
                assert!(dirty[0].size.w < 40 && dirty[0].size.h < 40);
            }
            if step == 3 {
                assert_eq!(
                    &*element.damage_since(1.0.into(), previous),
                    &[Rectangle::new((20, 8).into(), (4, 4).into())]
                );
            }
            if step == 4 {
                assert!(element.damage_since(1.25.into(), previous).is_empty());
            }
            if matches!(step, 2 | 3 | 5) {
                let geometry = element.geometry(1.25.into());
                assert_eq!(
                    &*element.damage_since(1.25.into(), previous),
                    &[Rectangle::from_size(geometry.size)]
                );
            }
            previous = Some(element.current_commit());
            step += 1;
        },
        |s| {
            let surface = s.surface();
            let queue = s.queue.handle();
            let viewporter: WpViewporter = s.globals.bind(&queue, 1..=1, ()).unwrap();
            let viewport = viewporter.get_viewport(&surface, &queue, ());
            for (step, (origin, size)) in [(0, 32), (8, 4), (8, 4), (8, 4), (4, 4), (11, 2)]
                .into_iter()
                .enumerate()
            {
                if step == 2 {
                    viewport.set_source(0.25, 0.5, 30.0, 30.0);
                    viewport.set_destination(30, 30);
                }
                if step == 3 {
                    viewport.set_source(-1., -1., -1., -1.);
                    viewport.set_destination(-1, -1);
                    surface
                        .set_buffer_transform(wayland_client::protocol::wl_output::Transform::_90);
                }
                if step == 4 {
                    surface.set_buffer_transform(
                        wayland_client::protocol::wl_output::Transform::Normal,
                    );
                    viewport.set_source(12.25, 12.25, 12., 12.);
                    viewport.set_destination(12, 12);
                }
                surface.attach(Some(&s.shm_size(32, 32)), 0, 0);
                surface.damage_buffer(origin, origin, size, size);
                surface.commit();
                s.check(0, 1);
            }
        },
    );
    assert_eq!(step, 6);
}

#[test]
#[ignore = "requires a private Wayland runtime directory and GLES renderer"]
fn asymmetric_viewport_crops_and_surface_damage_follow_all_transforms() {
    use smithay::backend::renderer::element::{
        Element, Kind, surface::{SurfaceTreeSnapshot, WaylandSurfaceRenderElement},
    };
    use smithay::utils::Rectangle;
    use wayland_client::protocol::wl_output::Transform::*;
    use wayland_protocols::wp::viewporter::client::wp_viewporter;

    // An oriented crop at (7,11) / 31×27 in a raw 53×59 buffer. The
    // asymmetric margins distinguish both inverse and reflected rotations.
    let expected = [
        (7, 11, 31, 27), (11, 21, 27, 31), (15, 21, 31, 27), (15, 7, 27, 31),
        (15, 11, 31, 27), (11, 7, 27, 31), (7, 21, 31, 27), (15, 21, 27, 31),
    ];
    let mut gpu = crate::presentation::test_gpu(true);
    let mut previous = None;
    let mut step = 0;
    serve_configured(
        ImportCapabilities { formats: Default::default(), device: None, timelines: None },
        |import| import.finish(true),
        None,
        |state, _| {
            let root = state.compositor_state.surfaces().next().unwrap();
            let element = with_states(root, |data| {
                WaylandSurfaceRenderElement::from_surface(
                    &mut gpu, root, data, (0., 0.).into(), 1., Kind::Unspecified,
                ).unwrap().unwrap()
            });
            let tree = SurfaceTreeSnapshot::capture(root);
            let (x, y, w, h) = expected[step / 2];
            let raw = Rectangle::new((x, y).into(), (w, h).into()).to_f64();
            assert_eq!(element.src(), raw, "GLES step {step}");
            assert_eq!(tree.buffer_views().next().unwrap().source, raw, "snapshot step {step}");
            if step % 2 == 1 {
                let changed = Rectangle::new((3, 5).into(), (7, 9).into());
                assert_eq!(&*element.damage_since(1.0.into(), previous), &[changed], "step {step}");
            }
            previous = Some(element.current_commit());
            step += 1;
        },
        |s| {
            let q = s.queue.handle();
            let manager: wp_viewporter::WpViewporter = s.globals.bind(&q, 1..=1, ()).unwrap();
            let surface = s.surface();
            let view = manager.get_viewport(&surface, &q, ());
            view.set_source(7., 11., 31., 27.);
            view.set_destination(31, 27);
            for transform in [Normal, _90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270] {
                surface.set_buffer_transform(transform);
                surface.attach(Some(&s.shm_size(53, 59)), 0, 0);
                surface.damage_buffer(0, 0, 53, 59);
                surface.commit();
                s.check(0, 1);
                surface.damage(3, 5, 7, 9);
                surface.commit();
                s.check(0, 1);
            }
        },
    );
    assert_eq!(step, 16);
}

#[test]
#[ignore = "requires a private Wayland runtime directory and GLES renderer"]
fn one_to_one_client_damage_follows_all_buffer_transforms() {
    use smithay::backend::renderer::element::{
        Element, Kind, surface::WaylandSurfaceRenderElement,
    };
    use smithay::utils::Rectangle;
    use wayland_client::protocol::wl_output::Transform;

    let mut gpu = crate::presentation::test_gpu(true);
    let mut previous = None;
    let mut cases = [
        (7, 11, 3, 5),
        (16, 7, 5, 3),
        (22, 16, 3, 5),
        (11, 22, 5, 3),
        (22, 11, 3, 5),
        (11, 7, 5, 3),
        (7, 16, 3, 5),
        (16, 22, 5, 3),
    ]
    .into_iter();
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
            let element = with_states(surface, |data| {
                WaylandSurfaceRenderElement::from_surface(
                    &mut gpu,
                    surface,
                    data,
                    (0., 0.).into(),
                    1.,
                    Kind::Unspecified,
                )
                .unwrap()
                .unwrap()
            });
            let expected = if previous.is_some() {
                let (x, y, w, h) = cases.next().unwrap();
                Rectangle::new((x, y).into(), (w, h).into())
            } else {
                Rectangle::from_size((32, 32).into())
            };
            assert_eq!(&*element.damage_since(1.0.into(), previous), &[expected]);
            previous = Some(element.current_commit());
        },
        |s| {
            let surface = s.surface();
            surface.attach(Some(&s.shm_size(32, 32)), 0, 0);
            surface.damage_buffer(0, 0, 32, 32);
            surface.commit();
            s.check(0, 1);
            for transform in [
                Transform::Normal,
                Transform::_90,
                Transform::_180,
                Transform::_270,
                Transform::Flipped,
                Transform::Flipped90,
                Transform::Flipped180,
                Transform::Flipped270,
            ] {
                surface.set_buffer_transform(transform);
                surface.attach(Some(&s.shm_size(32, 32)), 0, 0);
                surface.damage_buffer(7, 11, 3, 5);
                surface.commit();
                s.check(0, 1);
            }
        },
    );
    assert!(cases.next().is_none());
}

#[test]
#[ignore = "requires a private Wayland runtime directory and GLES renderer"]
fn two_surface_tree_snapshots_survive_replacement_and_destruction() {
    use smithay::{
        backend::renderer::{
            ExportMem,
            element::{
                Element, Kind,
                surface::{SurfaceTreeSnapshot, WaylandSurfaceTexture},
            },
        },
        utils::{Rectangle, Transform},
        wayland::compositor::get_parent,
    };
    use wayland_client::protocol::{wl_output, wl_subcompositor::WlSubcompositor};

    let mut gpu = crate::presentation::test_gpu(true);
    let mut trees = Vec::new();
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
            if step < 2 {
                let root = state
                    .compositor_state
                    .surfaces()
                    .find(|s| get_parent(s).is_none())
                    .unwrap();
                trees.push(SurfaceTreeSnapshot::capture(root));
            }
            if step > 0 {
                // Materialize newer, older, newer again on the same context.
                for version in [1, 0, 1] {
                    let elements = trees[version].render_elements(
                        &mut gpu,
                        (10, 20).into(),
                        1.0.into(),
                        1.,
                        Kind::Unspecified,
                    );
                    let expected = if version == 0 {
                        vec![
                            ((13, 21), (4, 4), 0xff00ff00u32),
                            ((10, 20), (8, 4), 0xffff0000),
                        ]
                    } else {
                        vec![((10, 20), (4, 8), 0xff0000ff)]
                    };
                    assert_eq!(elements.len(), expected.len());
                    for (element, (pos, size, argb)) in elements.iter().zip(expected) {
                        let geometry = element.geometry(1.0.into());
                        assert_eq!(geometry, Rectangle::new(pos.into(), size.into()));
                        assert_eq!(
                            element.transform(),
                            if version == 1 {
                                Transform::_90
                            } else {
                                Transform::Normal
                            }
                        );
                        let WaylandSurfaceTexture::Texture(tex) = element.texture() else {
                            panic!("expected SHM texture")
                        };
                        let rect = Rectangle::from_size(
                            element.buffer_size().to_buffer(1, element.transform()),
                        );
                        let map = gpu.copy_texture(tex, rect, Fourcc::Abgr8888).unwrap();
                        let [a, r, g, b] = argb.to_be_bytes();
                        assert!(
                            gpu.map_texture(&map)
                                .unwrap()
                                .chunks_exact(4)
                                .all(|p| p == [r, g, b, a])
                        );
                    }
                }
            }
            step += 1;
        },
        |s| {
            let root = s.surface();
            let child = s.surface();
            let q = s.queue.handle();
            let sub: WlSubcompositor = s.globals.bind(&q, 1..=1, ()).unwrap();
            let role = sub.get_subsurface(&child, &root, &q, ());
            let solid = |width, height, argb: u32| {
                let (buffer, mut file) = s.shm_file(width, height);
                file.write_all(&argb.to_ne_bytes().repeat((width * height) as usize))
                    .unwrap();
                buffer
            };
            let red = solid(8, 4, 0xffff0000);
            let green = solid(4, 4, 0xff00ff00);
            let blue = solid(8, 4, 0xff0000ff);
            role.set_position(3, 1);
            child.attach(Some(&green), 0, 0);
            child.damage_buffer(0, 0, 4, 4);
            child.commit();
            root.attach(Some(&red), 0, 0);
            root.damage_buffer(0, 0, 8, 4);
            root.commit();
            s.check(0, 2);
            role.destroy();
            child.destroy();
            root.set_buffer_transform(wl_output::Transform::_90);
            root.attach(Some(&blue), 0, 0);
            root.damage_buffer(0, 0, 8, 4);
            root.commit();
            red.destroy();
            green.destroy();
            s.check(0, 1);
            root.destroy();
            blue.destroy();
            s.check(0, 0);
        },
    );
    assert_eq!(step, 3);
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn scale_transform_and_damage_apply_without_reattaching_a_buffer() {
    use smithay::utils::{Rectangle, Transform};
    use wayland_client::protocol::wl_output;

    let mut previous = None;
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
            let root = state.compositor_state.surfaces().next().unwrap();
            with_states(root, |states| {
                let data = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()
                    .unwrap()
                    .lock()
                    .unwrap();
                let expected_scale = if step == 0 { 1 } else { 2 };
                assert_eq!(data.buffer_scale(), expected_scale);
                assert_eq!(
                    data.buffer_transform(),
                    if step == 1 {
                        Transform::_90
                    } else {
                        Transform::Normal
                    }
                );
                let size = match step {
                    0 => (32, 16),
                    1 => (8, 16),
                    _ => (16, 8),
                };
                assert_eq!(data.surface_size(), Some(size.into()));
                let rect = match step {
                    0 => Some((0, 0, 32, 16)),
                    2 => Some((2, 4, 3, 1)),
                    3 => Some((2, 4, 6, 8)),
                    _ => None,
                };
                let expected: Vec<_> = rect
                    .into_iter()
                    .map(|(x, y, w, h)| Rectangle::new((x, y).into(), (w, h).into()))
                    .collect();
                assert_eq!(&*data.damage_since(previous), &expected);
                previous = Some(data.current_commit());
            });
            step += 1;
        },
        |s| {
            let surface = s.surface();
            surface.attach(Some(&s.shm_size(32, 16)), 0, 0);
            surface.damage_buffer(0, 0, 32, 16);
            surface.commit();
            s.check(0, 1);
            surface.set_buffer_scale(2);
            surface.set_buffer_transform(wl_output::Transform::_90);
            surface.commit();
            s.check(0, 1);
            surface.set_buffer_transform(wl_output::Transform::Normal);
            surface.damage_buffer(2, 4, 3, 1);
            surface.commit();
            s.check(0, 1);
            surface.damage(1, 2, 3, 4);
            surface.commit();
            s.check(0, 1);
            surface.commit();
            s.check(0, 1);
        },
    );
    assert_eq!(step, 5);
}
