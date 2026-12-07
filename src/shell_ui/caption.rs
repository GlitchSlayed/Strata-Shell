//! A centered, fitted caption with identical geometry on raster and GLES outputs.
use super::sprites::Sprite;
use crate::{output_scale::Raster, typography::Typography};

#[derive(Clone, Copy)]
pub struct CaptionSlot {
    /// Logical area which may be painted by the foreground sprite layer.
    pub bounds: (i32, i32, i32, i32),
    pub text_y: i32,
    pub text_width: i32,
}

impl CaptionSlot {
    fn origin(self) -> (i32, i32) {
        let (x, _, width, _) = self.bounds;
        (x + width / 2, self.text_y)
    }

    /// Publish a row atomically. A lower image layer can move to the foreground
    /// only when every later caption stays inside its designated slot.
    pub fn collect_row<'a>(
        items: impl IntoIterator<Item = (Self, &'a str)>,
        text: &mut Typography,
        raster: &Raster,
        font: f32,
        tint: [u8; 4],
    ) -> Option<Vec<Sprite>> {
        let mut placements = Vec::new();
        for (slot, title) in items {
            let fitted = text.fitted_label(title, font, slot.text_width, 400);
            if !text.caption_sprites(
                raster,
                slot.bounds,
                slot.origin(),
                &fitted,
                font,
                tint,
                &mut placements,
            ) {
                return None;
            }
        }
        Some(placements)
    }

    pub fn paint(
        self,
        text: &mut Typography,
        raster: &mut Raster,
        logical_size: (i32, i32),
        title: &str,
        font: f32,
        tint: [u8; 4],
        sprites: Option<&mut Vec<Sprite>>,
    ) {
        let origin = self.origin();
        let fitted = text.fitted_label(title, font, self.text_width, 400);
        if sprites.is_some_and(|out| {
            text.caption_sprites(raster, self.bounds, origin, &fitted, font, tint, out)
        }) {
            return;
        }
        text.draw(raster, logical_size, origin, &fitted, font, tint, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_collection_requires_every_caption_to_fit_before_promoting_the_icons() {
        let mut text = Typography::default();
        let target = Raster::new((200, 80), 1.75);
        let good = CaptionSlot {
            bounds: (4, 4, 88, 45),
            text_y: 13,
            text_width: 76,
        };
        let narrow = CaptionSlot {
            bounds: (94, 4, 85, 9),
            ..good
        };
        let slots = [(good, "Files"), (narrow, "Music")];
        assert!(CaptionSlot::collect_row(slots, &mut text, &target, 13., [255; 4]).is_none());
        let batch = CaptionSlot::collect_row(
            [(good, "Files"), (good, "Music")],
            &mut text,
            &target,
            13.,
            [255; 4],
        )
        .unwrap();
        assert!(!batch.is_empty());
        assert!(target.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn foreground_and_raster_slots_fit_the_same_titles_without_publishing_partial_text() {
        let logical_size = (200, 80);
        let mut text = Typography::default();
        let slot = CaptionSlot {
            bounds: (28, 15, 88, 36),
            text_y: 20,
            text_width: 80,
        };
        let clipped = CaptionSlot {
            bounds: (28, 15, 88, 9),
            ..slot
        };
        let title = "مِلَفّ — résumé / notes / 2027";
        for scale in [1.25, 1.75] {
            let mut reference = Raster::new(logical_size, scale);
            let mut actual = Raster::new(logical_size, scale);
            reference.fill(31);
            actual.fill(31);
            let mut sprites = Vec::new();
            let tint = [248, 225, 181, 235];
            slot.paint(
                &mut text,
                &mut reference,
                logical_size,
                title,
                13.,
                tint,
                None,
            );
            slot.paint(
                &mut text,
                &mut actual,
                logical_size,
                title,
                13.,
                tint,
                Some(&mut sprites),
            );
            assert!(!sprites.is_empty());
            assert!(actual.iter().all(|&byte| byte == 31));
            for sprite in &sprites {
                sprite.paint(&mut actual);
            }
            assert!(
                actual
                    .iter()
                    .zip(reference.iter())
                    .all(|(a, b)| a.abs_diff(*b) <= 2)
            );
            let count = sprites.len();
            actual.fill(31);
            clipped.paint(
                &mut text,
                &mut actual,
                logical_size,
                title,
                13.,
                tint,
                Some(&mut sprites),
            );
            assert_eq!(sprites.len(), count);
            assert_eq!(&actual[..], &reference[..]);
        }
    }
}
