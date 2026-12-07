use super::*;

#[test]
fn reversing_compact_motion_preserves_tile_position() {
    for t in [0., 0.02, 0.25, 0.5, 0.8, 1.] {
        let forward = 1. - (1.0_f32 - t).powi(4);
        let reverse = (1. - reverse_compact_fraction(t)).powi(4);
        assert!((reverse - forward).abs() < 0.00001);
    }
    assert_eq!(reverse_compact_fraction(2.), 0.);
}

fn layout() -> crate::quick_settings::Layout {
    crate::quick_settings::Layout::new(
        (600, 720),
        crate::quick_settings::Style::default(),
        false,
        true,
        3,
        true,
    )
}

#[test]
fn snapshots_share_tiles_and_cards_and_compare_only_visible_tile_geometry() {
    let tiles = Tiles(Arc::new(layout()));
    let rows = Arc::from([(32, 15, 36), (7, 54, 44)]);
    let view = View::Quick(false, tiles.clone(), Arc::clone(&rows));
    let View::Quick(_, copied, cards) = view.clone() else {
        unreachable!()
    };
    assert!(Arc::ptr_eq(&tiles.0, &copied.0));
    assert!(Arc::ptr_eq(&rows, &cards));
    let mut changed = layout();
    changed.audio_limit = 150;
    assert!(tiles == Tiles(Arc::new(changed)));
    let mut changed = layout();
    changed.mode_arrow = false;
    assert!(tiles != Tiles(Arc::new(changed)));
    assert!(tiles != Tiles(Arc::new(layout().compact(true, false))));
}

#[test]
fn compact_batch_precedes_tiles_and_preserves_cropped_output_fallback() {
    let build = |layout: crate::quick_settings::Layout, size| Snapshot {
        rect: layout.bounds,
        size,
        scale: 1.25,
        view: View::Quick(layout.compact, Tiles(Arc::new(layout)), Rows::default()),
        buffer: MemoryRenderBuffer::default(),
    };
    let old = build(layout(), (600, 720));
    let mut new = build(layout().compact(true, false), old.size);
    let View::Quick(_, tiles, _) = &old.view else {
        unreachable!()
    };
    let damage = chrome_damage(old.rect, tiles, old.scale);
    assert!(damage.len() > 1);
    fn frame_at<'a>(old: &'a Snapshot, new: &'a Snapshot, damage: &Arc<[DeviceRect]>) -> Frame<'a> {
        let mut f = Frame {
            quick: false,
            clear: Vec::new(),
            layers: Vec::new(),
        };
        f.compact(old, new, damage, 0.12, 0.25);
        f
    }
    let frame = frame_at(&old, &new, &damage);
    assert!(frame.quick);
    let first = &frame.layers[0];
    assert!(Arc::ptr_eq(first.damage.as_ref().unwrap(), &damage));
    assert_eq!(
        (first.src, first.dest, first.clip),
        (old.rect, old.rect, None)
    );
    assert_eq!(first.alpha, 0.75f32.powi(4));
    assert!(frame.layers[1..].iter().all(|l| l.damage.is_none()));
    new.size.1 = 120;
    let short = frame_at(&old, &new, &damage);
    assert!(!short.quick);
    assert_eq!(short.layers.len(), 1);
    assert!(short.layers[0].damage.is_none());
}

#[test]
#[ignore = "requires an EGL device with a GLES renderer"]
fn batched_chrome_matches_individual_texture_draws_at_fractional_scale() {
    for allow_instancing in [true, false] {
        compare_chrome_draws(allow_instancing);
    }
}

fn compare_chrome_draws(allow_instancing: bool) {
    use smithay::{
        backend::{
            allocator::Fourcc,
            renderer::{
                Bind, ExportMem, Frame as _, ImportMem, Offscreen, Renderer,
                gles::{GlesRenderer, GlesTexture},
            },
        },
        utils::Transform,
    };
    let mut gpu = crate::presentation::test_gpu(allow_instancing);
    let mut layout = layout();
    layout.tiles = vec![(9, 13, 18, 15), (33, 13, 23, 15), (9, 33, 18, 12)];
    let tiles = Tiles(Arc::new(layout));
    let bounds = (3, 7, 64, 49);
    let direct = rectangle(bounds).subtract_rects(tiles.iter().map(|t| rectangle(t.rect)));
    for scale in [0.75, 1., 1.25, 1.5, 1.75, 2.] {
        let size = (
            crate::output_scale::px(79, scale),
            crate::output_scale::px(65, scale),
        )
            .into();
        let whole = DeviceRect::from_size(size);
        let phys = |r| {
            let (x, y, w, h) = crate::output_scale::rect(r, scale);
            DeviceRect::new((x, y).into(), (w, h).into())
        };
        let rgba: Vec<u8> = (0..size.h)
            .flat_map(|y| {
                (0..size.w).flat_map(move |x| {
                    let alpha = 64 + (x * 7 + y * 11) as u8 % 179;
                    [
                        (x * 71 + y * 3) as u8 % alpha,
                        (y * 53) as u8 % alpha,
                        (x ^ y) as u8 % alpha,
                        alpha,
                    ]
                })
            })
            .collect();
        let src = gpu
            .import_memory(&rgba, Fourcc::Abgr8888, (size.w, size.h).into(), false)
            .unwrap();
        let regions = chrome_damage(bounds, &tiles, scale);
        for alpha in [1., 0.93, 0.5, 0.22, 0.003] {
            let draw = |gpu: &mut GlesRenderer, batched| {
                let mut texture: GlesTexture = gpu
                    .create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())
                    .unwrap();
                {
                    let mut target = gpu.bind(&mut texture).unwrap();
                    let mut f = gpu
                        .render(&mut target, size, Transform::Flipped180)
                        .unwrap();
                    f.clear([0.16, 0.03, 0.41, 1.].into(), &[whole]).unwrap();
                    // Include a translucent fill cropped at the left and bottom output edges.
                    let clear = Frame {
                        clear: vec![(-5, 10, 18, 22), (29, 41, 31, 37), (57, 8, 4, 7)],
                        layers: Vec::new(),
                        quick: false,
                    };
                    let tint = [0.2 * alpha, 0.7 * alpha, 0.4 * alpha, alpha].into();
                    if batched {
                        f.draw_solid(whole, &clear.clear_regions(scale, whole), tint)
                            .unwrap();
                    } else {
                        for area in clear.clear {
                            let area = phys(area);
                            f.draw_solid(area, &[DeviceRect::from_size(area.size)], tint)
                                .unwrap();
                        }
                    }
                    let mut patch = |r: DeviceRect, damage: &[DeviceRect]| {
                        let src_rect = Rectangle::new(
                            (f64::from(r.loc.x), f64::from(r.loc.y)).into(),
                            (f64::from(r.size.w), f64::from(r.size.h)).into(),
                        );
                        f.render_texture_from_to(
                            &src,
                            src_rect,
                            r,
                            damage,
                            &[],
                            Transform::Normal,
                            alpha,
                            None,
                            &[],
                        )
                        .unwrap();
                    };
                    if batched {
                        patch(phys(bounds), &regions);
                    } else {
                        for part in &direct {
                            let r = phys(coords(*part));
                            patch(r, &[DeviceRect::from_size(r.size)]);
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
            };
            let reference = draw(&mut gpu, false);
            let batched = draw(&mut gpu, true);
            let mismatch = reference.iter().zip(&batched).position(|(a, b)| a != b);
            assert_eq!(
                mismatch, None,
                "scale {scale}, opacity {alpha}, instancing allowed {allow_instancing}"
            );
        }
    }
}
