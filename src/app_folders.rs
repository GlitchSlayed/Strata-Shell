//! App-grid folders backed by the GNOME desktop app-folders schemas.
use crate::applications::Application;
use gio::{glib, prelude::*};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

struct DefaultFolder {
    id: &'static str,
    name: &'static str,
    apps: &'static [&'static str],
    categories: &'static [&'static str],
}

const DEFAULT_FOLDERS: &[DefaultFolder] = &[
    DefaultFolder {
        id: "System",
        name: "X-GNOME-Shell-System.directory",
        apps: &[
            "nm-connection-editor.desktop",
            "org.gnome.DejaDup.desktop",
            "org.gnome.baobab.desktop",
            "org.gnome.DiskUtility.desktop",
            "org.gnome.Logs.desktop",
            "org.freedesktop.MalcontentControl.desktop",
            "org.freedesktop.GnomeAbrt.desktop",
            "org.gnome.Sysprof.desktop",
            "org.gnome.SystemMonitor.desktop",
            "org.gnome.tweaks.desktop",
        ],
        categories: &[],
    },
    DefaultFolder {
        id: "Utilities",
        name: "X-GNOME-Shell-Utilities.directory",
        apps: &[
            "org.gnome.Decibels.desktop",
            "org.gnome.Connections.desktop",
            "org.gnome.Papers.desktop",
            "org.gnome.FileRoller.desktop",
            "org.gnome.font-viewer.desktop",
            "org.gnome.Loupe.desktop",
            "org.gnome.seahorse.Application.desktop",
            "org.gnome.Seahorse.desktop",
            "org.gnome.Showtime.desktop",
        ],
        categories: &[],
    },
    DefaultFolder {
        id: "YaST",
        name: "suse-yast.directory",
        apps: &[],
        categories: &["X-SuSE-YaST"],
    },
    DefaultFolder {
        id: "Pardus",
        name: "X-Pardus-Apps.directory",
        apps: &[],
        categories: &["X-Pardus-Apps"],
    },
];

#[derive(Clone, Copy, PartialEq)]
pub enum Item {
    App(usize),
    Folder(usize),
}

pub struct Folder {
    pub key: String,
    pub name: String,
    pub members: Vec<usize>,
    settings: gio::Settings,
}

pub struct Folders {
    root: Option<gio::Settings>,
    schema: Option<gio::SettingsSchema>,
    dirty: Rc<Cell<bool>>,
    pub entries: Vec<Folder>,
}

impl Default for Folders {
    fn default() -> Self {
        let source = gio::SettingsSchemaSource::default();
        let lookup = |name| source.as_ref()?.lookup(name, true);
        let root = lookup("org.gnome.desktop.app-folders")
            .map(|s| gio::Settings::new_full(&s, None::<&gio::SettingsBackend>, None));
        let dirty = Rc::new(Cell::new(true));
        if let Some(r) = &root {
            let dirty = dirty.clone();
            r.connect_changed(Some("folder-children"), move |_, _| dirty.set(true));
        }
        Self {
            root,
            schema: lookup("org.gnome.desktop.app-folders.folder"),
            dirty,
            entries: Vec::new(),
        }
    }
}

fn directory_name(name: &str) -> Option<String> {
    if name.is_empty() || name.contains('/') {
        return None;
    }
    crate::session_data::user_data_dir()
        .into_iter()
        .chain(crate::session_data::dirs())
        .find_map(|dir| {
            let file = glib::KeyFile::new();
            file.load_from_file(
                dir.join("desktop-directories").join(name),
                glib::KeyFileFlags::KEEP_TRANSLATIONS,
            )
            .ok()?;
            file.locale_string("Desktop Entry", "Name", None)
                .ok()
                .map(|s| s.to_string())
        })
}

pub fn suggested_name(target: &Application, dragged: &Application) -> String {
    dragged
        .categories
        .iter()
        .filter(|c| target.categories.contains(c))
        .find_map(|category| directory_name(&format!("{category}.directory")))
        .unwrap_or_else(|| "Unnamed Folder".into())
}

