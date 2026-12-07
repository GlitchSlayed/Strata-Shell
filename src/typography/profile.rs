//! Repeatable, warm paint workload for the panel, calendar and settings tiles.
use super::*;
use crate::{icons::Icons, output_scale::Raster};
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "render profiling workload; requires installed Yaru icons"]
fn shell_label_and_icon_paint() {
    let mut text = Typography::default();
    let mut icons = Icons::default();
    let days: Vec<_> = (1..=31).map(|day| day.to_string()).collect();
    for scale in [1., 1.25, 1.75] {
        let mut pixels = Raster::new((384, 280), scale);
        let mut paint_text = |pixels: &mut Raster| {
            pixels.fill(18);
            for (i, day) in days.iter().enumerate() {
                let center = (16 + i as i32 % 7 * 33, 56 + i as i32 / 7 * 29);
                text.grid_label(pixels, (384, 280), center, day, 14., [237, 238, 239, 255]);
            }
            for (i, label) in [
                "Wed Dec 2  14:28",
                "Power Mode",
                "Balanced",
                "Wi-Fi",
                "العربية",
                "café 🌍",
            ]
            .iter()
            .enumerate()
            {
                text.draw_weight(
                    pixels,
                    (384, 280),
                    (201, 25 * i as i32),
                    label,
                    15.,
                    [250, 216, 208, 211],
                    false,
                    600,
                );
            }
        };
        let mut paint_icons = |pixels: &mut Raster| {
            pixels.fill(18);
            for (i, name) in [
                "audio-volume-medium-symbolic",
                "network-wireless-signal-good-symbolic",
                "battery-level-40-charging-symbolic",
                "bluetooth-active-symbolic",
                "display-brightness-symbolic",
                "system-shutdown-symbolic",
                "power-profile-performance-symbolic",
                "power-profile-balanced-symbolic",
            ]
            .iter()
            .enumerate()
            {
                assert!(icons.draw(
                    pixels,
                    (384, 280),
                    (i as i32 * 36, 12),
                    name,
                    "Yaru",
                    24,
                    [235; 4]
                ));
            }
        };
        for (role, paint) in [
            ("labels", &mut paint_text as &mut dyn FnMut(&mut Raster)),
            ("icons", &mut paint_icons),
        ] {
            paint(&mut pixels);
            let mut digest = DefaultHasher::new();
            pixels.hash(&mut digest);
            for trial in 0..7 {
                let start = Instant::now();
                for _ in 0..100 {
                    paint(black_box(&mut pixels));
                    black_box(&*pixels);
                }
                println!(
                    "paint,{role},{scale},{trial},{},{:016x}",
                    start.elapsed().as_nanos() / 100,
                    digest.finish()
                );
            }
        }
        println!("retained,{scale},{}", text.labels.retained_bytes());
    }
}

#[test]
#[ignore = "repeatable switcher caption paint and scene publication workload"]
fn switcher_caption_publication() {
    use crate::shell_ui::sprites::CaptionBatch;
    let logical = (620, 80);
    let mut text = Typography::default();
    let mut batch = CaptionBatch::default();
    let titles = ["Edit", "Terminal", "Music", "Camera", "Files", "Maps"];
    for scale in [1.25, 1.75] {
        let mut raster = Raster::new(logical, scale);
        for cycle in [false, true] {
            for gpu in [false, true] {
                let mut times = Vec::new();
                for iteration in 0..2048 {
                    let title = titles[if cycle {iteration % titles.len()} else {0}];
                    let now = Instant::now();
                    if gpu {
                        let mut sprites = Vec::new();
                        assert!(text.caption_sprites(&raster, (0, 0, 620, 80), (310, 12),
                            title, 13., [240; 4], &mut sprites));
                        batch.replace(sprites);
                        black_box(batch.pages());
                    } else {
                        text.draw(&mut raster, logical, (310, 12), title, 13., [240; 4], true);
                        black_box(&raster[..]);
                    }
                    if iteration >= 128 { times.push(now.elapsed().as_nanos()); }
                }
                times.sort_unstable();
                eprintln!("caption scale={scale} cycling={cycle} sprites={gpu} p50_ns={} p95_ns={}",
                    times[times.len()/2], times[times.len()*95/100]);
            }
        }
    }
}

