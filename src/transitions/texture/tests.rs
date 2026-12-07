use super::*;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen, Renderer,
            element::{Element, Kind, RenderElement, memory::MemoryRenderBufferRenderElement},
            gles::GlesRenderer,
        },
    },
    utils::{Physical, Size},
};

#[test]
fn resolves_only_sampled_sources_and_retries_after_failure() {
    let a = MemoryRenderBuffer::default();
    let b = MemoryRenderBuffer::default();
    let mut f = Frame::default();
    assert_eq!(
        f.prepare_sources::<(), ()>(|_| panic!()).unwrap().count(),
        0
    );
    let rect = (1, 2, 3, 4);
    f.patch(Source::Incoming(&b), rect, rect, 0.7, None);
    f.patch(Source::Incoming(&b), rect, rect, 0.3, None);
    let mut calls = Vec::new();
    let mut record = |source: &MemoryRenderBuffer| {
        calls.push(std::ptr::eq(source, &b));
        calls.len()
    };
    let selected = f.prepare_sources(|s| Ok::<_, ()>(record(s))).unwrap();
    assert_eq!(selected.count(), 1);
    assert_eq!(selected.get(Source::Incoming(&b)), &1);
    f.patch(Source::Outgoing(&a), rect, rect, 0.9, None);
    f.patch(Source::Incoming(&b), rect, rect, 0.6, None);
    let failed = f.prepare_sources(|s| {
        if record(s) == 3 {
            Err("import failed")
        } else {
            Ok(())
        }
    });
    assert!(matches!(failed, Err("import failed")));
    let both = f.prepare_sources(|s| Ok::<_, ()>(record(s))).unwrap();
    assert_eq!(both.count(), 2);
    assert_eq!(both.get(Source::Outgoing(&a)), &5);
    assert_eq!(calls, [true, true, false, true, false]);
}

fn patterned(seed: i32) -> MemoryRenderBuffer {
    let pixels: Vec<u8> = (0..96)
        .flat_map(|y| {
            (0..112).flat_map(move |x| {
                let a = 61 + ((seed + 7 * x + 13 * y) % 192) as u8;
                [
                    (seed + x * 5) as u8 % a,
                    (seed * 2 + y * 7) as u8 % a,
                    (x ^ y) as u8 % a,
                    a,
                ]
            })
        })
        .collect();
    MemoryRenderBuffer::from_slice(
        &pixels,
        Fourcc::Abgr8888,
        (112, 96),
        1,
        Transform::Normal,
        None,
    )
}

fn poses<'a>(a: &'a MemoryRenderBuffer, b: &'a MemoryRenderBuffer, reversed: bool) -> Frame<'a> {
    let (old, new) = if reversed { (b, a) } else { (a, b) };
    let mut f = Frame::default();
    f.patch(
        Source::Outgoing(old),
        (3, 4, 21, 24),
        (11, 6, 27, 19),
        0.73,
        Some((12, 7, 24, 17)),
    );
    f.patch(
        Source::Incoming(new),
        (0, 0, 26, 25),
        (4, 12, 33, 22),
        0.51,
        None,
    );
    f.layers[1].damage = Some(std::sync::Arc::from([
        DeviceRect::new((1, 3).into(), (8, 7).into()),
        DeviceRect::new((11, 0).into(), (6, 6).into()),
    ]));
    f.patch(
        Source::Incoming(new),
        (13, 7, 27, 15),
        (40, 18, 29, 27),
        0.95,
        Some((41, 19, 25, 24)),
    );
    f.patch(
        Source::Outgoing(old),
        (5, 3, 20, 25),
        (-4, 32, 30, 21),
        0.28,
        None,
    );
    f
}

