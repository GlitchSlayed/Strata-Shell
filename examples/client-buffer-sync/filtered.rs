//! Keep the same SHM texture across sampling changes. When its contents
//! change, use a fresh client allocation and damage only the edited texels.
use super::*;
use wayland_client::protocol::wl_output::Transform;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

pub(super) fn run(s: &mut Session, view: &WpViewport, (w, h): (u32, u32)) -> Result<()> {
    let pitch = w as usize * 4;
    let mut data = vec![0; pitch * h as usize];
    paint(&mut data, pitch, (w, h), 49);
    let mut current: Option<wl_buffer::WlBuffer> = None;
    for step in 0..=9 {
        let transform = match step {
            5 | 6 => Transform::Flipped90,
            7 | 8 => Transform::_90,
            _ => Transform::Normal,
        };
        s.surface.set_buffer_transform(transform);
        if matches!(step, 0 | 4 | 9) {
            view.set_source(-1., -1., -1., -1.);
        } else {
            // Pixel zero samples one texel outside the left crop. A patch
            // at x=1 must therefore be visible after a commit at step 3.
            view.set_source(2., 3.25, f64::from(w) / 2., f64::from(h) / 2.);
        }
        let patch = match step {
            0 => Some((0, 0, w, h)),
            2 => Some((15, 11, 8, 6)),
            3 => Some((1, 30, 1, 8)),
            6 => Some((28, 18, 7, 5)),
            8 => Some((33, h - 21, 4, 6)),
            _ => None,
        };
        if let Some((x, y, width, height)) = patch {
            if step != 0 {
                let color = [32, 64, step * 16, 255];
                for row in data
                    .chunks_exact_mut(pitch)
                    .skip(y as usize)
                    .take(height as usize)
                {
                    let start = 4 * x as usize;
                    for px in row[start..start + 4 * width as usize].chunks_exact_mut(4) {
                        px.copy_from_slice(&color);
                    }
                }
            }
            let buffer = tree::pixel_buffer(s, w as i32, h as i32, &data)?;
            s.surface.attach(Some(&buffer), 0, 0);
            s.surface
                .damage_buffer(x as i32, y as i32, width as i32, height as i32);
            if let Some(old) = current.replace(buffer) {
                old.destroy();
            }
        }
        // No frame callback: viewport/transform changes alone must request redraw.
        s.surface.commit();
        s.queue.roundtrip(&mut s.state)?;
        println!("filtered {step}");
        std::io::stdout().flush()?;
        if std::io::stdin().read_line(&mut String::new())? == 0 {
            return Err("missing filtered damage confirmation".into());
        }
    }
    current.unwrap().destroy();
    Ok(())
}

/// Multiples of eight give integral channel values at the chosen sample phases.
pub(super) fn paint(dst: &mut [u8], pitch: usize, (w, h): (u32, u32), point: u8) {
    for (y, row) in dst.chunks_exact_mut(pitch).take(h as usize).enumerate() {
        for (x, px) in row.chunks_exact_mut(4).take(w as usize).enumerate() {
            px.copy_from_slice(&[(y % 29) as u8 * 8, (x % 31) as u8 * 8, 241 - point, 255]);
        }
    }
}
