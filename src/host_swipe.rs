//! Winit handles pinch and hold. Subscribe to swipe on its existing Wayland connection.
use crate::Smallvil;
use std::collections::BTreeMap;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    protocol::{wl_pointer, wl_registry, wl_seat},
};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_swipe_v1 as swipe, zwp_pointer_gestures_v1 as manager,
};
enum Motion {
    Begin(u32),
    Update(f64, f64, u32),
    End(u32, bool),
}
struct Seat {
    proxy: wl_seat::WlSeat,
    pointer: Option<wl_pointer::WlPointer>,
    swipe: Option<swipe::ZwpPointerGestureSwipeV1>,
}
struct State {
    surface: usize,
    manager: Option<manager::ZwpPointerGesturesV1>,
    seats: BTreeMap<u32, Seat>,
    active: Option<u32>,
    events: Vec<Motion>,
}
pub struct HostSwipe {
    touchpad: Option<gio::Settings>,
    direction: f64,
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}
impl HostSwipe {
    /// The winit window and display must outlive this subscription.
    pub unsafe fn new(
        display: raw_window_handle::WaylandDisplayHandle,
        surface: raw_window_handle::WaylandWindowHandle,
    ) -> Self {
        let backend = unsafe {
            wayland_backend::client::Backend::from_foreign_display(display.display.as_ptr().cast())
        };
        let connection = Connection::from_backend(backend);
        let queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let _ = connection.flush();
        Self {
            touchpad: gio::SettingsSchemaSource::default()
                .and_then(|s| s.lookup("org.gnome.desktop.peripherals.touchpad", true))
                .map(|schema| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None)),
            direction: 1.,
            connection,
            queue,
            state: State {
                surface: surface.surface.as_ptr() as usize,
                manager: None,
                seats: BTreeMap::new(),
                active: None,
                events: Vec::new(),
            },
        }
    }
    pub fn dispatch(&mut self, shell: &mut Smallvil) {
        if self.queue.dispatch_pending(&mut self.state).is_err() {
            return;
        }
        let _ = self.connection.flush();
        for event in self.state.events.drain(..) {
            match event {
                Motion::Begin(n) => {
                    use gio::prelude::*;
                    self.direction = if self
                        .touchpad
                        .as_ref()
                        .is_none_or(|s| s.boolean("natural-scroll"))
                    {
                        1.
                    } else {
                        -1.
                    };
                    shell.gestures.begin(
                        if shell.pointer_preferences.touchpad_enabled() {
                            n
                        } else {
                            0
                        },
                        shell.swipe_workspace(),
                        400.,
                    );
                }
                Motion::Update(x, y, t) => {
                    shell
                        .gestures
                        .update(x * self.direction, y * self.direction, t)
                }
                Motion::End(t, c) => {
                    if let Some(step) = shell.gestures.end(t, c) {
                        shell.navigate_swipe(step)
                    }
                }
            }
        }
    }
}
impl State {
    fn attach(&mut self, q: &QueueHandle<Self>) {
        if let Some(manager) = &self.manager {
            for (&id, seat) in &mut self.seats {
                if seat.swipe.is_none()
                    && let Some(pointer) = &seat.pointer
                {
                    seat.swipe = Some(manager.get_swipe_gesture(pointer, q, id));
                }
            }
        }
    }
    fn detach(&mut self, id: u32) {
        if self.active == Some(id) {
            self.events.push(Motion::End(0, true));
            self.active = None;
        }
        if let Some(seat) = self.seats.get_mut(&id) {
            if let Some(g) = seat.swipe.take() {
                g.destroy();
            }
            if let Some(p) = seat.pointer.take()
                && p.version() >= 3
            {
                p.release();
            }
        }
    }
}
impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        match e {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_seat" => {
                s.seats.insert(
                    name,
                    Seat {
                        proxy: r.bind(name, version.min(7), q, name),
                        pointer: None,
                        swipe: None,
                    },
                );
            }
            wl_registry::Event::Global {
                name, interface, ..
            } if interface == "zwp_pointer_gestures_v1" => {
                s.manager = Some(r.bind(name, 1, q, ()));
                s.attach(q);
            }
            wl_registry::Event::GlobalRemove { name } => {
                s.detach(name);
                if let Some(seat) = s.seats.remove(&name)
                    && seat.proxy.version() >= 5
                {
                    seat.proxy.release();
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_seat::WlSeat, u32> for State {
    fn event(
        s: &mut Self,
        seat: &wl_seat::WlSeat,
        e: wl_seat::Event,
        id: &u32,
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: wayland_client::WEnum::Value(c),
        } = e
        {
            if c.contains(wl_seat::Capability::Pointer) {
                if let Some(entry) = s.seats.get_mut(id) {
                    entry.pointer.get_or_insert_with(|| seat.get_pointer(q, ()));
                }
                s.attach(q);
            } else {
                s.detach(*id);
            }
        }
    }
}
impl Dispatch<swipe::ZwpPointerGestureSwipeV1, u32> for State {
    fn event(
        s: &mut Self,
        _: &swipe::ZwpPointerGestureSwipeV1,
        e: swipe::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            swipe::Event::Begin {
                surface, fingers, ..
            } if surface.id().as_ptr() as usize == s.surface => {
                s.active = Some(*id);
                s.events.push(Motion::Begin(fingers));
            }
            swipe::Event::Update { dx, dy, time } if s.active == Some(*id) => {
                s.events.push(Motion::Update(dx, dy, time))
            }
            swipe::Event::End {
                cancelled, time, ..
            } if s.active == Some(*id) => {
                s.active = None;
                s.events.push(Motion::End(time, cancelled != 0));
            }
            _ => {}
        }
    }
}
delegate_noop!(State:ignore wl_pointer::WlPointer);
delegate_noop!(State:ignore manager::ZwpPointerGesturesV1);
