use crate::utils::{Buffer as BufferCoord, Rectangle};

/// Join successive, aligned buffer regions when their union is exactly a rectangle.
/// The caller clips them to the buffer before this pass. Keep gaps and partial
/// edges separate so texture imports and output repair retain the original pixels.
pub(super) fn join_buffer_damage(
    damage: impl Iterator<Item = Rectangle<i32, BufferCoord>>,
) -> impl Iterator<Item = Rectangle<i32, BufferCoord>> {
    let mut rects = damage.peekable();
    std::iter::from_fn(move || {
        let mut run = rects.next()?;
        while let Some(next) = rects.peek() {
            let vertical = run.loc.x == next.loc.x && run.size.w == next.size.w;
            let horizontal = run.loc.y == next.loc.y && run.size.h == next.size.h;
            if !(vertical || horizontal) || !run.overlaps_or_touches(*next) {
                break;
            }
            run = run.merge(rects.next().unwrap());
        }
        Some(run)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, BufferCoord> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn touching_reversed_overlapping_and_duplicate_bands_form_an_exact_run() {
        let bands = [rect(8, 9, 16, 3), rect(8, 4, 16, 5), rect(8, 2, 16, 4), rect(8, 2, 16, 4)];
        assert_eq!(join_buffer_damage(bands.into_iter()).collect::<Vec<_>>(), [rect(8, 2, 16, 10)]);
        let strips = [rect(10, 1, 3, 8), rect(4, 1, 6, 8), rect(0, 1, 4, 8)];
        assert_eq!(join_buffer_damage(strips.into_iter()).collect::<Vec<_>>(), [rect(0, 1, 13, 8)]);
    }

    #[test]
    fn gaps_partial_edges_and_corner_contacts_keep_separate_footprints() {
        let shapes = [rect(2, 5, 8, 3), rect(2, 9, 8, 3), rect(3, 12, 8, 3), rect(11, 15, 2, 2)];
        assert_eq!(join_buffer_damage(shapes.into_iter()).collect::<Vec<_>>(), shapes);
        assert_eq!(join_buffer_damage([].into_iter()).count(), 0);
    }
}
