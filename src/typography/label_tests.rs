//! Compare compositor labels against cosmic-text's independent Buffer::draw path.
use super::*;
use crate::output_scale::{Raster, px};
use cosmic_text::Color;

#[test]
fn retained_glyphs_match_direct_drawing_after_layout_and_theme_changes() {
    let mut typography = Typography::default();
    for (scale, gnome_font) in [(1., false), (1.75, false), (1.75, true), (1.25, false)] {
        typography.configure(
            &crate::config::Config {
                gnome_font,
                ..Default::default()
            },
            None,
        );
        let long = "abcdef العربية 🍊 ".repeat(16);
        for (logical, text, style) in [
            ((61, 39), " 21 ", TextStyle::Tabular(700)),
            ((93, 64), "العربية\nhello café", TextStyle::Italic(400)),
            ((61, 39), "❤️  👩‍💻", TextStyle::DefaultDigits(400)),
            ((43, 38), long.as_str(), TextStyle::DefaultDigits(600)),
            ((43, 38), "  ", TextStyle::DefaultDigits(400)),
        ] {
            let mut raster = Raster::new(logical, scale);
            let (w, h) = raster.size;
            let size = 14. * scale as f32;
            let mut reference = Buffer::new(&mut typography.fonts, Metrics::new(size, size * 1.35));
            reference.set_size(&mut typography.fonts, Some(w as f32), None);
            reference.set_text(
                &mut typography.fonts,
                text,
                &typography.face.attrs(style),
                Shaping::Advanced,
            );
            if reference.layout_runs().any(|run| run.rtl) {
                for line in &mut reference.lines {
                    line.set_align(Some(cosmic_text::Align::Left));
                }
            }
            reference.shape_until_scroll(&mut typography.fonts, false);
            let width = reference
                .layout_runs()
                .map(|run| run.line_w)
                .fold(0., f32::max);
            for (align, point, color) in [
                (Align::Left, (-3, -4), [26, 17, 236, 0]),
                (Align::Left, (-3, -4), [10, 65, 143, 171]),
                (Align::Center, (19, 27), [250, 192, 211, 255]),
                (Align::Right, (60, -1), [232, 175, 12, 89]),
                (Align::InkCenter, (23, 14), [230, 183, 149, 224]),
            ] {
                let mut expected = vec![31u8; raster.len()];
                let mut samples = Vec::new();
                reference.draw(
                    &mut typography.fonts,
                    &mut typography.cache,
                    Color::rgb(color[0], color[1], color[2]),
                    |x, y, _, _, c| samples.push((x, y, c)),
                );
                let (mut x, mut y) = (px(point.0, scale), px(point.1, scale));
                match align {
                    Align::Left => {}
                    Align::Center => x -= (width * 0.5).round() as i32,
                    Align::Right => x -= width.round() as i32,
                    Align::InkCenter => {
                        let ink = samples.iter().filter(|(_, _, c)| c.a() >= 32);
                        if let Some(min_x) = ink.clone().map(|s| s.0).min() {
                            x -= (min_x + ink.clone().map(|s| s.0).max().unwrap() + 1) / 2;
                            y -= (ink.clone().map(|s| s.1).min().unwrap()
                                + ink.map(|s| s.1).max().unwrap()
                                + 1)
                                / 2;
                        } else {
                            samples.clear();
                        }
                    }
                }
                for (dx, dy, c) in samples {
                    let (col, row) = (x + dx, y + dy);
                    if !(0..w).contains(&col) || !(0..h).contains(&row) {
                        continue;
                    }
                    let index = (row * w + col) as usize * 4;
                    let a = (u32::from(c.a()) * u32::from(color[3]) + 127) / 255;
                    for (ch, fg) in [c.r(), c.g(), c.b(), 255].into_iter().enumerate() {
                        expected[index + ch] = ((u32::from(fg) * a
                            + u32::from(expected[index + ch]) * (255 - a))
                            / 255) as u8;
                    }
                }
                raster.fill(31);
                typography.draw_aligned(
                    &mut raster,
                    logical,
                    point,
                    text,
                    14.,
                    color,
                    align,
                    style,
                );
                assert_eq!(
                    raster.iter().zip(&expected).position(|(a, b)| a != b),
                    None,
                    "scale {scale}, font preset {gnome_font}, label {text:?}"
                );
            }
        }
    }
}

#[test]
fn glyph_sprites_preserve_shaping_color_and_atomic_raster_fallback() {
    let logical = (240, 76);
    let slot = (0, 0, logical.0, logical.1);
    let origin = (118, 12);
    let mut text = Typography::default();
    for (scale, gnome_font) in [(1.25, false), (1.75, true)] {
        text.configure(&crate::config::Config { gnome_font, ..Default::default() }, None);
        for title in ["Terminal", "Settings · 👩‍💻", "مِلَفّ café", "AAA", "   "] {
            for color in [[241, 234, 207, 255], [35, 129, 194, 143]] {
                let mut direct = Raster::new(logical, scale);
                direct.fill(31);
                let mut composite = Raster::new(logical, scale);
                composite.fill(31);
                let mut sprites = Vec::new();
                assert!(text.caption_sprites(&direct, slot, origin, title, 13., color, &mut sprites));
                let mut repaint = Vec::new();
                assert!(text.caption_sprites(&direct, slot, origin, title, 13., color, &mut repaint));
                assert!(sprites == repaint, "a warm repaint shares its glyph images");
                for sprite in &sprites { sprite.paint(&mut composite); }
                text.draw(&mut direct, logical, origin, title, 13., color, true);
                let worst = composite.iter().zip(direct.iter()).map(|(a,b)| a.abs_diff(*b)).max().unwrap();
                assert!(worst <= 2, "{title:?} at {scale}x differed by {worst}");
                assert!(!text.caption_sprites(&direct, (0, 0, 120, 76), origin, "terminal",
                    13., color, &mut sprites));
                assert!(sprites == repaint, "a partially fitting label must roll back every glyph");
            }
        }
    }
}
