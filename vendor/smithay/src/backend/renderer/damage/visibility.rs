//! Visible area depends only on the clipped rectangle and opaque coverage in front of it.
use crate::utils::{Physical, Rectangle};

type Rect = Rectangle<i32, Physical>;

#[derive(Debug)]
struct Entry {
    rect: Rect,
    occluders: usize,
    pixels: usize,
}

#[derive(Debug, Default)]
pub(super) struct Visibility {
    entries: Vec<Entry>,
    opaque: Vec<Rect>,
    scratch: Vec<Rect>,
    next: usize,
    // Number of leading rectangles already compared in this evaluation.
    matched: Option<usize>,
}

impl Visibility {
    pub(super) fn begin(&mut self) {
        self.next = 0;
        self.matched = Some(0);
    }

    pub(super) fn area(&mut self, rect: Rect, occluders: &[Rect]) -> usize {
        let index = self.next;
        self.next += 1;
        if let Some(start) = self.matched {
            // The tracker only appends to this slice while walking front to back.
            let end = occluders.len();
            if self.opaque.get(start..end) == Some(&occluders[start..end]) {
                self.matched = Some(end);
                if let Some(old) = self.entries.get(index) {
                    if old.rect == rect && old.occluders == end {
                        return old.pixels;
                    }
                }
            } else {
                self.matched = None;
            }
        }

        self.scratch.clear();
        self.scratch.push(rect);
        self.scratch = Rectangle::subtract_rects_many_in_place(
            std::mem::take(&mut self.scratch),
            occluders.iter().copied(),
        );
        let pixels = self
            .scratch
            .iter()
            .map(|r| r.size.w as usize * r.size.h as usize)
            .sum();
        let entry = Entry {
            rect,
            occluders: occluders.len(),
            pixels,
        };
        if let Some(slot) = self.entries.get_mut(index) {
            *slot = entry;
        } else {
            self.entries.push(entry);
        }
        pixels
    }

    pub(super) fn finish(&mut self, occluders: &[Rect]) {
        self.entries.truncate(self.next);
        // Framebuffer effects can edit the tracker's occluders later in the frame.
        if self.opaque != occluders {
            self.opaque.clear();
            self.opaque.extend_from_slice(occluders);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn visible_area_tracks_geometry_coverage_order_and_empty_frames() {
        let all = r(0, 0, 12, 12);
        let left = r(0, 0, 6, 12);
        let top = r(0, 0, 12, 4);
        let right = r(6, 0, 6, 12);
        let mut cache = Visibility::default();
        let mut check = |layers: &[(Rect, Option<Rect>)]| {
            cache.begin();
            let mut opaque = Vec::new();
            for &(rect, cover) in layers {
                let expected = (rect.loc.y..rect.loc.y + rect.size.h)
                    .flat_map(|y| (rect.loc.x..rect.loc.x + rect.size.w).map(move |x| (x, y)))
                    .filter(|&p| !opaque.iter().any(|o: &Rect| o.contains(p)))
                    .count();
                assert_eq!(cache.area(rect, &opaque), expected);
                if expected > 0 {
                    opaque.extend(cover);
                }
            }
            cache.finish(&opaque);
        };
        let stack = [(all, Some(left)), (all, Some(top)), (left, None), (all, None)];
        check(&stack);
        check(&stack);
        check(&[(all, Some(right)), stack[1], stack[2], stack[3]]);
        check(&[stack[1], stack[0], stack[2], stack[3]]);
        check(&[(left, None), (all, Some(top)), (right, None)]);
        check(&[]);
        check(&stack);
    }
}
