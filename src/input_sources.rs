//! Track GNOME's XKB sources and options for nested Wayland clients.
use gio::prelude::*;
use std::{cell::Cell, rc::Rc};
pub struct Sources {
    settings: Option<gio::Settings>,
    changed: Rc<Cell<bool>>,
}
impl Default for Sources {
    fn default() -> Self {
        let settings = gio::SettingsSchemaSource::default()
            .and_then(|s| s.lookup("org.gnome.desktop.input-sources", true))
            .map(|s| gio::Settings::new_full(&s, gio::SettingsBackend::NONE, None));
        let changed = Rc::new(Cell::new(true));
        if let Some(s) = &settings {
            for key in ["sources", "xkb-options"] {
                let c = changed.clone();
                s.connect_changed(Some(key), move |_, _| c.set(true));
            }
        }
        Self { settings, changed }
    }
}
impl Sources {
    pub fn updated(&self) -> Option<(String, String, Option<String>)> {
        if !self.changed.replace(false) {
            return None;
        }
        let s = self.settings.as_ref()?;
        let sources = s.value("sources").get::<Vec<(String, String)>>()?;
        let mut layouts = Vec::new();
        let mut variants = Vec::new();
        for (_, name) in sources.iter().filter(|(kind, _)| kind == "xkb") {
            let (layout, variant) = name.split_once('+').unwrap_or((name, ""));
            layouts.push(layout);
            variants.push(variant);
        }
        let options = s
            .strv("xkb-options")
            .iter()
            .map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(",");
        Some((
            layouts.join(","),
            variants.join(","),
            (!options.is_empty()).then_some(options),
        ))
    }
}
