//! Render the same shell shapes through the GLES raster fallback and a single
//! Vulkan instance batch. These are additional frames, not a relaxation of
//! the original sampled-texture and external-buffer comparisons.
use super::{BYTES, EXTENT, INSTANCE_BYTES, SIZE, pattern};
use crate::shell_ui::rounded::Rounded;
use crate::vulkan::quad::{ROUNDED_STRIDE, pack_rounded};

pub(super) const SCALES: [f64; 5] = [1., 1.25, 1.5, 1.75, 2.];
pub(super) const COUNT: usize = 5;
pub(super) const BYTES_PER_BATCH: usize = COUNT * ROUNDED_STRIDE;

fn items() -> [Rounded; COUNT] {
    [
        crate::dash::indicator((11, 9), 64, false),
        Rounded {
            bounds: (18, 12, 27, 14),
            radius: 5.5,
            fill: [39, 126, 231, 169],
            stroke: Some(([252, 189, 111, 212], 1.25)),
        },
        crate::dash::indicator((32, 17), 64, true),
        Rounded {
            bounds: (35, 14, 12, 15),
            radius: 99.,
            fill: [0; 4],
            stroke: Some(([121, 240, 137, 192], 1.75)),
        },
        Rounded {
            bounds: (-5, 24, 22, 7),
            radius: 2.75,
            fill: [245, 121, 165, 255],
            stroke: None,
        },
    ]
}

pub(super) fn pack(storage: &mut [u8], scale: f64) {
    let start = BYTES as usize + INSTANCE_BYTES - BYTES_PER_BATCH;
    let batch = &mut storage[start..start + BYTES_PER_BATCH];
    for (item, dst) in items()
        .into_iter()
        .zip(batch.chunks_exact_mut(ROUNDED_STRIDE))
    {
        pack_rounded(item, scale, dst, EXTENT);
    }
}

/// Two independent source-over paths. Some fixed-function blend units
/// quantize each fragment to UNORM8 before multiplying the destination.
/// Insist on the exact alternate pixel rather than widening all tolerances.
pub(super) struct Reference {
    pub raster: Vec<[u8; 4]>,
    quantized: Vec<[u8; 4]>,
}

impl Reference {
    pub(super) fn matches_quantized(&self, index: usize, pixel: &[u8]) -> bool {
        let alternate = self.quantized[index];
        pixel == alternate
            && alternate
                .into_iter()
                .zip(self.raster[index])
                .all(|(a, b)| a.abs_diff(b) <= 2)
    }
}

/// Model a UNORM8 blend unit separately from the raster fallback. In
/// particular 190.5 rounds to even (190), not away from zero (191). The
/// destination is then scaled by this *rounded* alpha, once per draw.
fn quantized_over(item: Rounded, scale: f64, x: i32, y: i32, pixel: &mut [u8; 4]) {
    let (left, top, width, height) = crate::output_scale::rect(item.bounds, scale);
    if !(left..left + width).contains(&x) || !(top..top + height).contains(&y) {
        return;
    }
    let hw = f64::from(width) * 0.5;
    let hh = f64::from(height) * 0.5;
    let r = (f64::from(item.radius) * scale).clamp(0., hw.min(hh));
    let dx = (f64::from(x - left) + 0.5 - hw).abs() - hw + r;
    let dy = (f64::from(y - top) + 0.5 - hh).abs() - hh + r;
    let d = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r;
    let (stroke, thickness) = item.stroke.unwrap_or(([0; 4], 0.));
    let outside = (0.5 - d).clamp(0., 1.);
    let inside = (0.5 - d - f64::from(thickness) * scale).clamp(0., 1.);
    let premult = |[r, g, b, a]: [u8; 4], coverage: f64| {
        [b, g, r, 255].map(|n| f64::from(n) * f64::from(a) / 255. * coverage)
    };
    let fill = premult(item.fill, inside);
    let edge = premult(stroke, outside - inside);
    let src: [u8; 4] = std::array::from_fn(|i| (fill[i] + edge[i]).round_ties_even() as u8);
    let inverse = 255 - u32::from(src[3]);
    for (dest, src) in pixel.iter_mut().zip(src) {
        let remaining = (u32::from(*dest) * inverse + 127) / 255;
        *dest = src.saturating_add(remaining as u8);
    }
}

