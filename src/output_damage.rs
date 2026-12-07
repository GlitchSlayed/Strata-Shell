//! Damage since the last presentation and the larger repair a recycled EGL buffer may need.
use smithay::utils::{Physical, Rectangle};
use std::collections::VecDeque;

pub type Region = Rectangle<i32, Physical>;

pub(crate) const MAX_DAMAGE_RECTS: usize = 8;

/// Small, disjoint physical rectangles. Cap driver instances and repair bookkeeping
/// for fragmented client damage by conservatively coalescing to a bounding box.
#[derive(Clone, Debug, Default)]
pub struct DamageSet(arrayvec::ArrayVec<Region, MAX_DAMAGE_RECTS>);

impl DamageSet {
    pub fn as_slice(&self) -> &[Region] {
        &self.0
    }
    pub fn bounds(&self) -> Option<Region> {
        self.0.iter().copied().reduce(Region::merge)
    }
    pub fn pixels(&self) -> i64 {
        self.0
            .iter()
            .map(|r| i64::from(r.size.w) * i64::from(r.size.h))
            .sum()
    }
    /// Each scissor replays the layer stack. For two horizontal pieces of one
    /// strip, replay when the clean gap saves at least half the fill and 32K
    /// pixels. Other sparse arrangements need a fourfold fill saving. For
    /// four or more pieces, try two groups before accepting the enclosing box.
    pub fn composition_clips(&self) -> Self {
        let Some(bounds) = self.bounds() else {
            return Self::default();
        };
        if self.0.len() <= 1 {
            return self.clone();
        }
        let area = i64::from(bounds.size.w) * i64::from(bounds.size.h);
        let pixels = self.pixels();
        const MIN_GAP_PIXELS: i64 = 32 * 1024;
        if self.0.len() > 3 {
            if area / 4 >= pixels && area - pixels >= MIN_GAP_PIXELS {
                let groups = [true, false]
                    .into_iter()
                    .filter_map(|along_x| self.split_bounds(bounds, along_x))
                    .min_by_key(Self::pixels);
                if let Some(groups) = groups {
                    let fill = groups.pixels();
                    if fill <= area / 4 && area - fill >= MIN_GAP_PIXELS {
                        return groups;
                    }
                }
            }
            return bounds.into();
        }
        let split_strip = matches!(self.as_slice(), [a, b]
            if a.loc.y == b.loc.y && a.size.h == b.size.h && area - pixels >= MIN_GAP_PIXELS);
        if area / 4 >= pixels || (split_strip && area / 2 >= pixels) {
            self.clone()
        } else {
            bounds.into()
        }
    }

    /// Keep each rectangle intact and each group on its own side of the cut.
    fn split_bounds(&self, bounds: Region, along_x: bool) -> Option<Self> {
        let span = |r: Region| {
            if along_x {
                (r.loc.x, r.size.w)
            } else {
                (r.loc.y, r.size.h)
            }
        };
        let (start, length) = span(bounds);
        let midpoint = i64::from(start) + i64::from(length) / 2;
        let mut sides: [Option<Region>; 2] = [None, None];
        for &rect in self.as_slice() {
            let (start, length) = span(rect);
            let side = if i64::from(start) >= midpoint {
                1
            } else if i64::from(start) + i64::from(length) <= midpoint {
                0
            } else {
                return None;
            };
            sides[side] = Some(sides[side].map_or(rect, |other| other.merge(rect)));
        }
        Some(Self([sides[0]?, sides[1]?].into_iter().collect()))
    }

