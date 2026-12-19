mod input;
mod scenes;
mod membership;
use super::*;
use membership::{MonitorEvents, ScaleManager};
use smithay::{
    output::{Mode, PhysicalProperties, Scale, Subpixel},
    reexports::{calloop::EventLoop, wayland_server::Display},
    utils::Transform,
};
use std::{
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry,
        wl_seat, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface, wl_touch,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};

fn area(x: i32, y: i32, w: i32, h: i32) -> Area {
    Area::new((x, y).into(), (w, h).into())
}

#[test]
fn selects_the_occupied_monitor_across_seams_and_gaps() {
    let outputs = [(0, area(0, 0, 800, 600)), (1, area(-640, -120, 640, 480))];
    let pick = |rect| select_output(rect, outputs.into_iter());
    assert_eq!(pick(area(-120, 40, 200, 30)), Some(1));
    assert_eq!(pick(area(-80, 40, 200, 30)), Some(0));
    assert_eq!(pick(area(-100, 40, 200, 30)), Some(1)); // half on each
    assert_eq!(pick(area(0, 40, 0, 0)), Some(0));
    assert_eq!(pick(area(-1, 40, 0, 0)), Some(1));
    assert_eq!(pick(area(-75, 380, 10, 10)), Some(1)); // in the gap
    assert_eq!(pick(area(i32::MIN, i32::MIN, 1, 1)), Some(1));
    assert_eq!(pick(area(i32::MAX, i32::MAX, i32::MAX, i32::MAX)), Some(0));
    assert_eq!(
        select_output(area(0, 0, 1, 1), [(0, area(0, 0, 0, 0))].into_iter()),
        None
    );
}

