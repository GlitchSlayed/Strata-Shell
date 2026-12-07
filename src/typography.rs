//! Shaped, fractional-position text using Ubuntu Sans and system fallback fonts.
mod glyph_images;
mod label;
mod preview;
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache};
use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};

enum Align {
    Left,
    Right,
    Center,
    InkCenter,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InterfaceFace {
    pub family: String,
    weight: u16,
    style: cosmic_text::Style,
}

fn font_family(name: &str) -> Family<'_> {
    match name {
        name if name.eq_ignore_ascii_case("sans") || name.eq_ignore_ascii_case("sans-serif") => Family::SansSerif,
        name if name.eq_ignore_ascii_case("serif") => Family::Serif,
        name if name.eq_ignore_ascii_case("monospace") => Family::Monospace,
        name => Family::Name(name),
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub enum TextStyle {
    DefaultDigits(u16),
    Italic(u16),
    Tabular(u16),
}

impl From<u16> for TextStyle {
    fn from(weight: u16) -> Self { Self::DefaultDigits(weight) }
}

impl InterfaceFace {
    pub(crate) fn attrs(&self, style: impl Into<TextStyle>) -> Attrs<'_> {
        let style = style.into();
        let role_weight = match style { TextStyle::DefaultDigits(weight) | TextStyle::Italic(weight) | TextStyle::Tabular(weight) => weight };
        let family = font_family(&self.family);
        let weight = (i32::from(self.weight) + i32::from(role_weight) - 400).clamp(1, 1000);
        let mut attrs = Attrs::new().family(family).weight(cosmic_text::Weight(weight as u16)).style(self.style);
        if let TextStyle::Italic(_) = style { attrs = attrs.style(cosmic_text::Style::Italic); }
        if let TextStyle::Tabular(_) = style {
            attrs.font_features.enable(cosmic_text::FeatureTag::new(b"tnum"));
        }
        attrs
    }
}

#[derive(Clone)]
struct Measurement {
    text: String,
    size: u32,
    style: TextStyle,
    width: i32,
}

/// Shell configuration and the two GNOME interface keys that affect text.
pub(crate) struct FontPreferences(crate::shell_ui::SettingsInputs<(bool, u32)>);

impl FontPreferences {
    pub(crate) fn new(desktop: Option<&gio::Settings>) -> Self {
        Self(crate::shell_ui::SettingsInputs::new(desktop, &["font-name", "text-scaling-factor"]))
    }