fn read_layers(
    gpu: &mut GlesRenderer,
    layers: &Frame<'_>,
    scale: f64,
    rounded: &GlesTexProgram,
    reference: bool,
) -> Vec<u8> {
    let size: Size<i32, Physical> = (
        crate::output_scale::px(61, scale),
        crate::output_scale::px(49, scale),
    )
        .into();
    let radius = 6.;
    let mut texture: GlesTexture = gpu
        .create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())
        .unwrap();
    let mut elements = Vec::new();
    let sources = if reference {
        for layer in &layers.layers {
            let (x, y, w, h) = crate::output_scale::rect(layer.src, scale);
            let (dx, dy, dw, dh) = crate::output_scale::rect(layer.dest, scale);
            let buffer = layer.source.buffer();
            elements.push(
                MemoryRenderBufferRenderElement::from_buffer(
                    gpu,
                    (f64::from(dx), f64::from(dy)),
                    buffer,
                    Some(layer.alpha),
                    Some(Rectangle::new(
                        (f64::from(x), f64::from(y)).into(),
                        (f64::from(w), f64::from(h)).into(),
                    )),
                    Some((dw, dh).into()),
                    Kind::Unspecified,
                )
                .unwrap(),
            );
        }
        None
    } else {
        Some(layers.prepare_sources(|b| b.import_texture(gpu)).unwrap())
    };
    {
        let mut target = gpu.bind(&mut texture).unwrap();
        let mut f = gpu
            .render(&mut target, size, Transform::Flipped180)
            .unwrap();
        f.clear(
            [0.12, 0.27, 0.04, 1.].into(),
            &[DeviceRect::from_size(size)],
        )
        .unwrap();
        for (i, layer) in layers.layers.iter().enumerate() {
            if let Some(sources) = &sources {
                layer.draw(&mut f, sources, scale, rounded, radius).unwrap();
            } else {
                let elem = &elements[i];
                if let Some(r) = layer.clip {
                    let (x, y, w, h) = crate::output_scale::rect(r, scale);
                    f.override_default_tex_program(
                        rounded.clone(),
                        vec![
                            Uniform::new("output_height", size.h as f32),
                            Uniform::new("region", [x as f32, y as f32, w as f32, h as f32]),
                            Uniform::new("radius", radius * scale as f32),
                        ],
                    );
                }
                let dest = elem.geometry(1.0.into());
                let whole = DeviceRect::from_size(dest.size);
                elem.draw(
                    &mut f,
                    elem.src(),
                    dest,
                    layer
                        .damage
                        .as_deref()
                        .unwrap_or(std::slice::from_ref(&whole)),
                    &[],
                    None,
                )
                .unwrap();
                if layer.clip.is_some() {
                    f.clear_tex_program_override();
                }
            }
        }
        drop(f.finish().unwrap());
    }
    let map = gpu
        .copy_texture(
            &texture,
            Rectangle::from_size((size.w, size.h).into()),
            Fourcc::Abgr8888,
        )
        .unwrap();
    gpu.map_texture(&map).unwrap().to_vec()
}

#[test]
#[ignore = "requires an EGL device with a GLES renderer"]
fn shared_sources_match_elements_across_scales_contexts_and_buffer_commits() {
    let mut a = patterned(29);
    let b = patterned(91);
    for instanced in [false, true] {
        let mut gpu = crate::presentation::test_gpu(instanced);
        let rounded = crate::effects::rounded_program(&mut gpu).unwrap();
        for scale in [0.75, 1., 1.25, 1.5, 1.75, 2.] {
            for reversed in [false, true] {
                let f = poses(&a, &b, reversed);
                let shared = read_layers(&mut gpu, &f, scale, &rounded, false);
                let reference = read_layers(&mut gpu, &f, scale, &rounded, true);
                assert!(
                    reference == shared,
                    "scale {scale}, reversed {reversed}, instancing {instanced}"
                );
            }
        }
        let before = read_layers(&mut gpu, &poses(&a, &b, false), 1.5, &rounded, false);
        a.render()
            .draw(|data| {
                for row in data.chunks_exact_mut(112 * 4).take(48) {
                    for px in row[..64 * 4].chunks_exact_mut(4) {
                        px.copy_from_slice(if instanced {
                            &[0, 63, 0, 99]
                        } else {
                            &[63, 0, 30, 99]
                        });
                    }
                }
                Ok::<_, ()>(vec![Rectangle::from_size((64, 48).into())])
            })
            .unwrap();
        let changed = poses(&a, &b, false);
        let after = read_layers(&mut gpu, &changed, 1.5, &rounded, false);
        assert!(after != before, "changed pixels reached the renderer");
        assert!(after == read_layers(&mut gpu, &changed, 1.5, &rounded, true));
    }
}