#[derive(Default, Clone, Debug)]
struct Client {
    size: (i32, i32),
    bounds: (i32, i32),
    fullscreen: bool,
    maximized: bool,
    resizing: bool,
    pointer: Option<(f64, f64)>,
    pointer_presses: Vec<u32>,
    pointer_releases: usize,
    keys: Vec<wayland_client::WEnum<wl_keyboard::KeyState>>,
    touch_down: Option<(f64, f64)>,
    touch_motion: Option<(f64, f64)>,
    popup: Option<(i32, i32, i32, i32)>,
    frames: Vec<u32>,
    timestamps: Vec<u32>,
    monitors: MonitorEvents,
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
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
impl Dispatch<wl_callback::WlCallback, u32> for Client {
    fn event(
        this: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        tag: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { callback_data } = event {
            this.timestamps.push(callback_data);
            this.frames.push(*tag);
        }
    }
}
delegate_noop!(Client: ignore wl_seat::WlSeat);
impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
    fn event(
        this: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key { state, .. } = event {
            this.keys.push(state);
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for Client {
    fn event(
        s: &mut Self,
        _: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            }
            | wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            } => s.pointer = Some((surface_x, surface_y)),
            wl_pointer::Event::Leave { .. } => s.pointer = None,
            wl_pointer::Event::Button { serial, state, .. } => {
                match state {
                    wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed) => {
                        s.pointer_presses.push(serial);
                    }
                    wayland_client::WEnum::Value(wl_pointer::ButtonState::Released) => {
                        s.pointer_releases += 1;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_touch::WlTouch, ()> for Client {
    fn event(
        s: &mut Self,
        _: &wl_touch::WlTouch,
        e: wl_touch::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_touch::Event::Down { x, y, .. } => s.touch_down = Some((x, y)),
            wl_touch::Event::Motion { x, y, .. } => s.touch_motion = Some((x, y)),
            _ => {}
        }
    }
}
delegate_noop!(Client: ignore wl_compositor::WlCompositor);
delegate_noop!(Client: ignore wl_shm::WlShm);
delegate_noop!(Client: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(Client: ignore wl_subsurface::WlSubsurface);
delegate_noop!(Client: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Client: ignore wl_buffer::WlBuffer);
delegate_noop!(Client: ignore xdg_positioner::XdgPositioner);
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
    fn event(
        _: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
    fn event(
        this: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                let has = |s: xdg_toplevel::State| {
                    states
                        .chunks_exact(4)
                        .any(|bytes| u32::from_ne_bytes(bytes.try_into().unwrap()) == s as u32)
                };
                this.size = (width, height);
                this.fullscreen = has(xdg_toplevel::State::Fullscreen);
                this.maximized = has(xdg_toplevel::State::Maximized);
                this.resizing = has(xdg_toplevel::State::Resizing);
            }
            xdg_toplevel::Event::ConfigureBounds { width, height } => this.bounds = (width, height),
            _ => {}
        }
    }
}
impl Dispatch<xdg_popup::XdgPopup, ()> for Client {
    fn event(
        this: &mut Self,
        _: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_popup::Event::Configure {
            x,
            y,
            width,
            height,
        } = event
        {
            this.popup = Some((x, y, width, height));
        }
    }
}

enum Request {
    Sync,
    Full(usize),
    Leave,
    Maximize(bool),
    Popup,
    Frame(u32),
    MapPopup,
    SecondWindow,
    IndependentWindow,
    Rename,
    DestroyIndependent,
    WatchOutputs,
    #[cfg(feature = "vulkan")]
    UploadBuffer(bool),
    WideBuffer,
    MapLeftPopup,
    MapSubsurface,
    Geometry(i32, i32, i32, i32),
    ClientResize,
    Stop,
}

fn client(socket: UnixStream, commands: mpsc::Receiver<Request>, samples: mpsc::Sender<Client>) {
    let conn = Connection::from_socket(socket).unwrap();
    let (globals, mut queue) = registry_queue_init::<Client>(&conn).unwrap();
    let q = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&q, 1..=6, ()).unwrap();
    let shm: wl_shm::WlShm = globals.bind(&q, 1..=1, ()).unwrap();
    let wm: xdg_wm_base::XdgWmBase = globals.bind(&q, 4..=6, ()).unwrap();
    let outputs: Vec<wl_output::WlOutput> = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == wl_output::WlOutput::interface().name)
            .map(|g| globals.registry().bind(g.name, g.version.min(4), &q, ()))
            .collect()
    });
    assert_eq!(outputs.len(), 2);
    let seat: wl_seat::WlSeat = globals.bind(&q, 1..=7, ()).unwrap();
    let _keyboard = seat.get_keyboard(&q, ());
    let _pointer = seat.get_pointer(&q, ());
    let _touch = seat.get_touch(&q, ());
    let mut state = Client::default();
    let surface = compositor.create_surface(&q, ());
    let xdg = wm.get_xdg_surface(&surface, &q, ());
    let top = xdg.get_toplevel(&q, ());
    surface.commit();
    queue.roundtrip(&mut state).unwrap();
    let file = tempfile::tempfile().unwrap();
    use std::os::unix::fs::FileExt;
    let color = 0x002bb168_u32.to_ne_bytes();
    file.write_all_at(&color.repeat(160 * 100), 0).unwrap();
    let pool = shm.create_pool(file.as_fd(), 160 * 100 * 4, &q, ());
    let buf = pool.create_buffer(0, 160, 100, 640, wl_shm::Format::Xrgb8888, &q, ());
    surface.attach(Some(&buf), 0, 0);
    surface.damage(0, 0, 160, 100);
    surface.commit();
    queue.roundtrip(&mut state).unwrap();
    samples.send(state.clone()).unwrap();
    let mut visible_popup = None;
    let mut preferred = None;
    let mut unassigned = None;
    let mut popup_preferred = None;
    let mut subsurface = None;
    let mut second_windows: Vec<(wl_surface::WlSurface, xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel)> = Vec::new();
    for req in commands {
        match req {
            Request::Sync => {}
            Request::Geometry(x, y, w, h) => xdg.set_window_geometry(x, y, w, h),
            Request::ClientResize => {
                top.resize(&seat, *state.pointer_presses.last().unwrap(), xdg_toplevel::ResizeEdge::Right);
            }
            Request::WatchOutputs => {
                let manager: ScaleManager = globals.bind(&q, 1..=1, ()).unwrap();
                state.monitors.root = surface.id().protocol_id();
                let role = manager.get_fractional_scale(&surface, &q, state.monitors.root);
                let spare = compositor.create_surface(&q, ());
                state.monitors.unassigned = spare.id().protocol_id();
                let spare_scale = manager.get_fractional_scale(&spare, &q, state.monitors.unassigned);
                unassigned = Some((spare, spare_scale));
                preferred = Some((manager, role));
            }
            Request::MapSubsurface => {
                let sub: wl_subcompositor::WlSubcompositor = globals.bind(&q, 1..=1, ()).unwrap();
                let child = compositor.create_surface(&q, ());
                let role = sub.get_subsurface(&child, &surface, &q, ());
                role.set_position(0, 12);
                state.monitors.child = child.id().protocol_id();
                let fractional = preferred.as_ref().unwrap().0.get_fractional_scale(&child, &q, state.monitors.child);
                child.attach(Some(&buf), 0, 0);
                child.damage(0, 0, 160, 100);
                child.commit();
                subsurface = Some((sub, child, role, fractional));
            }
            #[cfg(feature = "vulkan")]
            Request::UploadBuffer(alpha) => {
                let stride = 96 * 4 + 12;
                let offset = if alpha { 32 } else { 32 + stride * 64 };
                let (format, pixel) = if alpha {
                    (wl_shm::Format::Argb8888, [20, 40, 80, 128])
                } else {
                    (wl_shm::Format::Xrgb8888, [16, 32, 64, 0])
                };
                for y in 0..64 {
                    file.write_all_at(&pixel.repeat(96), (offset + y * stride) as u64).unwrap();
                }
                let attachment = pool.create_buffer(offset, 96, 64, stride, format, &q, ());
                surface.attach(Some(&attachment), 0, 0);
                surface.damage(0, 0, 96, 64);
            }
            Request::WideBuffer => {
                let width = 1024;
                file.set_len(width * 100 * 4).unwrap();
                pool.resize((width * 100 * 4) as i32);
                let wide = pool.create_buffer(0, width as i32, 100, width as i32 * 4, wl_shm::Format::Xrgb8888, &q, ());
                surface.attach(Some(&wide), 0, 0);
                surface.damage(0, 0, width as i32, 100);
            }
            Request::Rename => {
                top.set_title("First".into());
                top.set_title("Changed".into());
                top.set_app_id("org.example.Picker".into());
            }
            Request::DestroyIndependent => {
                let (child, shell, toplevel) = second_windows.pop().unwrap();
                toplevel.destroy();
                shell.destroy();
                child.destroy();
            }
            Request::SecondWindow | Request::IndependentWindow => {
                let child = compositor.create_surface(&q, ());
                let shell = wm.get_xdg_surface(&child, &q, ());
                let toplevel = shell.get_toplevel(&q, ());
                if matches!(req, Request::SecondWindow) {
                    toplevel.set_parent(Some(&top));
                }
                child.commit();
                queue.roundtrip(&mut state).unwrap();
                child.attach(Some(&buf), 0, 0);
                child.damage(0, 0, 160, 100);
                child.commit();
                second_windows.push((child, shell, toplevel));
            }
            Request::Frame(tag) => {
                surface.frame(&q, tag);
            }
            Request::MapPopup | Request::MapLeftPopup => {
                let left = matches!(req, Request::MapLeftPopup);
                let pos = wm.create_positioner(&q, ());
                pos.set_size(160, 100);
                pos.set_anchor_rect(0, 0, 160, 100);
                pos.set_anchor(if left { xdg_positioner::Anchor::TopLeft } else { xdg_positioner::Anchor::TopRight });
                pos.set_gravity(if left { xdg_positioner::Gravity::BottomLeft } else { xdg_positioner::Gravity::BottomRight });
                let child = compositor.create_surface(&q, ());
                let shell = wm.get_xdg_surface(&child, &q, ());
                let popup = shell.get_popup(Some(&xdg), &pos, &q, ());
                if let Some((manager, _)) = &preferred {
                    state.monitors.popup = child.id().protocol_id();
                    popup_preferred = Some(manager.get_fractional_scale(&child, &q, state.monitors.popup));
                }
                if left { shell.set_window_geometry(8, 0, 144, 100); }
                child.commit();
                queue.roundtrip(&mut state).unwrap();
                child.attach(Some(&buf), 0, 0);
                child.damage(0, 0, 160, 100);
                child.commit();
                visible_popup = Some((child, shell, popup));
                pos.destroy();
            }
            Request::Full(i) => top.set_fullscreen(Some(&outputs[i])),
            Request::Leave => top.unset_fullscreen(),
            Request::Maximize(true) => top.set_maximized(),
            Request::Maximize(false) => top.unset_maximized(),
            Request::Popup => {
                let p = wm.create_positioner(&q, ());
                p.set_size(100, 80);
                p.set_anchor_rect(150, 70, 10, 10);
                p.set_anchor(xdg_positioner::Anchor::BottomRight);
                p.set_gravity(xdg_positioner::Gravity::BottomRight);
                p.set_constraint_adjustment(
                    xdg_positioner::ConstraintAdjustment::SlideX
                        | xdg_positioner::ConstraintAdjustment::SlideY,
                );
                let child = compositor.create_surface(&q, ());
                let shell = wm.get_xdg_surface(&child, &q, ());
                let popup = shell.get_popup(Some(&xdg), &p, &q, ());
                child.commit();
                queue.roundtrip(&mut state).unwrap();
                popup.destroy();
                shell.destroy();
                child.destroy();
                p.destroy();
            }
            Request::Stop => break,
        }
        surface.commit();
        queue.roundtrip(&mut state).unwrap();
        samples.send(state.clone()).unwrap();
    }
    drop((visible_popup, second_windows, popup_preferred, preferred, subsurface, unassigned));
}

