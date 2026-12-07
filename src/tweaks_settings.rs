//! GNOME Tweaks preferences, bound to the same desktop keys as native clients.
use crate::config::Config;
use adw::{gtk, prelude::*};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

fn schema(id: &str) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(id, true)?;
    Some(gio::Settings::new_full(
        &schema,
        gio::SettingsBackend::NONE,
        None,
    ))
}
fn has(s: &gio::Settings, key: &str) -> bool {
    s.settings_schema()
        .is_some_and(|schema| schema.has_key(key))
}
fn group(page: &adw::PreferencesPage, title: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(title).build();
    page.add(&group);
    group
}
fn switch(g: &adw::PreferencesGroup, s: &gio::Settings, key: &str, title: &str) {
    if !has(s, key) {
        return;
    }
    let row = adw::SwitchRow::builder().title(title).build();
    s.bind(key, &row, "active").build();
    g.add(&row);
}
fn choices(
    g: &adw::PreferencesGroup,
    s: &gio::Settings,
    key: &str,
    title: &str,
    options: Vec<(String, String)>,
) {
    if !has(s, key) {
        return;
    }
    let labels: Vec<_> = options.iter().map(|v| v.1.as_str()).collect();
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&labels))
        .build();
    let values: Rc<Vec<_>> = Rc::new(options.into_iter().map(|v| v.0).collect());
    let read = values.clone();
    s.bind(key, &row, "selected")
        .mapping(move |v, _| {
            Some(
                read.iter()
                    .position(|k| Some(k.as_str()) == v.str())
                    .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32)
                    .to_value(),
            )
        })
        .set_mapping(move |v, _| {
            values
                .get(v.get::<u32>().ok()? as usize)
                .map(|s| s.to_variant())
        })
        .build();
    g.add(&row);
}
fn combo(
    g: &adw::PreferencesGroup,
    s: &gio::Settings,
    key: &str,
    title: &str,
    opts: &[(&str, &str)],
) {
    choices(
        g,
        s,
        key,
        title,
        opts.iter()
            .map(|(v, l)| (v.to_string(), l.to_string()))
            .collect(),
    );
}
fn buttons(value: &str) -> [Vec<&str>; 2] {
    let (l, r) = value.split_once(':').unwrap_or((value, ""));
    [l, r].map(|s| s.split(',').filter(|x| !x.is_empty()).collect())
}
fn on_left(sides: &[Vec<&str>; 2]) -> bool {
    sides[0].contains(&"close")
        || (!sides[1].contains(&"close")
            && sides[0]
                .iter()
                .any(|s| matches!(*s, "minimize" | "maximize")))
}
fn edit_layout(value: &str, button: Option<(&'static str, bool)>, left: Option<bool>) -> String {
    let mut sides = buttons(value);
    let was_left = on_left(&sides);
    if let Some((name, enabled)) = button {
        if enabled == sides.iter().any(|side| side.contains(&name)) {
            return value.to_owned();
        }
        for side in &mut sides {
            side.retain(|b| *b != name);
        }
        if enabled {
            let side = &mut sides[usize::from(!was_left)];
            let order = if was_left {
                ["close", "minimize", "maximize"]
            } else {
                ["minimize", "maximize", "close"]
            };
            let rank = |x: &str| order.iter().position(|b| *b == x);
            let pos = side
                .iter()
                .position(|b| rank(b).zip(rank(name)).is_some_and(|(a, n)| a > n))
                .unwrap_or(side.len());
            side.insert(pos, name);
        }
    } else if left.is_some_and(|l| l != was_left) {
        sides.swap(0, 1);
        let side = &mut sides[usize::from(was_left)];
        if let Some(i) = side.iter().position(|s| *s == "close") {
            side.remove(i);
            if was_left {
                side.push("close");
            } else {
                side.insert(0, "close");
            }
        }
    }
    format!("{}:{}", sides[0].join(","), sides[1].join(","))
}
pub fn windows(config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Windows")
        .icon_name("preferences-system-windows-symbolic")
        .build();
    let workspaces = group(&page, "Workspaces");
    let dynamic = adw::SwitchRow::builder().title("Dynamic workspaces")
        .subtitle("Keep an empty workspace available for new windows").build();
    if let Some(settings) = schema("org.gnome.mutter").filter(|s| has(s, "dynamic-workspaces")) {
        settings.bind("dynamic-workspaces", &dynamic, "active").build();
    } else {
        dynamic.set_active(config.borrow().dynamic_workspaces);
        let config = config.clone();
        let save = save.clone();
        dynamic.connect_active_notify(move |row| {
            config.borrow_mut().dynamic_workspaces = row.is_active();
            save();
        });
    }
    workspaces.add(&dynamic);
    let count = adw::SpinRow::with_range(1., 36., 1.);
    count.set_title("Fixed number of workspaces");
    if let Some(settings) = schema("org.gnome.desktop.wm.preferences").filter(|s| has(s, "num-workspaces")) {
        settings.bind("num-workspaces", &count, "value")
            .mapping(|v, _| Some(f64::from(v.get::<i32>()?).to_value()))
            .set_mapping(|v, _| Some((v.get::<f64>().ok()?.round() as i32).to_variant()))
            .build();
    } else {
        count.set_value(config.borrow().fixed_workspaces.clamp(1, 36) as f64);
        let config = config.clone();
        let save = save.clone();
        count.connect_value_notify(move |row| {
            config.borrow_mut().fixed_workspaces = row.value().round() as usize;
            save();
        });
    }
    dynamic.bind_property("active", &count, "visible").invert_boolean().sync_create().build();
    workspaces.add(&count);
    let Some(s) = schema("org.gnome.desktop.wm.preferences") else {
        return page;
    };
    let g = group(&page, "Titlebar Buttons");
    for (name, title) in [("maximize", "Maximize"), ("minimize", "Minimize")] {
        let row = adw::SwitchRow::builder().title(title).build();
        let settings = s.clone();
        s.bind("button-layout", &row, "active")
            .mapping(move |v, _| {
                Some(
                    buttons(v.str()?)
                        .iter()
                        .any(|side| side.contains(&name))
                        .to_value(),
                )
            })
            .set_mapping(move |v, _| {
                Some(
                    edit_layout(
                        &settings.string("button-layout"),
                        Some((name, v.get().ok()?)),
                        None,
                    )
                    .to_variant(),
                )
            })
            .build();
        g.add(&row);
    }
    let row = adw::ComboRow::builder()
        .title("Placement")
        .model(&gtk::StringList::new(&["Left", "Right"]))
        .build();
    let settings = s.clone();
    s.bind("button-layout", &row, "selected")
        .mapping(|v, _| Some(u32::from(!on_left(&buttons(v.str()?))).to_value()))
        .set_mapping(move |v, _| {
            Some(
                edit_layout(
                    &settings.string("button-layout"),
                    None,
                    Some(v.get::<u32>().ok()? == 0),
                )
                .to_variant(),
            )
        })
        .build();
    g.add(&row);
    let g = group(&page, "Titlebar Actions");
    let actions = [
        ("none", "Do nothing"),
        ("toggle-maximize", "Toggle maximize"),
        ("toggle-maximize-horizontally", "Maximize horizontally"),
        ("toggle-maximize-vertically", "Maximize vertically"),
        ("minimize", "Minimize"),
        ("lower", "Lower"),
        ("menu", "Window menu"),
        ("toggle-shade", "Toggle shade"),
    ];
    for (key, title) in [
        ("action-double-click-titlebar", "Double-click"),
        ("action-middle-click-titlebar", "Middle-click"),
        ("action-right-click-titlebar", "Secondary-click"),
    ] {
        let valid = s
            .settings_schema()
            .unwrap()
            .key(key)
            .range()
            .child_value(1)
            .as_variant()
            .and_then(|v| v.get::<Vec<String>>())
            .unwrap_or_default();
        let opts = actions
            .iter()
            .copied()
            .filter(|(k, _)| valid.is_empty() || valid.iter().any(|v| v == k))
            .collect::<Vec<_>>();
        combo(&g, &s, key, title, &opts);
    }
    let g = group(&page, "Window Behavior");
    for (key, title, center) in [
        ("center-new-windows", "Center new windows", true),
        ("attach-modal-dialogs", "Attach modal dialogs", false),
    ] {
        if let Some(m) = schema("org.gnome.mutter").filter(|m| has(m, key)) {
            switch(&g, &m, key, title);
        } else {
            let row = adw::SwitchRow::builder()
                .title(title)
                .active(if center {
                    config.borrow().center_windows
                } else {
                    config.borrow().attach_dialogs
                })
                .build();
            let c = config.clone();
            let write = save.clone();
            row.connect_active_notify(move |r| {
                if center {
                    c.borrow_mut().center_windows = r.is_active();
                } else {
                    c.borrow_mut().attach_dialogs = r.is_active();
                }
                write();
            });
            g.add(&row);
        }
    }
    combo(
        &g,
        &s,
        "mouse-button-modifier",
        "Window action key",
        &[
            ("disabled", "Disabled"),
            ("<Alt>", "Alt"),
            ("<Super>", "Super"),
            ("<Control>", "Control"),
        ],
    );
    switch(
        &g,
        &s,
        "resize-with-right-button",
        "Resize with secondary-click",
    );
    let g = group(&page, "Window Focus");
    combo(
        &g,
        &s,
        "focus-mode",
        "Focus mode",
        &[
            ("click", "Click to focus"),
            ("sloppy", "Focus on hover"),
            ("mouse", "Focus follows mouse"),
        ],
    );
    switch(&g, &s, "auto-raise", "Raise windows when focused");
    let g = group(&page, "Window Switcher");
    use crate::config::WindowSwitcherMode;
    let choices = WindowSwitcherMode::CHOICES;
    if let Some(s) = schema("org.gnome.shell.window-switcher").filter(|s| has(s, "app-icon-mode")) {
        combo(
            &g,
            &s,
            "app-icon-mode",
            "Window switcher display",
            &choices.map(|(_, k, label)| (k, label)),
        );
    } else {
        let labels = choices.map(|(_, _, label)| label);
        let row = adw::ComboRow::builder()
            .title("Window switcher display")
            .model(&gtk::StringList::new(&labels))
            .selected(
                choices
                    .iter()
                    .position(|(v, _, _)| *v == config.borrow().window_switcher_mode)
                    .unwrap_or(2) as u32,
            )
            .build();
        let c = config.clone();
        let write = save.clone();
        row.connect_selected_notify(move |r| {
            if let Some((mode, _, _)) = choices.get(r.selected() as usize) {
                c.borrow_mut().window_switcher_mode = *mode;
                write();
            }
        });
        g.add(&row);
    }
    for (apps, title, id) in [
        (
            false,
            "Limit window switcher to current workspace",
            "org.gnome.shell.window-switcher",
        ),
        (
            true,
            "Limit application switcher to current workspace",
            "org.gnome.shell.app-switcher",
        ),
    ] {
        if let Some(s) = schema(id).filter(|s| has(s, "current-workspace-only")) {
            switch(&g, &s, "current-workspace-only", title);
        } else {
            let row = adw::SwitchRow::builder()
                .title(title)
                .active(if apps {
                    config.borrow().switcher_local_apps
                } else {
                    config.borrow().switcher_local_windows
                })
                .build();
            let c = config.clone();
            let write = save.clone();
            row.connect_active_notify(move |r| {
                if apps {
                    c.borrow_mut().switcher_local_apps = r.is_active()
                } else {
                    c.borrow_mut().switcher_local_windows = r.is_active()
                }
                write();
            });
            g.add(&row);
        }
    }
    page
}
fn themes(
    g: &adw::PreferencesGroup,
    s: &gio::Settings,
    key: &str,
    title: &str,
    dir: &str,
    marker: &str,
) {
    let mut roots = gio::glib::system_data_dirs();
    roots.push(gio::glib::user_data_dir());
    let mut dirs: Vec<_> = roots.into_iter().map(|d| d.join(dir)).collect();
    dirs.push(gio::glib::home_dir().join(format!(".{dir}")));
    let mut names = std::collections::BTreeSet::from([s.string(key).to_string()]);
    for dir in dirs {
        for p in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if p.path().join(marker).exists() {
                names.insert(p.file_name().to_string_lossy().into_owned());
            }
        }
    }
    choices(
        g,
        s,
        key,
        title,
        names.into_iter().map(|n| (n.clone(), n)).collect(),
    );
}
pub fn other(
    window: &adw::ApplicationWindow,
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Tweaks")
        .icon_name("preferences-other-symbolic")
        .build();
    if let Some(s) = schema("org.gnome.desktop.interface") {
        let g = group(&page, "Fonts");
        for (key, title) in [
            ("font-name", "Interface text"),
            ("document-font-name", "Document text"),
            ("monospace-font-name", "Monospace text"),
        ] {
            if !has(&s, key) {
                continue;
            }
            let row = adw::ActionRow::builder().title(title).build();
            let btn = gtk::FontButton::new();
            let refresh = {
                let config = config.clone();
                let btn = btn.downgrade();
                move |desktop: &gio::Settings| {
                    let Some(btn) = btn.upgrade() else { return };
                    let preset = config.borrow().gnome_font;
                    let family = if key == "monospace-font-name" {
                        strata_shell::font_preferences::monospace(preset)
                    } else {
                        strata_shell::font_preferences::family(preset)
                    };
                    let font = desktop.user_value(key).and_then(|v| v.get::<String>())
                        .unwrap_or_else(|| format!("{family} 11"));
                    btn.set_font(&font);
                }
            };
            refresh(&s);
            let on_change = refresh.clone();
            s.connect_changed(Some(key), move |desktop, _| on_change(desktop));
            let desktop = s.clone();
            btn.connect_map(move |_| refresh(&desktop));
            s.bind_writable(key, &btn, "sensitive", false);
            let desktop = s.clone();
            btn.connect_font_set(move |button| {
                if let Some(font) = button.font() {
                    let _ = desktop.set_string(key, &font);
                }
            });
            row.add_suffix(&btn);
            row.set_activatable_widget(Some(&btn));
            g.add(&row);
        }
        combo(
            &g,
            &s,
            "font-hinting",
            "Hinting",
            &[
                ("none", "None"),
                ("slight", "Slight"),
                ("medium", "Medium"),
                ("full", "Full"),
            ],
        );
        combo(
            &g,
            &s,
            "font-antialiasing",
            "Antialiasing",
            &[
                ("none", "None"),
                ("grayscale", "Grayscale"),
                ("rgba", "Subpixel"),
            ],
        );
        let scale = adw::SpinRow::with_range(0.5, 3., 0.05);
        scale.set_title("Text scaling factor");
        scale.set_digits(2);
        s.bind("text-scaling-factor", &scale, "value").build();
        g.add(&scale);
        let g = group(&page, "Styles");
        shell_style(&g, window);
        themes(&g, &s, "cursor-theme", "Cursor theme", "icons", "cursors");
        themes(
            &g,
            &s,
            "gtk-theme",
            "Legacy application theme",
            "themes",
            "gtk-3.0/gtk.css",
        );
        let g = group(&page, "Keyboard and Mouse");
        switch(&g, &s, "gtk-enable-primary-paste", "Middle-click paste");
        combo(
            &g,
            &s,
            "gtk-key-theme",
            "Editing shortcuts",
            &[("Default", "Default"), ("Emacs", "Emacs")],
        );
        if let Some(m) = schema("org.gnome.mutter") {
            combo(
                &g,
                &m,
                "overlay-key",
                "Overview shortcut",
                &[
                    ("Super_L", "Left Super"),
                    ("Super_R", "Right Super"),
                    ("", "Disabled"),
                ],
            );
        } else {
            let keys = ["Super_L", "Super_R", ""];
            let row = adw::ComboRow::builder()
                .title("Overview shortcut")
                .model(&gtk::StringList::new(&[
                    "Left Super",
                    "Right Super",
                    "Disabled",
                ]))
                .selected(
                    keys.iter()
                        .position(|k| *k == config.borrow().overlay_key)
                        .unwrap_or(0) as u32,
                )
                .build();
            row.connect_selected_notify(move |r| {
                config.borrow_mut().overlay_key = keys[r.selected() as usize].into();
                save();
            });
            g.add(&row);
        }
        if let Some(input) = schema("org.gnome.desktop.input-sources") {
            switch(
                &g,
                &input,
                "show-all-sources",
                "Show extended input sources",
            );
            xkb_options(&g, &input, window);
        }
        for (id, name) in [
            ("touchpad", "Touchpad"),
            ("pointingstick", "Pointing stick"),
        ] {
            if let Some(d) = schema(&format!("org.gnome.desktop.peripherals.{id}")) {
                combo(
                    &g,
                    &d,
                    "accel-profile",
                    &format!("{name} acceleration"),
                    &[
                        ("default", "Device default"),
                        ("flat", "Flat"),
                        ("adaptive", "Adaptive"),
                    ],
                );
                if id == "touchpad" {
                    combo(
                        &g,
                        &d,
                        "click-method",
                        "Touchpad click method",
                        &[
                            ("default", "Device default"),
                            ("none", "Disabled"),
                            ("areas", "Areas"),
                            ("fingers", "Fingers"),
                        ],
                    );
                } else {
                    combo(
                        &g,
                        &d,
                        "scroll-method",
                        "Pointing stick scrolling",
                        &[
                            ("default", "Device default"),
                            ("none", "Disabled"),
                            ("on-button-down", "On button press"),
                        ],
                    );
                }
            }
        }
    }
    if let Some(s) = schema("org.gnome.desktop.sound") {
        let g = group(&page, "Sound");
        themes(
            &g,
            &s,
            "theme-name",
            "System sound theme",
            "sounds",
            "index.theme",
        );
    }
    if let Some(s) = schema("org.gnome.desktop.background") {
        let g = group(&page, "Background");
        for (key, title) in [
            ("picture-uri", "Light background"),
            ("picture-uri-dark", "Dark background"),
        ] {
            if !has(&s, key) {
                continue;
            }
            let row = adw::ActionRow::builder()
                .title(title)
                .activatable(true)
                .build();
            s.bind(key, &row, "subtitle").get_only().build();
            let select = s.clone();
            let parent = window.downgrade();
            row.connect_activated(move |_| {
                let chooser = gtk::FileChooserNative::new(
                    Some(title),
                    parent.upgrade().as_ref(),
                    gtk::FileChooserAction::Open,
                    Some("Select"),
                    Some("Cancel"),
                );
                let settings = select.clone();
                chooser.connect_response(move |dialog, response| {
                    if response == gtk::ResponseType::Accept
                        && let Some(file) = dialog.file()
                    {
                        let _ = settings.set_string(key, &file.uri());
                    }
                    dialog.destroy();
                });
                chooser.show();
            });
            g.add(&row);
        }
        combo(
            &g,
            &s,
            "picture-options",
            "Background adjustment",
            &[
                ("none", "None"),
                ("wallpaper", "Tile"),
                ("centered", "Center"),
                ("scaled", "Fit"),
                ("stretched", "Stretch"),
                ("zoom", "Zoom"),
                ("spanned", "Span"),
            ],
        );
    }
    startup(&page, window);
    page
}
fn xkb_options(group: &adw::PreferencesGroup, s: &gio::Settings, window: &adw::ApplicationWindow) {
    let row = crate::settings_widgets::navigation_row("Additional layout options");
    group.add(&row);
    let settings = s.clone();
    let parent = window.downgrade();
    row.connect_activated(move |_| {
        let page = adw::PreferencesPage::new();
        let dlg = adw::PreferencesWindow::builder()
            .title("Additional Layout Options")
            .modal(true)
            .search_enabled(true)
            .default_width(560)
            .default_height(600)
            .build();
        dlg.set_transient_for(parent.upgrade().as_ref());
        dlg.add(&page);
        let root = std::env::var_os("XKB_CONFIG_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/share/X11/xkb"));
        let source = std::fs::read_to_string(root.join("rules/evdev.xml")).unwrap_or_default();
        let parsed = roxmltree::Document::parse(&source);
        let Ok(doc) = parsed else {
            self::group(&page, "XKB options unavailable");
            dlg.present();
            return;
        };
        for section in doc.descendants().filter(|n| {
            n.has_tag_name("group") && n.parent().is_some_and(|p| p.has_tag_name("optionList"))
        }) {
            let item = |n: roxmltree::Node<'_, '_>, key: &str| {
                n.children()
                    .find(|c| c.has_tag_name("configItem"))?
                    .children()
                    .find(|c| c.has_tag_name(key))?
                    .text()
                    .map(str::to_owned)
            };
            let Some(title) = item(section, "description") else {
                continue;
            };
            let g = self::group(&page, &title);
            let exclusive = section.attribute("allowMultipleSelection") != Some("true");
            let options: Vec<_> = section
                .children()
                .filter(|n| n.has_tag_name("option"))
                .filter_map(|n| Some((item(n, "name")?, item(n, "description")?)))
                .collect();
            let siblings = Rc::new(options.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>());
            for (id, label) in options {
                let row = adw::SwitchRow::builder()
                    .title(label.trim())
                    .use_markup(false)
                    .build();
                let siblings = siblings.clone();
                let read = id.clone();
                let st = settings.clone();
                settings
                    .bind("xkb-options", &row, "active")
                    .mapping(move |v, _| Some(v.get::<Vec<String>>()?.contains(&read).to_value()))
                    .set_mapping(move |v, _| {
                        let mut opts = st.value("xkb-options").get::<Vec<String>>()?;
                        opts.retain(|k| k != &id);
                        if v.get::<bool>().ok()? {
                            if exclusive {
                                opts.retain(|k| !siblings.contains(k));
                            }
                            opts.push(id.clone());
                        }
                        Some(opts.to_variant())
                    })
                    .build();
                g.add(&row);
            }
        }
        dlg.present();
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a GTK display and GSETTINGS_BACKEND=memory"]
    fn titlebar_switches_follow_desktop_button_layout() {
        use crate::settings_widgets::find;
        assert_eq!(std::env::var("GSETTINGS_BACKEND").as_deref(), Ok("memory"));
        adw::init().unwrap();
        let desktop = schema("org.gnome.desktop.wm.preferences").unwrap();
        let key = "button-layout";
        desktop.set_string(key, "menu:close").unwrap();
        let page = windows(Default::default(), Rc::new(|| {}));
        let root = page.upcast_ref();
        let switch = |title: &str| find::<adw::SwitchRow>(root, &|r| r.title() == title).unwrap();
        let min = switch("Minimize");
        let max = switch("Maximize");
        let placement = find::<adw::ComboRow>(root, &|r| r.title() == "Placement").unwrap();
        assert!(!min.is_active() && !max.is_active());
        max.set_active(true);
        min.set_active(true);
        assert_eq!(desktop.string(key), "menu:minimize,maximize,close");
        placement.set_selected(0);
        assert_eq!(desktop.string(key), "close,minimize,maximize:menu");
        min.set_active(false);
        assert_eq!(desktop.string(key), "close,maximize:menu");
        desktop.set_string(key, "menu:minimize,close").unwrap();
        assert!(min.is_active() && !max.is_active());
        assert_eq!(placement.selected(), 1);
    }

    #[test]
    #[ignore = "requires a GTK display and GSETTINGS_BACKEND=memory"]
    fn workspace_controls_follow_desktop_preferences() {
        use crate::settings_widgets::find;
        assert_eq!(std::env::var("GSETTINGS_BACKEND").as_deref(), Ok("memory"));
        adw::init().unwrap();
        let config = Rc::new(RefCell::new(Config::default()));
        let page = windows(config.clone(), Rc::new(|| {}));
        let root = page.upcast_ref();
        let dynamic = find::<adw::SwitchRow>(root, &|r| r.title() == "Dynamic workspaces").unwrap();
        let count = find::<adw::SpinRow>(root, &|r| r.title() == "Fixed number of workspaces").unwrap();
        dynamic.set_active(false);
        assert!(count.property::<bool>("visible"));
        count.set_value(7.);
        let wm = schema("org.gnome.desktop.wm.preferences").unwrap();
        assert_eq!(wm.int("num-workspaces"), 7);
        wm.set_int("num-workspaces", 2).unwrap();
        assert_eq!(count.value(), 2.);
        if let Some(mutter) = schema("org.gnome.mutter").filter(|s| has(s, "dynamic-workspaces")) {
            assert!(!mutter.boolean("dynamic-workspaces"));
            mutter.set_boolean("dynamic-workspaces", true).unwrap();
        } else {
            assert!(!config.borrow().dynamic_workspaces);
            dynamic.set_active(true);
            assert!(config.borrow().dynamic_workspaces);
        }
        assert!(dynamic.is_active());
        assert!(!count.property::<bool>("visible"));
    }

    #[test]
    fn changing_buttons_preserves_other_controls() {
        assert_eq!(
            edit_layout("menu:close", Some(("maximize", true)), None),
            "menu:maximize,close"
        );
        assert_eq!(
            edit_layout("menu:minimize,maximize,close", None, Some(true)),
            "close,minimize,maximize:menu"
        );
        assert_eq!(
            edit_layout(
                "close,maximize,minimize:menu",
                Some(("maximize", false)),
                None
            ),
            "close,minimize:menu"
        );
    }
}

fn startup(page: &adw::PreferencesPage, window: &adw::ApplicationWindow) {
    let g = group(page, "Startup Applications");
    fn append(g: &adw::PreferencesGroup, path: PathBuf, name: &str) {
        let row = adw::ActionRow::builder()
            .title(name)
            .use_markup(false)
            .build();
        let remove = gtk::Button::from_icon_name("list-remove-symbolic");
        remove.set_tooltip_text(Some("Remove from startup"));
        remove.set_valign(gtk::Align::Center);
        row.add_suffix(&remove);
        let group = g.downgrade();
        let weak = row.downgrade();
        remove.connect_clicked(move |_| {
            if let (Some(group), Some(row)) = (group.upgrade(), weak.upgrade()) {
                match std::fs::remove_file(&path) {
                    Ok(()) => group.remove(&row),
                    Err(e) => row.set_subtitle(&e.to_string()),
                }
            }
        });
        g.add(&row);
    }
    for (path, app) in strata_shell::startup::entries() {
        append(&g, path, &app.display_name());
    }
    let add = gtk::Button::from_icon_name("list-add-symbolic");
    add.set_tooltip_text(Some("Add startup application"));
    g.set_header_suffix(Some(&add));
    let window = window.downgrade();
    add.connect_clicked(move |_| {
        let chooser = adw::PreferencesWindow::builder()
            .title("Add Startup Application")
            .modal(true)
            .search_enabled(true)
            .default_width(460)
            .default_height(540)
            .build();
        chooser.set_transient_for(window.upgrade().as_ref());
        let page = adw::PreferencesPage::new();
        let options = group(&page, "Applications");
        chooser.add(&page);
        let mut apps = gio::AppInfo::all();
        apps.sort_by_key(|a| a.display_name().to_lowercase());
        for app in apps {
            let Ok(app) = app.downcast::<gio::DesktopAppInfo>() else {
                continue;
            };
            if !app.should_show() {
                continue;
            }
            let Some(id) = app.id() else { continue };
            let path = strata_shell::startup::dir().join(id.as_str());
            if path.exists() {
                continue;
            }
            let row = adw::ActionRow::builder()
                .title(app.display_name())
                .use_markup(false)
                .activatable(true)
                .build();
            let target = g.downgrade();
            let dlg = chooser.downgrade();
            row.connect_activated(move |row| match strata_shell::startup::add(&app) {
                Ok(()) => {
                    if let Some(g) = target.upgrade() {
                        append(&g, path.clone(), &app.display_name());
                    }
                    if let Some(d) = dlg.upgrade() {
                        d.close();
                    }
                }
                Err(e) => row.set_subtitle(&e.to_string()),
            });
            options.add(&row);
        }
        chooser.present();
    });
}

fn shell_style(group: &adw::PreferencesGroup, window: &adw::ApplicationWindow) {
    let row = adw::ActionRow::builder()
        .title("Shell stylesheet")
        .subtitle("Choose a Strata JSON theme. Changes apply next session.")
        .activatable(true)
        .build();
    let parent = window.downgrade();
    let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
    reset.set_valign(gtk::Align::Center);
    reset.set_tooltip_text(Some("Restore bundled Yaru style"));
    let weak = row.downgrade();
    reset.connect_clicked(move |_| {
        if let Some(row) = weak.upgrade() {
            let p = Config::path().with_file_name("style.json");
            match std::fs::remove_file(p) {
                Ok(()) => row.set_subtitle("Bundled Yaru style selected for next session"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    row.set_subtitle("Using the bundled Yaru style")
                }
                Err(e) => row.set_subtitle(&e.to_string()),
            }
        }
    });
    row.add_suffix(&reset);
    row.connect_activated(move |r| {
        let dlg = gtk::FileChooserNative::new(
            Some("Select Shell Stylesheet"),
            parent.upgrade().as_ref(),
            gtk::FileChooserAction::Open,
            Some("Select"),
            Some("Cancel"),
        );
        let filter = gtk::FileFilter::new();
        filter.add_pattern("*.json");
        dlg.add_filter(&filter);
        let row = r.downgrade();
        dlg.connect_response(move |dlg, response| {
            if response == gtk::ResponseType::Accept
                && let Some(path) = dlg.file().and_then(|f| f.path())
                && let Some(row) = row.upgrade()
            {
                match std::env::current_exe().and_then(|me| {
                    std::process::Command::new(me.with_file_name("strata-shell"))
                        .arg("--install-style")
                        .arg(&path)
                        .output()
                }) {
                    Ok(out) if out.status.success() => {
                        row.set_subtitle(&format!("{} · applies next session", path.display()))
                    }
                    Ok(out) => row.set_subtitle(&String::from_utf8_lossy(&out.stderr)),
                    Err(e) => row.set_subtitle(&e.to_string()),
                }
            }
            dlg.destroy();
        });
        dlg.show();
    });
    group.add(&row);
}
