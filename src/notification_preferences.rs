//! GNOME's relocatable notification settings, shared with the shell and control center.
use gio::prelude::*;
use std::{cell::Cell, rc::Rc};

const MASTER: &str = "org.gnome.desktop.notifications";
const APPLICATION: &str = "org.gnome.desktop.notifications.application";
const CHILDREN: &str = "application-children";

#[derive(Clone)]
pub struct Preferences {
    master: gio::Settings,
    schema: gio::SettingsSchema,
}

fn desktop_id(value: &str) -> Option<String> {
    let stem = value.strip_suffix(".desktop").unwrap_or(value);
    (!stem.is_empty() && stem.len() <= 247 && !stem.contains(['/', '\0']))
        .then(|| format!("{stem}.desktop"))
}

fn canonical_id(stem: &str) -> String {
    let mut key = String::new();
    for ch in stem.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            key.push(ch);
        } else if !key.ends_with('-') {
            key.push('-');
        }
    }
    key
}

impl Preferences {
    pub fn load() -> Option<Self> {
        let source = gio::SettingsSchemaSource::default()?;
        let master = source.lookup(MASTER, true)?;
        let schema = source.lookup(APPLICATION, true)?;
        if !master.has_key(CHILDREN)
            || !schema.has_key("enable")
            || !schema.has_key("force-expanded")
            || !schema.has_key("enable-sound-alerts")
            || !schema.has_key("show-banners")
            || !schema.has_key("application-id")
        {
            return None;
        }
        Some(Self {
            master: gio::Settings::new_full(&master, gio::SettingsBackend::NONE, None),
            schema,
        })
    }

    pub fn master(&self) -> &gio::Settings {
        &self.master
    }

    fn child(&self, key: &str) -> gio::Settings {
        let path = format!("/org/gnome/desktop/notifications/application/{key}/");
        gio::Settings::new_full(&self.schema, gio::SettingsBackend::NONE, Some(&path))
    }

    pub fn app_settings(&self, desktop: &str) -> gio::Settings {
        self.child(&canonical_id(
            desktop.strip_suffix(".desktop").unwrap_or(desktop),
        ))
    }

    pub fn applications(&self) -> Vec<gio::DesktopAppInfo> {
        let mut apps = gio::AppInfo::all()
            .into_iter()
            .filter_map(|app| app.downcast::<gio::DesktopAppInfo>().ok())
            .filter(|app| app.boolean("X-GNOME-UsesNotifications"))
            .collect::<Vec<_>>();
        for key in self.master.strv(CHILDREN) {
            if key.is_empty() || canonical_id(&key) != key.as_str() {
                continue;
            }
            let id = self.child(&key).string("application-id");
            if let Some(app) = desktop_id(&id).and_then(|name| gio::DesktopAppInfo::new(&name)) {
                apps.push(app);
            }
        }
        apps.sort_by_cached_key(|app| (app.display_name().to_lowercase(), app.id()));
        apps.dedup_by_key(|app| app.id());
        apps
    }

    fn register(&self, desktop: &str) -> gio::Settings {
        let key = canonical_id(desktop.strip_suffix(".desktop").unwrap_or(desktop));
        let settings = self.child(&key);
        if settings.string("application-id") != desktop {
            let _ = settings.set_string("application-id", desktop);
        }
        let mut children = self.master.strv(CHILDREN);
        if !children.iter().any(|child| child.as_str() == key) {
            children.push(key.into());
            let _ = self.master.set_strv(CHILDREN, children);
        }
        settings
    }
}

#[derive(Clone)]
pub struct AppPolicy {
    settings: gio::Settings,
    enabled: Rc<Cell<bool>>,
    expanded: Rc<Cell<bool>>,
}

impl AppPolicy {
    pub fn new(settings: gio::Settings, changed: Rc<Cell<bool>>) -> Self {
        Self::observe(settings, move || changed.set(true))
    }

    fn observe(settings: gio::Settings, on_change: impl Fn() + Clone + 'static) -> Self {
        let watch = |key: &'static str| {
            let flag = Rc::new(Cell::new(false));
            let observed = flag.clone();
            let on_change = on_change.clone();
            settings.connect_changed(Some(key), move |settings, _| {
                let value = settings.boolean(key);
                if observed.replace(value) != value {
                    on_change();
                }
            });
            flag.set(settings.boolean(key));
            flag
        };
        let enabled = watch("enable");
        let expanded = watch("force-expanded");
        Self {
            settings,
            enabled,
            expanded,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }
    pub fn force_expanded(&self) -> bool {
        self.expanded.get()
    }

    pub fn sound_enabled(&self) -> bool {
        self.settings.boolean("enable-sound-alerts")
    }

    pub fn show_banners(&self) -> bool {
        self.settings.boolean("show-banners")
    }
}

#[derive(Default)]
pub struct BannerPolicies {
    preferences: Option<Preferences>,
    apps: std::collections::HashMap<String, AppPolicy>,
    revision: Rc<Cell<u64>>,
    last_poll: Cell<u64>,
}

impl BannerPolicies {
    pub fn load() -> Self {
        Self {
            preferences: Preferences::load(),
            ..Default::default()
        }
    }

    pub fn revision(&self) -> u64 { self.revision.get() }

    pub fn take_changed(&self) -> bool {
        let revision = self.revision();
        self.last_poll.replace(revision) != revision
    }

    pub fn resolve(&mut self, desktop: &str, app_name: &str) -> Option<AppPolicy> {
        let prefs = self.preferences.as_ref()?;
        for id in [desktop, app_name].into_iter().filter_map(desktop_id) {
            if let Some(policy) = self.apps.get(&id) {
                return Some(policy.clone());
            }
            if gio::DesktopAppInfo::new(&id).is_some() {
                let settings = prefs.register(&id);
                let revision = self.revision.clone();
                let policy = AppPolicy::observe(settings, move || revision.set(revision.get().wrapping_add(1)));
                self.apps.insert(id, policy.clone());
                return Some(policy);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_names_use_the_gnome_settings_path() {
        assert_eq!(
            canonical_id("Org.Example__App--Nightly"),
            "org-example-app-nightly"
        );
        assert_eq!(
            desktop_id("org.gnome.Console.desktop"),
            desktop_id("org.gnome.Console")
        );
        assert!(desktop_id("../console").is_none());
        assert!(desktop_id(".desktop").is_none());
    }
}
