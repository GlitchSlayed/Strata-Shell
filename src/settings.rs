//! Native GTK4/libadwaita settings application. Uses the same config schema as the compositor.
use strata_shell::{
    accents, accounts, backlight, bluetooth, config, pipeline, power_profiles, shortcuts,
    tiling_layout,
};
mod user_settings;
mod notification_settings;
mod accessibility_settings;
mod accent_settings;
mod bluetooth_settings;
mod display_settings;
mod monitor_editor;
mod settings_widgets;
mod settings_window;
mod tweaks_settings;
mod display_layout;
mod vrr;
mod host_outputs;
mod pipeline_import;
mod pipeline_library;
mod pipeline_settings;
mod power_profile_settings;
mod motion_settings;
mod sanket_preview;
mod sanket_settings;
mod settings_navigation;
mod shortcut_editor;
mod tiling_settings;
mod weather_gallery;
use adw::{gtk, prelude::*};
use std::{cell::RefCell, rc::Rc};
fn main() -> gtk::glib::ExitCode {
    strata_shell::notification_time::bind_catalog();
    application().run()
}

fn application() -> adw::Application {
    let app = adw::Application::builder()
        .application_id("io.strata.Shell.Settings")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.add_main_option(
        "power",
        gtk::glib::Char(0),
        gtk::glib::OptionFlags::NONE,
        gtk::glib::OptionArg::None,
        "Open power settings",
        None,
    );
    app.add_main_option(
        "weather-gallery",
        gtk::glib::Char(0),
        gtk::glib::OptionFlags::NONE,
        gtk::glib::OptionArg::None,
        "Open the weather animation gallery",
        None,
    );
    app.add_main_option("panel",gtk::glib::Char(0),gtk::glib::OptionFlags::NONE,gtk::glib::OptionArg::String,"Open a settings panel by name",Some("NAME"));
    settings_window::connect(&app);
    app.set_accels_for_action("win.find-panel", &["<Control>f"]);
    app
}