#[test]
#[ignore = "profiles fitting and publishing the six visible application switcher captions"]
fn application_caption_row() {
    use crate::shell_ui::{caption::CaptionSlot, sprites::CaptionBatch};

    let logical_size = (688, 64);
    let mut text = Typography::default();
    let titles = ["Maps", "Edit", "Terminal", "Music", "Camera", "Files"];
    for scale in [1.25, 1.75] {
        let mut raster = Raster::new(logical_size, scale);
        for atlas in [false, true] {
            let mut batch = CaptionBatch::default();
            let mut times = Vec::new();
            for n in 0..1024 {
                let now = Instant::now();
                let mut placements = Vec::new();
                for (i, title) in titles.iter().enumerate() {
                    let slot = CaptionSlot {
                        bounds: (8 + i as i32 * 112, 8, 112, 35),
                        text_y: 17,
                        text_width: 104,
                    };
                    slot.paint(&mut text, &mut raster, logical_size, title, 13., [255; 4],
                        atlas.then_some(&mut placements));
                }
                batch.replace(placements);
                black_box(batch.pages());
                black_box(&raster[..]);
                if n >= 64 {
                    times.push(now.elapsed().as_nanos());
                }
            }
            times.sort_unstable();
            eprintln!("application-caption-row scale={scale} atlas={atlas} p50_ns={} p95_ns={}",
                times[times.len() / 2], times[times.len() * 95 / 100]);
        }
    }
}

#[test]
#[ignore = "profiles publication of the Yaru application switcher icon row"]
fn application_icon_row() {
    use crate::shell_ui::{icon::IconSlot, sprites::SpriteBatch};
    let names = ["org.gnome.Maps", "accessories-text-editor", "utilities-terminal",
        "rhythmbox", "camera-web", "org.gnome.Nautilus"];
    let mut icons = Icons::default();
    for scale in [1.25, 1.75] {
        let mut raster = Raster::new((688, 128), scale);
        for atlas in [false, true] {
            let mut batch = SpriteBatch::default();
            let mut times = Vec::new();
            for n in 0..512 {
                let start = Instant::now();
                let mut placements = Vec::new();
                for (i, name) in names.iter().enumerate() {
                    let slot = IconSlot { origin: (16 + i as i32 * 112, 15), extent: 96 };
                    assert!(slot.paint(&mut icons, &mut raster, name, "Yaru", [255; 4],
                        atlas.then_some(&mut placements)));
                }
                batch.replace(placements);
                black_box(batch.pages());
                black_box(&raster[..]);
                if n >= 32 { times.push(start.elapsed().as_nanos()); }
            }
            times.sort_unstable();
            eprintln!("app-icon-row scale={scale} atlas={atlas} p50_ns={} p95_ns={}",
                times[times.len() / 2], times[times.len() * 95 / 100]);
        }
    }
}

#[test]
#[ignore = "profiles warm shell label fitting with different whitespace and widths"]
fn fitting_shell_labels() {
    let mut typography = Typography::default();
    for (case, label, width) in [
        ("title", "Build output", 256),
        ("action", "View log", 84),
        ("trimmed", "  Wi-Fi  ", 160),
        ("multilingual", "ملفات 日本語", 256),
        ("normalized", "Open\t  recent\u{a0}file", 256),
        ("ellipsis", "An application with a sufficiently long window title", 104),
    ] {
        let fit = |text: &mut Typography| text.fitted_label(black_box(label), 15., width, 600);
        let expected = fit(&mut typography);
        for trial in 0..7 {
            let start = Instant::now();
            for _ in 0..4096 {
                black_box(fit(&mut typography));
            }
            eprintln!("fit,{case},{trial},{},{expected}", start.elapsed().as_nanos() / 4096);
        }
    }
}

#[test]
#[ignore = "profiles paragraph reuse during visible notification replacements"]
fn notification_preview_replacements() {
    let tail = "Compile\nLink\nTest\nPackage\nPublish\nDetails";
    let short = [format!("Build 0\n{tail}"), format!("Build 1\n{tail}")];
    let mixed = [
        "ملفات 日本語\nStatus 👩‍💻 e\u{301}\n\nline end".to_owned(),
        "ملفات 日本語\r\nStatus 👩‍💻 e\u{301}\r\n\r\nnew end".to_owned(),
    ];
    let long = ["an uncached paragraph ".repeat(32), "a separate paragraph ".repeat(32)];
    let unique: Vec<_> = (0..16).map(|i| {
        (0..6).map(|j| format!("Stage {i}/{j}")).collect::<Vec<_>>().join("\n")
    }).collect();
    for (name, texts, width, limit) in [
        ("status", short.as_slice(), 272, 6),
        ("mixed", mixed.as_slice(), 75, 6),
        ("unique", unique.as_slice(), 272, 6),
        ("long", long.as_slice(), 110, 6),
    ] {
        let mut font = Typography::default();
        for text in texts { black_box(font.wrap_preview(text, 13., width, limit)); }
        for trial in 0..7 {
            let start = Instant::now();
            for index in 0..128 {
                black_box(font.wrap_preview(&texts[index % texts.len()], 13., width, limit));
            }
            eprintln!("preview,{name},{trial},{}", start.elapsed().as_nanos() / 128);
        }
    }
}
