//! Compare retained GLES output with a fresh repaint when one buffer is drawn in several places.
use smithay::{
    backend::{
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            element::{
                Id, Kind,
                solid::{SolidColorBuffer, SolidColorRenderElement},
            },
            gles::{GlesRenderer, GlesTexture},
        },
    },
    utils::{Rectangle, Transform},
};
use std::{error::Error, fs, hint::black_box, path::Path, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const SIZE: (i32, i32) = (320, 192);
const CLEAR: [f32; 4] = [0.06, 0.12, 0.18, 1.0];

fn pixels(gpu: &mut GlesRenderer, texture: &GlesTexture) -> Result<Vec<u8>> {
    let map = gpu.copy_texture(texture, Rectangle::from_size(SIZE.into()), Fourcc::Abgr8888)?;
    Ok(gpu.map_texture(&map)?.to_vec())
}

fn draw(
    gpu: &mut GlesRenderer,
    tracker: &mut OutputDamageTracker,
    target: &mut GlesTexture,
    age: usize,
    scene: &[SolidColorRenderElement],
) -> Result<(usize, i32)> {
    let mut framebuffer = gpu.bind(target)?;
    let result = tracker.render_output(gpu, &mut framebuffer, age, scene, CLEAR)?;
    let damage = result.damage.map(Vec::as_slice).unwrap_or_default();
    Ok((
        damage.len(),
        damage.iter().map(|rect| rect.size.w * rect.size.h).sum(),
    ))
}

fn capture(path: &Path) -> Result<()> {
    fs::create_dir(path)?;
    let device = EGLDevice::enumerate()?.next().ok_or("No EGL device")?;
    let display = unsafe { EGLDisplay::new(device) }?;
    let context = EGLContext::new(&display)?;
    let mut gpu = unsafe { GlesRenderer::new(context) }?;
    let before = SolidColorBuffer::new((64, 40), [0.9, 0.25, 0.1, 1.]);
    let mut after = before.clone();
    after.set_color([0.15, 0.72, 0.95, 1.]);
    let tile = |buffer: &SolidColorBuffer, x, y| {
        SolidColorRenderElement::from_buffer(buffer, (x, y), 1., 0.72, Kind::Unspecified)
    };
    let left = tile(&before, 18, 26);
    let middle = tile(&before, 119, 70);
    let right = tile(&before, 221, 115);
    let moved = tile(&before, 250, 138);
    let new_left = tile(&after, 18, 26);
    let new_middle = tile(&after, 119, 70);
    let clipped = tile(&after, -35, 165);
    let scenes = [
        ("initial", vec![&left, &middle, &right]),
        ("retire", vec![&left, &middle]),
        ("restore", vec![&left, &middle, &right]),
        ("move", vec![&left, &middle, &moved]),
        ("advance-left", vec![&new_left, &middle, &moved]),
        ("settled-mixed", vec![&new_left, &middle, &moved]),
        ("advance-middle", vec![&new_left, &new_middle, &moved]),
        ("clipped", vec![&new_left, &new_middle, &clipped]),
        ("retire-clipped", vec![&new_left, &new_middle]),
        ("one-copy", vec![&new_left]),
        ("no-copies", vec![]),
    ];
    let mut failed = 0;
    println!("buffers,stage,age,rectangles,repair_pixels,different_pixels");
    for buffers in [1, 2] {
        let mut targets: Vec<GlesTexture> = (0..buffers)
            .map(|_| gpu.create_buffer(Fourcc::Abgr8888, SIZE.into()))
            .collect::<std::result::Result<_, _>>()?;
        let mut last_submission = vec![None; buffers];
        let mut submissions = 0usize;
        let mut oracle = gpu.create_buffer(Fourcc::Abgr8888, SIZE.into())?;
        let tracker = || OutputDamageTracker::new(SIZE, 1., Transform::Normal);
        let mut retained = tracker();
        let mut full = tracker();
        for (step, (name, elements)) in scenes.iter().enumerate() {
            let slot = step % buffers;
            let age = last_submission[slot].map_or(0, |last: usize| submissions - last + 1);
            let scene: Vec<_> = elements.iter().map(|&element| element.clone()).collect();
            let (rectangles, area) =
                draw(&mut gpu, &mut retained, &mut targets[slot], age, &scene)?;
            if rectangles != 0 {
                submissions += 1;
                last_submission[slot] = Some(submissions);
            }
            draw(&mut gpu, &mut full, &mut oracle, 0, &scene)?;
            let actual = pixels(&mut gpu, &targets[slot])?;
            let expected = pixels(&mut gpu, &oracle)?;
            let different = actual
                .chunks_exact(4)
                .zip(expected.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            println!("{buffers},{name},{age},{rectangles},{area},{different}");
            for (label, data) in [("retained", actual), ("full", expected)] {
                image::save_buffer(
                    path.join(format!("{buffers}-{name}-{label}.png")),
                    &data,
                    SIZE.0 as u32,
                    SIZE.1 as u32,
                    image::ColorType::Rgba8,
                )?;
            }
            failed += usize::from(different != 0);
        }
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} frames differed from full composition").into())
    }
}

fn bench() -> Result<()> {
    // A partially transparent grid keeps every placement visible without opaque-region subtraction.
    println!("placements,shared_id,frames,elapsed_ns");
    for count in [1, 16, 128, 512, 1024] {
        for shared in [false, true] {
            let id = Id::new();
            let scene: Vec<_> = (0..count)
                .map(|slot| {
                    SolidColorRenderElement::new(
                        if shared { id.clone() } else { Id::new() },
                        Rectangle::new((slot % 32 * 8, slot / 32 * 4).into(), (8, 4).into()),
                        0usize,
                        [0.31, 0.1, 0.2, 0.5],
                        Kind::Unspecified,
                    )
                })
                .collect();
            let mut tracker = OutputDamageTracker::new((256, 128), 1., Transform::Normal);
            tracker.damage_output(0, &scene)?;
            for _ in 0..16 {
                assert!(tracker.damage_output(1, &scene)?.0.is_none());
            }
            for _ in 0..5 {
                let start = Instant::now();
                for _ in 0..256 {
                    assert!(
                        black_box(tracker.damage_output(1, black_box(&scene))?)
                            .0
                            .is_none()
                    );
                }
                println!("{count},{shared},256,{}", start.elapsed().as_nanos());
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(arg), None) if arg == "--bench" => bench(),
        (Some(path), None) => capture(Path::new(&path)),
        _ => Err("Usage: profile-element-placements OUTPUT_DIR | --bench".into()),
    }
}