    pub fn add(&mut self, mut rect: Region) {
        if rect.is_empty() {
            return;
        }
        let mut i = 0;
        while i < self.0.len() {
            let other = self.0[i];
            if other.contains_rect(rect) {
                return;
            }
            // Joining strips that share a complete edge adds no clean pixels.
            // Leave partial edges and diagonal neighbors as separate regions.
            let same_span = (other.loc.x == rect.loc.x && other.size.w == rect.size.w)
                || (other.loc.y == rect.loc.y && other.size.h == rect.size.h);
            if other.overlaps(rect) || (same_span && other.overlaps_or_touches(rect)) {
                rect = rect.merge(self.0.swap_remove(i));
                // The new bounding box can now intersect an earlier rectangle.
                i = 0;
            } else {
                i += 1;
            }
        }
        if self.0.is_full() {
            rect = self.bounds().unwrap().merge(rect);
            self.0.clear();
        }
        self.0.push(rect);
    }
}

impl From<Region> for DamageSet {
    fn from(region: Region) -> Self {
        let mut set = Self::default();
        set.add(region);
        set
    }
}

#[derive(Default)]
pub struct DamageHistory(VecDeque<DamageSet>);

impl DamageHistory {
    pub fn repair(&self, changed: &DamageSet, age: Option<usize>, output: Region) -> DamageSet {
        let Some(previous) = age.and_then(|n| n.checked_sub(1)) else {
            return output.into();
        };
        if previous > self.0.len() {
            return output.into();
        }
        let mut result = DamageSet::default();
        for frame in std::iter::once(changed).chain(self.0.iter().take(previous)) {
            for rect in frame.as_slice() {
                if let Some(rect) = rect.intersection(output) {
                    result.add(rect);
                }
            }
        }
        result
    }

