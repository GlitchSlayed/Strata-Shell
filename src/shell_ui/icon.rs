//! One themed icon placement shared by the shell raster and GLES sprite paths.
use super::sprites::Sprite;
use crate::{
    icons::Icons,
    output_scale::{Raster, px, rect},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconSlot {
    pub origin: (i32, i32),
    pub extent: u16,
}

impl IconSlot {
    fn physical_origin(self, scale: f64) -> (i32, i32) {
        (px(self.origin.0, scale), px(self.origin.1, scale))
    }

    /// The image resolver rounds its extent independently of the cell edges.
    pub fn fits(self, bounds: (i32, i32, i32, i32), scale: f64) -> bool {
        let (left, top, width, height) = rect(bounds, scale);
        let (x, y) = self.physical_origin(scale);
        let extent = px(i32::from(self.extent), scale).clamp(1, i32::from(u16::MAX));
        x >= left && y >= top && x + extent <= left + width && y + extent <= top + height
    }

    pub fn paint(
        self,
        icons: &mut Icons,
        target: &mut Raster,
        name: &str,
        theme: &str,
        tint: [u8; 4],
        foreground: Option<&mut Vec<Sprite>>,
    ) -> bool {
        let Some(image) = icons.image(name, theme, self.extent, tint, target.scale) else {
            return false;
        };
        let origin = self.physical_origin(target.scale);
        match foreground {
            Some(sprites) => sprites.push(Sprite::at(image, origin)),
            None => image.paint(target, origin),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_and_sprite_share_resolved_pixels_at_fractional_and_clipped_positions() {
        use std::fs;
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("icon.svg");
        fs::write(
            &file,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12">
            <circle cx="5" cy="5" r="4.4" fill="#bf6242" fill-opacity=".65"/></svg>"##,
        )
        .unwrap();
        let name = file.to_str().unwrap();
        let mut icons = Icons::default();
        for scale in [1.25, 1.75] {
            let slot = IconSlot {
                origin: (-2, 3),
                extent: 13,
            };
            let mut direct = Raster::new((24, 22), scale);
            direct.fill(43);
            let mut composed = Raster::new((24, 22), scale);
            composed.fill(43);
            let mut placements = Vec::new();
            assert!(slot.paint(&mut icons, &mut direct, name, "Yaru", [255; 4], None));
            assert!(slot.paint(
                &mut icons,
                &mut composed,
                name,
                "Yaru",
                [255; 4],
                Some(&mut placements)
            ));
            assert!(composed.iter().all(|&b| b == 43));
            assert!(!slot.paint(
                &mut icons,
                &mut composed,
                "/nonexistent/strata-icon-test.svg",
                "Yaru",
                [255; 4],
                Some(&mut placements)
            ));
            assert_eq!(placements.len(), 1);
            placements[0].paint(&mut composed);
            assert!(direct.iter().any(|&b| b != 43));
            assert_eq!(&direct[..], &composed[..]);
        }
    }

    #[test]
    fn physical_fit_uses_resolved_image_extent_and_shared_cell_edges() {
        let slot = IconSlot {
            origin: (2, 2),
            extent: 2,
        };
        // 2.5 rounds to 3 for both the origin and the extent. The far cell edge is 5.
        assert!(!slot.fits((2, 2, 2, 2), 1.25));
        assert!(slot.fits((2, 2, 3, 3), 1.25));
        assert!(slot.fits((2, 2, 2, 2), 2.0));
        assert!(!slot.fits((3, 2, 4, 4), 1.75));
    }
}
