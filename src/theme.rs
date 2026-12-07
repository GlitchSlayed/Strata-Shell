//! Yaru-style semantic colors. Native clients receive appearance preferences through the Settings portal.
use crate::shell_ui::rounded::paint as raster_round;

#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct PopoverStyle {
    pub fill: [u8; 4],
    pub outline: [u8; 4],
    pub outline_width: f32,
    pub blurred_opacity: u8,
}
#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct FolderColors {
    fill: [u8; 4],
    ink: [u8; 4],
    button: [u8; 4],
    selection: [u8; 4],
    outline: [u8; 4],
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(default)]
pub struct FolderPalette {
    transparent: FolderColors,
    light: FolderColors,
    dark: FolderColors,
}

impl Default for FolderPalette {
    fn default() -> Self {
        Self {
            transparent: FolderColors { fill: [0; 4], ink: [255, 255, 255, 230], button: [0; 4],
                selection: [255, 255, 255, 26], outline: [0; 4] },
            light: FolderColors { fill: [255, 255, 255, 166], ink: [0, 0, 0, 217], button: [0, 0, 0, 26],
                selection: [0, 0, 0, 33], outline: [0, 0, 0, 13] },
            dark: FolderColors { fill: [30, 30, 33, 128], ink: [255, 255, 255, 230], button: [255, 255, 255, 26],
                selection: [255, 255, 255, 33], outline: [255, 255, 255, 15] },
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct Theme {
    #[serde(default)]
    pub popover: Option<PopoverStyle>,
    #[serde(default)]
    pub app_grid: crate::app_grid::GridStyle,
    #[serde(default)]
    pub switcher: crate::window_switcher::SwitcherStyle,
    #[serde(default)]
    pub window_picker: crate::window_picker::Style,
    #[serde(default)]
    pub window_menu: crate::window_menu::Style,
    #[serde(default)]
    pub run_dialog: crate::run_dialog::Style,
    #[serde(default)]
    pub quick_settings: crate::quick_settings::Style,
    #[serde(default)]
    pub notification_cards: crate::island::CardStyle,
    #[serde(default)]
    pub panel_foreground: Option<[u8; 4]>,
    #[serde(default = "panel_gradient_color")]
    pub panel_gradient_color: [u8; 4],
    #[serde(default)]
    pub panel_styles: PanelPalette,
    #[serde(default)]
    pub folder_styles: FolderPalette,
    #[serde(default = "panel_light_text")]
    pub panel_light_text: [u8; 4],
    #[serde(default = "panel_light_overview_text")]
    pub panel_light_overview_text: [u8; 4],
    pub panel: [u8; 4],
    #[serde(default = "calendar_radius")]
    pub calendar_radius: f32,
    pub search_radius: f32,
    pub dock_radius: f32,
    pub background: [u8; 4],
    pub surface: [u8; 4],
    pub raised: [u8; 4],
    pub foreground: [u8; 4],
    pub border: [u8; 4],
    pub accent: [u8; 4],
    #[serde(default = "default_overdrive")]
    pub overdrive: [u8; 4],
}
fn calendar_radius() -> f32 { 22. }

#[derive(serde::Deserialize)]
        struct Stylesheet {
            light: Theme,
            dark: Theme,
        }

pub fn install_style(path:&std::path::Path)->Result<(),Box<dyn std::error::Error>>{
    use std::io::Write;
    let bytes=std::fs::read(path)?;
    serde_json::from_slice::<Stylesheet>(&bytes)?;
    let target=crate::config::Config::path().with_file_name("style.json");
    let dir=target.parent().ok_or("missing configuration directory")?;
    std::fs::create_dir_all(dir)?;
    let mut tmp=tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&bytes)?;
    tmp.persist(target)?;
    Ok(())
}
#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(default)]
pub struct PanelPalette {
    light: [u8; 4],
    dark: [u8; 4],
    controls: [u8; 4],
    hover: [u8; 4],
    checked: [u8; 4],
    ink: [u8; 4],
}
impl Default for PanelPalette {
    fn default() -> Self {
        Self { light: [255, 255, 255, 148], dark: [30, 30, 33, 128],
            controls: [0, 0, 0, 204], hover: [42, 42, 42, 217],
            checked: [64, 64, 64, 230], ink: [255; 4] }
    }
}
impl PanelPalette {
    pub fn ink(self) -> [u8; 4] { self.ink }
    pub fn control(self, pixels: &mut crate::output_scale::Raster,
        bounds: &std::ops::Range<i32>, hovered: bool, checked: bool) {
        let width = bounds.end - bounds.start - 6;
        if width <= 0 { return; }
        let color = if checked { self.checked } else if hovered { self.hover } else { self.controls };
        // The inset highlight overlays the button fill. raster_round accepts a separate edge color.
        let weight = u32::from(color[3]) * 247;
        let alpha = weight + 8 * 255;
        let mut edge = color.map(|v| ((u32::from(v) * weight + 8 * 255 * 255 + alpha / 2) / alpha) as u8);
        edge[3] = ((alpha + 127) / 255) as u8;
        raster_round(pixels, (bounds.start + 3, 3, width, 26), 14., Some(color), Some((edge, 1.)), 0);
    }
}

fn panel_gradient_color() -> [u8; 4] { [0, 0, 0, 128] }
fn panel_light_text() -> [u8; 4] { [246, 245, 244, 255] }
fn panel_light_overview_text() -> [u8; 4] { [0, 0, 0, 204] }

impl Theme {
    pub fn folder_dialog(mut self, config: &crate::config::Config, blurred: bool) -> Self {
        use crate::config::FolderStyle;
        if !blurred { return self; }
        let light = match config.folder_style {
            FolderStyle::Light => true,
            FolderStyle::Automatic => config.light,
            _ => false,
        };
        let colors = match config.folder_style {
            FolderStyle::Theme => return self,
            FolderStyle::Transparent => self.folder_styles.transparent,
            _ if light => self.folder_styles.light,
            _ => self.folder_styles.dark,
        };
        self.popover = Some(PopoverStyle { fill: colors.fill, outline: colors.outline,
            outline_width: 1., blurred_opacity: colors.fill[3] });
        self.foreground = colors.ink;
        self.surface = colors.button;
        self.raised = colors.selection;
        self.contrast(config.high_contrast, light)
    }

    pub fn overview_fill(&self, config: &crate::config::Config, target: Option<crate::config::BlurTarget>) -> [u8; 4] {
        let mut fill = self.background;
        if let Some(target) = target {
            fill[3] = config.blur_profile(target).map_or(210, |p| p.opacity);
        }
        fill
    }

    pub fn panel_fill(&self, config: &crate::config::Config, surface: crate::config::PanelSurface) -> [u8; 4] {
        let mut fill = self.panel;
        if surface.uses_pipeline_fill() {
            use crate::config::PanelStyle;
            match config.effective_panel_style(surface) {
                PanelStyle::Dark => return self.panel_styles.dark,
                PanelStyle::Light => return self.panel_styles.light,
                PanelStyle::Contrasted | PanelStyle::Transparent => return [0; 4],
                PanelStyle::Theme | PanelStyle::Automatic => {}
            }
            fill[3] = config.blur_profile(crate::config::BlurTarget::Panel).map_or(235, |p| p.opacity);
        }
        fill
    }

    pub fn panel_ink(&self, config: &crate::config::Config, overview: bool, blur_enabled: bool) -> [u8; 4] {
        if blur_enabled && config.blur_panel {
            if overview && config.light && config.panel_match_overview_theme {
                return self.panel_light_overview_text;
            }
            if config.panel_force_light_text {
                return self.panel_light_text;
            }
        }
        self.panel_foreground.unwrap_or(self.foreground)
    }

    pub fn for_shell(config: &crate::config::Config) -> Self {
        let mut theme = Self::new(config.light, config.accent).contrast(config.high_contrast, config.light);
        if let Some(radius) = config.quick_settings_corner_radius {
            theme.quick_settings.radius = f32::from(radius);
        }
        if let Some(radius) = config.calendar_corner_radius {
            theme.calendar_radius = f32::from(radius);
        }
        if let Some(radius) = config.workspace_corner_radius {
            theme.window_picker.workspace_radius = f32::from(radius);
        }
        theme
    }

    pub fn contrast(mut self, enabled: bool, light: bool) -> Self {
        if enabled {
            let ink = if light { [0, 0, 0, 255] } else { [255; 4] };
            self.foreground = ink;
            self.border = ink;
            if let Some(p) = &mut self.popover {
                p.outline = ink;
                p.outline_width = p.outline_width.max(2.);
            }
        }
        self
    }
    pub fn for_blur_target(mut self, config: &crate::config::Config, target: crate::config::BlurTarget) -> Self {
        if let (Some(popover), Some(profile)) = (&mut self.popover, config.blur_profile(target)) {
            popover.blurred_opacity = profile.opacity;
        }
        self
    }

    pub fn backdrop(&self, blurred: bool) -> [u8; 4] {
        let mut surface = self.popover.map_or(self.surface, |p| p.fill);
        if blurred {
            surface[3] = surface[3].min(self.popover.map_or(218, |p| p.blurred_opacity));
        }
        surface
    }
    pub fn draw_popover(
        &self,
        pixels: &mut crate::output_scale::Raster,
        _size: (i32, i32),
        rect: (i32, i32, i32, i32),
        radius: f32,
        blurred: bool,
    ) {
        raster_round(
            pixels,
            rect,
            radius,
            Some(self.backdrop(blurred)),
            self.popover.map(|p| (p.outline, p.outline_width.max(0.))),
            0,
        );
    }
    pub fn draw_switcher_selection(&self, pixels: &mut crate::output_scale::Raster,
        rect: (i32, i32, i32, i32), focused: bool, high_contrast: bool) {
        let style = self.switcher;
        let (fill, stroke) = if focused {
            let ink = if high_contrast { self.foreground } else { self.accent };
            let mut fill = ink;
            fill[3] = if high_contrast { 77 } else { style.selection_fill_opacity };
            (fill, Some((ink, style.selection_border_width.clamp(0., 8.))))
        } else {
            (self.raised, None)
        };
        raster_round(pixels, rect, style.selection_radius.max(0.), Some(fill), stroke, 0);
    }
    pub fn draw_focus_ring(&self, pixels: &mut crate::output_scale::Raster, _size: (i32, i32),
        rect: (i32, i32, i32, i32)) {
        raster_round(pixels, rect, rect.3 as f32 / 2., Some(self.surface), Some((self.accent, 2.)), 0);
    }
    pub fn draw_card_focus(&self, pixels: &mut crate::output_scale::Raster, rect: (i32, i32, i32, i32)) {
        raster_round(pixels, rect, 8., Some(self.surface), Some((self.accent, 2.)), 0);
    }
    pub fn on_accent(&self) -> [u8; 4] {
        let linear = |value: u8| {
            let v = f64::from(value) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let [r, g, b, _] = self.accent;
        let luminance = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
        if luminance > 0.179 {
            [0, 0, 0, 255]
        } else {
            [255; 4]
        }
    }
    pub fn new(light: bool, accent: Option<[u8; 3]>) -> Self {
        static STYLE: std::sync::OnceLock<Stylesheet> = std::sync::OnceLock::new();
        let style = STYLE.get_or_init(|| {
            let path = crate::config::Config::path().with_file_name("style.json");
            std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_else(|| {
                    serde_json::from_str(include_str!("../assets/yaru.style.json"))
                        .expect("bundled stylesheet")
                })
        });
        let mut theme = if light { style.light } else { style.dark };
        if let Some([r, g, b]) = accent {
            theme.accent = [r, g, b, 255];
        }
        theme
    }
}

/// Antialiased rounded rectangle in premultiplied RGBA. Rasterized only on UI changes.
pub fn rounded(
    pixels: &mut crate::output_scale::Raster,
    _size: (i32, i32),
    rect: (i32, i32, i32, i32),
    radius: f32,
    color: [u8; 4],
) {
    raster_round(pixels, rect, radius, Some(color), None, 0);
}

/// Clip the panel fill and its separator before the foreground controls are painted.
pub fn clip_panel(
    pixels: &mut crate::output_scale::Raster, height: i32, config: &crate::config::Config,
    background: [u8; 4],
) {
    let alpha = f32::from(background[3]) / 255.;
    let behind = [background[0], background[1], background[2], 255].map(|v| f32::from(v) * alpha);
    let (width, buffer_height) = pixels.size;
    let height = height.min(buffer_height);
    let radius = config.panel_radius_px(width, height, pixels.scale);
    let extent = radius.ceil() as i32;
    for y in 0..extent {
        let dy = radius - (y as f32 + 0.5);
        for x in 0..extent {
            let dx = radius - (x as f32 + 0.5);
            let coverage = (radius + 0.5 - dx.hypot(dy)).clamp(0., 1.);
            if coverage == 1. { continue; }
            for (row, enabled) in [(y, config.panel_corners.top()), (height - 1 - y, config.panel_corners.bottom())] {
                if enabled {
                    for col in [x, width - 1 - x] {
                        let i = ((row * width + col) * 4) as usize;
                        for (channel, back) in pixels[i..i+4].iter_mut().zip(behind) {
                            *channel = (f32::from(*channel) * coverage + back * (1. - coverage)).round() as u8;
                        }
                    }
                }
            }
        }
    }
}

/// Remove the rounded workspace area from the cached overlay so the GPU wallpaper shows through.
pub fn cutout(pixels: &mut crate::output_scale::Raster, _size: (i32, i32), rect: (i32, i32, i32, i32), radius: f32) {
    raster_round(pixels, rect, radius, None, None, 0);
}

/// Paint just the exposed lower edge of a rounded card.
pub fn rounded_bottom_edge(pixels: &mut crate::output_scale::Raster,
    (x, y, w, h): (i32, i32, i32, i32), radius: f32, color: [u8; 4]) {
    let above = radius.ceil() as i32 * 2;
    let clip = crate::output_scale::px(y, pixels.scale);
    raster_round(pixels, (x, y - above, w, h + above), radius, Some(color), None, clip);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_styles_follow_appearance_and_restore_the_shell_theme() {
        use crate::config::{Config, FolderStyle};
        let theme = Theme::new(false, None);
        let mut config = Config::default();
        assert_eq!(theme.folder_dialog(&config, true).backdrop(false), theme.backdrop(false));
        config.folder_style = FolderStyle::Automatic;
        for (light, expected) in [(false, theme.folder_styles.dark), (true, theme.folder_styles.light)] {
            config.light = light;
            let folder = theme.folder_dialog(&config, true);
            assert_eq!(folder.backdrop(false), expected.fill);
            assert_eq!(folder.foreground, expected.ink);
            assert_eq!(folder.raised, expected.selection);
        }
        config.folder_style = FolderStyle::Transparent;
        assert_eq!(theme.folder_dialog(&config, true).backdrop(false)[3], 0);
        assert_eq!(theme.folder_dialog(&config, false).backdrop(false), theme.backdrop(false));
    }

    #[test]
    fn panel_style_switches_appearance_and_preserves_proximity_choices() {
        use crate::config::{Config, PanelProximity, PanelStyle, PanelSurface};
        let mut cfg = Config::default();
        let theme = Theme::new(false, None);
        cfg.panel_proximity = PanelProximity::Blur;
        cfg.panel_style = PanelStyle::Automatic;
        for light in [false, true] {
            cfg.light = light;
            let style = cfg.panel_surface(false, true, true);
            assert_eq!(theme.panel_fill(&cfg, style), if light { theme.panel_styles.light } else { theme.panel_styles.dark });
        }
        cfg.override_panel_background = false;
        for near in [false, true] {
            let surface = cfg.panel_surface(false, true, near);
            assert_eq!(surface, PanelSurface::ThemeOverBlur);
            assert_eq!(theme.panel_fill(&cfg, surface), theme.panel);
        }
        assert_eq!(cfg.panel_surface(true, true, true), PanelSurface::Theme);
        cfg.override_panel_background = true;
        assert_eq!(cfg.panel_surface(false, true, false), PanelSurface::Transparent);
    }
    #[test]
    fn panel_appearance_follows_overview_and_power_state() {
        let theme = Theme::new(true, None);
        let mut config = crate::config::Config::parse(b"{}").unwrap();
        assert!(config.overview_behind_panel(true, true));
        assert!(!config.overview_behind_panel(false, true));
        config.light = true;
        config.panel_match_overview_theme = true;
        config.panel_force_light_text = true;
        assert_eq!(theme.panel_ink(&config, false, true), theme.panel_light_text);
        assert_eq!(theme.panel_ink(&config, true, true), theme.panel_light_overview_text);
        config.unblur_panel_in_overview = false;
        assert!(!config.overview_behind_panel(true, true));
        assert_eq!(theme.panel_ink(&config, true, true), theme.panel_light_overview_text);
        config.unblur_panel_in_overview = true;
        for (panel, blur) in [(false, true), (true, false)] {
            config.blur_panel = panel;
            assert!(!config.overview_behind_panel(true, blur));
            assert_eq!(theme.panel_ink(&config, true, blur), theme.panel_foreground.unwrap_or(theme.foreground));
        }
    }

    #[test]
    fn panel_mask_clips_only_the_selected_edges_and_panel_rows() {
        use crate::config::{Config, PanelCorners};
        let mut config = Config::parse(br#"{"panel_corner_radius":200}"#).unwrap();
        assert_eq!(config.panel_corner_radius, 150);
        for corners in PanelCorners::CHOICES {
            config.panel_corners = corners;
            let mut pixels = crate::output_scale::Raster::new((48, 40), 1.25);
            pixels.fill(255);
            clip_panel(&mut pixels, 40, &config, [0; 4]);
            let width = pixels.size.0 as usize;
            let alpha = |x, y| pixels[(y * width + x) * 4 + 3];
            for x in [0, width - 1] {
                assert_eq!(alpha(x, 0), if corners.top() { 0 } else { 255 });
                assert_eq!(alpha(x, 39), if corners.bottom() { 0 } else { 255 });
                assert_eq!(alpha(x, 40), 255);
            }
            assert_eq!(alpha(width / 2, 0), 255);
        }
    }

    #[test]
    fn oled_popover_stays_black_inside_its_one_pixel_outline() {
        #[derive(serde::Deserialize)]
        struct Sheet {
            dark: Theme,
        }
        let theme = serde_json::from_str::<Sheet>(include_str!("../assets/yaru.style.json"))
            .unwrap()
            .dark;
        let mut pixels = crate::output_scale::Raster::new((32,32),1.); pixels.fill(255);
        theme.draw_popover(&mut pixels, (32, 32), (2, 2, 28, 28), 8., true);
        let sample = |x: usize, y: usize| &pixels[(32 * y + x) * 4..(32 * y + x) * 4 + 4];
        assert_eq!(sample(16, 2), &[63, 63, 63, 255]);
        assert_eq!(sample(16, 3), &[0, 0, 0, 255]);
        assert_eq!(sample(2, 2), &[255; 4]);
    }

    #[test]
    fn rounded_corners_preserve_premultiplied_alpha() {
        let mut pixels = crate::output_scale::Raster::new((20,20),1.);
        rounded(
            &mut pixels,
            (20, 20),
            (0, 0, 20, 20),
            8.,
            [255, 255, 255, 255],
        );
        assert_eq!(pixels[3], 0);
        assert_eq!(pixels[(10 * 20 + 10) * 4 + 3], 255);
        assert!(pixels.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255));
        for p in pixels.chunks_exact(4) {
            assert!(p[..3].iter().all(|c| *c <= p[3]));
        }
    }
}

fn default_overdrive() -> [u8; 4] { [224, 66, 50, 255] }

impl Theme {
    /// Paint the track, optional overdrive segment and normal-volume mark.
    /// The return value locates the slider handle in logical pixels.
    pub fn level_bar(&self, pixels: &mut crate::output_scale::Raster, size: (i32, i32),
        (x, y, w, h): (i32, i32, i32, i32), value: u8, maximum: u8, active: [u8; 4]) -> i32 {
        let position = |level: u8| (w * i32::from(level.min(maximum)) + i32::from(maximum) / 2) / i32::from(maximum);
        let fill = position(value);
        let rtl = crate::typography::right_to_left();
        let segment_x = |start, end| x + if rtl { w - end } else { start };
        let radius = h as f32 / 2.;
        rounded(pixels, size, (x, y, w, h), radius, self.raised);
        if fill > 0 {
            rounded(pixels, size, (segment_x(0, fill), y, fill, h), radius, active);
        }
        if maximum > 100 {
            let normal = position(100);
            if fill > normal {
                rounded(pixels, size, (segment_x(normal, fill), y, fill - normal, h), radius, self.overdrive);
            }
            rounded(pixels, size, (segment_x(normal, normal) - 1, y - 2, 2, h + 4), 1., self.foreground);
        }
        segment_x(fill, fill) - x
    }
}