    pub fn presented(&mut self, damage: DamageSet) {
        self.0.truncate(3);
        self.0.push_front(damage);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Region {
        Region::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn client_damage_snapshots_preserve_bursts_and_expire_old_coordinates() {
        use smithay::backend::renderer::utils::DamageBag;
        let mut history = DamageBag::new(16);
        let initial = Some(history.current_commit());
        // More than four disjoint rectangles also exercises a heap-backed entry.
        let fragmented: Vec<_> = (0..20).map(|x| rect(x * 3, 0, 1, 1)).collect();
        history.add(fragmented.iter().copied());
        let saved = history.snapshot();
        for i in 1..16 {
            history.add([rect(i, i, 1, 1)]);
        }
        history.add([rect(0, 0, 0, 0)]);
        let current = history.damage_since(initial).unwrap();
        assert_eq!(current.len(), fragmented.len() + 15);
        assert!(fragmented.iter().all(|r| current.contains(r)));
        history.add([rect(17, 0, 1, 1)]);
        assert!(history.damage_since(initial).is_none());
        let before_reset = Some(history.current_commit());
        history.reset();
        history.add([rect(0, 0, 1, 1)]);
        assert!(history.damage_since(before_reset).is_none());
        assert_eq!(
            &*saved.damage_since(initial).unwrap(),
            fragmented.as_slice()
        );

        let mut untracked = DamageBag::new(0);
        let previous = Some(untracked.current_commit());
        untracked.add([rect(0, 0, 1, 1)]);
        assert!(untracked.damage_since(previous).is_none());
        assert!(untracked.raw().next().is_none());
    }

    #[test]
    fn enlarged_boxes_merge_again_and_never_count_a_pixel_twice() {
        let mut set = DamageSet::default();
        for r in [rect(0, 0, 2, 2), rect(1, 5, 5, 2), rect(5, 1, 2, 5)] {
            set.add(r);
        }
        assert_eq!(set.as_slice(), &[rect(0, 0, 7, 7)]);
        set.add(rect(3, 0, 0, 3));
        set.add(rect(2, 3, 1, 2));
        assert_eq!(set.pixels(), 49);
    }

    #[test]
    fn interleaved_horizontal_and_vertical_strips_retain_two_exact_regions() {
        let mut set = DamageSet::default();
        for i in 0..12 {
            set.add(rect(80 + i * 5, 284, 5, 60));
            set.add(rect(640, 113 + (11 - i) * 5, 60, 5));
        }
        let expected = [rect(80, 284, 60, 60), rect(640, 113, 60, 60)];
        assert_eq!(set.pixels(), 7200);
        assert!(expected.iter().all(|r| set.as_slice().contains(r)));
        assert_eq!(set.composition_clips().pixels(), 7200);

        // Bridging two previously separated runs needs to revisit both sides.
        let mut bridged = DamageSet::from(rect(-10, -10, 3, 4));
        bridged.add(rect(-4, -10, 3, 4));
        bridged.add(rect(-7, -10, 3, 4));
        assert_eq!(bridged.as_slice(), &[rect(-10, -10, 9, 4)]);
    }

    #[test]
    fn partial_edges_corners_and_gaps_remain_separate() {
        let mut set = DamageSet::from(rect(0, 0, 4, 4));
        for region in [rect(4, 1, 4, 2), rect(-2, -2, 2, 2), rect(9, 1, 1, 2)] {
            set.add(region);
        }
        assert_eq!(set.as_slice().len(), 4);
        assert_eq!(set.pixels(), 30);
    }

    #[test]
    fn fragmentation_fallback_preserves_every_changed_pixel() {
        let mut set = DamageSet::default();
        for i in 0..8 {
            set.add(rect(i * 8, 0, 2, 2));
        }
        assert_eq!(set.as_slice().len(), 8);
        set.add(rect(64, 0, 2, 2));
        assert_eq!(set.as_slice(), &[rect(0, 0, 66, 2)]);
    }

    #[test]
    fn stage_replays_only_a_few_well_separated_clips() {
        let mut set = DamageSet::from(rect(0, 0, 4, 4));
        set.add(rect(5, 0, 4, 4));
        assert_eq!(set.composition_clips().as_slice(), &[rect(0, 0, 9, 4)]);
        set.add(rect(90, 20, 2, 2));
        assert_eq!(set.composition_clips().as_slice(), set.as_slice());
        set.add(rect(95, 20, 2, 2));
        assert_eq!(set.composition_clips().as_slice(), &[rect(0, 0, 97, 22)]);
    }

    #[test]
    fn grouped_scissors_bound_two_sparse_sets_without_overlap() {
        for transpose in [false, true] {
            let map = |x, y, w, h| {
                if transpose {
                    rect(y, x, h, w)
                } else {
                    rect(x, y, w, h)
                }
            };
            let mut damage = DamageSet::default();
            for step in 0..4 {
                damage.add(map(-300 + step * 15, 40, 5, 60));
                damage.add(map(400 + step * 15, 60, 5, 60));
            }
            let clips = damage.composition_clips();
            assert_eq!(
                clips.as_slice(),
                &[map(-300, 40, 50, 60), map(400, 60, 50, 60)]
            );
            assert_eq!(damage.pixels(), 2400);
            assert_eq!(clips.pixels(), 6000);
        }
    }

    #[test]
    fn grouped_scissors_cover_all_damage_and_keep_dense_repairs_in_one_pass() {
        let mut checker = DamageSet::default();
        for (x, y) in [(0, 0), (990, 0), (0, 990), (990, 990)] {
            checker.add(rect(x, y, 10, 10));
        }
        let clips = checker.composition_clips();
        assert_eq!(clips.as_slice().len(), 2);
        assert_eq!(clips.pixels(), 20_000);
        assert!(!clips.as_slice()[0].overlaps(clips.as_slice()[1]));
        assert!(
            checker
                .as_slice()
                .iter()
                .all(|r| clips.as_slice().iter().any(|c| c.contains_rect(*r)))
        );
        // Cross both midlines without intersecting another damaged rectangle.
        checker.add(rect(250, 450, 500, 100));
        assert_eq!(
            checker.composition_clips().as_slice(),
            &[rect(0, 0, 1000, 1000)]
        );

        let mut dense = DamageSet::default();
        for (x, y) in [(0, 0), (220, 0), (0, 220), (220, 220)] {
            dense.add(rect(x, y, 200, 200));
        }
        assert_eq!(
            dense.composition_clips().as_slice(),
            &[rect(0, 0, 420, 420)]
        );
    }

    #[test]
    fn an_aligned_pair_replays_when_the_gap_saves_enough_fill() {
        let first = rect(16, 32, 128, 128);
        for (second, split) in [
            (rect(400, 32, 128, 128), true),  // 32K gap, half of the fill
            (rect(399, 32, 128, 128), false), // one column short
            (rect(400, 33, 128, 128), false), // different row span
            (rect(400, 32, 128, 127), false), // different height
            (rect(400, 32, 144, 128), false), // 32K gap below half of the fill
        ] {
            let mut damage = DamageSet::from(first);
            damage.add(second);
            let clips = damage.composition_clips();
            if split {
                assert_eq!(clips.as_slice(), &[first, second]);
            } else {
                assert_eq!(clips.as_slice(), &[first.merge(second)]);
            }
        }
    }

    #[test]
    fn repair_clips_each_frame_to_the_current_output() {
        let mut history = DamageHistory::default();
        let mut last = DamageSet::from(rect(-1, -1, 3, 3));
        last.add(rect(18, 4, 5, 3));
        history.presented(last);
        let repair = history.repair(&rect(8, 3, 4, 4).into(), Some(2), rect(0, 0, 20, 10));
        assert_eq!(
            repair.as_slice(),
            &[rect(8, 3, 4, 4), rect(0, 0, 2, 2), rect(18, 4, 2, 3)]
        );
    }

    #[test]
    fn a_recycled_buffer_includes_intervening_damage() {
        let full = Region::from_size((100, 80).into());
        let left = Region::new((5, 12).into(), (10, 8).into());
        let right = Region::new((75, 14).into(), (12, 10).into());
        let mut history = DamageHistory::default();
        assert_eq!(history.repair(&left.into(), None, full).as_slice(), &[full]);
        assert_eq!(
            history.repair(&left.into(), Some(0), full).as_slice(),
            &[full]
        );
        history.presented(full.into());
        history.presented(right.into());
        assert_eq!(
            history.repair(&left.into(), Some(1), full).as_slice(),
            &[left]
        );
        assert_eq!(
            history.repair(&left.into(), Some(2), full).as_slice(),
            &[left, right]
        );
        assert_eq!(
            history.repair(&left.into(), Some(3), full).as_slice(),
            &[full]
        );
        assert_eq!(
            history.repair(&left.into(), Some(8), full).as_slice(),
            &[full]
        );
    }
    #[test]
    fn indicator_motion_and_dismissal_leave_no_trails_on_recycled_buffers() {
        let output = Region::from_size((12, 6).into());
        let first = Region::new((1, 1).into(), (3, 3).into());
        let moved = Region::new((8, 3).into(), (3, 2).into());
        for buffers in 1..=5 {
            let mut history = DamageHistory::default();
            let mut swapchain = vec![[255u8; 72]; buffers];
            let mut last = None;
            for (i, visible) in [
                None,
                Some(first),
                Some(moved),
                None,
                Some(first),
                None,
                None,
            ]
            .into_iter()
            .enumerate()
            {
                let mut damage = DamageSet::default();
                for r in last.into_iter().chain(visible) {
                    damage.add(r);
                }
                let age = (i >= buffers).then_some(buffers);
                let repair = history.repair(&damage, age, output);
                let buffer = &mut swapchain[i % buffers];
                for y in 0..6 {
                    for x in 0..12 {
                        let point = (x, y);
                        let expected = if visible.is_some_and(|r| r.contains(point)) {
                            200
                        } else {
                            0
                        };
                        let pixel = &mut buffer[(y * 12 + x) as usize];
                        if repair.as_slice().iter().any(|r| r.contains(point)) {
                            *pixel = expected;
                        }
                        assert_eq!(*pixel, expected, "frame {i} with {buffers} buffers");
                    }
                }
                history.presented(damage);
                last = visible;
            }
        }
    }
}

#[cfg(test)]
mod restack;
