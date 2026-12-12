//! Freedesktop icon theme lookup with inheritance, cached SVG/PNG/XPM rasterization.
use std::collections::HashMap;
pub struct Icons {
    resolver: crate::icon_theme::Resolver,
    cache: HashMap<(String, String, u16, u16, u16, [u8; 4]), Option<crate::shell_ui::sprites::Image>>,
}
impl Default for Icons {
    fn default() -> Self {
        Self {
            resolver: Default::default(),
            cache: HashMap::new(),
        }
    }
}
impl Icons {
    pub fn refresh_if_changed(&mut self) -> bool {
        if !self.resolver.changed() {
            return false;
        }
        *self = Self::default();
        true
    }
    pub fn draw(
        &mut self,
        pixels: &mut crate::output_scale::Raster,
        _size: (i32, i32),
        origin: (i32, i32),
        name: &str,
        theme: &str,
        extent: u16,
        color: [u8; 4],
    ) -> bool {
        crate::shell_ui::icon::IconSlot { origin, extent }
            .paint(self, pixels, name, theme, color, None)
    }

    pub fn image(&mut self, name: &str, theme: &str, logical_extent: u16, color: [u8; 4], scale: f64)
        -> Option<&crate::shell_ui::sprites::Image> {
        let asset_scale = scale.ceil().max(1.) as u16;
        let extent = crate::output_scale::px(logical_extent.into(), scale).clamp(1, u16::MAX.into()) as u16;
        let key = (
            theme.to_string(),
            name.to_string(),
            logical_extent,
            extent,
            asset_scale,
            color,
        );
        let data = self.cache.entry(key).or_insert_with(|| {
            let icon = self
                .resolver
                .lookup(name, theme, logical_extent, asset_scale)
                .or_else(|| {
                    self.resolver
                        .lookup(name, "Adwaita", logical_extent, asset_scale)
                })
                .or_else(|| {
                    fallback_icons(name).iter().find_map(|fallback| {
                        self.resolver
                            .lookup(fallback, theme, logical_extent, asset_scale)
                            .or_else(|| {
                                self.resolver.lookup(
                                    fallback,
                                    "Adwaita",
                                    logical_extent,
                                    asset_scale,
                                )
                            })
                    })
                })?;
            let mut rgba = if icon.extension().and_then(|s| s.to_str()) == Some("svg") {
                let bytes = std::fs::read(icon).ok()?;
                let tree =
                    resvg::usvg::Tree::from_data(&bytes, &resvg::usvg::Options::default()).ok()?;
                let mut pixmap = resvg::tiny_skia::Pixmap::new(extent as u32, extent as u32)?;
                let scale =
                    (extent as f32 / tree.size().width()).min(extent as f32 / tree.size().height());
                resvg::render(
                    &tree,
                    resvg::tiny_skia::Transform::from_scale(scale, scale),
                    &mut pixmap.as_mut(),
                );
                pixmap.take()
            } else {
                let decoded = if icon.extension().and_then(|s| s.to_str()) == Some("xpm") {
                    image::DynamicImage::ImageRgba8(crate::xpm::decode(&std::fs::read(icon).ok()?)?)
                } else {
                    image::open(icon).ok()?
                };
                let image = decoded
                    .resize_exact(
                        extent as u32,
                        extent as u32,
                        image::imageops::FilterType::Lanczos3,
                    )
                    .to_rgba8();
                let mut bytes = image.into_raw();
                for p in bytes.chunks_exact_mut(4) {
                    for c in 0..3 {
                        p[c] = (p[c] as u32 * p[3] as u32 / 255) as u8;
                    }
                }
                bytes
            };
            if name.ends_with("-symbolic") {
                for p in rgba.chunks_exact_mut(4) {
                    p[3] = ((u32::from(p[3]) * u32::from(color[3]) + 127) / 255) as u8;
                    for c in 0..3 {
                        p[c] = (color[c] as u32 * p[3] as u32 / 255) as u8;
                    }
                }
            }
            Some(crate::shell_ui::sprites::Image::rgba(rgba, (extent.into(), extent.into())))
        });
        data.as_ref()
    }
}

fn fallback_icons(name: &str) -> &'static [&'static str] {
    if name.contains('/') {
        // Explicit paths are deliberate: a missing file must not silently become a generic icon.
        return &[];
    }
    if name.ends_with("-symbolic") {
        &["application-x-executable-symbolic", "image-missing"]
    } else if name.contains("terminal") || name == "kgx" || name == "org.gnome.Console" {
        &["utilities-terminal", "application-x-executable", "image-missing"]
    } else {
        &["application-x-executable", "image-missing"]
    }
}

#[cfg(test)]
mod installed_theme_tests {
    use super::*;

    #[test]
    fn every_icon_name_has_a_generic_fallback() {
        assert_eq!(fallback_icons("kgx")[0], "utilities-terminal");
        assert_eq!(
            fallback_icons("org.gnome.Console")[0],
            "utilities-terminal"
        );
        assert_eq!(
            fallback_icons("network-wireless-signal-good-symbolic")[0],
            "application-x-executable-symbolic"
        );
        assert_eq!(
            fallback_icons("com.mitchellh.ghostty")[0],
            "application-x-executable"
        );
        assert!(fallback_icons("com.mitchellh.ghostty").contains(&"image-missing"));
        assert!(fallback_icons("/nonexistent/strata-icon-test.svg").is_empty());
    }

    // These use real theme metadata and assets. Distributions package both themes separately.
    fn check_panel_icons(theme: &str) {
        let mut icons = Icons::default();
        for name in [
            "audio-volume-medium-symbolic",
            "network-wireless-signal-good-symbolic",
            "battery-level-40-charging-symbolic",
            "bluetooth-active-symbolic",
            "bluetooth-disabled-symbolic",
            "display-brightness-symbolic",
            "system-shutdown-symbolic",
            "power-profile-balanced-symbolic",
            "power-profile-performance-symbolic",
            "power-profile-power-saver-symbolic",
        ] {
            let path = icons
                .resolver
                .lookup(name, theme, 16, 1)
                .expect("install the icon theme before running its smoke test");
            assert!(
                path.components().any(|part| part.as_os_str() == theme),
                "{name} resolved outside {theme}: {path:?}"
            );
            for size in [16, 20] {
                let mut pixels = crate::output_scale::Raster::new((size as i32, size as i32), 1.);
                assert!(icons.draw(
                    &mut pixels,
                    (size as i32, size as i32),
                    (0, 0),
                    name,
                    theme,
                    size as u16,
                    [242, 242, 242, 255]
                ));
                assert!(
                    pixels.chunks_exact(4).any(|p| p[3] > 127),
                    "{theme}/{name} rendered empty"
                );
            }
        }
    }
    #[test]
    #[ignore = "requires the installed Yaru icon theme"]
    fn yaru_panel_assets() {
        check_panel_icons("Yaru");
    }
    #[test]
    #[ignore = "requires the installed Adwaita icon theme"]
    fn adwaita_panel_assets() {
        check_panel_icons("Adwaita");
    }
}