fn display_name(settings: &gio::Settings, fallback: &str) -> String {
    let name = settings.string("name");
    if settings.boolean("translate")
        && let Some(translated) = directory_name(&name)
    {
        return translated;
    }
    if name.is_empty() {
        fallback.into()
    } else {
        name.into()
    }
}

impl Folders {
    pub fn initialize_defaults<'a>(
        &self,
        app_ids: impl Iterator<Item = &'a str>,
    ) -> Result<(), glib::BoolError> {
        let (Some(root), Some(schema)) = (&self.root, &self.schema) else {
            return Ok(());
        };
        if root.user_value("folder-children").is_some()
            || !root.strv("folder-children").is_empty()
            || !root.is_writable("folder-children")
        {
            return Ok(());
        }

        let installed: HashSet<_> = app_ids.collect();
        let mut children = Vec::new();
        for folder in DEFAULT_FOLDERS {
            let path = format!("/org/gnome/desktop/app-folders/folders/{}/", folder.id);
            let child = gio::Settings::new_full(schema, root.backend().as_ref(), Some(&path));
            child.delay();
            child.set_string("name", folder.name)?;
            child.set_boolean("translate", true)?;
            if !folder.categories.is_empty() {
                child.set_strv("categories", folder.categories)?;
            }
            let ids: Vec<_> = folder
                .apps
                .iter()
                .copied()
                .filter(|id| installed.contains(id))
                .collect();
            if !ids.is_empty() {
                child.set_strv("apps", ids)?;
            }
            children.push(child);
        }
        for child in children {
            child.apply();
        }
        root.set_strv(
            "folder-children",
            DEFAULT_FOLDERS.iter().map(|f| f.id).collect::<Vec<_>>(),
        )
    }

    pub fn changed(&self) -> bool {
        self.dirty.get()
    }

    pub fn reload(&mut self, apps: &[Application]) {
        self.dirty.set(false);
        self.entries.clear();
        let (Some(root), Some(schema)) = (&self.root, &self.schema) else {
            return;
        };
        let by_id: HashMap<_, _> = apps
            .iter()
            .enumerate()
            .map(|(i, a)| (a.id.as_str(), i))
            .collect();
        let mut seen = HashSet::new();
        for id in root.strv("folder-children") {
            if id.is_empty() || id.contains('/') || !seen.insert(id.to_string()) {
                continue;
            }
            let key = format!("folder:{id}");
            let path = format!("/org/gnome/desktop/app-folders/folders/{id}/");
            let settings = gio::Settings::new_full(schema, root.backend().as_ref(), Some(&path));
            let dirty = self.dirty.clone();
            settings.connect_changed(None, move |_, _| dirty.set(true));
            let excluded = settings.strv("excluded-apps");
            let categories = settings.strv("categories");
            let explicit = settings.strv("apps");
            let mut added = HashSet::new();
            let members = explicit
                .iter()
                .filter_map(|name| by_id.get(name.as_str()).copied())
                .chain(apps.iter().enumerate().filter_map(|(i, app)| {
                    app.categories
                        .iter()
                        .any(|c| categories.iter().any(|v| v.as_str() == c))
                        .then_some(i)
                }))
                .filter(|&i| !excluded.iter().any(|v| v.as_str() == apps[i].id) && added.insert(i))
                .collect();
            self.entries.push(Folder {
                name: display_name(&settings, &id),
                key,
                members,
                settings,
            });
        }
    }

    pub fn available(&self) -> bool {
        self.root
            .as_ref()
            .is_some_and(|r| r.is_writable("folder-children"))
            && self.schema.is_some()
    }

    pub fn create(&self, name: &str, ids: &[&str]) -> Result<String, glib::BoolError> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| glib::bool_error!("Folder settings are unavailable"))?;
        let schema = self
            .schema
            .as_ref()
            .ok_or_else(|| glib::bool_error!("Folder schema is unavailable"))?;
        let id = glib::uuid_string_random();
        let path = format!("/org/gnome/desktop/app-folders/folders/{id}/");
        let child = gio::Settings::new_full(schema, root.backend().as_ref(), Some(&path));
        child.delay();
        child.set_string("name", name)?;
        child.set_strv("apps", ids)?;
        child.apply();
        let mut folders = root
            .strv("folder-children")
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>();
        folders.push(id.to_string());
        if let Err(e) = root.set_strv("folder-children", folders.as_slice()) {
            child.reset("apps");
            child.reset("name");
            child.apply();
            return Err(e);
        }
        self.dirty.set(true);
        Ok(format!("folder:{id}"))
    }

    pub fn remove_member(&self, index: usize, id: &str) -> Result<(), glib::BoolError> {
        let settings = &self.entries[index].settings;
        let mut excluded = settings
            .strv("excluded-apps")
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>();
        if !excluded.iter().any(|s| s.as_str() == id) {
            excluded.push(id.into());
        }
        let apps = settings.strv("apps");
        settings.delay();
        let result = settings
            .set_strv("excluded-apps", excluded.as_slice())
            .and_then(|_| {
                settings.set_strv(
                    "apps",
                    apps.iter()
                        .map(|s| s.as_str())
                        .filter(|s| *s != id)
                        .collect::<Vec<_>>(),
                )
            });
        if result.is_ok() {
            settings.apply();
        } else {
            settings.revert();
        }
        result
    }

    pub fn rename(&self, index: usize, name: &str) -> Result<(), glib::BoolError> {
        let settings = &self.entries[index].settings;
        settings.delay();
        let result = settings
            .set_string("name", name)
            .and_then(|_| settings.set_boolean("translate", false));
        if result.is_ok() {
            settings.apply();
        } else {
            settings.revert();
        }
        result
    }

    pub fn set_members(&self, index: usize, ids: &[&str]) -> Result<(), glib::BoolError> {
        let settings = &self.entries[index].settings;
        let previous = settings.strv("apps");
        let mut ordered = ids.to_vec();
        let mut seen: HashSet<_> = ids.iter().copied().collect();
        // Preserve explicitly included desktop IDs that are currently unavailable or excluded.
        ordered.extend(
            previous
                .iter()
                .map(|id| id.as_str())
                .filter(|id| seen.insert(*id)),
        );
        settings.set_strv("apps", ordered)?;
        settings.apply();
        Ok(())
    }

    pub fn add(&self, index: usize, id: &str) -> Result<(), glib::BoolError> {
        let settings = &self.entries[index].settings;
        let mut apps = settings
            .strv("apps")
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>();
        if !apps.iter().any(|v| v.as_str() == id) {
            apps.push(id.into());
        }
        let excluded = settings.strv("excluded-apps");
        settings.delay();
        let result = settings.set_strv("apps", apps.as_slice()).and_then(|_| {
            settings.set_strv(
                "excluded-apps",
                excluded
                    .iter()
                    .map(|s| s.as_str())
                    .filter(|s| *s != id)
                    .collect::<Vec<_>>(),
            )
        });
        if result.is_ok() {
            settings.apply();
        } else {
            settings.revert();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_use_installed_apps_and_preserve_explicit_folder_choices() {
        let Some(source) = gio::SettingsSchemaSource::default() else {
            return;
        };
        let Some(schema) = source.lookup("org.gnome.desktop.app-folders", true) else {
            return;
        };
        let backend = gio::memory_settings_backend_new();
        let root = gio::Settings::new_full(&schema, Some(&backend), None);
        let folders = Folders {
            root: Some(root.clone()),
            schema: source.lookup("org.gnome.desktop.app-folders.folder", true),
            dirty: Default::default(),
            entries: Vec::new(),
        };
        let disk = "org.gnome.DiskUtility.desktop";
        folders.initialize_defaults([disk].into_iter()).unwrap();
        assert_eq!(root.strv("folder-children").len(), 4);
        let system = gio::Settings::new_full(
            folders.schema.as_ref().unwrap(),
            Some(&backend),
            Some("/org/gnome/desktop/app-folders/folders/System/"),
        );
        assert_eq!(system.strv("apps").as_slice(), &[disk]);
        assert!(system.boolean("translate"));
        system.set_string("name", "My tools").unwrap();
        folders.initialize_defaults(std::iter::empty()).unwrap();
        assert_eq!(system.string("name").as_str(), "My tools");
        root.set_strv("folder-children", &[] as &[&str]).unwrap();
        folders.initialize_defaults([disk].into_iter()).unwrap();
        assert!(root.strv("folder-children").is_empty());
    }
}
