//! Settings backend for xdg-desktop-portal. GTK handles its own stylesheet rendering.
use crate::{accents, config::Config, theme::Theme};
use gio::{
    glib::{self, Variant},
    prelude::*,
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
};

const BUS: &str = "org.freedesktop.impl.portal.desktop.strata";
const PATH: &str = "/org/freedesktop/portal/desktop";
const IFACE: &str = "org.freedesktop.impl.portal.Settings";
const XML: &str = r#"<node><interface name="org.freedesktop.impl.portal.Settings">
<method name="ReadAll"><arg type="as" direction="in"/><arg type="a{sa{sv}}" direction="out"/></method>
<method name="Read"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
<signal name="SettingChanged"><arg type="s"/><arg type="s"/><arg type="v"/></signal>
<property name="version" type="u" access="read"/></interface></node>"#;
type Values = BTreeMap<String, BTreeMap<String, Variant>>;

fn theme_roots() -> Vec<PathBuf> {
    let mut roots: Vec<_> = glib::system_data_dirs()
        .into_iter()
        .map(|p| p.join("themes"))
        .collect();
    roots.push(glib::user_data_dir().join("themes"));
    roots.push(glib::home_dir().join(".themes"));
    roots
}
fn gtk_theme(light: bool, rgb: [u8; 3], roots: &[PathBuf]) -> String {
    let dark = if light { "" } else { "-dark" };
    let color = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
    let variant = accents::PRESETS
        .iter()
        .find(|(_, _, c)| *c == color)
        .map(|(_, name, _)| *name)
        .unwrap_or("");
    let base = format!("Yaru{dark}");
    let candidate = if variant.is_empty() {
        base.clone()
    } else {
        format!("Yaru-{variant}{dark}")
    };
    for name in [candidate, base] {
        if roots
            .iter()
            .any(|root| root.join(&name).join("gtk-4.0/gtk.css").is_file())
        {
            return name;
        }
    }
    format!("Adwaita{dark}")
}
fn values(config: &Config) -> Values {
    let [r, g, b, _] = Theme::new(config.light, config.accent).accent;
    let color = (
        f64::from(r) / 255.,
        f64::from(g) / 255.,
        f64::from(b) / 255.,
    );
    BTreeMap::from([
        (
            "org.freedesktop.appearance".into(),
            BTreeMap::from([
                (
                    "color-scheme".into(),
                    (if config.light { 2u32 } else { 1 }).to_variant(),
                ),
                (
                    "contrast".into(),
                    u32::from(config.high_contrast).to_variant(),
                ),
                ("accent-color".into(), color.to_variant()),
            ]),
        ),
        (
            "org.gnome.desktop.interface".into(),
            BTreeMap::from([
                (
                    "gtk-theme".into(),
                    gtk_theme(config.light, [r, g, b], &theme_roots()).to_variant(),
                ),
                (
                    "font-name".into(),
                    format!("{} 11", crate::fonts::family(config.gnome_font)).to_variant(),
                ),
                (
                    "document-font-name".into(),
                    format!("{} 11", crate::fonts::family(config.gnome_font)).to_variant(),
                ),
                (
                    "monospace-font-name".into(),
                    format!("{} 11", strata_shell::font_preferences::monospace(config.gnome_font)).to_variant(),
                ),
                (
                    "text-scaling-factor".into(),
                    f64::from(config.text_scale.clamp(0.75, 2.)).to_variant(),
                ),
                ("color-scheme".into(), (if config.light { "prefer-light" } else { "prefer-dark" }).to_variant()),
                ("icon-theme".into(), config.icon_theme.to_variant()),
            ]),
        ),
    ])
}
const TWEAK_KEYS:&[(&str,&[&str])]=&[
    ("org.gnome.desktop.wm.preferences",&["button-layout","action-double-click-titlebar","action-middle-click-titlebar","action-right-click-titlebar"]),
    ("org.gnome.desktop.interface",&["gtk-theme","font-name","document-font-name","monospace-font-name","text-scaling-factor","cursor-theme","cursor-size","font-hinting","font-antialiasing","clock-format","clock-show-seconds","clock-show-date","clock-show-weekday","gtk-enable-primary-paste","gtk-key-theme"]),
    ("org.gnome.desktop.sound",&["theme-name","event-sounds","input-feedback-sounds"]),
];
fn desktop_values(config:&Config,sources:&[(&str,gio::Settings,&[&str])])->Values{
    let mut all=values(config);
    for (id,s,keys) in sources{
        let schema=s.settings_schema().unwrap();
        let group=all.entry((*id).to_owned()).or_default();
        for &key in *keys{
            if schema.has_key(key) && (!group.contains_key(key)||s.user_value(key).is_some()){
                group.insert(key.to_owned(),s.value(key));
            }
        }
    }
    let interface = "org.gnome.desktop.interface";
    let desktop = sources.iter().find(|(id, _, _)| *id == interface).map(|(_, s, _)| s);
    let group = all.entry(interface.into()).or_default();
    for pref in strata_shell::clock_preferences::Preference::ALL {
        group.insert(pref.key().into(), pref.variant(pref.read(config, desktop)));
    }
    all
}
fn write_font_aliases(path: &Path, values: &Values) -> std::io::Result<()> {
    use std::io::Write;
    let interface = &values["org.gnome.desktop.interface"];
    let mut xml = String::from("<fontconfig>");
    for (generic, key) in [("sans", "font-name"), ("sans-serif", "font-name"), ("monospace", "monospace-font-name")] {
        let Some(name) = interface.get(key).and_then(Variant::str) else { continue };
        if let Some(family) = pango::FontDescription::from_string(name).family() {
            let mut preferred = String::new();
            for name in strata_shell::font_preferences::families(&family) {
                if name.eq_ignore_ascii_case(generic) { break; }
                preferred.push_str(&format!("<family>{}</family>", glib::markup_escape_text(name)));
            }
            if !preferred.is_empty() {
                xml.push_str(&format!("<alias binding=\"strong\"><family>{generic}</family><prefer>{preferred}</prefer></alias>"));
            }
        }
    }
    xml.push_str("</fontconfig>");
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    file.write_all(xml.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

fn matches_namespace(patterns: &[String], name: &str) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|p| {
            p.is_empty()
                || p == name
                || p.strip_suffix('*')
                    .is_some_and(|prefix| name.starts_with(prefix))
        })
}
pub fn serve(public: bool) -> Result<(), Box<dyn std::error::Error>> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let (bus_name, iface) = if public {
        (
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.portal.Settings",
        )
    } else {
        (BUS, IFACE)
    };
    let xml = if public {
        XML.replace(IFACE,iface).replace("<signal name=",r#"<method name="ReadOne"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method><signal name="#)
    } else {
        XML.to_owned()
    };
    let node = gio::DBusNodeInfo::for_xml(&xml)?;
    let source=gio::SettingsSchemaSource::default();
    let sources=Rc::new(TWEAK_KEYS.iter().filter_map(|&(id,keys)|{
        let schema=source.as_ref()?.lookup(id,true)?;
        Some((id,gio::Settings::new_full(&schema,gio::SettingsBackend::NONE,None),keys))
    }).collect::<Vec<_>>());
    let current = Rc::new(RefCell::new(desktop_values(&Config::load().unwrap_or_default(),&sources)));
    let aliases = std::env::var_os("STRATA_SESSION_FONT_ALIASES").map(PathBuf::from);
    if let Some(path) = &aliases { write_font_aliases(path, &current.borrow())?; }
    let exposed = current.clone();
    let _registration = bus
        .register_object(PATH, &node.lookup_interface(iface).unwrap())
        .property(move |_, _, _, _, _| (if public { 2u32 } else { 1u32 }).to_variant())
        .method_call(move |_, _, _, _, method, args, reply| {
            let settings = exposed.borrow();
            match method {
                "ReadAll" => {
                    let patterns = args.child_get::<Vec<String>>(0);
                    let selected: Values = settings
                        .iter()
                        .filter(|(name, _)| matches_namespace(&patterns, name))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    reply.return_value(Some(&(selected,).to_variant()));
                }
                "Read" | "ReadOne" => {
                    let (group, key) = args.get::<(String, String)>().unwrap();
                    if let Some(value) = settings.get(&group).and_then(|g| g.get(&key)) {
                        let value = if public && method == "Read" {
                            value.to_variant()
                        } else {
                            value.clone()
                        };
                        reply.return_value(Some(&(value,).to_variant()));
                    } else {
                        reply.return_dbus_error(
                            "org.freedesktop.portal.Error.NotFound",
                            "Unknown setting",
                        );
                    }
                }
                _ => reply.return_dbus_error(
                    "org.freedesktop.DBus.Error.UnknownMethod",
                    "Unknown settings method",
                ),
            }
        })
        .build()?;
    let path = Config::path();
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let monitor = gio::File::for_path(dir)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)?;
    let signals = bus.clone();
    let observed=sources.clone();
    let sync = Rc::new(move || {
        let next = desktop_values(&Config::load().unwrap_or_default(),&observed);
        let mut previous = current.borrow_mut();
        let interface = "org.gnome.desktop.interface";
        if let Some(path) = &aliases
            && ["font-name", "monospace-font-name"].iter().any(|key| previous[interface].get(*key) != next[interface].get(*key))
            && let Err(error) = write_font_aliases(path, &next)
        {
            eprintln!("Strata session font aliases: {error}");
        }
        for (group, entries) in &next {
            for (key, value) in entries {
                if previous.get(group).and_then(|g| g.get(key)) != Some(value) {
                    let _ = signals.emit_signal(
                        None,
                        PATH,
                        iface,
                        "SettingChanged",
                        Some(&(group, key, value).to_variant()),
                    );
                }
            }
        }
        *previous = next;
    });
    for (_,settings,keys) in sources.iter(){let keys=*keys;let refresh=sync.clone();settings.connect_changed(None,move|_,key|{if keys.contains(&key){refresh();}});}
    sync();
    monitor.connect_changed(move |_, file, other, _| {
        if file.path().as_ref() == Some(&path)
            || other.and_then(|f| f.path()).as_ref() == Some(&path)
        {
            sync();
        }
    });
    let event_loop = glib::MainLoop::new(None, false);
    let quit = event_loop.clone();
    bus.connect_closed(move |_, _, _| quit.quit());
    let owner = bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        Some(&(bus_name, 4u32).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        3000,
        gio::Cancellable::NONE,
    )?;
    if owner.get::<(u32,)>() != Some((1,)) {
        return Err("Strata Settings portal already has an owner on this bus".into());
    }
    event_loop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_theme_requires_installed_gtk4_files_and_honors_the_requested_scheme() {
        let root = tempfile::tempdir().unwrap();
        let roots = [root.path().to_path_buf()];
        let rgb = [119, 100, 216];
        assert_eq!(gtk_theme(false, rgb, &roots), "Adwaita-dark");
        for name in ["Yaru-dark", "Yaru-purple", "Yaru-purple-dark"] {
            let dir = root.path().join(name).join("gtk-4.0");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("gtk.css"), "").unwrap();
        }
        assert_eq!(gtk_theme(true, rgb, &roots), "Yaru-purple");
        assert_eq!(gtk_theme(false, rgb, &roots), "Yaru-purple-dark");
        assert_eq!(gtk_theme(false, [18, 52, 86], &roots), "Yaru-dark");
    }
    #[test]
    fn portal_filters_namespace_patterns_and_exports_custom_rgb() {
        let config = Config {
            accent: Some([18, 52, 86]),
            icon_theme: "Yaru".into(),
            ..Default::default()
        };
        let data = values(&config);
        let appearance = &data["org.freedesktop.appearance"];
        assert_eq!(
            appearance["accent-color"].get::<(f64, f64, f64)>(),
            Some((18. / 255., 52. / 255., 86. / 255.))
        );
        assert_eq!(appearance["color-scheme"].get::<u32>(), Some(1));
        assert_eq!(
            data["org.gnome.desktop.interface"]["icon-theme"].str(),
            Some("Yaru")
        );
        assert_eq!(data["org.gnome.desktop.interface"]["color-scheme"].str(), Some("prefer-dark"));
        let light = values(&Config { light: true, ..config });
        assert_eq!(light["org.gnome.desktop.interface"]["color-scheme"].str(), Some("prefer-light"));
        assert_eq!(light["org.freedesktop.appearance"]["color-scheme"].get::<u32>(), Some(2));
        assert!(matches_namespace(
            &["org.gnome.*".into()],
            "org.gnome.desktop.interface"
        ));
        assert!(!matches_namespace(
            &["org.gnome.*".into()],
            "org.freedesktop.appearance"
        ));
    }
}
