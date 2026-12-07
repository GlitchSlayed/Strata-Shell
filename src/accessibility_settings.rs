use crate::config::Config;
use adw::{gtk, prelude::*};
use std::{cell::RefCell, rc::Rc};
fn preferences(id: &str) -> Option<gio::Settings> {
    gio::SettingsSchemaSource::default()?
        .lookup(id, true)
        .map(|s| gio::Settings::new_full(&s, gio::SettingsBackend::NONE, None))
}
fn switch(group: &adw::PreferencesGroup, settings: &gio::Settings, key: &str, title: &str) {
    if !settings.settings_schema().is_some_and(|s| s.has_key(key)) {
        return;
    }
    let row = adw::SwitchRow::builder().title(title).build();
    settings.bind(key, &row, "active").build();
    group.add(&row);
}
pub fn page(config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Accessibility")
        .icon_name("preferences-desktop-accessibility-symbolic")
        .build();
    let visual = adw::PreferencesGroup::builder().title("Seeing").build();
    page.add(&visual);
    let contrast = adw::SwitchRow::builder()
        .title("High contrast shell")
        .active(config.borrow().high_contrast)
        .build();
    visual.add(&contrast);
    let c = config.clone();
    let write = save.clone();
    contrast.connect_active_notify(move |r| {
        c.borrow_mut().high_contrast = r.is_active();
        write();
    });
    let text = adw::SpinRow::with_range(0.75, 2., 0.05);
    text.set_digits(2);
    text.set_title("Shell text scale");
    text.set_value(config.borrow().text_scale.into());
    visual.add(&text);
    text.connect_value_notify(move |r| {
        config.borrow_mut().text_scale = r.value() as f32;
        save();
    });
    if let Some(s) = preferences("org.gnome.desktop.interface") {
        switch(&visual, &s, "enable-animations", "Interface animations");
    }
    if let Some(s) = preferences("org.gnome.desktop.a11y.applications") {
        switch(&visual, &s, "screen-magnifier-enabled", "Zoom");
    }
    page
}
pub fn mouse() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Mouse & Touchpad")
        .icon_name("input-mouse-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title("Window controls")
        .build();
    page.add(&group);
    if let Some(s) = preferences("org.gnome.desktop.wm.preferences") {
        switch(
            &group,
            &s,
            "resize-with-right-button",
            "Resize with secondary click and the window modifier",
        );
        let keys = ["<Super>", "<Alt>", "<Control>"];
        let row = adw::ComboRow::builder()
            .title("Window modifier")
            .model(&gtk::StringList::new(&["Super", "Alt", "Control"]))
            .selected(
                keys.iter()
                    .position(|k| s.string("mouse-button-modifier") == *k)
                    .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
            )
            .build();
        group.add(&row);
        row.connect_selected_notify(move |r| {
            if let Some(key) = keys.get(r.selected() as usize) {
                let _ = s.set_string("mouse-button-modifier", key);
            }
        });
    }
    if let Some(s) = preferences("org.gnome.desktop.peripherals.touchpad") {
        let g = adw::PreferencesGroup::builder().title("Touchpad").build();
        page.add(&g);
        switch(&g, &s, "natural-scroll", "Natural scrolling");
    }
    page
}