fn monitor(
    state: &mut Smallvil,
    name: &str,
    origin: (i32, i32),
    pixels: (i32, i32),
    scale: f64,
) -> Output {
    let out = Output::new(
        name.into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Strata".into(),
            model: "Test".into(),
            serial_number: "0".into(),
        },
    );
    out.create_global::<Smallvil>(&state.display_handle);
    out.change_current_state(
        Some(Mode {
            size: pixels.into(),
            refresh: 60000,
        }),
        Some(Transform::Normal),
        Some(Scale::Fractional(scale)),
        Some(origin.into()),
    );
    state.space.map_output(&out, origin);
    out
}

type Sample<'a> = dyn FnMut(&mut Smallvil, Option<Request>) -> Client + 'a;

fn with_desktop(test: impl FnOnce(&mut Smallvil, [Output; 2], &mut Sample<'_>)) {
    let mut events = EventLoop::try_new().unwrap();
    let mut state = Smallvil::new(
        &mut events,
        Display::new().unwrap(),
        true,
        "window-output-test",
    );
    let primary = monitor(&mut state, "primary", (0, 0), (800, 600), 1.);
    let secondary = monitor(&mut state, "secondary", (-640, -120), (800, 600), 1.25);
    let (server, socket) = UnixStream::pair().unwrap();
    let _client = state
        .display_handle
        .insert_client(server, Arc::new(crate::state::ClientState::default()))
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let (samples, recv) = mpsc::channel();
    let worker = std::thread::spawn(move || client(socket, rx, samples));
    let mut sample = |state: &mut Smallvil, req: Option<Request>| {
        if let Some(req) = req {
            tx.send(req).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match recv.try_recv() {
                Ok(s) => return s,
                Err(mpsc::TryRecvError::Disconnected) => {
                    panic!("client disconnected before configure")
                }
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "client did not receive configure"
            );
            events.dispatch(Duration::from_millis(2), state).unwrap();
            state.display_handle.flush_clients().unwrap();
        }
    };
    test(&mut state, [primary, secondary], &mut sample);
    tx.send(Request::Stop).unwrap();
    worker.join().unwrap();
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn nested_focus_loss_releases_super_and_client_clicks_still_work() {
    use smithay::{
        backend::input::{ButtonState, InputEvent, InputTime, KeyState},
        input::keyboard::{FilterResult, keysyms},
        utils::SERIAL_COUNTER,
    };

    with_desktop(|state, [primary, _], sample| {
        sample(state, None);
        let window = state.space.elements().next().unwrap().clone();
        state.set_window_position(&window, (200, 200).into());
        let keyboard = state.seat.get_keyboard().unwrap();
        let key = keyboard.keycode_for_keysym(keysyms::KEY_Super_L.into()).unwrap();
        let ctrl = keyboard.keycode_for_keysym(keysyms::KEY_Control_L.into()).unwrap();
        let time = InputTime::now();
        let surface = window.toplevel().unwrap().wl_surface().clone();
        keyboard.set_focus(state, Some(surface), SERIAL_COUNTER.next_serial());
        keyboard.input::<(), _>(state, ctrl, KeyState::Pressed, SERIAL_COUNTER.next_serial(), time, |_, _, _| {
            FilterResult::Forward
        });
        keyboard.input(state, key, KeyState::Pressed, SERIAL_COUNTER.next_serial(), time, |_, _, _| {
            FilterResult::Intercept(())
        });
        state.intercepted_keys.insert(key);
        state.shell.super_tap = true;
        assert!(keyboard.modifier_state().logo);

        state.release_nested_keyboard();
        assert!(!keyboard.modifier_state().logo);
        assert!(keyboard.pressed_keys().is_empty());
        assert!(state.intercepted_keys.is_empty());
        assert!(!state.shell.super_tap);
        assert!(!state.shell.overview);

        state.process_input_event::<input::Backend>(&primary, InputEvent::PointerMotionAbsolute {
            event: input::Position(250. / 800., 250. / 600.),
        });
        state.pointer_button(0x110, ButtonState::Pressed, time);
        state.process_input_event::<input::Backend>(&primary, InputEvent::PointerMotionAbsolute {
            event: input::Position(270. / 800., 270. / 600.),
        });
        state.pointer_button(0x110, ButtonState::Released, time);
        let s = sample(state, Some(Request::Sync));
        assert_eq!(s.keys, [
            wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed),
            wayland_client::WEnum::Value(wl_keyboard::KeyState::Released),
        ]);
        assert_eq!(s.pointer_presses.len(), 1);
        assert_eq!(s.pointer_releases, 1);
        assert_eq!(s.pointer, Some((70., 70.)));
        assert_eq!(state.space.element_location(&window), Some((200, 200).into()));
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn unmodified_border_grabs_resize_and_preserve_client_requested_resize() {
    use smithay::backend::input::{ButtonState, InputEvent, InputTime};

    with_desktop(|state, [primary, _], sample| {
        sample(state, None);
        let window = state.space.elements().next().unwrap().clone();
        state.set_window_position(&window, (200, 200).into());
        let motion = |state: &mut Smallvil, x, y| {
            state.process_input_event::<input::Backend>(&primary, InputEvent::PointerMotionAbsolute {
                event: input::Position(x / 800., y / 600.),
            });
        };
        let time = InputTime::now();
        // Pull the exterior bottom-right corner, then exercise an edge on the window itself.
        for (start, end, expected) in [
            ((361., 301.), (381., 331.), (180, 130)),
            ((200., 250.), (180., 250.), (180, 100)),
        ] {
            motion(state, start.0, start.1);
            state.pointer_button(0x110, ButtonState::Pressed, time);
            assert_eq!(state.wm_drag_button, Some(0x110));
            motion(state, end.0, end.1);
            let s = sample(state, Some(Request::Sync));
            assert!(s.resizing);
            assert_eq!(s.size, expected);
            assert!(s.pointer_presses.is_empty());
            state.pointer_button(0x110, ButtonState::Released, time);
            assert!(!sample(state, Some(Request::Sync)).resizing);
            assert!(!state.seat.get_pointer().unwrap().is_grabbed());
            state.set_window_position(&window, (200, 200).into());
        }

        // A client-side handle lies outside the xdg geometry but inside the buffer.
        sample(state, Some(Request::Geometry(8, 0, 144, 100)));
        state.set_window_position(&window, (200, 200).into());
        motion(state, 347., 250.);
        state.pointer_button(0x110, ButtonState::Pressed, time);
        assert_eq!(sample(state, Some(Request::Sync)).pointer_presses.len(), 1);
        assert!(sample(state, Some(Request::ClientResize)).resizing);
        motion(state, 367., 250.);
        assert_eq!(sample(state, Some(Request::Sync)).size, (164, 100));
        state.pointer_button(0x110, ButtonState::Released, time);
        assert!(!sample(state, Some(Request::Sync)).resizing);
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn xdg_fullscreen_maximize_and_popups_follow_their_output() {
    with_desktop(|state, [primary, secondary], sample| {
        let first = sample(state, None);
        let window = state.space.elements().next().unwrap().clone();
        assert_eq!(first.bounds, (800, 568));
        let initial = state.space.element_location(&window).unwrap();
        let s = sample(state, Some(Request::Full(1)));
        assert_eq!((s.size, s.fullscreen), ((640, 480), true));
        assert_eq!(state.window_location(&window).unwrap(), (-400, 70).into());
        assert!(state.surface_under((-390., 80.).into()).is_some());
        assert!(state.surface_under((-630., -110.).into()).is_none());
        assert_eq!(state.window_output(&window), Some(&secondary));
        let s = sample(state, Some(Request::Full(0)));
        assert_eq!(s.size, (800, 600));
        assert_eq!(state.window_location(&window).unwrap(), (320, 250).into());
        assert_eq!(state.window_output(&window), Some(&primary));
        let s = sample(state, Some(Request::Leave));
        assert!(!s.fullscreen);
        assert_eq!(state.window_location(&window), Some(initial));

        // At 125%, host (1/2, 1/4) is local (320,120) and global (-320,0).
        // A panel hit test in global coordinates would consume this client event.
        use input::{Backend, Position};
        use smithay::backend::input::InputEvent;
        state.set_window_position(&window, (-340, -20).into());
        let down = Position(0.5, 0.25);
        state.process_input_event::<Backend>(
            &secondary,
            InputEvent::PointerMotionAbsolute { event: down },
        );
        state.process_input_event::<Backend>(&secondary, InputEvent::TouchDown { event: down });
        state.process_input_event::<Backend>(
            &secondary,
            InputEvent::TouchMotion {
                event: Position(0.53125, 0.3125),
            },
        );
        state.process_input_event::<Backend>(&secondary, InputEvent::TouchUp { event: down });
        let s = sample(state, Some(Request::Sync));
        assert_eq!(s.pointer, Some((20., 20.)));
        assert_eq!(s.touch_down, Some((20., 20.)));
        assert_eq!(s.touch_motion, Some((40., 50.)));
        let floating = (-170, 250).into();
        state.set_window_position(&window, floating);
        let s = sample(state, Some(Request::Popup));
        assert_eq!(s.popup, Some((70, 30, 100, 80))); // right and bottom edges of secondary
        assert_eq!(s.bounds, (640, 448));
        let s = sample(state, Some(Request::Maximize(true)));
        assert_eq!((s.size, s.maximized), ((640, 448), true));
        assert_eq!(state.window_location(&window).unwrap(), (-640, -88).into());
        sample(state, Some(Request::Full(0)));
        let s = sample(state, Some(Request::Leave));
        assert_eq!((s.size, s.maximized), ((640, 448), true));
        assert_eq!(state.window_location(&window).unwrap(), (-640, -88).into());
        let s = sample(state, Some(Request::Maximize(false)));
        assert_eq!(s.size, (160, 100));
        assert_eq!(state.window_location(&window), Some(floating));

        state.space.unmap_elem(&window);
        state.shell.minimized[0].push((window.clone(), floating));
        sample(state, Some(Request::Full(0)));
        sample(state, Some(Request::Leave));
        assert!(state.space.element_location(&window).is_none());
        assert_eq!(state.window_location(&window), Some(floating));
        primary.change_current_state(
            Some(Mode {
                size: (400, 300).into(),
                refresh: 60000,
            }),
            None,
            None,
            None,
        );
        state.output_geometry_changed(&primary, (800, 600).into());
        assert_eq!(state.window_location(&window), Some(floating));
        sample(state, Some(Request::Sync));
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn fullscreen_backing_blocks_hidden_windows_and_tracks_committed_geometry() {
    with_desktop(|state, [primary, secondary], sample| {
        sample(state, None);
        let front = state.space.elements().next().unwrap().clone();
        sample(state, Some(Request::SecondWindow));
        let lower = state.space.elements().find(|w| **w != front).unwrap().clone();
        state.set_window_position(&lower, (10, 60).into());
        state.space.raise_element(&front, false);
        let margin = (30., 75.).into();
        sample(state, Some(Request::Full(0)));
        assert!(state.space.element_under(margin).is_some());
        assert!(state.window_under(margin).is_none());
        sample(state, Some(Request::Geometry(12, 8, 120, 80)));
        assert_eq!(state.window_location(&front), Some((340, 260).into()));
        assert_eq!(state.window_under((342., 262.).into()), Some((&front, (328, 252).into())));
        state.space.raise_element(&lower, false);
        assert_eq!(state.window_under(margin).unwrap().0, &lower);
        state.space.raise_element(&front, false);
        // A popup extending across the seam belongs to its fullscreen parent's output.
        sample(state, Some(Request::MapPopup));
        state.set_window_position(&front, (-35, 80).into());
        let viewport = OutputViewport::mapped(state, &secondary).unwrap();
        assert!(!viewport.includes(state, &front, (-35, 80).into()));
        assert!(state.window_under((-10., 96.).into()).is_none());
        let mut stack = vec![(front.clone(), (-35, 80).into()), (lower.clone(), (10, 60).into())];
        assert!(OutputViewport::mapped(state, &primary).unwrap().project_stack(state, &mut stack));
        assert_eq!(stack.len(), 1);
        sample(state, Some(Request::Full(1)));
        assert_eq!(state.window_under(margin).unwrap().0, &lower);

        state.shell.config.attach_dialogs = true;
        state.modal_surfaces.insert(lower.toplevel().unwrap().wl_surface().clone());
        state.update_attached_dialogs();
        assert_eq!(state.window_output(&lower), Some(&secondary));
        state.fullscreen_on(lower.clone(), true, Some(primary.clone()));
        state.update_attached_dialogs();
        assert_eq!(state.window_location(&lower), Some((320, 250).into()));
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn disconnected_outputs_recover_fullscreen_and_hidden_placements() {
    with_desktop(|state, [first, second], sample| {
        sample(state, None);
        let window = state.space.elements().next().unwrap().clone();
        state.set_window_position(&window, (-600, -60).into());
        sample(state, Some(Request::Full(1)));
        state.recover_outputs(vec![second.clone()]);
        let observed = sample(state, Some(Request::Sync));
        assert_eq!((observed.fullscreen, observed.size), (true, (800, 600)));
        assert_eq!(state.window_output(&window), Some(&first));
        assert_eq!(
            state.shell.fullscreen_restore[&window].restore.loc,
            (40, 60).into()
        );
        // The old global may still be bound by this client.
        assert_eq!(sample(state, Some(Request::Full(1))).size, (800, 600));
        state.recover_outputs(Vec::new());
        assert_eq!(state.window_output(&window), Some(&first));
        sample(state, Some(Request::Leave));
        assert_eq!(state.window_location(&window), Some((40, 60).into()));

        let ws = state.shell.workspace;
        state.space.unmap_elem(&window);
        state.shell.minimized[ws].push((window.clone(), (-600, -60).into()));
        state.recover_outputs(vec![first.clone(), second.clone()]);
        assert_eq!(state.window_location(&window), Some((-600, -60).into()));
        state.recover_outputs(vec![second.clone()]);
        assert_eq!(state.window_location(&window), Some((40, 60).into()));
        assert!(state.space.element_location(&window).is_none());
        assert_eq!(state.shell.minimized[ws].len(), 1);

        // Returning the second output restores eligibility for future requests.
        state.recover_outputs(Vec::new());
        state.shell.minimized[ws].clear();
        state.space.map_element(window.clone(), (40, 60), false);
        assert_eq!(sample(state, Some(Request::Full(1))).size, (640, 480));
        state.recover_outputs(vec![first.clone()]);
        assert_eq!(state.window_output(&window), Some(&second));
        sample(state, Some(Request::Leave));
        assert_eq!(state.window_location(&window), Some((-600, -60).into()));
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn recovered_maximized_and_fullscreen_tiled_windows_keep_their_restore_geometry() {
    with_desktop(|state, [primary, secondary], sample| {
        sample(state, None);
        let w = state.space.elements().next().unwrap().clone();
        state.set_window_position(&w, (-600, -60).into());
        sample(state, Some(Request::Maximize(true)));
        state.recover_outputs(vec![secondary.clone()]);
        assert_eq!(sample(state, Some(Request::Sync)).size, (800, 568));
        sample(state, Some(Request::Maximize(false)));
        assert_eq!(state.window_location(&w), Some((40, 60).into()));

        state.recover_outputs(vec![]);
        state.set_window_position(&w, (-600, -60).into());
        let old_tile = Area::new((-640, -88).into(), (320, 448).into());
        assert!(state.place_tile(&w, old_tile, (-600, -60).into()));
        sample(state, Some(Request::Full(0)));
        state.recover_outputs(vec![secondary]);
        let next = Area::new((0, 32).into(), (400, 568).into());
        assert_eq!(state.tiled.get(&w), Some(&next));
        assert_eq!(state.shell.fullscreen_restore[&w].restore, next);
        assert_eq!(state.window_output(&w), Some(&primary));
        assert_eq!(sample(state, Some(Request::Leave)).size, (400, 568));
        state.size_window(w.clone(), "unmaximize");
        assert_eq!(state.window_location(&w), Some((40, 60).into()));
        assert!(!state.tiled.contains_key(&w));
    });
}

#[cfg(feature = "vulkan")]
#[test]
#[ignore = "requires an isolated desktop test session and a Vulkan 1.3 ICD"]
fn vulkan_uploads_retained_shm_after_replacement() {
    use smithay::backend::renderer::element::surface::SurfaceTreeSnapshot;

    with_desktop(|state, _, sample| {
        sample(state, None);
        let window = state.space.elements().next().unwrap().clone();
        let surface = window.toplevel().unwrap().wl_surface();
        sample(state, Some(Request::UploadBuffer(true)));
        let previous = SurfaceTreeSnapshot::capture(surface);
        sample(state, Some(Request::UploadBuffer(false)));
        let current = SurfaceTreeSnapshot::capture(surface);
        std::thread::spawn(move || {
            crate::vulkan::verify_client_uploads(&previous, &current).unwrap();
        }).join().unwrap();
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn picker_caption_changes_reuse_layout_and_retire_with_the_toplevel() {
    use crate::shell_ui::entity::Dirty;

    with_desktop(|state, [primary, _], sample| {
        sample(state, None);
        let first = state.space.elements().next().unwrap().clone();
        sample(state, Some(Request::IndependentWindow));
        state.shell_output = Some(primary);
        state.shell.overview = true;
        let size = (800, 600);
        state.refresh_picker(size);
        assert_eq!(state.shell.tiles.len(), 2);
        let other = state.shell.tiles.iter().find(|t| t.window != first).unwrap().window.clone();
        let mut owner = state.shell.picker_cache.observe(&first);
        let mut sibling = state.shell.picker_cache.observe(&other);
        assert_eq!(owner.take(), Some(Dirty::all()));
        assert_eq!(sibling.take(), Some(Dirty::all()));
        let old = state.shell.tiles.clone();
        sample(state, Some(Request::Rename));
        assert_eq!(owner.take(), Some(Dirty::PAINT | Dirty::ACCESSIBILITY));
        assert_eq!(owner.take(), Some(Dirty::empty()));
        assert_eq!(sibling.take(), Some(Dirty::empty()));
        state.refresh_picker(size);
        for (tile, previous) in state.shell.tiles.iter().zip(&old) {
            assert!(tile.same_preview(previous));
            assert!(std::ptr::eq(tile.windows().next().unwrap(), previous.windows().next().unwrap()));
            if tile.window == first {
                assert_eq!(tile.title, "Changed");
                assert_eq!(tile.app_id, "org.example.Picker");
            } else {
                assert!(tile == previous);
            }
        }
        sample(state, Some(Request::DestroyIndependent));
        assert_eq!(sibling.take(), None);
        state.refresh_picker(size);
        assert_eq!(state.shell.tiles.len(), 1);
        sample(state, Some(Request::IndependentWindow));
        state.refresh_picker(size);
        assert_eq!(state.shell.tiles.len(), 2);
        assert_eq!(sibling.take(), None);
        assert_eq!(owner.take(), Some(Dirty::empty()));
        state.shell.overview = false;
        state.refresh_picker(size);
        assert_eq!(owner.take(), None);
    });
}

#[test]
#[ignore = "requires an isolated desktop, dbus-daemon and gdbus"]
fn picker_caption_and_panel_layout_survive_banner_replacement() {
    use crate::shell_ui::entity::Dirty;
    use std::process::Command;

    with_desktop(|state, [primary, _], sample| {
        sample(state, None);
        state.shell_output = Some(primary);
        state.shell.overview = true;
        let size = (800, 600);
        let session = crate::app_session::Session::start(&state.socket_name).unwrap();
        state.shell.notifications = Some(
            crate::notifications::Service::new(Some(session.address()), false).unwrap()
        );
        let notify = |state: &mut Smallvil, id: u32, title: &str| {
            let mut message = Command::new("gdbus")
                .args(["call", "--address", session.address(), "--dest",
                    "org.freedesktop.Notifications", "--object-path",
                    "/org/freedesktop/Notifications", "--method",
                    "org.freedesktop.Notifications.Notify", "Picker", &id.to_string(),
                    "", title, "Body", "[]", "{'urgency': <byte 2>, 'suppress-sound': <true>}", "0"])
                .spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                state.refresh_picker(size);
                state.shell.buffer("primary", size.0, size.1, 1, 1., (-1, -1));
                let service = state.shell.notifications.as_ref().unwrap();
                if let Some(banner) = service.current(false)
                    && banner.title == title
                {
                    assert!(message.wait().unwrap().success());
                    return banner.id;
                }
                assert!(Instant::now() < deadline, "notification never became visible");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let id = notify(state, 0, "Initial");
        let tile = state.shell.tiles[0].clone();
        let mut caption = state.shell.picker_cache.observe(&tile.window);
        assert_eq!(caption.take(), Some(Dirty::all()));
        let panel = state.shell.panel_controls(size.0);
        for title in ["Replacement", "Another replacement"] {
            assert_eq!(notify(state, id, title), id);
            assert_eq!(caption.take(), Some(Dirty::empty()));
            assert!(Arc::ptr_eq(&panel, &state.shell.panel_controls(size.0)));
            let current = &state.shell.tiles[0];
            assert!(tile == *current);
            assert!(std::ptr::eq(tile.windows().next().unwrap(), current.windows().next().unwrap()));
        }
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn picker_capture_retires_on_destroy_and_modal_takeover() {
    use smithay::{
        backend::input::{ButtonState, InputEvent, InputTime},
        input::keyboard::keysyms,
    };

    with_desktop(|state, [primary, _], sample| {
        sample(state, None);
        let first = state.space.elements().next().unwrap().clone();
        sample(state, Some(Request::IndependentWindow));
        state.shell_output = Some(primary.clone());
        state.shell.overview = true;
        let size = (800, 600);
        state.refresh_picker(size);
        let press = |state: &mut Smallvil| {
            let tile = state.shell.tiles.iter().find(|t| t.window != first).unwrap();
            let r = tile.rect;
            let target = tile.window.clone();
            let x = r.loc.x + r.size.w / 2;
            let y = r.loc.y + r.size.h / 2;
            state.process_input_event::<input::Backend>(
                &primary,
                InputEvent::PointerMotionAbsolute {
                    event: input::Position(x as f64 / 800., y as f64 / 600.),
                },
            );
            assert_eq!(state.shell.tiles[state.shell.tile_selection].window, target);
            state.pointer_button(0x110, ButtonState::Pressed, InputTime::now());
            assert_eq!(state.shell.preview_drag.as_ref().unwrap().window, target);
        };
        press(state);
        sample(state, Some(Request::DestroyIndependent));
        assert!(state.shell.preview_drag.is_none());
        sample(state, Some(Request::IndependentWindow));
        state.refresh_picker(size);
        state.pointer_button(0x110, ButtonState::Released, InputTime::now());
        assert!(state.shell.overview);
        assert!(state.switcher_button.is_none());
        press(state);
        state.shell.grid_open = true;
        // Input can arrive before the next scene refresh.
        let selection = state.shell.tile_selection;
        state.step_picker(keysyms::KEY_Tab, false);
        assert_eq!(state.shell.tile_selection, selection);
        state.choose_tile(selection);
        assert!(state.shell.overview);
        state.close_tile(selection);
        assert!(state.shell.picker_cache.closing.is_none());
        state.pointer_button(0x110, ButtonState::Released, InputTime::now());
        assert!(state.shell.overview && state.shell.grid_open);
        assert!(state.shell.preview_drag.is_none());
        state.shell.grid_open = false;
        state.refresh_picker(size);
        let keyboard = state.seat.get_keyboard().unwrap();
        let before = keyboard.current_focus();
        state.step_picker(keysyms::KEY_Tab, false);
        assert_eq!(state.shell.tiles[state.shell.tile_selection].window, first);
        assert_eq!(keyboard.current_focus(), before);
        sample(state, Some(Request::DestroyIndependent));
        state.refresh_picker(size);
        assert_eq!(state.shell.tiles[state.shell.tile_selection].window, first);
        state.choose_tile(state.shell.tile_selection);
        assert!(!state.shell.overview);
        assert_eq!(keyboard.current_focus().as_ref(), Some(first.toplevel().unwrap().wl_surface()));

        sample(state, Some(Request::IndependentWindow));
        state.shell.overview = true;
        state.refresh_picker(size);
        press(state);
        let target = state.shell.preview_drag.as_ref().unwrap().window.clone();
        state.pointer_button(0x110, ButtonState::Released, InputTime::now());
        assert!(!state.shell.overview);
        assert_eq!(keyboard.current_focus().as_ref(), Some(target.toplevel().unwrap().wl_surface()));
    });
}
