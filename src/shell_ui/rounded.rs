//! Paint a rounded fill, outline or cutout into a compositor-owned RGBA raster.
use crate::output_scale::{Raster, rect};

type Color = [u8; 4];

/// A logical, source-over shape. Keep cutouts separate: clearing existing
/// content cannot be expressed as a transparent source-over fill.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Rounded {
    pub bounds: (i32, i32, i32, i32),
    pub radius: f32,
    pub fill: Color,
    pub stroke: Option<(Color, f32)>,
}

impl Rounded {
    pub fn paint(self, raster: &mut Raster) {
        paint(
            raster,
            self.bounds,
            self.radius,
            Some(self.fill),
            self.stroke,
            0,
        )
    }
}

pub(crate) fn paint(
    raster: &mut Raster,
    bounds: (i32, i32, i32, i32),
    radius: f32,
    fill: Option<Color>,
    stroke: Option<(Color, f32)>,
    clip_top: i32,
) {
    let (width, height) = raster.size;
    let (x, y, w, h) = rect(bounds, raster.scale);
    let left = x.max(0);
    let right = (x + w).min(width);
    if right <= left {
        return;
    }

    let half_w = w as f32 / 2.;
    let half_h = h as f32 / 2.;
    let r = (radius * raster.scale as f32)
        .min(half_w)
        .min(half_h)
        .max(0.);
    let stroke = stroke.map(|(ink, width)| (ink, width * raster.scale as f32));
    let stroke_width = stroke.map_or(0., |(_, width)| width);
    // Keep one extra device pixel for fractional coverage at the boundary.
    let edge_inset = (stroke_width.min(w.max(h) as f32).ceil() as i32).saturating_add(1);
    let corner_inset = edge_inset.max((r.ceil() as i32).saturating_add(1));
    for yy in y.max(clip_top).max(0)..(y + h).min(height) {
        let depth = (yy - y).min(y + h - 1 - yy);
        // Each row farther from the edge can extend the solid span by a pixel
        // on both sides. This inscribes a diagonal inside each circular corner.
        let margin = corner_inset - (depth - edge_inset).clamp(0, corner_inset - edge_inset);
        let middle = (x + margin).clamp(left, right);
        let end = (x + w - margin).clamp(middle, right);
        let row_start = yy as usize * width as usize * 4;
        let row = &mut raster[row_start..row_start + width as usize * 4];
        let dy = ((yy - y) as f32 + 0.5 - half_h).abs() - (half_h - r);

        if end > middle {
            let span = &mut row[middle as usize * 4..end as usize * 4];
            if depth >= edge_inset {
                fill_span(span, fill);
            } else {
                // The top or bottom edge has constant coverage across its straight section.
                Edge::new(dy - r, fill, stroke).blend(span);
            }
        }
        for xx in (left..middle).chain(end..right) {
            let dx = ((xx - x) as f32 + 0.5 - half_w).abs() - (half_w - r);
            let distance = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r;
            let start = xx as usize * 4;
            Edge::new(distance, fill, stroke).blend(&mut row[start..start + 4]);
        }
    }
}

fn fill_span(span: &mut [u8], fill: Option<Color>) {
    match fill {
        None => span.fill(0),
        Some(c) if c[3] == 255 => span.as_chunks_mut::<4>().0.fill(c),
        Some(c) => {
            // Red/blue and green/alpha use separate 16-bit lanes.
            const LANES: u32 = 0x00ff_00ff;
            let alpha = u32::from(c[3]);
            let inverse = 255 - alpha;
            let source = u32::from_le_bytes([c[0], c[1], c[2], 255]);
            let rb = (source & LANES) * alpha + 0x007f_007f;
            let ga = ((source >> 8) & LANES) * alpha + 0x007f_007f;
            let channels = |value: u32, base: u32| {
                let n = (value & LANES) * inverse + base;
                // floor(n / 255) per lane for 0 <= n <= 255*255+127.
                ((n + 0x0001_0001 + ((n >> 8) & LANES)) >> 8) & LANES
            };
            for pixel in span.as_chunks_mut::<4>().0 {
                let dest = u32::from_le_bytes(*pixel);
                let result = channels(dest, rb) | (channels(dest >> 8, ga) << 8);
                *pixel = result.to_le_bytes();
            }
        }
    }
}

/// Premultiplied source and destination weight for one antialiased coverage value.
struct Edge {
    source: [f32; 4],
    inverse: f32,
}

impl Edge {
    fn new(distance: f32, fill: Option<Color>, stroke: Option<(Color, f32)>) -> Self {
        let coverage = (0.5 - distance).clamp(0., 1.);
        let Some(color) = fill else {
            return Self {
                source: [0.; 4],
                inverse: 1. - coverage,
            };
        };
        let (ink, outline) = stroke.map_or((color, 0.), |(ink, width)| {
            (ink, coverage - (0.5 - distance - width).clamp(0., 1.))
        });
        let fill_alpha = (coverage - outline) * f32::from(color[3]) / 255.;
        let edge_alpha = outline * f32::from(ink[3]) / 255.;
        let alpha = fill_alpha + edge_alpha;
        let mut source = [0., 0., 0., 255. * alpha];
        for i in 0..3 {
            source[i] = f32::from(color[i]) * fill_alpha + f32::from(ink[i]) * edge_alpha;
        }
        Self {
            source,
            inverse: 1. - alpha,
        }
    }

    fn blend(&self, span: &mut [u8]) {
        let pixels = span.as_chunks_mut::<4>().0;
        if self.inverse == 0. {
            pixels.fill(self.source.map(|c| c.round() as u8));
        } else {
            for pixel in pixels {
                for (dest, source) in pixel.iter_mut().zip(self.source) {
                    *dest = (source + f32::from(*dest) * self.inverse).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
