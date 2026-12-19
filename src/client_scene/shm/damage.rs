//! Project changes against both visible stacks. A child's draw index is not
//! its identity: a hidden sibling can enter or leave the list at any time.
use super::{Id, LayerStamp, SampledLayer, SampledScene};
use crate::output_damage::{DamageSet, Region};
use smithay::backend::renderer::element::surface::aligned_damage;

impl From<&SampledLayer> for LayerStamp {
    fn from(layer: &SampledLayer) -> Self {
        Self {
            surface: layer.surface.clone(),
            attachment: Id::from_wayland_resource(&*layer.buffer),
            commit: layer.damage.current_commit(),
            raster: layer.raster,
            source: layer.source,
            transform: layer.transform,
            opacity: layer.opacity,
            opaque: layer.opaque,
            bounds: layer.bounds,
        }
    }
}

impl LayerStamp {
    /// Project raw damage before clipping it against the output and covering layers.
    /// A linear sample may see a changed texel just outside the viewport, so
    /// expand first. The exact grid path must not pay for that extra footprint.
    fn project(
        &self,
        dirty: smithay::utils::Rectangle<i32, super::BufferCoords>,
    ) -> Option<Region> {
        use smithay::utils::{Physical, Rectangle};
        if let Some(source) = super::aligned_source(self.source, self.transform, self.bounds) {
            return aligned_damage(dirty, source, self.transform);
        }
        let mut footprint = dirty.to_f64();
        footprint.loc.x -= 1.;
        footprint.loc.y -= 1.;
        footprint.size.w += 2.;
        footprint.size.h += 2.;
        let clipped = footprint.intersection(self.source)?;
        let size = self.transform.transform_size(self.source.size);
        let start = clipped.loc - self.source.loc;
        let finish = start + clipped.size;
        let project = |point| {
            let p = self.transform.transform_point_in(point, &self.source.size);
            smithay::utils::Point::<f64, Physical>::from((
                p.x * f64::from(self.bounds.size.w) / size.w,
                p.y * f64::from(self.bounds.size.h) / size.h,
            ))
        };
        Rectangle::bounding_box([project(start), project(finish)])
            .to_i32_up::<i32>()
            .intersection(Region::from_size(self.bounds.size))
    }
}

#[derive(Default)]
struct Projection {
    damage: DamageSet,
    scratch: Vec<Region>,
}

impl Projection {
    fn mark(&mut self, stack: &[LayerStamp], index: usize, rect: Region, output: Region) {
        let Some(clip) = rect.intersection(output) else {
            return;
        };
        let mut covers = stack[index + 1..]
            .iter()
            .filter(|layer| layer.opaque && layer.opacity == 1. && layer.bounds.overlaps(clip))
            .map(|layer| layer.bounds)
            .peekable();
        if covers.peek().is_none() {
            self.damage.add(clip);
            return;
        }
        self.scratch.clear();
        self.scratch.push(clip);
        self.scratch =
            Region::subtract_rects_many_in_place(std::mem::take(&mut self.scratch), covers);
        for &piece in &self.scratch {
            self.damage.add(piece);
        }
    }

    fn remap(old: &[LayerStamp], new: &[LayerStamp], output: Region) -> Self {
        let mut result = Self::default();
        // Both stacks are bounded by the upload layer cap. No retained
        // surface or lookup map is needed to match identities across frames.
        for (index, layer) in old.iter().enumerate() {
            if !new.iter().any(|next| layer.same_mapping(next)) {
                result.mark(old, index, layer.bounds, output);
            }
        }
        for (index, layer) in new.iter().enumerate() {
            let Some(before) = old.iter().position(|prior| layer.same_mapping(prior)) else {
                result.mark(new, index, layer.bounds, output);
                continue;
            };
            // Same coordinates and content can still produce different pixels
            // after a restack. Only inverted pairs with overlap can do so.
            for (j, front) in new.iter().enumerate().skip(index + 1) {
                if let Some(intersection) = layer.bounds.intersection(front.bounds)
                    && old[..before].iter().any(|prior| front.same_mapping(prior))
                {
                    result.mark(new, j, intersection, output);
                }
            }
        }
        result
    }
}