#[test]
#[ignore = "manual timing with warmed GLES textures"]
fn profile_warm_transition_preparation() {
    use std::{hint::black_box, time::Instant};
    let mut gpu = crate::presentation::test_gpu(true);
    let a = patterned(11);
    let b = patterned(31);
    let mut f = Frame::default();
    let area = (1, 2, 16, 12);
    for index in 0..32 {
        let source = if index % 2 == 0 {
            Source::Incoming(&a)
        } else {
            Source::Outgoing(&b)
        };
        f.patch(source, area, area, 0.7, None);
    }
    let shared = f.prepare_sources(|s| s.import_texture(&mut gpu)).unwrap();
    assert_eq!(shared.count(), 2);
    let src = Rectangle::new((1., 2.).into(), (16., 12.).into());
    let iterations = 5_000;
    for trial in 0..7 {
        for shared in [trial % 2 == 0, trial % 2 != 0] {
            let start = Instant::now();
            for _ in 0..iterations {
                let frame = black_box(&f);
                if shared {
                    black_box(
                        frame
                            .prepare_sources(|s| s.import_texture(&mut gpu))
                            .unwrap(),
                    );
                } else {
                    let mut elements = Vec::with_capacity(frame.layers.len());
                    for layer in &frame.layers {
                        let buffer = layer.source.buffer();
                        elements.push(
                            MemoryRenderBufferRenderElement::from_buffer(
                                &mut gpu,
                                (1., 2.),
                                buffer,
                                Some(layer.alpha),
                                Some(src),
                                Some((16, 12).into()),
                                Kind::Unspecified,
                            )
                            .unwrap(),
                        );
                    }
                    black_box(elements);
                }
            }
            println!(
                "trial={trial} shared={shared} prep_ns={}",
                start.elapsed().as_nanos() / iterations
            );
        }
    }
}

#[test]
#[ignore = "requires an EGL device with a GLES renderer"]
fn repainting_previous_and_current_popup_bounds_matches_full_frames() {
    use crate::output_damage::DamageSet;
    let mut gpu = crate::presentation::test_gpu(true);
    let rounded = crate::effects::rounded_program(&mut gpu).unwrap();
    let old = patterned(53);
    let new = patterned(71);
    for scale in [0.75, 1., 1.25, 1.5, 1.75, 2.] {
        let size = (
            crate::output_scale::px(78, scale),
            crate::output_scale::px(64, scale),
        );
        let whole = DeviceRect::from_size(size.into());
        let mut retained: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, size.into()).unwrap();
        let mut full: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, size.into()).unwrap();
        let mut previous = None;
        // Initial scene, popup, movement, reversal, replacement, dismissal and idle.
        for (i, shift) in [None, Some(-6), Some(13), Some(5), Some(40), None, None]
            .into_iter()
            .enumerate()
        {
            let mut pose = Frame::default();
            if let Some(dx) = shift {
                let tile = (dx + 5, 12, 22, 17);
                pose.clear.push((dx, 6, 33, 26));
                pose.patch(
                    Source::Outgoing(&old),
                    (1, 4, 19, 17),
                    tile,
                    0.5,
                    Some(tile),
                );
                pose.patch(
                    Source::Incoming(&new),
                    (0, 3, 20, 13),
                    (dx + 7, 19, 25, 13),
                    0.35,
                    None,
                );
            }
            let current = pose.footprint(scale, whole);
            let mut damage = DamageSet::default();
            for r in previous.into_iter().chain(current) {
                damage.add(r);
            }
            if i == 0 {
                damage.add(whole);
            }
            if i == 6 {
                assert!(damage.as_slice().is_empty());
            }
            if i > 0 {
                assert!(damage.pixels() < i64::from(size.0) * i64::from(size.1));
            }
            previous = current;
            let sources = pose
                .prepare_sources(|buffer| buffer.import_texture(&mut gpu))
                .unwrap();
            for (texture, clips) in [
                (&mut full, DamageSet::from(whole)),
                (&mut retained, damage.composition_clips()),
            ] {
                if clips.as_slice().is_empty() {
                    continue;
                }
                let mut target = gpu.bind(texture).unwrap();
                let mut frame = gpu
                    .render(&mut target, size.into(), Transform::Flipped180)
                    .unwrap();
                for r in clips.as_slice() {
                    frame
                        .with_context(|gl| unsafe {
                            gl.Scissor(r.loc.x, size.1 - r.loc.y - r.size.h, r.size.w, r.size.h);
                        })
                        .unwrap();
                    frame
                        .draw_solid(whole, &[whole], [0.22, 0.07, 0.13, 1.].into())
                        .unwrap();
                    let clear = pose.clear_regions(scale, whole);
                    if !clear.is_empty() {
                        frame
                            .draw_solid(whole, &clear, [0.13, 0.04, 0.09, 0.51].into())
                            .unwrap();
                    }
                    for layer in &pose.layers {
                        layer
                            .draw(&mut frame, &sources, scale, &rounded, 8.)
                            .unwrap();
                    }
                }
                drop(frame.finish().unwrap());
            }
            let mut read = |t: &GlesTexture| {
                let map = gpu
                    .copy_texture(t, Rectangle::from_size(size.into()), Fourcc::Abgr8888)
                    .unwrap();
                gpu.map_texture(&map).unwrap().to_vec()
            };
            let reference = read(&full);
            assert!(read(&retained) == reference, "scale {scale}, pose {i}");
        }
    }
}
