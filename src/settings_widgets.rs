//! Common libadwaita controls used across Settings panels.
use adw::{gtk, prelude::*};

/// Use the same selection and secondary-surface colors as surrounding GTK controls.
pub struct DiagramColors {
    selected: (gtk::gdk::RGBA, gtk::gdk::RGBA),
    normal: (gtk::gdk::RGBA, gtk::gdk::RGBA),
}

impl DiagramColors {
    pub fn for_widget(area: &gtk::DrawingArea) -> Self {
        let style = area.style_context();
        let foreground = style.color();
        let accent = style.lookup_color("accent_bg_color")
            .or_else(|| style.lookup_color("theme_selected_bg_color"))
            .unwrap_or(foreground);
        Self {
            selected: (accent, style.lookup_color("accent_fg_color")
                .or_else(|| style.lookup_color("theme_selected_fg_color"))
                .unwrap_or(gtk::gdk::RGBA::WHITE)),
            normal: (style.lookup_color("headerbar_bg_color")
                .or_else(|| style.lookup_color("theme_bg_color"))
                .unwrap_or(gtk::gdk::RGBA::TRANSPARENT), foreground),
        }
    }

    pub fn set_fill(&self, cr: &gtk::cairo::Context, selected: bool) -> &gtk::gdk::RGBA {
        let (fill, label) = if selected { &self.selected } else { &self.normal };
        cr.set_source_color(fill);
        label
    }
}

/// Draw a diagram label at its baseline, inheriting the widget's Pango font and fallback.
pub fn draw_diagram_label(
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    baseline: (f64, f64),
    design_px: f64,
    text: &str,
    color: &gtk::gdk::RGBA,
) {
    let layout = area.create_pango_layout(Some(text));
    let attrs = pango::AttrList::new();
    // Diagram sizes are specified against the default 11 pt interface at 96 dpi.
    attrs.insert(pango::AttrFloat::new_scale(design_px / (11. * 96. / 72.)));
    layout.set_attributes(Some(&attrs));
    let snapshot = gtk::Snapshot::new();
    snapshot.append_layout(&layout, color);
    if let Some(node) = snapshot.to_node()
        && cr.save().is_ok()
    {
        cr.translate(
            baseline.0,
            baseline.1 - f64::from(layout.baseline()) / f64::from(pango::SCALE),
        );
        node.draw(cr);
        let _ = cr.restore();
    }
}

pub fn navigation_row(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .activatable(true)
        .build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row
}

#[cfg(test)]
pub(crate) fn find<T: gtk::glib::object::IsA<gtk::Widget> + gtk::glib::types::StaticType>(
    root: &gtk::Widget,
    matches: &impl Fn(&T) -> bool,
) -> Option<T> {
    if let Ok(widget) = root.clone().downcast::<T>()
        && matches(&widget)
    {
        return Some(widget);
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        if let Some(result) = find(&w, matches) {
            return Some(result);
        }
        child = w.next_sibling();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a GTK display"]
    fn diagram_labels_render_with_widget_font_style_and_size() {
        gtk::init().unwrap();
        let area = gtk::DrawingArea::new();
        let render = |description: &str| {
            area.pango_context()
                .set_font_description(Some(&pango::FontDescription::from_string(description)));
            let mut image =
                gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 320, 80).unwrap();
            {
                let cr = gtk::cairo::Context::new(&image).unwrap();
                draw_diagram_label(
                    &area,
                    &cr,
                    (8., 60.),
                    16.,
                    "Strata · مرحبا",
                    &gtk::gdk::RGBA::WHITE,
                );
            }
            let pixels = image.data().unwrap().to_vec();
            assert!(pixels.iter().any(|v| *v != 0));
            pixels
        };
        let regular = render("Ubuntu Sans 11");
        assert_ne!(regular, render("Ubuntu Sans Italic 11"));
        let larger = render("Ubuntu Sans 22");
        let width = |pixels: &[u8]| {
            pixels
                .chunks_exact(4)
                .enumerate()
                .filter(|(_, pixel)| pixel.iter().any(|v| *v != 0))
                .map(|(i, _)| i % 320)
                .max()
                .unwrap()
                - 8
        };
        assert!(width(&larger) > width(&regular) * 3 / 2);
    }
}
