//! GNOME 51's default light/dark wallpapers, uploaded once per GLES context.
use smithay::backend::{
    allocator::Fourcc,
    renderer::{
        element::{
            Kind,
            texture::{TextureBuffer, TextureRenderElement},
        },
        gles::{GlesRenderer, GlesTexture},
    },
};
use smithay::utils::{Rectangle, Transform};

use gio::prelude::*;
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    file: Option<std::path::PathBuf>,
    mode: String,
}
impl Selection {
    pub fn read(settings: Option<&gio::Settings>, light: bool) -> Self {
        let Some(s) = settings else {
            return Self::default();
        };
        let key = if !light
            && s.settings_schema()
                .is_some_and(|sc| sc.has_key("picture-uri-dark"))
        {
            "picture-uri-dark"
        } else {
            "picture-uri"
        };
        Self {
            file: s
                .user_value(key)
                .and_then(|v| gio::File::for_uri(v.str()?).path()),
            mode: s.string("picture-options").into(),
        }
    }
    // Only viewport-sized canvases need new pixels after an output resize.
    // Keep file selections sensitive to size so a previously unavailable image is retried.
    fn canvas_size(&self, viewport: (i32, i32)) -> Option<(i32, i32)> {
        match (self.mode.as_str(), &self.file) {
            ("none", _) | ("" | "zoom" | "spanned", None) => None,
            _ => Some(viewport),
        }
    }

    pub(crate) fn pixels(
        &self,
        light: bool,
        viewport: (i32, i32),
    ) -> Result<(gio::glib::Bytes, (i32, i32)), Box<dyn std::error::Error>> {
        if self.mode == "none" {
            return Ok((gio::glib::Bytes::from_static(&[0, 0, 0, 255]), (1, 1)));
        }
        let data: &[u8] = if light {
            include_bytes!("../assets/backgrounds/adwaita-light.png")
        } else {
            include_bytes!("../assets/backgrounds/adwaita-dark.png")
        };
        let custom = self
            .file
            .as_ref()
            .and_then(|p| gdk_pixbuf::Pixbuf::from_file(p).ok());
        let prepared = if let Some(im) = custom {
            canvas(&im, &self.mode, viewport)
        } else if !matches!(self.mode.as_str(), "" | "zoom" | "spanned") {
            let im = bundled_canvas_source(data)?;
            canvas(&im, &self.mode, viewport)
        } else {
            None
        };
        if let Some(im) = prepared {
            Ok((im.read_pixel_bytes(), (im.width(), im.height())))
        } else {
            let im =
                image::load_from_memory_with_format(data, image::ImageFormat::Png)?.into_rgba8();
            let extent = (im.width() as i32, im.height() as i32);
            Ok((gio::glib::Bytes::from_owned(im.into_raw()), extent))
        }
    }
}
// GdkPixbuf uses different interpolation arithmetic for RGB and RGBA. The
// bundled artwork is opaque and its original canvases were filtered as RGB.
fn bundled_canvas_source(data: &[u8]) -> image::ImageResult<gdk_pixbuf::Pixbuf> {
    let rgb = image::load_from_memory_with_format(data, image::ImageFormat::Png)?.into_rgb8();
    let (width, height) = (rgb.width() as i32, rgb.height() as i32);
    Ok(gdk_pixbuf::Pixbuf::from_bytes(
        &gio::glib::Bytes::from_owned(rgb.into_raw()),
        gdk_pixbuf::Colorspace::Rgb,
        false,
        8,
        width,
        height,
        width * 3,
    ))
}

fn canvas(
    image: &gdk_pixbuf::Pixbuf,
    mode: &str,
    (w, h): (i32, i32),
) -> Option<gdk_pixbuf::Pixbuf> {
    use gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
    let dest = Pixbuf::new(Colorspace::Rgb, true, 8, w, h)?;
    dest.fill(0x000000ff);
    let (iw, ih) = (image.width(), image.height());
    if mode == "wallpaper" {
        for x in (0..w).step_by(iw as usize) {
            for y in (0..h).step_by(ih as usize) {
                image.composite(
                    &dest,
                    x,
                    y,
                    iw.min(w - x),
                    ih.min(h - y),
                    x as f64,
                    y as f64,
                    1.,
                    1.,
                    InterpType::Nearest,
                    255,
                );
            }
        }
    } else {
        let (sx, sy) = (w as f64 / iw as f64, h as f64 / ih as f64);
        let (sx, sy) = match mode {
            "centered" => (1., 1.),
            "scaled" => (sx.min(sy), sx.min(sy)),
            "stretched" => (sx, sy),
            _ => (sx.max(sy), sx.max(sy)),
        };
        let (dw, dh) = (
            (sx * iw as f64).round() as i32,
            (sy * ih as f64).round() as i32,
        );
        let (x, y) = ((w - dw) / 2, (h - dh) / 2);
        image.composite(
            &dest,
            x.max(0),
            y.max(0),
            dw.min(w),
            dh.min(h),
            x as f64,
            y as f64,
            sx,
            sy,
            InterpType::Bilinear,
            255,
        );
    }
    Some(dest)
}
#[cfg(feature = "vulkan")]
#[derive(Clone, PartialEq)]
pub(crate) struct Background {
    pub selection: Selection,
    pub light: bool,
    pub viewport: (i32, i32),
    pub destination: (i32, i32),
    pub logical: (i32, i32),
}

