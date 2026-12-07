//! Exercise the shared preview, capture and lock-screen draw path on GLES.
use super::*;
use smithay::backend::{
    egl::{EGLContext, EGLDevice, EGLDisplay},
    renderer::{
        ExportMem,
        element::{Id, Kind, solid::SolidColorRenderElement},
        utils::{CommitCounter, draw_render_elements},
    },
};

#[test]
#[ignore = "requires EGL/GLES with RGBA readback"]
fn clips_preserve_stacking_and_report_damage_even_outside_the_elements() {
    let device = EGLDevice::enumerate().unwrap().next().unwrap();
    let display = unsafe { EGLDisplay::new(device) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut gpu = unsafe { GlesRenderer::new(context) }.unwrap();
    let band = |x, width| Rectangle::new((x, 0).into(), (width, 4).into());
    let solid = |geometry, color: [f32; 4]| {
        SolidColorRenderElement::new(
            Id::new(),
            geometry,
            CommitCounter::default(),
            color,
            Kind::Unspecified,
        )
    };
    let whole = band(0, 12);
    let elements = [
        solid(band(3, 3), [1., 0., 0., 1.]),
        solid(band(4, 1), [0., 1., 0., 1.]),
        solid(band(1, 8), [0., 0., 1., 1.]),
    ];
    let buffer_size = (whole.size.w, whole.size.h).into();
    let mut texture: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, buffer_size).unwrap();
    for clips in [
        vec![],
        vec![band(0, 0)],
        vec![band(10, 2)],
        vec![whole],
        vec![band(1, 3), band(6, 3)],
        vec![band(1, 3), band(4, 3)],
    ] {
        for report_damage in [true, false] {
            let mut target = gpu.bind(&mut texture).unwrap();
            let mut frame = gpu
                .render(&mut target, whole.size, Transform::Normal)
                .unwrap();
            frame.clear([0., 0., 0., 1.].into(), &[whole]).unwrap();
            if report_damage {
                let draw = draw_render_elements::<GlesRenderer, _, SolidColorRenderElement>;
                assert!(draw(&mut frame, 1., &[], &clips).unwrap().is_none());
                let reported = draw(&mut frame, 1., &elements, &clips).unwrap();
                let expected: Vec<_> = clips.iter().copied().filter(|r| !r.is_empty()).collect();
                let merged = match expected.as_slice() {
                    [left, right] if left.overlaps_or_touches(*right) => vec![left.merge(*right)],
                    _ => expected,
                };
                let mut reported = reported.unwrap_or_default();
                reported.sort_by_key(|r| r.loc.x);
                assert_eq!(reported, merged);
            } else {
                smithay::backend::renderer::utils::draw_render_elements_in_damage::<
                    GlesRenderer,
                    _,
                    _,
                >(&mut frame, 1., &elements, &clips)
                .unwrap();
            }
            drop(frame.finish().unwrap());
            drop(target);
            let map = gpu
                .copy_texture(
                    &texture,
                    Rectangle::from_size(buffer_size),
                    Fourcc::Abgr8888,
                )
                .unwrap();
            for (i, pixel) in gpu.map_texture(&map).unwrap().chunks_exact(4).enumerate() {
                let x = (i % 12) as i32;
                let expected = if clips.iter().any(|r| r.contains((x, 0))) {
                    match x {
                        3..=5 => [255, 0, 0, 255],
                        1..=8 => [0, 0, 255, 255],
                        _ => [0, 0, 0, 255],
                    }
                } else {
                    [0, 0, 0, 255]
                };
                assert_eq!(
                    pixel, expected,
                    "pixel {i} for {clips:?}, report {report_damage}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires EGL/GLES with RGBA readback"]
fn updating_preview_clips_preserves_fractionally_sampled_texels() {
    use smithay::backend::renderer::ImportMem;
    let device = EGLDevice::enumerate().unwrap().next().unwrap();
    let display = unsafe { EGLDisplay::new(device) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut gpu = unsafe { GlesRenderer::new(context) }.unwrap();
    let pixels: Vec<_> = (0..41 * 29_u32)
        .flat_map(|i| [(i * 73) as u8, (i * 31 + i / 3) as u8, (i * 47) as u8, 255])
        .collect();
    let source = gpu
        .import_memory(&pixels, Fourcc::Abgr8888, (41, 29).into(), false)
        .unwrap();
    let size = (131, 87);
    let whole = Rectangle::from_size(size.into());
    let patches = [
        Rectangle::new((4, 8).into(), (7, 31).into()),
        Rectangle::new((18, 5).into(), (43, 19).into()),
        Rectangle::new((53, 36).into(), (71, 17).into()),
    ];
    for transform in [Transform::Normal, Transform::_90, Transform::Flipped270] {
        for scale in [1., 1.25, 1.75, 2.5] {
            let elements: Vec<_> = [(31.3, 25.6), (70.1, 41.25), (-8.5, 3.1)]
                .into_iter()
                .map(|location| {
                    TextureRenderElement::from_static_texture(
                        Id::new(),
                        gpu.context_id(),
                        location,
                        source.clone(),
                        1,
                        transform,
                        Some(0.75),
                        Some(Rectangle::new((1.35, 2.7).into(), (24.4, 18.2).into())),
                        Some((43, 31).into()),
                        None,
                        Kind::Unspecified,
                    )
                })
                .collect();
            let mut paint = |reference: bool| {
                let mut tex: GlesTexture =
                    gpu.create_buffer(Fourcc::Abgr8888, size.into()).unwrap();
                let mut fb = gpu.bind(&mut tex).unwrap();
                let mut frame = gpu
                    .render(&mut fb, whole.size, Transform::Flipped180)
                    .unwrap();
                frame.clear([0.1, 0.2, 0.3, 1.].into(), &[whole]).unwrap();
                for clip in patches {
                    frame
                        .with_context(|gl| unsafe {
                            gl.Scissor(
                                clip.loc.x,
                                size.1 - clip.loc.y - clip.size.h,
                                clip.size.w,
                                clip.size.h,
                            );
                        })
                        .unwrap();
                    if reference {
                        draw_render_elements::<GlesRenderer, _, _>(
                            &mut frame,
                            scale,
                            &elements,
                            &[whole],
                        )
                        .unwrap();
                    } else {
                        draw_preview_elements(&mut frame, scale, &elements, whole, clip).unwrap();
                    }
                }
                drop(frame.finish().unwrap());
                drop(fb);
                let map = gpu
                    .copy_texture(&tex, Rectangle::from_size(size.into()), Fourcc::Abgr8888)
                    .unwrap();
                gpu.map_texture(&map).unwrap().to_vec()
            };
            let a = paint(true);
            let b = paint(false);
            assert!(a.chunks_exact(4).any(|pixel| pixel != &a[..4]));
            let changed = a
                .chunks_exact(4)
                .zip(b.chunks_exact(4))
                .filter(|(x, y)| x != y)
                .count();
            assert_eq!(changed, 0, "{transform:?} at {scale}");
        }
    }
}
