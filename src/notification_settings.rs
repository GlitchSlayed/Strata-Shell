//! Application banner switches backed by GNOME notification preferences.
use adw::{gtk, prelude::*};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use strata_shell::notification_preferences::Preferences;

pub fn add_applications(page: &adw::PreferencesPage) {
    let Some(prefs) = Preferences::load() else {
        return;
    };
    let group = adw::PreferencesGroup::builder()
        .title("Applications")
        .build();
    page.add(&group);
    let rows = Rc::new(RefCell::new(HashMap::new()));
    let refresh = {
        let weak = group.downgrade();
        let rows = rows.clone();
        move |prefs: &Preferences| {
            let Some(group) = weak.upgrade() else { return };
            let mut rows = rows.borrow_mut();
            let mut installed = std::collections::HashSet::new();
            for app in prefs.applications() {
                let Some(id) = app.id() else { continue };
                installed.insert(id.clone());
                rows.entry(id.clone()).or_insert_with(|| {
                    let row = adw::ExpanderRow::builder()
                        .title(app.display_name())
                        .use_markup(false)
                        .build();
                    if let Some(icon) = app.icon() {
                        row.add_prefix(&gtk::Image::from_gicon(&icon));
                    }
                    let settings = prefs.app_settings(&id);
                    let allow = adw::SwitchRow::builder()
                        .title("Allow Notifications")
                        .build();
                    settings.bind("enable", &allow, "active").build();
                    row.add_row(&allow);
                    for (key, title) in [
                        ("show-banners", "Show Banners"),
                        ("force-expanded", "Show Message Content"),
                        ("enable-sound-alerts", "Sound Alerts"),
                    ] {
                        let control = adw::SwitchRow::builder().title(title).build();
                        if key == "show-banners" {
                            control.set_subtitle(
                                "Critical alerts can still appear when notifications are allowed.",
                            );
                        }
                        if key == "force-expanded" {
                            control.set_subtitle("Expand message text in notification banners.");
                        }
                        settings
                            .bind(key, &control, "active")
                            .no_sensitivity()
                            .build();
                        let weak = control.downgrade();
                        let sync = move |settings: &gio::Settings| {
                            if let Some(row) = weak.upgrade() {
                                row.set_sensitive(
                                    settings.boolean("enable")
                                        && settings.is_writable(key)
                                        && (key != "force-expanded"
                                            || settings.boolean("show-banners")),
                                );
                            }
                        };
                        sync(&settings);
                        if key == "force-expanded" {
                            let on_banners = sync.clone();
                            settings.connect_changed(Some("show-banners"), move |settings, _| {
                                on_banners(settings)
                            });
                        }
                        let on_enable = sync.clone();
                        settings.connect_changed(Some("enable"), move |settings, _| {
                            on_enable(settings)
                        });
                        settings
                            .connect_writable_changed(Some(key), move |settings, _| sync(settings));
                        row.add_row(&control);
                    }
                    group.add(&row);
                    row
                });
            }
            rows.retain(|id, row| {
                let keep = installed.contains(id);
                if !keep {
                    group.remove(row);
                }
                keep
            });
            group.set_visible(!rows.is_empty());
        }
    };
    let changed = refresh.clone();
    prefs
        .master()
        .connect_changed(Some("application-children"), move |_, _| {
            if let Some(prefs) = Preferences::load() {
                changed(&prefs);
            }
        });
    page.connect_map(move |_| refresh(&prefs));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a GTK display, notification schemas and Console desktop entry"]
    fn application_banner_switch_tracks_gnome_preferences() {
        adw::init().unwrap();
        let prefs = Preferences::load().unwrap();
        let settings = prefs.app_settings("org.gnome.Console.desktop");
        let page = adw::PreferencesPage::new();
        add_applications(&page);
        let window = gtk::Window::builder().child(&page).build();
        window.present();
        let app = gio::DesktopAppInfo::new("org.gnome.Console.desktop").unwrap();
        let app_row =
            crate::settings_widgets::find::<adw::ExpanderRow>(page.upcast_ref(), &|row| {
                row.title() == app.display_name()
            })
            .unwrap();
        app_row.set_expanded(true);
        let switch = |name: &str| {
            crate::settings_widgets::find::<adw::SwitchRow>(app_row.upcast_ref(), &|row| {
                row.title() == name
            })
            .unwrap()
        };
        let allow = switch("Allow Notifications");
        let banners = switch("Show Banners");
        let expanded = switch("Show Message Content");
        expanded.set_active(true);
        assert!(settings.boolean("force-expanded"));
        let sound = switch("Sound Alerts");
        sound.set_active(false);
        assert!(!settings.boolean("enable-sound-alerts"));
        settings.set_boolean("show-banners", false).unwrap();
        assert!(!banners.is_active() && !expanded.is_sensitive());
        allow.set_active(false);
        assert!(!settings.boolean("enable") && !banners.is_sensitive() && !sound.is_sensitive());
        settings.set_boolean("enable", true).unwrap();
        assert!(allow.is_active() && banners.is_sensitive() && !banners.is_active());
        assert!(sound.is_sensitive() && !sound.is_active());
        settings.set_boolean("enable-sound-alerts", true).unwrap();
        assert!(sound.is_active());
        banners.set_active(true);
        assert!(expanded.is_sensitive() && expanded.is_active());
        assert!(settings.boolean("show-banners"));
        window.close();
    }
}
