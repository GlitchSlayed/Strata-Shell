//! Shared libadwaita preference rows for native Sanket surfaces.
use crate::config::{AvatarAction, Config, NotificationLayout, Scrollbar};
use adw::{gtk, prelude::*};
use std::{cell::RefCell, rc::Rc};
/// Register each row's default with its own group's reset button.
pub fn reset(group: &adw::PreferencesGroup, restore: impl Fn() + 'static) {
    let button = group
        .header_suffix()
        .and_then(|w| w.downcast::<gtk::Button>().ok())
        .unwrap_or_else(|| {
            let b = gtk::Button::from_icon_name("edit-undo-symbolic");
            b.set_tooltip_text(Some(&format!("Reset {} settings", group.title())));
            b.add_css_class("flat");
            group.set_header_suffix(Some(&b));
            b
        });
    button.connect_clicked(move |_| restore());
}
pub fn calendar_week_rows(group: &adw::PreferencesGroup) {
    use strata_shell::calendar_preferences::{self, DAYS, FIRST_DAY, WEEK_NUMBERS};
    let Some((schema, settings)) = calendar_preferences::desktop() else {
        return;
    };
    if schema.has_key(FIRST_DAY) {
        let row = adw::ComboRow::builder()
            .title("First day of the week")
            .model(&gtk::StringList::new(&[
                "Follow locale",
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
            ]))
            .build();
        let default = schema.key(FIRST_DAY).default_value();
        settings
            .bind(FIRST_DAY, &row, "selected")
            .mapping(|value, _| {
                Some(
                    (DAYS
                        .iter()
                        .position(|&day| Some(day) == value.str())
                        .map_or(0, |i| i as u32 + 1))
                    .to_value(),
                )
            })
            .set_mapping(move |value, _| match value.get::<u32>().ok()? {
                0 => Some(default.clone()),
                i => DAYS.get((i - 1) as usize).map(|s| s.to_variant()),
            })
            .build();
        group.add(&row);
        let prefs = settings.clone();
        reset(group, move || prefs.reset(FIRST_DAY));
    }
    if schema.has_key(WEEK_NUMBERS) {
        let row = adw::SwitchRow::builder().title("Show week numbers").build();
        settings.bind(WEEK_NUMBERS, &row, "active").build();
        group.add(&row);
        reset(group, move || settings.reset(WEEK_NUMBERS));
    }
}
pub struct Rows {
    pub config: Rc<RefCell<Config>>,
    pub save: Rc<dyn Fn()>,
}
impl Rows {
    pub fn choice<T: Copy + PartialEq + 'static>(
        &self,
        group: &adw::PreferencesGroup,
        title: &str,
        options: &'static [(&'static str, T)],
        field: fn(&mut Config) -> &mut T,
    ) -> adw::ComboRow {
        let labels: Vec<_> = options.iter().map(|(s, _)| *s).collect();
        let value = *field(&mut self.config.borrow_mut());
        let index = options.iter().position(|(_, v)| *v == value).unwrap_or(0);
        let row = adw::ComboRow::builder()
            .title(title)
            .model(&gtk::StringList::new(&labels))
            .selected(index as u32)
            .build();
        let config = self.config.clone();
        let save = self.save.clone();
        row.connect_selected_notify(move |r| {
            if let Some((_, v)) = options.get(r.selected() as usize) {
                *field(&mut config.borrow_mut()) = *v;
                save();
            }
        });
        group.add(&row);
        let default = *field(&mut Config::default());
        let first = options.iter().position(|(_, v)| *v == default).unwrap_or(0) as u32;
        let reset_row = row.clone();
        reset(group, move || reset_row.set_selected(first));
        row
    }
    pub fn avatar(&self, page: &adw::PreferencesPage, previews: &crate::sanket_preview::Previews) {
        let g = adw::PreferencesGroup::builder()
            .title("User Avatar")
            .build();
        previews.add(
            &g,
            crate::sanket_preview::Preview::Avatar,
            self.config.clone(),
        );
        self.choice(&g, "Show avatar", &[("On", true), ("Off", false)], |c| {
            &mut c.show_avatar
        });
        self.choice(
            &g,
            "Shape",
            &[("Circle", false), ("Pill with name", true)],
            |c| &mut c.avatar_pill,
        );
        self.choice(&g, "Position", &[("Start", false), ("End", true)], |c| {
            &mut c.avatar_end
        });
        self.choice(
            &g,
            "Name",
            &[("Real name", false), ("Login name", true)],
            |c| &mut c.avatar_login_name,
        );
        self.choice(
            &g,
            "Click action",
            &[
                ("User accounts", AvatarAction::Users),
                ("Switch user", AvatarAction::Switch),
                ("None", AvatarAction::None),
            ],
            |c| &mut c.avatar_action,
        );
        let scale = adw::SpinRow::with_range(0.5, 1., 0.05);
        scale.set_title("Picture scale");
        scale.set_digits(2);
        scale.set_value(self.config.borrow().avatar_size as f64);
        let config = self.config.clone();
        let save = self.save.clone();
        scale.connect_value_notify(move |r| {
            config.borrow_mut().avatar_size = r.value() as f32;
            save();
        });
        g.add(&scale);
        reset(&g, move || {
            scale.set_value(Config::default().avatar_size as f64)
        });
        page.add(&g);
    }
    pub fn notifications(&self, g: &adw::PreferencesGroup) {
        self.choice(
            g,
            "Notification location",
            &[
                ("Floating island", NotificationLayout::Island),
                ("Inside Quick Settings", NotificationLayout::Merged),
            ],
            |c| &mut c.notify_layout,
        );
        self.choice(
            g,
            "Scrollbar",
            &[
                ("While scrolling", Scrollbar::Auto),
                ("Always", Scrollbar::Always),
                ("Never", Scrollbar::Never),
            ],
            |c| &mut c.scrollbar,
        );
    }
}