pub(super) fn expected(scale: f64, seed: u8) -> Reference {
    use crate::output_scale::Raster;
    let (w, h) = (SIZE.width as usize, SIZE.height as usize);
    let mut raster = Raster::new((w as i32, h as i32), scale);
    // Compare the top-left 96x64 physical region of a scaled logical scene.
    let stride = raster.size.0 as usize * 4;
    let mut result = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let pixel = pattern(x, y, seed);
            result.push(pixel);
            let [b, g, r, a] = pixel;
            let i = y * stride + x * 4;
            raster[i..i + 4].copy_from_slice(&[r, g, b, a]);
        }
    }
    let mut quantized = result.clone();
    for item in items() {
        item.paint(&mut raster);
        for y in 9..h {
            for x in 13..w {
                quantized_over(item, scale, x as i32, y as i32, &mut quantized[y * w + x]);
            }
        }
    }
    // Same external scissor as the existing crop. Do not translate the shapes.
    for y in 9..h {
        for x in 13..w {
            let i = y * stride + x * 4;
            result[y * w + x] = [raster[i + 2], raster[i + 1], raster[i], raster[i + 3]];
        }
    }
    Reference {
        raster: result,
        quantized,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_instances_follow_sampled_records_without_touching_the_source() {
        let len = BYTES as usize + INSTANCE_BYTES;
        let mut storage = vec![0xab; len + 16];
        for scale in SCALES {
            pack(&mut storage, scale);
            assert!(storage[..len - BYTES_PER_BATCH].iter().all(|&n| n == 0xab));
            assert!(storage[len..].iter().all(|&n| n == 0xab));
        }
        let batch = &storage[len - BYTES_PER_BATCH..len];
        let get = |item: usize, field: usize| {
            let i = item * ROUNDED_STRIDE + field * 4;
            f32::from_ne_bytes(batch[i..i + 4].try_into().unwrap())
        };
        assert_eq!((get(0, 4), get(0, 5), get(0, 6)), (12., 4., 4.));
        assert_eq!((get(2, 4), get(2, 5), get(2, 6)), (24., 4., 4.));
        assert_eq!(get(1, 7), 2.5);
        assert_eq!(get(3, 6), 12.);
        assert_eq!(get(3, 11), 0.);
        assert!(get(4, 0) < -1.);
        for i in 0..COUNT {
            for j in [8, 12] {
                for c in 0..3 {
                    assert!((0. ..=get(i, j + 3)).contains(&get(i, j + c)));
                }
            }
        }
    }

    #[test]
    fn layered_unorm_source_rounding_is_not_a_global_tolerance() {
        let expected = expected(2., 12);
        let i = 49 * SIZE.width as usize + 74;
        assert_eq!(expected.raster[i], [155, 174, 142, 255]);
        assert_eq!(expected.quantized[i], [157, 174, 142, 255]);
        assert!(expected.matches_quantized(i, &[157, 174, 142, 255]));
        assert!(!expected.matches_quantized(i, &[157, 175, 142, 255]));
    }

    #[test]
    fn scales_and_scissor_change_only_visible_shape_pixels() {
        let mut last = Vec::new();
        for scale in SCALES {
            let image = expected(scale, 0).raster;
            let mut changed = 0;
            for (i, pixel) in image.iter().enumerate() {
                let x = i % SIZE.width as usize;
                let y = i / SIZE.width as usize;
                if *pixel != pattern(x, y, 0) {
                    assert!(x >= 13 && y >= 9);
                    changed += 1;
                }
            }
            assert!(changed > 180);
            assert_ne!(image, last);
            last = image;
        }
    }
}
