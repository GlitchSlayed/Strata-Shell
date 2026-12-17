use super::*;
use smithay::backend::renderer::Offscreen;

// Imported linear scanout buffers expose their first memory row at GLES y=0.
// Read the bound target in memory order and compare it to top-down KMS RGB.
#[test]
#[ignore = "requires a working EGL device"]
fn gpu_output_matches_kms_row_order_across_sparse_repair() {
    let mut gpu = EGLDevice::enumerate()
        .unwrap()
        .find_map(|d| renderer(d).ok())
        .expect("EGL device");
    let size = (37, 23);
    let whole = Region::from_size(size.into());
    let mut source: GlesTexture = gpu.create_buffer(OUTPUT_FORMAT, size.into()).unwrap();
    let mut dest: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, size.into()).unwrap();
    let left = Region::new((2, 3).into(), (11, 5).into());
    let right = Region::new((26, 14).into(), (7, 6).into());
    for pass in 0..2 {
        {
            let mut target = gpu.bind(&mut source).unwrap();
            let mut frame = gpu
                .render(&mut target, size.into(), Transform::Flipped180)
                .unwrap();
            if pass == 0 {
                frame.clear([0., 0., 0., 1.].into(), &[whole]).unwrap();
                frame
                    .draw_solid(whole, &[left], [1., 0., 0., 1.].into())
                    .unwrap();
            } else {
                frame
                    .draw_solid(whole, &[right], [0., 1., 0., 1.].into())
                    .unwrap();
            }
            frame.finish().unwrap().wait().unwrap();
        }
        {
            let mut target = gpu.bind(&mut dest).unwrap();
            copy_to_scanout(
                &mut gpu,
                &mut target,
                &source,
                whole,
                &[if pass == 0 { whole } else { right }],
            )
            .unwrap()
            .wait()
            .unwrap();
        }
        let map = gpu
            .copy_texture(&dest, Rectangle::from_size(size.into()), Fourcc::Abgr8888)
            .unwrap();
        let bytes = gpu.map_texture(&map).unwrap();
        for (i, rgba) in bytes.chunks_exact(4).enumerate() {
            let pos = ((i as i32) % size.0, (i as i32) / size.0);
            let expected = if left.contains(pos) {
                [255, 0, 0, 255]
            } else if pass == 1 && right.contains(pos) {
                [0, 255, 0, 255]
            } else {
                [0, 0, 0, 255]
            };
            assert_eq!(rgba, expected, "pass {pass}, pixel {pos:?}");
        }
    }
}

#[test]
#[ignore = "requires a working EGL device"]
fn completed_output_replaces_stale_scanout_colors_inside_each_repair() {
    let mut gpu = crate::presentation::test_gpu(true);
    let size = (19, 11);
    let whole = Region::from_size(size.into());
    let repairs = [
        Region::new((1, 2).into(), (4, 3).into()),
        Region::new((13, 8).into(), (5, 2).into()),
    ];
    let mut stage = gpu.create_buffer(OUTPUT_FORMAT, size.into()).unwrap();
    let mut destination = gpu.create_buffer(Fourcc::Abgr8888, size.into()).unwrap();
    {
        let mut target = gpu.bind(&mut stage).unwrap();
        let mut frame = gpu
            .render(&mut target, size.into(), Transform::Flipped180)
            .unwrap();
        // The RGBA allocation backing an XRGB stage can contain arbitrary alpha.
        frame.clear([0.25, 0., 0., 0.25].into(), &[whole]).unwrap();
        frame.finish().unwrap().wait().unwrap();
    }
    for stale in [[0., 1., 0., 1.], [0., 0., 1., 1.]] {
        {
            let mut target = gpu.bind(&mut destination).unwrap();
            let mut frame = gpu
                .render(&mut target, size.into(), Transform::Normal)
                .unwrap();
            frame.clear(stale.into(), &[whole]).unwrap();
            frame.finish().unwrap().wait().unwrap();
            copy_to_scanout(&mut gpu, &mut target, &stage, whole, &repairs)
                .unwrap()
                .wait()
                .unwrap();
        }
        let readback = gpu
            .copy_texture(
                &destination,
                Rectangle::from_size(size.into()),
                Fourcc::Abgr8888,
            )
            .unwrap();
        let bytes = gpu.map_texture(&readback).unwrap();
        for (index, pixel) in bytes.chunks_exact(4).enumerate() {
            let position = (index as i32 % size.0, index as i32 / size.0);
            let expected = if repairs.iter().any(|r| r.contains(position)) {
                [64, 0, 0, 255]
            } else {
                stale.map(|channel| (channel * 255.) as u8)
            };
            assert_eq!(pixel, expected, "scanout pixel {position:?}");
        }
    }
}

#[test]
#[ignore = "requires a working EGL device"]
fn software_repair_preserves_pitch_row_order_and_opaque_pixels() {
    let mut gpu = crate::presentation::test_gpu(true);
    let size = (37, 23);
    let whole = Region::from_size(size.into());
    let upper = Region::from_size((size.0, 9).into());
    let mut stage = gpu.create_buffer(OUTPUT_FORMAT, size.into()).unwrap();
    {
        let mut target = gpu.bind(&mut stage).unwrap();
        let mut frame = gpu.render(&mut target, size.into(), Transform::Flipped180).unwrap();
        frame.clear([0.25, 0.5, 0.75, 0.5].into(), &[whole]).unwrap();
        frame.clear([0.75, 0.25, 0., 0.25].into(), &[upper]).unwrap();
        frame.finish().unwrap().wait().unwrap();
    }
    let repairs = [
        Region::new((0, 0).into(), (5, 4).into()),
        Region::new((13, 7).into(), (11, 6).into()),
        Region::new((34, 21).into(), (3, 2).into()),
    ];
    // Include padding and deliberately misalign the slice. Only repaired
    // pixels can change, including when a rectangle crosses the color split.
    let pitch = size.0 as usize * 4 + 12;
    for regions in [&repairs[..], &[whole][..]] {
        let mut slot = vec![0x5a; pitch * size.1 as usize + 2];
        let len = slot.len();
        read_pixels(&mut gpu, &mut stage, size.1, pitch, &mut slot[1..len - 1], regions).unwrap();
        assert_eq!((slot[0], slot[len - 1]), (0x5a, 0x5a));
        for (y, row) in slot[1..len - 1].chunks_exact(pitch).enumerate() {
            let (pixels, padding) = row.split_at(size.0 as usize * 4);
            assert!(padding.iter().all(|&byte| byte == 0x5a));
            for (x, pixel) in pixels.chunks_exact(4).enumerate() {
                let point = (x as i32, y as i32);
                let expected = if !regions.iter().any(|r| r.contains(point)) {
                    [0x5a; 4]
                } else if upper.contains(point) {
                    [0, 64, 191, 255]
                } else {
                    [191, 128, 64, 255]
                };
                assert_eq!(pixel, expected, "scanout pixel {point:?}");
            }
        }
    }
}