impl SampledScene {
    pub(crate) fn changes(
        &self,
        previous: &[LayerStamp],
        output: Region,
    ) -> (DamageSet, Vec<LayerStamp>) {
        // PRIME and SHM share the same surface damage contract. Only the
        // upload cache below the compositor needs to distinguish their storage.
        let layers = self.layers.iter();
        let next: Vec<_> = layers.clone().map(LayerStamp::from).collect();
        // An empty stack can still be a valid, already presented wallpaper.
        // ClientCache invalidates the output on a background change.
        if previous.is_empty() && self.wallpaper.is_none() {
            return (output.into(), next);
        }
        let mut result = Projection::remap(previous, &next, output);
        for (index, (layer, stamp)) in layers.zip(&next).enumerate() {
            // Inserted or moved footprints were already handled above.
            let Some(old) = previous.iter().find(|old| stamp.same_mapping(old)) else {
                continue;
            };
            if stamp.commit == old.commit {
                if stamp.attachment != old.attachment {
                    result.mark(&next, index, stamp.bounds, output);
                }
            } else if let Some(changes) = layer.damage.damage_since(Some(old.commit)) {
                for rect in changes.iter() {
                    if let Some(mut changed) = stamp.project(*rect) {
                        changed.loc += stamp.bounds.loc;
                        result.mark(&next, index, changed, output);
                    }
                }
            } else {
                result.mark(&next, index, stamp.bounds, output);
            }
        }
        (result.damage, next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::utils::{Physical, Point, Rectangle, Transform};

    fn stamp(x: i32, y: i32, w: i32, h: i32) -> LayerStamp {
        LayerStamp {
            surface: Id::new(),
            attachment: Id::new(),
            commit: Default::default(),
            raster: (w, h).into(),
            source: Rectangle::from_size((f64::from(w), f64::from(h)).into()),
            transform: Transform::Normal,
            opacity: 1.,
            opaque: true,
            bounds: Region::new((x, y).into(), (w, h).into()),
        }
    }

    #[test]
    fn filtered_damage_includes_every_contributing_texel_in_all_orientations() {
        use Transform::*;
        for transform in [
            Normal, _90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270,
        ] {
            for (w, h) in [(11, 9), (4, 3), (9, 4)] {
                let mut layer = stamp(0, 0, w, h);
                layer.source = Rectangle::new((1.25, 2.5).into(), (5.5, 3.75).into());
                layer.transform = transform;
                layer.raster = (9, 9).into();
                for y in 0..h {
                    for x in 0..w {
                        let u = (f64::from(x) + 0.5) / f64::from(w);
                        let v = (f64::from(y) + 0.5) / f64::from(h);
                        // Independent inverse UV oracle, not the forward projection.
                        let (u, v) = match transform {
                            Normal => (u, v),
                            _90 => (v, 1. - u),
                            _180 => (1. - u, 1. - v),
                            _270 => (1. - v, u),
                            Flipped => (1. - u, v),
                            Flipped90 => (v, u),
                            Flipped180 => (u, 1. - v),
                            Flipped270 => (1. - v, 1. - u),
                        };
                        let sx = 1.25 + 5.5 * u - 0.5;
                        let sy = 2.5 + 3.75 * v - 0.5;
                        for ty in [sy.floor(), sy.ceil()] {
                            for tx in [sx.floor(), sx.ceil()] {
                                let dirty =
                                    Rectangle::new((tx as i32, ty as i32).into(), (1, 1).into());
                                let patch = layer.project(dirty).expect("contributing texel");
                                assert!(
                                    patch.contains((x, y)),
                                    "{transform:?} {dirty:?} -> {patch:?}"
                                );
                                assert!(layer.bounds.contains_rect(patch));
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn filtered_damage_does_not_expand_aligned_or_unrelated_texels() {
        let mut layer = stamp(0, 0, 64, 64);
        let dirty = |x| Rectangle::new((x, 7).into(), (1, 1).into());
        assert_eq!(
            layer.project(dirty(6)),
            Some(Region::new((6, 7).into(), (1, 1).into()))
        );
        layer.source = Rectangle::new((4.25, 4.).into(), (32., 32.).into());
        assert_eq!(layer.project(dirty(2)), None);
        // A neighboring texel outside the nominal crop can influence the first pixel.
        assert_eq!(
            layer.project(dirty(3)),
            Some(Region::new((0, 4).into(), (2, 6).into()))
        );
        assert_eq!(
            layer.project(dirty(6)),
            Some(Region::new((1, 4).into(), (7, 6).into()))
        );
    }

    #[test]
    fn restacking_repaints_only_visible_intersection() {
        let output = Region::from_size((50, 40).into());
        let old = [
            stamp(2, 2, 22, 16),
            stamp(12, 10, 28, 12),
            stamp(12, 10, 4, 12),
        ];
        let new = [old[1].clone(), old[0].clone(), old[2].clone()];
        let delta = Projection::remap(&old, &new, output).damage;
        assert_eq!(
            delta.as_slice(),
            &[Region::new((16, 10).into(), (8, 8).into())]
        );
    }

    /// A software visibility signature: enumerate the exact contributors at
    /// a pixel, front-to-back, until the first fully opaque texel.
    fn signature(
        stack: &[LayerStamp],
        pixel: Point<i32, Physical>,
    ) -> Vec<(Id, i32, i32, bool, f32)> {
        let mut result = Vec::new();
        for layer in stack.iter().rev().filter(|s| s.bounds.contains(pixel)) {
            let p = pixel - layer.bounds.loc;
            result.push((layer.surface.clone(), p.x, p.y, layer.opaque, layer.opacity));
            if layer.opaque && layer.opacity == 1. {
                break;
            }
        }
        result
    }

    #[test]
    fn every_changed_pixel_survives_clipping_reorder_removal_and_alpha() {
        let output = Region::from_size((21, 14).into());
        let old = [
            stamp(0, 0, 21, 14),
            stamp(-1, 2, 14, 11),
            stamp(7, -2, 11, 13),
            stamp(4, 4, 10, 6),
        ];
        for i in 0..96 {
            let mut new = old.to_vec();
            new[1].bounds.loc.x += i % 7 - 3;
            new[2].bounds.loc.y += i % 5 - 2;
            new[3].opaque = i % 2 == 0;
            new[2].opacity = if i % 3 == 0 { 0.5 } else { 1. };
            new[1..].rotate_left((i % 3) as usize);
            if i % 4 == 0 {
                new.remove(2);
            }
            if i % 5 == 0 {
                new.insert(1, stamp(0, 3, 8, 9));
            }
            let delta = Projection::remap(&old, &new, output).damage;
            for y in 0..14 {
                for x in 0..21 {
                    let pixel = (x, y).into();
                    if signature(&old, pixel) != signature(&new, pixel) {
                        assert!(
                            delta.as_slice().iter().any(|r| r.contains(pixel)),
                            "case {i}: missed ({x}, {y}) in {delta:?}"
                        );
                    }
                }
            }
        }
    }
}
