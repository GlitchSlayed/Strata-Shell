//! Exercise the shape and wl_pointer protocols without touching the host seat.
use super::*;
use smithay::{
    backend::input::InputTime,
    input::pointer::{CursorIcon, CursorImageStatus, MotionEvent},
    utils::SERIAL_COUNTER,
};
use std::sync::atomic::{AtomicU32, Ordering};
use wayland_client::protocol::{wl_pointer, wl_seat};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1 as device, wp_cursor_shape_manager_v1 as manager,
};

delegate_noop!(Peer: ignore wl_seat::WlSeat);
delegate_noop!(Peer: ignore manager::WpCursorShapeManagerV1);
delegate_noop!(Peer: ignore device::WpCursorShapeDeviceV1);

impl Dispatch<wl_pointer::WlPointer, Arc<AtomicU32>> for Peer {
    fn event(
        _: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        serial: &Arc<AtomicU32>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Enter { serial: enter, .. } = event {
            serial.store(enter, Ordering::Relaxed);
        }
    }
}

fn focus(state: &mut Smallvil, enter: bool) {
    let pointer = state.seat.get_pointer().unwrap();
    let target = enter.then(|| {
        let surface = state.compositor_state.surfaces().next().unwrap().clone();
        (surface, (0., 0.).into())
    });
    pointer.motion(
        state,
        target,
        &MotionEvent {
            location: (1., 1.).into(),
            serial: SERIAL_COUNTER.next_serial(),
            time: InputTime::now(),
        },
    );
    pointer.frame(state);
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn nested_cursor_tracks_focused_seat_and_resets_on_leave_or_destruction() {
    let mut step = 0;
    let default = CursorImageStatus::default_named();
    serve_configured(
        ImportCapabilities {
            formats: [].into_iter().collect(),
            device: None,
            timelines: None,
        },
        |_| unreachable!(),
        None,
        |state, _| {
            match step {
                0 => focus(state, true),
                1 | 5 | 7 | 10 => assert_eq!(state.cursor_request, default),
                8 => {
                    assert_eq!(state.cursor_request, default);
                    focus(state, true);
                }
                9 => assert_eq!(state.cursor_request, CursorImageStatus::Hidden),
                2 => assert_eq!(
                    state.cursor_request,
                    CursorImageStatus::Named(CursorIcon::Text)
                ),
                3 => assert_eq!(state.cursor_request, CursorImageStatus::Hidden),
                4 => assert!(matches!(
                    state.cursor_request,
                    CursorImageStatus::Surface(_)
                )),
                6 => {
                    assert_eq!(state.cursor_request, CursorImageStatus::Hidden);
                    focus(state, false);
                    assert_eq!(state.cursor_request, default);
                }
                _ => unreachable!(),
            }
            step += 1;
        },
        |s| {
            let q = s.queue.handle();
            let seat: wl_seat::WlSeat = s.globals.bind(&q, 1..=7, ()).unwrap();
            let entered = Arc::new(AtomicU32::new(0));
            let pointer = seat.get_pointer(&q, entered.clone());
            let manager: manager::WpCursorShapeManagerV1 = s.globals.bind(&q, 1..=2, ()).unwrap();
            let shape = manager.get_pointer(&pointer, &q, ());
            let root = s.surface();
            root.attach(Some(&s.shm()), 0, 0);
            root.commit();
            s.check(0, 1);
            s.roundtrip();
            let serial = entered.load(Ordering::Relaxed);
            assert_ne!(serial, 0);
            shape.set_shape(serial.wrapping_sub(1), device::Shape::Pointer);
            s.check(0, 1);
            shape.set_shape(serial, device::Shape::Text);
            s.check(0, 1);
            pointer.set_cursor(serial, None, 0, 0);
            s.check(0, 1);
            let image = s.surface();
            image.attach(Some(&s.shm()), 0, 0);
            image.commit();
            pointer.set_cursor(serial, Some(&image), 1, 2);
            s.check(0, 2);
            image.destroy();
            s.check(0, 1);
            pointer.set_cursor(serial, None, 0, 0);
            s.check(0, 1);
            shape.set_shape(serial, device::Shape::Text);
            s.check(0, 1);
            pointer.set_cursor(serial, None, 0, 0);
            s.check(0, 1);
            s.roundtrip();
            let next = entered.load(Ordering::Relaxed);
            assert_ne!(serial, next);
            pointer.set_cursor(next, None, 0, 0);
            s.check(0, 1);
            root.destroy();
            s.check(0, 0);
        },
    );
    assert_eq!(step, 11);
}

#[test]
#[ignore = "requires a private Wayland runtime directory"]
fn custom_pointer_reloads_applied_shm_pixels_and_hotspots() {
    use crate::handlers::cursor::{Bitmap, bitmap};
    use smithay::reexports::winit::cursor::CustomCursorSource;
    let mut step = 0;
    let mut generation = 0;
    serve_configured(
        ImportCapabilities {
            formats: Default::default(),
            device: None,
            timelines: None,
        },
        |_| unreachable!(),
        None,
        |state, _| {
            if step == 0 {
                focus(state, true);
            } else {
                let CursorImageStatus::Surface(surface) = &state.cursor_request else {
                    panic!("lost pointer image")
                };
                assert_ne!(state.cursor_epoch, generation);
                generation = state.cursor_epoch;
                let pixels = |scale| {
                    let Bitmap::Ready(CustomCursorSource::Image(image)) = bitmap(surface, scale)
                    else {
                        panic!("failed to read cursor at step {step}")
                    };
                    image
                };
                match step {
                    1 | 7 => assert!(matches!(bitmap(surface, 1.), Bitmap::Unmapped)),
                    2 => {
                        let image = pixels(1.5);
                        assert_eq!(
                            (
                                image.width(),
                                image.height(),
                                image.hotspot_x(),
                                image.hotspot_y()
                            ),
                            (6, 6, 2, 3)
                        );
                        assert_eq!(&image.buffer()[..4], &[128, 64, 2, 128]);
                        assert_eq!(&image.buffer()[140..], &[0; 4]);
                    }
                    3 => {
                        let image = pixels(1.);
                        assert_eq!((image.hotspot_x(), image.hotspot_y()), (0, 1));
                    }
                    4 => {
                        let image = pixels(1.);
                        assert_eq!((image.hotspot_x(), image.hotspot_y()), (1, 0));
                    }
                    5 => {
                        let image = pixels(2.);
                        assert_eq!((image.width(), image.height()), (4, 6));
                        assert!(
                            image
                                .buffer()
                                .chunks_exact(4)
                                .all(|pixel| pixel == [32, 16, 8, 255])
                        );
                    }
                    6 => assert!(matches!(bitmap(surface, 1.), Bitmap::Unsupported)),
                    _ => unreachable!(),
                }
            }
            step += 1;
        },
        |s| {
            let q = s.queue.handle();
            let seat: wl_seat::WlSeat = s.globals.bind(&q, 1..=7, ()).unwrap();
            let entered = Arc::new(AtomicU32::new(0));
            let pointer = seat.get_pointer(&q, entered.clone());
            let root = s.surface();
            root.attach(Some(&s.shm()), 0, 0);
            root.commit();
            s.check(0, 1);
            s.roundtrip();
            let serial = entered.load(Ordering::Relaxed);
            let image = s.surface();
            pointer.set_cursor(serial, Some(&image), 1, 2);
            s.check(0, 1);
            let (argb, mut file) = s.shm_file(4, 4);
            file.write_all(&[1, 32, 64, 128]).unwrap();
            image.attach(Some(&argb), 0, 0);
            image.commit();
            s.check(0, 2);
            image.offset(1, 1);
            image.commit();
            s.check(0, 2);
            pointer.set_cursor(serial, Some(&image), 1, 0);
            s.check(0, 2);
            let (xrgb, mut file) = s.shm_file_with_format(6, 4, wl_shm::Format::Xrgb8888);
            file.write_all(&[8, 16, 32, 0].repeat(24)).unwrap();
            image.set_buffer_scale(2);
            image.set_buffer_transform(wayland_client::protocol::wl_output::Transform::_90);
            image.attach(Some(&xrgb), 0, 0);
            image.commit();
            s.check(0, 2);
            image.set_buffer_scale(1);
            image.set_buffer_transform(wayland_client::protocol::wl_output::Transform::Normal);
            image.attach(Some(&s.shm_size(257, 4)), 0, 0);
            image.commit();
            s.check(0, 2);
            image.attach(None, 0, 0);
            image.commit();
            s.check(0, 1);
        },
    );
    assert_eq!(step, 8);
}
