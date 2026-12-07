use super::*;

/// Reference equation at each device-pixel center, independent of scanline splitting.
fn reference(
    raster: &mut Raster,
    bounds: (i32, i32, i32, i32),
    radius: f32,
    fill: Option<Color>,
    stroke: Option<(Color, f32)>,
    clip_top: i32,
) {
    let (x, y, w, h) = rect(bounds, raster.scale);
    let hw = w as f32 / 2.;
    let hh = h as f32 / 2.;
    let r = (radius * raster.scale as f32).min(hw).min(hh).max(0.);
    let width = raster.size.0;
    for yy in y.max(0).max(clip_top)..(y + h).min(raster.size.1) {
        for xx in x.max(0)..(x + w).min(width) {
            let dx = ((xx - x) as f32 + 0.5 - hw).abs() - (hw - r);
            let dy = ((yy - y) as f32 + 0.5 - hh).abs() - (hh - r);
            let d = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r;
            let coverage = (0.5 - d).clamp(0., 1.);
            let index = (yy * width + xx) as usize * 4;
            let scale = raster.scale as f32;
            let pixel = &mut raster[index..index + 4];
            if let Some(fill) = fill {
                let (ink, thickness) = stroke.unwrap_or((fill, 0.));
                let inside = (0.5 - d - thickness * scale).clamp(0., 1.);
                let outline = coverage - inside;
                let a = (coverage - outline) * f32::from(fill[3]) / 255.;
                let b = outline * f32::from(ink[3]) / 255.;
                for i in 0..3 {
                    pixel[i] = (f32::from(fill[i]) * a
                        + f32::from(ink[i]) * b
                        + f32::from(pixel[i]) * (1. - (a + b)))
                        .round() as u8;
                }
                pixel[3] = (255. * (a + b) + f32::from(pixel[3]) * (1. - (a + b))).round() as u8;
            } else {
                for c in pixel {
                    *c = (f32::from(*c) * (1. - coverage)).round() as u8;
                }
            }
        }
    }
}

#[test]
fn clipped_fractional_scanlines_match_the_reference_on_every_channel() {
    let cases = [
        ((-6, -3, 79, 42), 7.35, 0),
        ((-35, 13, 55, 1), 12., 0),
        ((8, 6, 49, 32), 0., 4),
        ((25, 5, 37, 37), 19., 0),
        ((18, 51, 71, 45), 11.7, 73),
        ((76, 16, 9, 34), 6., 0),
        ((-49, 7, 3, 0), 0., 0),
        ((2, -25, 1, 96), 1., 0),
        ((-30, -30, 144, 156), 18., 0),
    ];
    for scale in [0.5, 1., 1.25, 161. / 120., 1.75, 2., 4.] {
        let mut expected = Raster::new((83, 69), scale);
        for (i, p) in expected.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let alpha = (i.wrapping_mul(211) >> 4) as u8;
            *p = [
                (i * 3) as u8 & alpha,
                (i * 5) as u8 & alpha,
                (i * 7) as u8 & alpha,
                alpha,
            ];
        }
        let mut actual = Raster::new((83, 69), scale);
        actual.copy_from_slice(&expected);
        for (bounds, radius, clip) in cases {
            for fill in [
                None,
                Some([83, 31, 23, 127]),
                Some([203, 70, 19, 255]),
                Some([1, 7, 8, 0]),
            ] {
                for stroke in [None, Some(([9, 4, 103, 179], 1.3)), Some(([255; 4], 10.5))] {
                    paint(&mut actual, bounds, radius, fill, stroke, clip);
                    reference(&mut expected, bounds, radius, fill, stroke, clip);
                    if let Some(i) = expected.iter().zip(actual.iter()).position(|(a, b)| a != b) {
                        panic!(
                            "scale {scale}, bounds {bounds:?}, radius {radius}, fill {fill:?}, stroke {stroke:?}, byte {i}: {} != {}",
                            actual[i], expected[i]
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn solid_rgba_spans_round_every_channel_like_scalar_source_over() {
    let mut row = [[0u8; 4]; 256];
    for alpha in 0..=u8::MAX {
        for red in 0..=u8::MAX {
            let fill = [red, red.rotate_left(1), !red, alpha];
            let source = [fill[0], fill[1], fill[2], 255];
            let background = |i: u8| [i, !i, i.rotate_right(1), i.wrapping_add(41)];
            for (i, pixel) in row.iter_mut().enumerate() {
                *pixel = background(i as u8);
            }
            fill_span(row.as_flattened_mut(), Some(fill));
            for (i, pixel) in row.iter().enumerate() {
                let dst = background(i as u8);
                let expected = std::array::from_fn(|n| {
                    ((u32::from(source[n]) * u32::from(alpha)
                        + u32::from(dst[n]) * u32::from(255 - alpha)
                        + 127)
                        / 255) as u8
                });
                assert_eq!(*pixel, expected);
            }
        }
    }
}
