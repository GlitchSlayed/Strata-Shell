//! Requires a pointer in the fullscreen test window. The fixture moves only a
//! private headless Weston seat; this client never synthesizes input itself.
use super::*;
use wayland_client::protocol::{wl_pointer, wl_seat};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1 as shape, wp_cursor_shape_manager_v1 as shapes,
};

delegate_noop!(Client: ignore wl_seat::WlSeat);
delegate_noop!(Client: ignore shapes::WpCursorShapeManagerV1);
delegate_noop!(Client: ignore shape::WpCursorShapeDeviceV1);
impl Dispatch<wl_pointer::WlPointer, ()> for Client {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter { serial, .. } => state.enter_serial = Some(serial),
            wl_pointer::Event::Leave { .. } => state.enter_serial = None,
            _ => {}
        }
    }
}

pub(super) fn run(s: &mut Session, comp: &wl_compositor::WlCompositor) -> Result<()> {
    let q = s.queue.handle();
    let seat: wl_seat::WlSeat = s.globals.bind(&q, 1..=7, ())?;
    let pointer = seat.get_pointer(&q, ());
    let shapes: shapes::WpCursorShapeManagerV1 = s.globals.bind(&q, 1..=2, ())?;
    let device = shapes.get_pointer(&pointer, &q, ());
    let (w, h) = s.state.size;
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
        return Err("Unexpected fullscreen extent".into());
    }
    let bg = tree::solid(s, w as i32, h as i32, 0x202040)?;
    tree::show(&s.surface, &bg, w as i32, h as i32);
    println!("Waiting for pointer enter");
    std::io::stdout().flush()?;
    s.until("pointer enter", |state| Ok(state.enter_serial.is_some()))?;
    let serial = s.state.enter_serial.unwrap();
    device.set_shape(serial, shape::Shape::Text);
    s.queue.roundtrip(&mut s.state)?;
    pointer.set_cursor(serial, None, 0, 0);
    s.queue.roundtrip(&mut s.state)?;
    let image = comp.create_surface(&q, ());
    pointer.set_cursor(serial, Some(&image), 3, 5);
    let opacity = if std::env::var("STRATA_TEST_CURSOR_OPACITY").as_deref() == Ok("1") {
        use wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1;
        let manager: WpAlphaModifierV1 = s.globals.bind(&q, 1..=1, ())?;
        let modifier = manager.get_surface(&image, &q, ());
        manager.destroy();
        Some(modifier)
    } else {
        None
    };
    let mut current: Option<wl_buffer::WlBuffer> = None;
    for i in 1..=16 {
        image.frame(&q, ());
        if let Some(modifier) = &opacity
            && i >= 14
        {
            // Keep the thirteenth attachment mapped. Only the multiplier changes.
            match i {
                14 => modifier.set_multiplier(0x8000_0000),
                15 => modifier.set_multiplier(0),
                _ => modifier.destroy(),
            }
            image.commit();
        } else {
            let color = if i % 2 == 0 { 0x40e080 } else { 0xf06020 };
            let tile = tree::solid(s, 32, 24, color)?;
            tree::show(&image, &tile, 32, 24);
            if let Some(old) = current.replace(tile) {
                old.destroy();
            }
        }
        s.until("cursor callback", |state| Ok(state.frames == i))?;
        if s.state.enter_serial != Some(serial) {
            return Err("cursor lost pointer focus".into());
        }
        if std::env::var_os("STRATA_CURSOR_STEP").is_some() {
            println!("cursor {i}");
            std::io::stdout().flush()?;
            if std::io::stdin().read_line(&mut String::new())? == 0 {
                return Err("cursor fixture input closed".into());
            }
        }
    }
    if let Some(last) = current {
        last.destroy();
    }
    image.destroy();
    s.queue.roundtrip(&mut s.state)?;
    println!("16 cursor image callbacks received without a new window frame");
    Ok(())
}