fn build_preferences(window: &adw::ApplicationWindow) -> relm4::Controller<accent_settings::AccentSettings> {
    let loaded = config::Config::load();
    let load_error = loaded.as_ref().err().map(ToString::to_string);
    let config = Rc::new(RefCell::new(loaded.unwrap_or_default()));
    adw::StyleManager::default().set_color_scheme(if config.borrow().light {
        adw::ColorScheme::ForceLight
    } else {
        adw::ColorScheme::ForceDark
    });
    let navigation = settings_navigation::Navigation::new(window);
    let page = adw::PreferencesPage::builder()
        .title("Appearance")
        .icon_name("preferences-desktop-appearance-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title("Desktop appearance")
        .description(
            "Appearance applies to Strata and native apps that follow the desktop settings.",
        )
        .build();
    let theme = adw::ComboRow::builder()
        .title("Color scheme")
        .model(&gtk::StringList::new(&["Dark", "Light"]))
        .selected(if config.borrow().light { 1 } else { 0 })
        .build();
    let blur = adw::SwitchRow::builder()
        .title("Background blur")
        .subtitle("GPU blur behind the panel and overview")
        .active(config.borrow().blur)
        .build();
    let (min_radius, max_radius) = config.borrow().blur_method.radius_bounds();
    let radius = adw::SpinRow::with_range(min_radius as f64, max_radius as f64, 1.);
    radius.set_title("Blur radius");
    radius.set_value(config.borrow().blur_radius as f64);
    radius.set_sensitive(config.borrow().blur);
    let icons = adw::EntryRow::builder()
        .title("Icon theme")
        .text(&config.borrow().icon_theme)
        .show_apply_button(true)
        .build();
    group.add(&theme);
    group.add(&icons);
    let reload_icons = gtk::Button::with_label("Reload");
    reload_icons.set_valign(gtk::Align::Center);
    let reload_row = adw::ActionRow::builder()
        .title("Reload icon packs")
        .subtitle("Refresh after installing or updating a theme")
        .build();
    reload_row.add_suffix(&reload_icons);
    reload_row.set_activatable_widget(Some(&reload_icons));
    group.add(&reload_row);
    group.add(&blur);
    group.add(&radius);
    page.add(&group);
    navigation.add(&page);
    let previews = sanket_preview::Previews::default();
    let baseline = Rc::new(RefCell::new(config.borrow().clone()));
    let save = {
        let previews = previews.clone();
        let window = window.downgrade();
        let config = config.clone();
        let baseline = baseline.clone();
        Rc::new(move || {
            let result = config.borrow().save_changes(&baseline.borrow());
            match result {
                Ok(merged) => {
                    *baseline.borrow_mut() = merged.clone();
                    *config.borrow_mut() = merged;
                    previews.refresh();
                }
                Err(e) => {
                    if let Some(w) = window.upgrade() {
                        settings_navigation::toast(
                            &w,
                            adw::Toast::new(&format!("Could not save: {e}")),
                        );
                    }
                }
            }
        })
    };
    let typeface = adw::ComboRow::builder()
        .title("Interface font")
        .model(&gtk::StringList::new(&strata_shell::font_preferences::INTERFACE))
        .selected(config.borrow().gnome_font as u32)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        typeface.connect_selected_notify(move |r| {
            let gnome = r.selected() == 1;
            config.borrow_mut().gnome_font = gnome;
            if let Some(schema) = gio::SettingsSchemaSource::default().and_then(|s| s.lookup("org.gnome.desktop.interface", true)) {
                let desktop = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
                if let Some(value) = desktop.user_value("font-name").filter(|_| desktop.is_writable("font-name")) {
                    let mut font = pango::FontDescription::from_string(value.str().unwrap_or_default());
                    font.set_family(strata_shell::font_preferences::family(gnome));
                    let _ = desktop.set_string("font-name", &font.to_string());
                }
            }
            save();
        });
    }
    group.add(&typeface);
    use relm4::{Component, ComponentController};
    let accents = accent_settings::AccentSettings::builder()
        .launch((config.clone(), save.clone()))
        .detach();
    page.add(accents.widget());
    {
        let config = config.clone();
        let save = save.clone();
        reload_icons.connect_clicked(move |_| {
            let next = config.borrow().icon_revision.wrapping_add(1);
            config.borrow_mut().icon_revision = next;
            save();
        });
    }
    {
        let config = config.clone();
        let save = save.clone();
        icons.connect_apply(move |row| {
            let name = row.text().trim().to_string();
            config.borrow_mut().icon_theme = if name.is_empty() {
                config::DEFAULT_ICON_THEME.to_owned()
            } else {
                name
            };
            save();
        });
    }
    {
        let config = config.clone();
        let save = save.clone();
        theme.connect_selected_notify(move |row| {
            let changed = config.borrow().light != (row.selected() == 1);
            config.borrow_mut().light = row.selected() == 1;
            adw::StyleManager::default().set_color_scheme(if row.selected() == 1 {
                adw::ColorScheme::ForceLight
            } else {
                adw::ColorScheme::ForceDark
            });
            if changed {
                save();
            }
        });
    }
    {
        let config = config.clone();
        let save = save.clone();
        let radius = radius.clone();
        blur.connect_active_notify(move |row| {
            let changed = config.borrow().blur != row.is_active();
            config.borrow_mut().blur = row.is_active();
            radius.set_sensitive(row.is_active());
            if changed {
                save();
            }
        });
    }
    {
        let config = config.clone();
        let save = save.clone();
        radius.connect_value_notify(move |row| {
            config.borrow_mut().blur_radius = row.value() as f32;
            save();
        });
    }
    let (night_group, sync_night) = display_settings::night_light(config.clone(), save.clone());
    let quiet = adw::SwitchRow::builder()
        .title("Do Not Disturb")
        .subtitle("Only show critical notification banners")
        .active(config.borrow().do_not_disturb)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        quiet.connect_active_notify(move |row| {
            if config.borrow().do_not_disturb == row.is_active() { return; }
            config.borrow_mut().do_not_disturb = row.is_active();
            save();
        });
    }
    // The shell and Settings both edit these preferences.
    {
        let window = window.downgrade();
        let config = config.clone();
        let quiet = quiet.clone();
        gtk::glib::timeout_add_seconds_local(1, move || {
            if window.upgrade().is_none() {
                return gtk::glib::ControlFlow::Break;
            }
            if let Ok(disk) = config::Config::load() {
                let night_changed = config.borrow().night_light != disk.night_light;
                {
                    let mut current = config.borrow_mut();
                    current.do_not_disturb = disk.do_not_disturb;
                    current.light = disk.light;
                    current.blur = disk.blur;
                    current.night_light = disk.night_light;
                    let mut previous = baseline.borrow_mut();
                    previous.do_not_disturb = disk.do_not_disturb;
                    previous.light = disk.light;
                    previous.blur = disk.blur;
                    previous.night_light = disk.night_light;
                }
                if night_changed { sync_night(disk.night_light); }
                quiet.set_active(disk.do_not_disturb);
                theme.set_selected(u32::from(disk.light));
                blur.set_active(disk.blur);
            }
            gtk::glib::ControlFlow::Continue
        });
    }
    let desktop = adw::PreferencesPage::builder()
        .title("Desktop")
        .name("desktop")
        .icon_name("preferences-desktop-display-symbolic")
        .build();
    let clock_group = adw::PreferencesGroup::builder()
        .title("Top Bar")
        .description("Choose how the clock appears on the panel.")
        .build();
    use strata_shell::clock_preferences::Preference;
    let clock_settings = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
        .map(|schema| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None));
    for (title, pref) in [
        ("24-hour time", Preference::Hour24), ("Show seconds", Preference::Seconds),
        ("Show date", Preference::Date), ("Show weekday", Preference::Weekday),
    ] {
        let settings = clock_settings.clone().filter(|s| s.settings_schema().is_some_and(|schema| schema.has_key(pref.key())));
        let row = adw::SwitchRow::builder().title(title)
            .active(pref.read(&config.borrow(), settings.as_ref())).build();
        if let Some(s) = &settings {
            s.bind_writable(pref.key(), &row, "sensitive", false);
            let row = row.downgrade();
            let config = config.clone();
            s.connect_changed(Some(pref.key()), move |s, _| {
                if let Some(row) = row.upgrade() { row.set_active(pref.read(&config.borrow(), Some(s))); }
            });
        }
        let config = config.clone();
        let save = save.clone();
        row.connect_active_notify(move |row| {
            let active = row.is_active();
            if active == pref.read(&config.borrow(), settings.as_ref()) { return; }
            let stored = if let Some(s) = &settings {
                if s.set_value(pref.key(), &pref.variant(active)).is_err() {
                    row.set_active(pref.read(&config.borrow(), Some(s)));
                    return;
                }
                None
            } else { Some(active) };
            pref.set_stored(&mut config.borrow_mut(), stored);
            save();
        });
        clock_group.add(&row);
    }

    desktop.add(&clock_group);
    for (title, icon, group) in [
        (
            "Displays",
            "video-display-symbolic",
            display_settings::group(),
        ),
        (
            "Power",
            "system-shutdown-symbolic",
            power_profile_settings::group(),
        ),
        (
            "Bluetooth",
            "bluetooth-symbolic",
            bluetooth_settings::group(),
        ),
    ] {
        let panel = adw::PreferencesPage::builder()
            .title(title)
            .icon_name(icon)
            .build();
        panel.add(&group);
        if title == "Displays" {
            panel.add(&night_group);
            panel.add(&display_settings::graphics(config.clone(), save.clone()));
        }
        navigation.add(&panel);
    }
    if let Some(sound) = strata_shell::sound_preferences::settings() {
        let page = adw::PreferencesPage::builder().title("Sound").icon_name("audio-volume-high-symbolic").build();
        let group = adw::PreferencesGroup::builder().title("Volume").build();
        let boost = adw::SwitchRow::builder().title("Overamplification")
            .subtitle("Allow volume above 100%. High levels can distort sound.").build();
        sound.bind(strata_shell::sound_preferences::BOOST_KEY, &boost, "active").build();
        group.add(&boost);
        page.add(&group);
        navigation.add(&page);
    }
    navigation.add(&desktop);
    let effects_page = adw::PreferencesPage::builder()
        .title("Effects")
        .icon_name("preferences-desktop-wallpaper-symbolic")
        .build();
    let effects_group = adw::PreferencesGroup::builder()
        .title("Blur Surfaces")
        .description("These choices apply while Background Blur is enabled.")
        .build();
    let surfaces: [(&str, fn(&mut config::Config) -> &mut bool); 9] = [
        ("Pause blur in Power Saver", |c| &mut c.pause_blur_in_power_saver),
        ("Top Panel", |c| &mut c.blur_panel),
        ("Quick Settings", |c| &mut c.blur_quick_settings),
        ("Calendar", |c| &mut c.blur_calendar),
        ("Notification banners", |c| &mut c.blur_notifications),
        ("Overview", |c| &mut c.blur_overview),
        ("App folder background", |c| &mut c.blur_app_folders),
        ("Window Switcher", |c| &mut c.blur_switchers),
        ("Run Command and Window Menu", |c| &mut c.blur_dialogs),
    ];
    let panel_group = adw::PreferencesGroup::builder()
        .title("Top Panel")
        .description("Applies while panel blur is enabled.")
        .build();
    let panel: [(&str, fn(&mut config::Config) -> &mut bool); 3] = [
        ("Show overview background behind the panel", |c| &mut c.unblur_panel_in_overview),
        ("Force light text and icons", |c| &mut c.panel_force_light_text),
        ("Match text and icons to the light theme in overview", |c| &mut c.panel_match_overview_theme),
    ];
    for (group, rows) in [(&effects_group, surfaces.as_slice()), (&panel_group, panel.as_slice())] {
        for &(title, setting) in rows {
            let row = adw::SwitchRow::builder()
                .title(title)
                .active(*setting(&mut config.borrow_mut()))
                .build();
            let config = config.clone();
            let save = save.clone();
            row.connect_active_notify(move |row| {
                *setting(&mut config.borrow_mut()) = row.is_active();
                save();
            });
            group.add(&row);
        }
    }
    let banner_radius = adw::SpinRow::with_range(0., 150., 1.);
    banner_radius.set_title("Notification banner corner radius");
    banner_radius.set_subtitle("Logical pixels");
    banner_radius.set_value(config.borrow().notification_corner_radius.into());
    {
        let config = config.clone();
        let save = save.clone();
        banner_radius.connect_value_notify(move |row| {
            config.borrow_mut().notification_corner_radius = row.value() as u8;
            save();
        });
    }
    effects_group.add(&banner_radius);
    pipeline_settings::panel_controls(&panel_group, config.clone(), save.clone());
    pipeline_settings::install(&effects_page, config.clone(), save.clone(), &radius);
    effects_page.add(&effects_group);
    effects_page.add(&pipeline_settings::folder_controls(config.clone(), save.clone()));
    effects_page.add(&panel_group);
    effects_page.add(&pipeline_settings::popup_corners(config.clone(), save.clone()));
    effects_page.add(&pipeline_settings::workspace_corners(config.clone(), save.clone()));
    navigation.add(&effects_page);
    navigation.add(&motion_settings::page(config.clone(), save.clone()));
    let calendar_page = adw::PreferencesPage::builder()
        .title("Calendar")
        .icon_name("x-office-calendar-symbolic")
        .build();
    let calendar_group = adw::PreferencesGroup::builder()
        .title("Calendar and World Clocks")
        .build();
    sanket_settings::calendar_week_rows(&calendar_group);
    let compact_group = adw::PreferencesGroup::builder()
        .title("Compact Quick Settings")
        .build();
    let enabled = adw::SwitchRow::builder()
        .title("Use compact Quick Settings")
        .active(config.borrow().compact_enabled)
        .build();
    compact_group.add(&enabled);
    {
        let config = config.clone();
        let save = save.clone();
        enabled.connect_active_notify(move |row| {
            config.borrow_mut().compact_enabled = row.is_active();
            save();
        });
    }
    let sanket_rows = sanket_settings::Rows {
        config: config.clone(),
        save: save.clone(),
    };
    let mode = sanket_rows.choice(
        &compact_group,
        "Show compact controls",
        &[
            ("Always", config::CompactMode::Always),
            ("When space is limited", config::CompactMode::Auto),
            ("On demand", config::CompactMode::Demand),
        ],
        |c| &mut c.compact_mode,
    );
    enabled
        .bind_property("active", &mode, "sensitive")
        .sync_create()
        .build();
    let remember = sanket_rows.choice(
        &compact_group,
        "Remember on-demand expansion",
        &[("Off", false), ("On", true)],
        |c| &mut c.remember_expanded,
    );
    enabled
        .bind_property("active", &remember, "sensitive")
        .sync_create()
        .build();
    let reset_cfg = config.clone();
    let reset_save = save.clone();
    let reset_enabled = enabled.clone();
    sanket_settings::reset(&compact_group, move || {
        reset_enabled.set_active(false);
        {
            let mut c = reset_cfg.borrow_mut();
            c.toggle_order.clear();
            c.compact_expanded = false;
        }
        reset_save();
    });
    page.add(&compact_group);
    sanket_rows.avatar(&page, &previews);
    let alerts = adw::PreferencesGroup::builder()
        .title("Notifications")
        .build();
    let keep = adw::SwitchRow::builder()
        .title("Keep pinned notifications after logout")
        .subtitle("Saves pinned cards and their order. Hold Ctrl and drag a pinned card to move it.")
        .active(config.borrow().keep_pinned)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        keep.connect_active_notify(move |row| {
            config.borrow_mut().keep_pinned = row.is_active();
            save();
        });
    }
    previews.add(&alerts, sanket_preview::Preview::Island, config.clone());
    previews.add(
        &calendar_group,
        sanket_preview::Preview::Calendar,
        config.clone(),
    );
    sanket_rows.notifications(&alerts);
    alerts.add(&quiet);
    alerts.add(&keep);
    sanket_settings::reset(&alerts, move || {
        quiet.set_active(false);
        keep.set_active(false);
    });
    let notifications_page = adw::PreferencesPage::builder()
        .title("Notifications")
        .icon_name("preferences-system-notifications-symbolic")
        .build();
    notifications_page.add(&alerts);
    notification_settings::add_applications(&notifications_page);
    navigation.add(&notifications_page);
    let columns = adw::SwitchRow::builder()
        .title("Two-column layout")
        .subtitle("Uses a stacked layout on narrow displays")
        .active(config.borrow().calendar_columns)
        .build();
    let clocks = adw::EntryRow::builder()
        .title("World clocks — IANA timezones, separated by commas")
        .text(config.borrow().world_clocks.join(", "))
        .show_apply_button(true)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        columns.connect_active_notify(move |row| {
            config.borrow_mut().calendar_columns = row.is_active();
            save();
        });
    }
    {
        let config = config.clone();
        let save = save.clone();
        clocks.connect_apply(move |row| {
            config.borrow_mut().world_clocks = row
                .text()
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(String::from)
                .collect();
            save();
        });
    }
    let weather = adw::EntryRow::builder()
        .title("Weather location")
        .text(&config.borrow().weather_location)
        .show_apply_button(true)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        weather.connect_apply(move |row| {
            config.borrow_mut().weather_location = row.text().trim().to_owned();
            save();
        });
    }
    let weather_group=adw::PreferencesGroup::builder().title("Weather").description("Use a city saved in GNOME Weather. Leave the location empty to use the first saved city.").build();
    let gallery = crate::settings_widgets::navigation_row("Weather Gallery");
    let owner = window.downgrade();
    let gallery_config = config.clone();
    let actions = gio::SimpleActionGroup::new();
    let action = gio::SimpleAction::new("gallery", None);
    action.connect_activate(move |_, _| {
        if let Some(w) = owner.upgrade() {
            weather_gallery::open(&w, gallery_config.clone());
        }
    });
    actions.add_action(&action);
    window.insert_action_group("sanket", Some(&actions));
    gallery.set_action_name(Some("sanket.gallery"));
    weather_group.add(&gallery);
    weather_group.add(&weather);
    let weather_field = weather.clone();
    let cfg = config.clone();
    let write = save.clone();
    sanket_settings::reset(&weather_group, move || {
        weather_field.set_text("");
        cfg.borrow_mut().weather_location.clear();
        write();
    });
    calendar_page.add(&weather_group);
    calendar_group.add(&columns);
    for (title, field) in [
        (
            "Analog world clocks",
            (|c: &mut config::Config| &mut c.analog_clocks) as fn(&mut config::Config) -> &mut bool,
        ),
        ("Use GNOME Clocks locations", |c| &mut c.import_clocks),
        ("Show date header", |c| &mut c.show_date_header),
        ("Show today’s events", |c| &mut c.show_events),
        ("Animate weather", |c| &mut c.weather_animated),
        ("Show setup hints", |c| &mut c.show_setup_hints),
        ("Two compact rows", |c| &mut c.compact_double),
        ("Keep volume slider", |c| &mut c.compact_volume),
        ("Keep brightness slider", |c| &mut c.compact_brightness),
    ] {
        let row = adw::SwitchRow::builder()
            .title(title)
            .active(*field(&mut config.borrow_mut()))
            .build();
        let config = config.clone();
        let save = save.clone();
        row.connect_active_notify(move |row| {
            *field(&mut config.borrow_mut()) = row.is_active();
            save();
        });
        let group = match title {
            "Two compact rows" | "Keep volume slider" | "Keep brightness slider" => &compact_group,
            "Animate weather" | "Show setup hints" => &weather_group,
            _ => &calendar_group,
        };
        if group == &compact_group {
            enabled
                .bind_property("active", &row, "sensitive")
                .sync_create()
                .build();
        }
        group.add(&row);
        let default = *field(&mut config::Config::default());
        sanket_settings::reset(group, move || row.set_active(default));
    }
    calendar_group.add(&clocks);
    let cfg = config.clone();
    let write = save.clone();
    sanket_settings::reset(&calendar_group, move || {
        columns.set_active(true);
        clocks.set_text("UTC");
        cfg.borrow_mut().world_clocks = config::Config::default().world_clocks;
        write();
    });
    calendar_page.add(&calendar_group);
    navigation.add(&calendar_page);
    if let Some(error) = load_error {
        settings_navigation::toast(
            window,
            adw::Toast::new(&format!("Could not load settings: {error}")),
        );
    }
    navigation.add(&tweaks_settings::windows(config.clone(), save.clone()));
    navigation.add(&tweaks_settings::other(window, config.clone(),save.clone()));
    navigation.add(&user_settings::page());
    navigation.add(&accessibility_settings::page(config.clone(),save.clone()));
    navigation.add(&accessibility_settings::mouse());
    navigation.add(&tiling_settings::page(config.clone(), save.clone()));
    navigation.add(&shortcut_editor::page(window, config.clone()));
    accents
}
