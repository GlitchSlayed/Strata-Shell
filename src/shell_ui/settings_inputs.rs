//! Dispatch-thread dependencies for shell components that also follow desktop preferences.
use gio::prelude::*;
use std::{cell::Cell, rc::Rc};

pub(crate) struct SettingsInputs<T> {
    settings: Option<gio::Settings>,
    handlers: Vec<gio::glib::SignalHandlerId>,
    dirty: Rc<Cell<bool>>,
    previous: Option<T>,
}

impl<T: PartialEq> SettingsInputs<T> {
    pub(crate) fn new(settings: Option<&gio::Settings>, keys: &[&str]) -> Self {
        let dirty = Rc::new(Cell::new(false));
        let mut handlers = Vec::new();
        if let Some(settings) = settings
            && let Some(schema) = settings.settings_schema()
        {
            for key in keys.iter().copied().filter(|key| schema.has_key(key)) {
                let changed = dirty.clone();
                handlers.push(settings.connect_changed(Some(key), move |_, _| changed.set(true)));
                let writable = dirty.clone();
                handlers.push(settings.connect_writable_changed(Some(key), move |_, _| writable.set(true)));
                // GSettings starts delivering key changes after a read with the handler installed.
                let _ = settings.value(key);
            }
        }
        Self { settings: settings.cloned(), handlers, dirty, previous: None }
    }

    pub(crate) fn settings(&self) -> Option<&gio::Settings> {
        self.settings.as_ref()
    }

    pub(crate) fn changed(&mut self, local: T) -> bool {
        if !self.dirty.replace(false) && self.previous.as_ref() == Some(&local) {
            return false;
        }
        self.previous = Some(local);
        true
    }
}

impl<T> Drop for SettingsInputs<T> {
    fn drop(&mut self) {
        if let Some(settings) = &self.settings {
            for handler in self.handlers.drain(..) {
                settings.disconnect(handler);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_keys_and_repeated_local_values_do_not_invalidate_inputs() {
        let context = gio::glib::MainContext::new();
        context.with_thread_default(|| {
            let Some(schema) = gio::SettingsSchemaSource::default()
                .and_then(|source| source.lookup("org.gnome.desktop.interface", true)) else { return };
            let backend = gio::memory_settings_backend_new();
            let settings = gio::Settings::new_full(&schema, Some(&backend), None);
            let writer = gio::Settings::new_full(&schema, Some(&backend), None);
            let mut inputs = SettingsInputs::new(Some(&settings), &["font-name"]);
            assert!(inputs.changed(1));
            writer.set_boolean("clock-show-seconds", !writer.boolean("clock-show-seconds")).unwrap();
            while context.iteration(false) {}
            assert!(!inputs.changed(1));
            writer.set_string("font-name", "Ubuntu Sans Bold 13").unwrap();
            while context.iteration(false) {}
            assert!(inputs.changed(1));
            assert!(!inputs.changed(1));
            assert!(inputs.changed(2));
        }).unwrap();
    }
}
