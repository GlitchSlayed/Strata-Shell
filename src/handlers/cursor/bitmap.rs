//! Convert only a bounded, committed SHM attachment. No client pointer, buffer
//! reference, or access to the Wayland display crosses into Winit's event pump.
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    input::pointer::CursorImageSurfaceData,
    reexports::{
        wayland_server::protocol::wl_surface::WlSurface, winit::cursor::CustomCursorSource,
    },
    utils::{Logical, Point},
    wayland::{
        compositor::{get_children, with_states},
        shm::with_buffer_contents,
    },
};

const MAX_EDGE: i32 = 256;

pub(crate) enum Bitmap {
    Unmapped,
    Unsupported,
    Ready(CustomCursorSource),
}

fn channel(premultiplied: u8, alpha: u8) -> u8 {
    // Winit accepts straight RGBA and floors when premultiplying for Wayland.
    // Round up here so forwarding a valid channel does not darken the image.
    if alpha == 0 {
        return 0;
    }
    (u16::from(premultiplied) * 255)
        .div_ceil(u16::from(alpha))
        .min(255) as u8
}

fn straight_rgba(bgra: &[u8], opacity: f32) -> [u8; 4] {
    // Apply the modifier in premultiplied space before unpremultiplying.
    // Rounding the original RGB to straight bytes first can lose a channel
    // when Winit multiplies it by the new, rounded alpha.
    let scaled = |c| (f32::from(c) * opacity).round() as u8;
    let a = scaled(bgra[3]);
    [
        channel(scaled(bgra[2]), a),
        channel(scaled(bgra[1]), a),
        channel(scaled(bgra[0]), a),
        a,
    ]
}

pub(crate) fn bitmap(surface: &WlSurface, scale: f64) -> Bitmap {
    let hotspot = with_states(surface, |states| {
        states
            .data_map
            .get::<CursorImageSurfaceData>()
            .map(|data| data.lock().unwrap().hotspot)
    });
    let Some(hotspot) = hotspot else {
        return Bitmap::Unsupported;
    };
    if !get_children(surface).is_empty() {
        return Bitmap::Unsupported;
    }
    with_renderer_surface_state(surface, |state| {
        let Some(buffer) = state.buffer() else {
            return Some(Bitmap::Unmapped);
        };
        let view = state.view()?;
        let area = state.buffer_size()?;
        let transform = state.buffer_transform();
        let buffer_scale = state.buffer_scale();
        let opacity = state.alpha_multiplier();
        let screen = view.dst.to_f64().to_physical(scale).to_i32_round::<i32>();
        let pixels = area.to_buffer(buffer_scale, transform);
        if ![screen.w, screen.h, pixels.w, pixels.h]
            .into_iter()
            .all(|edge| (1..=MAX_EDGE).contains(&edge))
        {
            return None;
        }
        let hot = hotspot.to_f64().to_physical(scale).to_i32_round::<i32>();
        if !(0..screen.w).contains(&hot.x) || !(0..screen.h).contains(&hot.y) {
            return None;
        }
        let mut source = vec![0u8; (pixels.w * pixels.h * 4) as usize];
        with_buffer_contents(buffer, |ptr, len, info| {
            if (info.width, info.height) != (pixels.w, pixels.h) {
                return None;
            }
            // SAFETY: Smithay guards the live mapping during this closure;
            // pack validates the complete offset, stride and copy length.
            unsafe { crate::shm_pixels::pack(ptr, len, info, &mut source) }.ok()
        })
        .ok()??;
        let mut rgba = Vec::with_capacity((screen.w * screen.h * 4) as usize);
        for y in 0..screen.h {
            for x in 0..screen.w {
                // Sample pixel centers in the logical view, including viewport
                // crops, buffer transforms, buffer scale and fractional output scale.
                let point = Point::<f64, Logical>::from((
                    view.src.loc.x + (f64::from(x) + 0.5) * view.src.size.w / f64::from(screen.w),
                    view.src.loc.y + (f64::from(y) + 0.5) * view.src.size.h / f64::from(screen.h),
                ));
                let src = point
                    .to_buffer(f64::from(buffer_scale), transform, &area.to_f64())
                    .to_i32_floor::<i32>();
                if !(0..pixels.w).contains(&src.x) || !(0..pixels.h).contains(&src.y) {
                    return None;
                }
                let at = ((src.y * pixels.w + src.x) * 4) as usize;
                rgba.extend_from_slice(&straight_rgba(&source[at..at + 4], opacity));
            }
        }
        CustomCursorSource::from_rgba(
            rgba,
            screen.w as u16,
            screen.h as u16,
            hot.x as u16,
            hot.y as u16,
        )
        .ok()
        .map(Bitmap::Ready)
    })
    .unwrap_or(Some(Bitmap::Unmapped))
    .unwrap_or(Bitmap::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opacity_scales_each_premultiplied_cursor_channel_once() {
        for opacity in [0., 0.25, 0.5, 0.75, 1.] {
            for alpha in 0..=255u8 {
                for component in 0..=alpha {
                    let input = [component, alpha, 0, alpha];
                    let [r, g, b, a] = straight_rgba(&input, opacity);
                    let output = [b, g, r].map(|c| (f32::from(c) * (f32::from(a) / 255.)) as u8);
                    let expected = input.map(|c| (f32::from(c) * opacity).round() as u8);
                    assert_eq!([output[0], output[1], output[2], a], expected);
                }
            }
        }
    }

    #[test]
    fn straight_alpha_round_trips_valid_wayland_channels() {
        for alpha in 1..=255u8 {
            for component in 0..=alpha {
                let straight = channel(component, alpha);
                assert_eq!(
                    (f32::from(straight) * (f32::from(alpha) / 255.)) as u8,
                    component
                );
            }
        }
        assert_eq!(channel(172, 0), 0);
        assert_eq!(channel(255, 12), 255);
    }
}
