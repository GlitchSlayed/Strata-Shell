use crate::config::Config;
use adw::{gtk, prelude::*};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};
use std::{cell::RefCell, rc::Rc};

fn rgba([r, g, b]: [u8; 3]) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::new(r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.)
}

pub struct AccentSettings {
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
}

pub struct Widgets {
    picker: gtk::ColorButton,
    buttons: Vec<([u8; 3], gtk::ToggleButton)>,
}

impl SimpleComponent for AccentSettings {
    type Input = [u8; 3];
    type Output = ();
    type Init = (Rc<RefCell<Config>>, Rc<dyn Fn()>);
    type Root = adw::PreferencesGroup;
    type Widgets = Widgets;

    fn init_root() -> Self::Root {
        adw::PreferencesGroup::builder()
            .title("Accent color")
            .build()
    }
    fn init(
        (config, save): Self::Init,
        group: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let swatches = gtk::FlowBox::builder()
            .homogeneous(true)
            .min_children_per_line(1)
            .max_children_per_line(10)
            .selection_mode(gtk::SelectionMode::None)
            .build();
        let initial = config.borrow().accent.unwrap_or([233, 84, 32]);
        let picker = gtk::ColorButton::with_rgba(&rgba(initial));
        picker.set_title("Choose an accent color");
        picker.set_use_alpha(false);
        picker.set_valign(gtk::Align::Center);
        let mut buttons = Vec::new();
        for (name, _, value) in crate::accents::PRESETS {
            let [_, r, g, b] = value.to_be_bytes();
            let rgb = [r, g, b];
            let button = gtk::ToggleButton::builder().tooltip_text(name).build();
            button.update_property(&[gtk::accessible::Property::Label(name)]);
            if let Some((_, first)) = buttons.first() {
                button.set_group(Some(first));
            }
            let dot = gtk::DrawingArea::builder()
                .content_width(18)
                .content_height(22)
                .build();
            dot.set_draw_func(move |_, cr, w, h| {
                cr.set_source_rgb(r as f64 / 255., g as f64 / 255., b as f64 / 255.);
                cr.arc(w as f64 / 2., h as f64 / 2., 8., 0., std::f64::consts::TAU);
                let _ = cr.fill();
            });
            button.set_child(Some(&dot));
            button.set_active(initial == rgb);
            let sender = sender.clone();
            button.connect_clicked(move |_| sender.input(rgb));
            swatches.insert(&button, -1);
            buttons.push((rgb, button));
        }
        picker.connect_color_set(move |picker| {
            let c = picker.rgba();
            let rgb = [c.red(), c.green(), c.blue()].map(|v| (v * 255.).round() as u8);
            sender.input(rgb);
        });
        let row = adw::ActionRow::builder().title("Custom color").build();
        row.add_suffix(&picker);
        row.set_activatable_widget(Some(&picker));
        let presets = adw::PreferencesRow::builder()
            .activatable(false)
            .selectable(false)
            .child(&swatches)
            .build();
        group.add(&presets);
        group.add(&row);
        ComponentParts {
            model: Self { config, save },
            widgets: Widgets { picker, buttons },
        }
    }

    fn update(&mut self, rgb: Self::Input, _: ComponentSender<Self>) {
        self.config.borrow_mut().accent = Some(rgb);
        (self.save)();
    }

    fn update_view(&self, widgets: &mut Widgets, _: ComponentSender<Self>) {
        let rgb = self.config.borrow().accent.unwrap_or([233, 84, 32]);
        widgets.picker.set_rgba(&rgba(rgb));
        for (preset, button) in &widgets.buttons {
            button.set_active(*preset == rgb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use relm4::{Component, ComponentController};
    use std::cell::Cell;

    #[test]
    #[ignore = "requires GTK with a display"]
    fn presets_and_custom_colors_update_the_same_model() {
        adw::init().unwrap();
        let config = Rc::new(RefCell::new(Config::default()));
        let writes = Rc::new(Cell::new(0));
        let count = writes.clone();
        let controller = AccentSettings::builder()
            .launch((config.clone(), Rc::new(move || count.set(count.get() + 1))))
            .detach();
        let (rgb, button) = controller.widgets().buttons[1].clone();
        let picker = controller.widgets().picker.clone();
        let context = gtk::glib::MainContext::default();
        button.emit_clicked();
        while context.iteration(false) {}
        assert_eq!(config.borrow().accent, Some(rgb));
        assert_eq!(picker.rgba(), rgba(rgb));
        assert!(button.is_active());
        let custom = [12, 34, 56];
        picker.set_rgba(&rgba(custom));
        picker.emit_by_name::<()>("color-set", &[]);
        while context.iteration(false) {}
        assert_eq!(config.borrow().accent, Some(custom));
        assert!(
            controller
                .widgets()
                .buttons
                .iter()
                .all(|(_, button)| !button.is_active())
        );
        assert_eq!(writes.get(), 2);
    }
}