    pub(crate) fn apply(&mut self, text: &mut Typography, config: &crate::config::Config) -> bool {
        self.0.changed((config.gnome_font, config.text_scale.to_bits()))
            && text.configure(config, self.0.settings())
    }
}

pub struct Typography {
    labels: label::LabelCache,
    previews: preview::PreviewCache,
    glyph_images: glyph_images::GlyphImages,
    measurements: Vec<Option<Measurement>>,
    pub scale: f32,
    pub(crate) face: InterfaceFace,
    pub(crate) fonts: FontSystem,
    pub(crate) cache: SwashCache,
}
impl Default for Typography {
    fn default() -> Self {
        let mut fonts = FontSystem::new();
        for (_, data) in crate::fonts::FACES.iter().chain(crate::fonts::APP_FACES) {
            fonts.db_mut().load_font_source(cosmic_text::fontdb::Source::Binary(std::sync::Arc::new(*data)));
        }
        Self {
            labels: Default::default(),
            previews: Default::default(),
            glyph_images: Default::default(),
            measurements: vec![None; 256],
            scale: 1.,
            face: InterfaceFace { family: crate::fonts::family(false).into(), weight: 400, style: cosmic_text::Style::Normal },
            fonts,
            cache: SwashCache::new(),
        }
    }
}
fn wrapped_range(run: &cosmic_text::LayoutRun<'_>) -> std::ops::Range<usize> {
    let start = run.glyphs.iter().map(|glyph| glyph.start).min().unwrap_or(0);
    let end = run.glyphs.iter().map(|glyph| glyph.end).max().unwrap_or(start);
    start..end
}

impl Typography {
    pub fn configure(&mut self, config: &crate::config::Config, desktop: Option<&gio::Settings>) -> bool {
        use gio::prelude::SettingsExt;
        let schema = desktop.and_then(|settings| settings.settings_schema());
        let user_value = |key: &str| desktop.filter(|_| schema.as_ref().is_some_and(|s| s.has_key(key)))
            .and_then(|settings| settings.user_value(key));
        let custom = user_value("font-name").and_then(|v| v.get::<String>())
            .map(|name| pango::FontDescription::from_string(&name));
        let custom_family = custom.as_ref().and_then(|d| d.family());
        let preset = crate::fonts::family(config.gnome_font);
        let family = match custom_family.as_deref() {
            Some(list) => {
                strata_shell::font_preferences::families(list).find_map(|name| match font_family(name) {
                    Family::Name(_) => self.fonts.db().faces().flat_map(|face| &face.families)
                        .find(|(installed, _)| installed.eq_ignore_ascii_case(name))
                        .map(|(installed, _)| installed.as_str()),
                    _ => Some(name),
                }).unwrap_or(preset)
            }
            None => preset,
        };
        let points = custom.as_ref().filter(|d| d.size() > 0)
            .map_or(11., |d| {
                let size = d.size() as f32 / pango::SCALE as f32;
                if d.is_size_absolute() { size * 72. / 96. } else { size }
            });
        let factor = user_value("text-scaling-factor")
            .and_then(|v| v.get::<f64>()).map_or(config.text_scale, |v| v as f32);
        let scale = (factor * points / 11.).clamp(0.5, 4.);
        use gio::glib::translate::IntoGlib;
        let weight = custom.as_ref().map_or(400, |d| d.weight().into_glib().clamp(1, 1000) as u16);
        let style = match custom.as_ref().map(|d| d.style()) {
            Some(pango::Style::Italic) => cosmic_text::Style::Italic,
            Some(pango::Style::Oblique) => cosmic_text::Style::Oblique,
            _ => cosmic_text::Style::Normal,
        };
        if self.face.family == family && self.face.style == style && self.face.weight == weight && self.scale == scale {
            return false;
        }
        self.face = InterfaceFace { family: family.into(), weight, style };
        self.scale = scale;
        self.measurements.fill(None);
        self.labels.clear();
        self.previews = Default::default();
        self.glyph_images = Default::default();
        true
    }
    fn measure(&mut self, text: &str, font: f32) -> i32 {
        self.measure_weight(text, font, 400)
    }
    pub(crate) fn measure_weight(&mut self, text: &str, font: f32, weight: impl Into<TextStyle>) -> i32 {
        let font = font * self.scale;
        let weight = weight.into();
        let size = font.to_bits();
        // Only retain short labels. Collisions replace a slot after checking the full key.
        let slot = (text.len() <= 128).then(|| {
            let mut hash = DefaultHasher::new();
            (text, size, weight).hash(&mut hash);
            hash.finish() as usize % self.measurements.len()
        });
        if let Some(entry) = slot.and_then(|i| self.measurements[i].as_ref()) {
            if entry.size == size && entry.style == weight && entry.text == text {
                return entry.width;
            }
        }
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(font, font * 1.35));
        buffer.set_wrap(&mut self.fonts, cosmic_text::Wrap::None);
        buffer.set_text(
            &mut self.fonts,
            text,
            &self.face.attrs(weight),
            Shaping::Advanced,
        );
        buffer.shape_until_scroll(&mut self.fonts, false);
        let width = buffer
            .layout_runs()
            .map(|r| r.line_w.ceil() as i32)
            .max()
            .unwrap_or(0);
        if let Some(i) = slot {
            self.measurements[i] = Some(Measurement { text: text.into(), size, style: weight, width });
        }
        width
    }
    fn wrapping_buffer(&mut self, font: f32, width: i32) -> Buffer {
        let font = font * self.scale;
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(font, font * 1.35));
        buffer.set_size(&mut self.fonts, Some(width.max(1) as f32), None);
        buffer.set_wrap(&mut self.fonts, cosmic_text::Wrap::WordOrGlyph);
        buffer
    }

    pub fn wrap(&mut self, text: &str, font: f32, width: i32) -> Vec<String> {
        let mut buffer = self.wrapping_buffer(font, width);
        buffer.set_text(&mut self.fonts, text, &self.face.attrs(400), Shaping::Advanced);
        buffer.layout_runs().map(|run| run.text[wrapped_range(&run)].to_owned()).collect()
    }

    pub fn fit(&mut self, text: &str, font: f32, width: i32) -> String {
        self.fit_weight(text, font, width, 400)
    }
    pub fn fit_weight(&mut self, text: &str, font: f32, width: i32, weight: impl Into<TextStyle>) -> String {
        self.fitted_label(text, font, width, weight).into_owned()
    }

    /// Fit a single-line shell label. Paint callers can borrow unchanged text.
    pub fn fitted_label<'a>(&mut self, text: &'a str, font: f32, width: i32, weight: impl Into<TextStyle>) -> Cow<'a, str> {
        let text = text.trim();
        if text.is_empty() {
            return Cow::Borrowed(text);
        }
        let weight = weight.into();
        let label = if text.contains("  ") || text.chars().any(|c| c != ' ' && c.is_whitespace()) {
            Cow::Owned(text.split_whitespace().collect::<Vec<_>>().join(" "))
        } else {
            Cow::Borrowed(text)
        };
        // At most one grapheme per byte. A short label fits within the first
        // measurement batch, so it needs no boundary list unless it overflows.
        const FIRST_BATCH: usize = 32;
        let short = label.len() <= FIRST_BATCH;
        if short && self.measure_weight(&label, font, weight) <= width {
            return label;
        }
        use unicode_segmentation::UnicodeSegmentation;
        let mut graphemes = label.grapheme_indices(true).map(|(i, cluster)| i + cluster.len());
        let mut ends = vec![0];
        // Measure increasingly long prefixes, stopping at the first one that overflows.
        let mut batch = FIRST_BATCH;
        loop {
            ends.extend(graphemes.by_ref().take(batch));
            let end = *ends.last().unwrap();
            if short || self.measure_weight(&label[..end], font, weight) > width { break; }
            if end == label.len() { return label; }
            batch = ends.len() - 1;
        }
        if self.measure_weight("…", font, weight) > width {
            return Cow::Borrowed("");
        }
        let n = ends.partition_point(|i| {
            self.measure_weight(&format!("{}…", &label[..*i]), font, weight) <= width
        });
        Cow::Owned(format!("{}…", &label[..ends[n.saturating_sub(1)]]))
    }
    pub fn caption(
        &mut self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        anchor: (i32, i32),
        title: &str,
        max_width: i32,
        fg: [u8; 4],
        bg: [u8; 4],
    ) {
        let label = self.fitted_label(title, 13., max_width.min(size.0).saturating_sub(16), 400);
        let width = self.measure(&label, 13.);
        let w = (width + 16).min(size.0);
        let x = (anchor.0 - w / 2).clamp(0, (size.0 - w).max(0));
        crate::theme::rounded(pixels, size, (x, anchor.1, w, 24), 8., bg);
        self.draw(
            pixels,
            size,
            (x + w / 2, anchor.1 + 3),
            &label,
            13.,
            fg,
            true,
        );
    }
    pub fn draw(
        &mut self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        origin: (i32, i32),
        text: &str,
        font_size: f32,
        color: [u8; 4],
        centered: bool,
    ) {
        self.draw_weight(pixels, size, origin, text, font_size, color, centered, 400);
    }
    /// Draw a single label inside a directional text slot measured in logical pixels.
    pub fn draw_start(
        &mut self, pixels: &mut crate::output_scale::Raster, size: (i32, i32),
        origin: (i32, i32), width: i32, text: &str, font: f32, color: [u8; 4], rtl: bool,
    ) {
        self.draw_start_weight(pixels, size, origin, width, text, font, color, rtl, 400);
    }
    pub fn draw_start_weight(
        &mut self, pixels: &mut crate::output_scale::Raster, size: (i32, i32),
        origin: (i32, i32), width: i32, text: &str, font: f32, color: [u8; 4], rtl: bool, weight: impl Into<TextStyle>,
    ) {
        if width <= 0 { return; }
        let weight = weight.into();
        let label = self.fitted_label(text, font, width, weight);
        let (x, align) = if rtl { (origin.0 + width, Align::Right) } else { (origin.0, Align::Left) };
        self.draw_aligned(pixels, size, (x, origin.1), &label, font, color, align, weight);
    }
    pub fn draw_weight(
        &mut self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        origin: (i32, i32),
        text: &str,
        font_size: f32,
        color: [u8; 4],
        centered: bool,
        weight: impl Into<TextStyle>,
    ) {
        let align = if centered { Align::Center } else { Align::Left };
        self.draw_aligned(pixels, size, origin, text, font_size, color, align, weight);
    }

    /// Publish a centered caption only if its ink fits its designated layer.
    /// The caller can draw the entire label into the raster on failure.
    pub fn caption_sprites(
        &mut self,
        target: &crate::output_scale::Raster,
        slot: (i32, i32, i32, i32),
        origin: (i32, i32),
        text: &str,
        font: f32,
        color: [u8; 4],
        sprites: &mut Vec<crate::shell_ui::sprites::Sprite>,
    ) -> bool {
        use crate::output_scale::{px, rect};
        let size = font * self.scale * target.scale as f32;
        let layout = self.labels.layout(&mut self.fonts, &self.face, text, size, target.size.0, 400.into());
        layout.centered_sprites(&mut self.fonts, &mut self.cache, &mut self.glyph_images,
            (px(origin.0, target.scale), px(origin.1, target.scale)), rect(slot, target.scale), color, sprites)
    }

    /// Center the visible ink of short calendar labels inside their cells.
    pub fn grid_label(
        &mut self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        center: (i32, i32),
        label: &str,
        font: f32,
        color: [u8; 4],
    ) {
        self.draw_aligned(
            pixels,
            size,
            center,
            label,
            font,
            color,
            Align::InkCenter,
            TextStyle::Tabular(400),
        );
    }

    fn draw_aligned(
        &mut self,
        pixels: &mut crate::output_scale::Raster,
        _size: (i32, i32),
        origin: (i32, i32),
        text: &str,
        font_size: f32,
        color: [u8; 4],
        align: Align,
        weight: impl Into<TextStyle>,
    ) {
        let origin = (crate::output_scale::px(origin.0, pixels.scale),
                      crate::output_scale::px(origin.1, pixels.scale));
        let size = font_size * self.scale * pixels.scale as f32;
        let layout = self.labels.layout(&mut self.fonts, &self.face, text, size, pixels.size.0, weight.into());
        layout.draw(&mut self.fonts, &mut self.cache, pixels, origin, color, align);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_wrapping_matches_the_visible_prefix_of_full_layout() {
        let mut font = Typography::default();
        for text in [
            "", "\n", "alpha\r\n\r\nbeta\n\rgamma\rdelta\n",
            "a\nb\nc\nd\ne\nf", "a\nb\nc\nd\ne\nf\n", "a\nb\nc\nd\ne\nf\ng",
            "שלום עולם e\u{301} 👩‍💻 العربية 日本語\nאבג xyz\nlast",
            "A single paragraph which wraps several times before a second paragraph appears.\nNext",
        ] {
            for width in [5, 64, 200] {
                let full = font.wrap(text, 13., width);
                for limit in [0, 1, 2, 6] {
                    let mut expected: Vec<_> = full.iter().take(limit).cloned().collect();
                    if full.len() > limit && let Some(last) = expected.last_mut() {
                        *last = font.fit(&format!("{}…", last.trim_end()), 13., width);
                    }
                    assert_eq!(font.wrap_preview(text, 13., width, limit), expected,
                        "text={text:?}, width={width}, limit={limit}");
                }
            }
        }
    }

    #[test]
    fn font_inputs_follow_peer_edits_local_presets_and_independent_resets() {
        use gio::prelude::SettingsExt;
        let context = gio::glib::MainContext::new();
        context.with_thread_default(|| {
            let Some(schema) = gio::SettingsSchemaSource::default()
                .and_then(|source| source.lookup("org.gnome.desktop.interface", true)) else { return };
            let backend = gio::memory_settings_backend_new();
            let desktop = gio::Settings::new_full(&schema, Some(&backend), None);
            let writer = gio::Settings::new_full(&schema, Some(&backend), None);
            let mut prefs = FontPreferences::new(Some(&desktop));
            let mut text = Typography::default();
            let mut config = crate::config::Config { gnome_font: false, text_scale: 1.25, ..Default::default() };
            assert!(prefs.apply(&mut text, &config));
            assert!(!prefs.apply(&mut text, &config));
            writer.set_string("font-name", "Adwaita Sans Bold Italic 22").unwrap();
            writer.set_double("text-scaling-factor", 1.5).unwrap();
            while context.iteration(false) {}
            assert!(prefs.apply(&mut text, &config));
            assert_eq!((&*text.face.family, text.face.weight, text.face.style, text.scale),
                       ("Adwaita Sans", 700, cosmic_text::Style::Italic, 3.0));
            config.text_scale = 1.75;
            assert!(!prefs.apply(&mut text, &config));
            writer.reset("text-scaling-factor");
            while context.iteration(false) {}
            assert!(prefs.apply(&mut text, &config));
            assert_eq!(text.scale, 3.5);
            writer.reset("font-name");
            while context.iteration(false) {}
            assert!(prefs.apply(&mut text, &config));
            assert_eq!((&*text.face.family, text.scale), ("Ubuntu Sans", 1.75));
            config.gnome_font = true;
            assert!(prefs.apply(&mut text, &config));
            assert_eq!(text.face.family, "Adwaita Sans");
        }).unwrap();
    }

    #[test]
    fn missing_desktop_font_keys_preserve_local_face_and_scale() {
        let Some(schema) = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup("org.gnome.desktop.a11y.applications", true)) else { return };
        let desktop = gio::Settings::new_full(&schema, Some(&gio::memory_settings_backend_new()), None);
        let mut prefs = FontPreferences::new(Some(&desktop));
        let mut text = Typography::default();
        let config = crate::config::Config { gnome_font: true, text_scale: 1.5, ..Default::default() };
        assert!(prefs.apply(&mut text, &config));
        assert_eq!((&*text.face.family, text.scale), ("Adwaita Sans", 1.5));
        assert!(!prefs.apply(&mut text, &config));
    }

    #[test]
    fn generic_font_families_accept_mixed_case_desktop_preferences() {
        for (name, expected) in [
            ("sans", Family::SansSerif), ("Sans-serif", Family::SansSerif),
            ("SERIF", Family::Serif), ("MONOSPACE", Family::Monospace),
            ("Ubuntu Sans", Family::Name("Ubuntu Sans")),
        ] {
            let face = InterfaceFace { family: name.into(), weight: 400, style: cosmic_text::Style::Normal };
            assert_eq!(face.attrs(400).family, expected);
        }
    }
    #[test]
    fn shell_and_desktop_font_preferences_share_a_family_and_scale() {
        use gio::prelude::SettingsExt;
        let config = crate::config::Config { gnome_font: true, text_scale: 1.25, ..Default::default() };
        let mut text = Typography::default();
        text.configure(&config, None);
        assert_eq!(text.face.family, "Adwaita Sans");
        assert_eq!(text.scale, 1.25);
        let Some(schema) = gio::SettingsSchemaSource::default().and_then(|s| s.lookup("org.gnome.desktop.interface", true)) else { return };
        let desktop = gio::Settings::new_full(&schema, Some(&gio::memory_settings_backend_new()), None);
        desktop.set_string("font-name", "Ubuntu Sans 22").unwrap();
        desktop.set_double("text-scaling-factor", 1.5).unwrap();
        assert!(text.configure(&config, Some(&desktop)));
        assert_eq!(text.face.family, "Ubuntu Sans");
        assert_eq!(text.scale, 3.);
        assert!(!text.configure(&config, Some(&desktop)));
        desktop.set_string("font-name", "Missing Strata Test Face 22").unwrap();
        assert!(text.configure(&config, Some(&desktop)));
        assert_eq!(text.face.family, "Adwaita Sans");
        assert_eq!(text.scale, 3.);
        desktop.set_string("font-name", "ubuntu sans 22").unwrap();
        assert!(text.configure(&config, Some(&desktop)));
        assert_eq!(text.face.family, "Ubuntu Sans");
        desktop.set_string("font-name", "Missing Strata Test Face,Adwaita Sans,Ubuntu Sans 22").unwrap();
        assert!(text.configure(&config, Some(&desktop)));
        assert_eq!(text.face.family, "Adwaita Sans");
        assert_eq!(text.scale, 3.);
        desktop.set_string("font-name", "Missing Strata Test Face,Ubuntu Sans,Adwaita Sans 22").unwrap();
        assert!(text.configure(&config, Some(&desktop)));
        assert_eq!(text.face.family, "Ubuntu Sans");
        desktop.set_string("font-name", "Ubuntu Sans Medium Italic 22").unwrap();
        assert!(text.configure(&config, Some(&desktop)));
        assert_eq!(text.face.attrs(400).style, cosmic_text::Style::Italic);
        assert_eq!(text.face.attrs(400).weight.0, 500);
        assert_eq!(text.face.attrs(600).weight.0, 700);
        desktop.reset("font-name");
        assert!(text.configure(&config, Some(&desktop)));
        assert_eq!(text.face.attrs(400).style, cosmic_text::Style::Normal);
        assert_eq!(text.face.attrs(400).weight.0, 400);
    }

    #[test]
    fn repeated_measurements_follow_live_typeface_changes() {
        let mut text = Typography::default();
        let label = "Wednesday 09:45";
        let first = text.measure_weight(label, 14., TextStyle::Tabular(600));
        assert_eq!(first, text.measure_weight(label, 14., TextStyle::Tabular(600)));
        assert_eq!(text.measurements.iter().flatten().count(), 1);
        text.configure(&crate::config::Config { gnome_font: true, text_scale: 2., ..Default::default() }, None);
        assert!(text.measurements.iter().all(Option::is_none));
        assert!(text.measure_weight(label, 14., TextStyle::Tabular(600)) > first);
        text.measure(&"a".repeat(129), 14.);
        assert_eq!(text.measurements.iter().flatten().count(), 1);
    }

    #[test]
    fn glyph_coverage_respects_the_text_opacity() {
        let mut text = Typography::default();
        let render = |text: &mut Typography, opacity| {
            let mut pixels = crate::output_scale::Raster::new((96, 32), 1.);
            text.draw_weight(&mut pixels, (96, 32), (4, 2), "02:58", 16., [0, 0, 0, opacity], false, 700);
            pixels
        };
        let opaque = render(&mut text, 255);
        let dim = render(&mut text, 204);
        assert!(opaque.chunks_exact(4).any(|p| p[3] == 255));
        for (a, b) in opaque.chunks_exact(4).zip(dim.chunks_exact(4)) {
            assert_eq!(u32::from(b[3]), (u32::from(a[3]) * 204 + 127) / 255);
        }
    }

    #[test]
    fn panel_clock_digits_keep_the_same_advance_in_both_presets() {
        let mut typography = Typography::default();
        let style = TextStyle::Tabular(700);
        for gnome_font in [false, true] {
            typography.configure(&crate::config::Config { gnome_font, ..Default::default() }, None);
            for scale in [1.0, 1.5] {
                typography.scale = scale;
                let width = typography.measure_weight("00:00:00", 14., style);
                for digit in '0'..='9' {
                    let pair = format!("{digit}{digit}");
                    let clock = format!("{pair}:{pair}:{pair}");
                    assert_eq!(typography.measure_weight(&clock, 14., style), width);
                    assert_eq!(typography.fit_weight(&clock, 14., width, style), clock);
                    assert_ne!(typography.fit_weight(&clock, 14., width - 1, style), clock);
                }
            }
        }
    }

    #[test]
    fn calendar_numerals_share_the_circle_center_in_both_fonts() {
        let mut text = Typography::default();
        for font in [false, true] {
            text.configure(&crate::config::Config { gnome_font: font, ..Default::default() }, None);
            for day in 1..=31 {
                let mut pixels = crate::output_scale::Raster::new((32,32),1.);
                text.grid_label(
                    &mut pixels,
                    (32, 32),
                    (16, 16),
                    &day.to_string(),
                    14.,
                    [255; 4],
                );
                let mut bounds = (32i32, 32i32, 0i32, 0i32);
                for (i, pixel) in pixels
                    .chunks_exact(4)
                    .enumerate()
                    .filter(|(_, p)| p[3] >= 32)
                {
                    let (x, y) = (i as i32 % 32, i as i32 / 32);
                    bounds = (
                        bounds.0.min(x),
                        bounds.1.min(y),
                        bounds.2.max(x + 1),
                        bounds.3.max(y + 1),
                    );
                    assert_eq!(pixel[0], pixel[3]);
                }
                assert!(
                    (bounds.0 + bounds.2 - 32).abs() <= 1
                        && (bounds.1 + bounds.3 - 32).abs() <= 1
                        && bounds.2 > bounds.0,
                    "{} day {day}: {bounds:?}",
                    text.face.family
                );
            }
        }
    }
    #[test]
    fn fitted_shell_labels_borrow_canonical_text_and_preserve_whitespace_and_clipping_rules() {
        let mut text = Typography::default();
        for source in ["", "  View log  ", "ملفات 日本語", "Ame\u{301}lie 👩‍💻", "a fairly long label which spans two fitting batches"] {
            let label = text.fitted_label(source, 15., 2000, 600);
            assert!(matches!(label, Cow::Borrowed(_)));
            assert_eq!(label, source.trim());
        }
        for source in ["Open\trecent  file", " Open\u{a0}recent\nfile ", "Open recent file"] {
            let canonical = "Open recent file";
            let width = text.measure_weight(canonical, 15., 500);
            assert_eq!(text.fitted_label(source, 15., width, 500), canonical);
            assert!(text.fitted_label(source, 15., width - 1, 500).ends_with('…'));
            assert_eq!(text.fitted_label(source, 15., -1, 500), "");
        }
    }
    #[test]
    fn ellipsis_does_not_split_combining_characters_or_emoji_sequences() {
        use unicode_segmentation::UnicodeSegmentation;
        let title = "Ame\u{301}lie 👩‍💻 🇬🇧 notes";
        let boundaries: Vec<_> = title.grapheme_indices(true).map(|(i, _)| i).collect();
        let mut typography = Typography::default();
        for width in 0..typography.measure(title, 13.) {
            let label = typography.fit(title, 13., width);
            if let Some(prefix) = label.strip_suffix('…') {
                assert!(boundaries.contains(&prefix.len()));
                assert!(title.starts_with(prefix));
            }
        }
    }
    #[test]
    fn centered_rtl_labels_draw_inside_their_cell() {
        let mut typography = Typography::default();
        let mut pixels = crate::output_scale::Raster::new((400, 48), 1.);
        typography.draw(&mut pixels, (400, 48), (95, 4), "الحاسبة", 16., [255; 4], true);
        let xs: Vec<_> = pixels.chunks_exact(4).enumerate()
            .filter(|(_, p)| p[3] > 32).map(|(i, _)| i % 400).collect();
        let left = xs.iter().min().unwrap();
        let right = xs.iter().max().unwrap();
        assert!((left + right).abs_diff(190) < 6);
    }
    #[test]
    fn shapes_and_clips_multilingual_text() {
        let mut typography = Typography::default();
        let mut pixels = crate::output_scale::Raster::new((300,60),1.);
        typography.draw(
            &mut pixels,
            (300, 60),
            (-2, 0),
            "office café العربية",
            16.,
            [255; 4],
            false,
        );
        assert!(pixels.iter().any(|p| *p > 0));
        assert!(
            pixels
                .chunks_exact(4)
                .all(|p| p[..3].iter().all(|v| *v <= p[3]))
        );
    }
}

/// Direction of the desktop message language, shared by slider painting and input.
pub fn right_to_left() -> bool {
    static RTL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RTL.get_or_init(|| {
        gio::glib::language_names_with_category("LC_MESSAGES").first().is_some_and(|name| {
            let language = name.split(['.', '@']).next().unwrap_or(name).replace('_', "-");
            let sample = pango::Language::from_string(&language).sample_string();
            pango::find_base_dir(&sample) == pango::Direction::Rtl
        })
    })
}

#[cfg(test)]
mod profile;

#[cfg(test)]
mod label_tests;