/// Both renderers use the same centered cover crop in source texels.
pub(crate) fn crop((ew, eh): (i32, i32), (w, h): (i32, i32))
    -> Rectangle<f64, smithay::utils::Logical>
{
    let (ew, eh) = (ew as f64, eh as f64);
    let scale = (w as f64 / ew).max(h as f64 / eh);
    let sw = w as f64 / scale;
    let sh = h as f64 / scale;
    Rectangle::new(((ew - sw) / 2., (eh - sh) / 2.).into(), (sw, sh).into())
}

pub struct Wallpapers {
    light: bool,
    selection: Selection,
    canvas_size: Option<(i32, i32)>,
    extent: (i32, i32),
    texture: TextureBuffer<GlesTexture>,
}
impl Wallpapers {
    pub fn new(
        renderer: &mut GlesRenderer,
        light: bool,
        selection: &Selection,
        viewport: (i32, i32),
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let (bytes, extent) = selection.pixels(light, viewport)?;
        let size = extent.into();
        let texture = TextureBuffer::from_memory(
            renderer,
            bytes.as_ref(),
            Fourcc::Abgr8888,
            size,
            false,
            1,
            Transform::Normal,
            Some(vec![Rectangle::from_size(size)]),
        )?;
        Ok(Self {
            light,
            texture,
            selection: selection.clone(),
            canvas_size: selection.canvas_size(viewport),
            extent,
        })
    }
    pub fn update(
        &mut self,
        renderer: &mut GlesRenderer,
        light: bool,
        selection: &Selection,
        viewport: (i32, i32),
    ) -> Result<(), Box<dyn std::error::Error>> {
        if self.light != light
            || &self.selection != selection
            || self.canvas_size != selection.canvas_size(viewport)
        {
            *self = Self::new(renderer, light, selection, viewport)?;
        }
        Ok(())
    }
    pub fn element(&self, rect: (i32, i32, i32, i32)) -> TextureRenderElement<GlesTexture> {
        let (x, y, w, h) = rect;
        let buffer = &self.texture;
        let src = crop(self.extent, (w, h));
        TextureRenderElement::from_texture_buffer(
            (x as f64, y as f64),
            buffer,
            None,
            Some(src),
            Some((w, h).into()),
            Kind::Unspecified,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_source_sized_backgrounds_survive_a_viewport_resize() {
        let size = (800, 600);
        for mode in [
            "",
            "zoom",
            "spanned",
            "scaled",
            "stretched",
            "centered",
            "wallpaper",
            "none",
        ] {
            let mut selection = Selection {
                file: None,
                mode: mode.into(),
            };
            let canvas = matches!(mode, "scaled" | "stretched" | "centered" | "wallpaper");
            assert_eq!(
                selection.canvas_size(size),
                canvas.then_some(size),
                "{mode}"
            );
            selection.file = Some("/missing".into());
            assert_eq!(
                selection.canvas_size(size),
                (mode != "none").then_some(size),
                "{mode}"
            );
        }
    }

    #[test]
    #[ignore = "requires a working EGL device"]
    fn resizing_reuses_the_bundled_texture_and_retries_a_missing_file() {
        use smithay::backend::renderer::element::Element;
        let mut gpu = crate::presentation::test_gpu(false);
        let mut selection = Selection {
            file: None,
            mode: "zoom".into(),
        };
        let mut paper = Wallpapers::new(&mut gpu, false, &selection, (800, 600)).unwrap();
        let id = |paper: &Wallpapers| paper.element((0, 0, 800, 600)).id().clone();
        let initial = id(&paper);
        paper
            .update(&mut gpu, false, &selection, (480, 640))
            .unwrap();
        assert_eq!(id(&paper), initial);
        paper
            .update(&mut gpu, true, &selection, (480, 640))
            .unwrap();
        assert_ne!(id(&paper), initial);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("custom.png");
        selection.file = Some(path.clone());
        paper
            .update(&mut gpu, true, &selection, (480, 640))
            .unwrap();
        let fallback = id(&paper);
        assert_eq!(paper.extent, (1536, 1536));
        image::RgbImage::from_pixel(5, 3, image::Rgb([12, 34, 56]))
            .save(path)
            .unwrap();
        paper.update(&mut gpu, true, &selection, (67, 41)).unwrap();
        assert_ne!(id(&paper), fallback);
        assert_eq!(paper.extent, (67, 41));
    }

    #[test]
    fn disabling_the_picture_uses_one_opaque_black_texel() {
        let selection = Selection {
            file: Some("/unavailable/wallpaper".into()),
            mode: "none".into(),
        };
        for (light, viewport) in [(false, (800, 600)), (true, (3840, 2160))] {
            let (pixels, size) = selection.pixels(light, viewport).unwrap();
            assert_eq!(size, (1, 1));
            assert_eq!(pixels.as_ref(), [0, 0, 0, 255]);
        }
    }

    #[test]
    fn bundled_canvas_matches_interpolation_of_the_opaque_rgb_artwork() {
        let data = include_bytes!("../assets/backgrounds/adwaita-dark.png");
        let rgb = image::load_from_memory(data).unwrap().into_rgb8();
        let (w, h) = rgb.dimensions();
        let source = gdk_pixbuf::Pixbuf::from_mut_slice(
            rgb.into_raw(),
            gdk_pixbuf::Colorspace::Rgb,
            false,
            8,
            w as i32,
            h as i32,
            w as i32 * 3,
        );
        let selection = Selection {
            file: None,
            mode: "scaled".into(),
        };
        let viewport = (137, 91);
        let expected = canvas(&source, &selection.mode, viewport).unwrap();
        let (pixels, size) = selection.pixels(false, viewport).unwrap();
        assert_eq!(size, viewport);
        assert!(pixels.as_ref() == expected.read_pixel_bytes().as_ref());
    }
}
