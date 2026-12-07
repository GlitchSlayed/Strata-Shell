//! Keyboard preferences share the compositor's action catalog and saved overrides.
use crate::{config::Config, shortcuts};
use adw::{gtk, prelude::*};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
fn binding_label(bindings: &[String]) -> String {
    if bindings.is_empty() {
        return "Disabled".into();
    }
    bindings
        .iter()
        .map(|binding| {
            gtk::accelerator_parse(binding)
                .map(|(key, mods)| gtk::accelerator_get_label(key, mods).to_string())
                .unwrap_or_else(|| binding.clone())
        })
        .collect::<Vec<_>>()
        .join("  ·  ")
}

pub fn page(window: &adw::ApplicationWindow, config: Rc<RefCell<Config>>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Keyboard")
        .icon_name("input-keyboard-symbolic")
        .build();
    let mut groups = BTreeMap::new();
    for action in shortcuts::actions() {
        let group = groups.entry(&action.group).or_insert_with(|| {
            let group = adw::PreferencesGroup::builder()
                .title(&action.group)
                .build();
            page.add(&group);
            group
        });
        let row = adw::ActionRow::builder().title(&action.title).build();
        let bound = binding_label(&shortcuts::effective(
            action,
            &config.borrow().shortcuts,
            config.borrow().tiling.keys,
        ));
        row.set_use_markup(false);
        row.set_subtitle(&bound);
        if action.unavailable {
            let requirement = if action.id.starts_with("switch-to-session-") {
                "Requires a physical login seat"
            } else if action.id == "cancel-input-capture" {
                "Requires an Input Capture portal session"
            } else if action.id.starts_with("move-to-monitor-") {
                "Requires multiple outputs"
            } else {
                "Requires a display management backend"
            };
            row.set_subtitle(&format!("{bound}  ·  {requirement}"));
            row.set_sensitive(false);
            group.add(&row);
            continue;
        }
        let edit = gtk::Button::from_icon_name("document-edit-symbolic");
        edit.set_tooltip_text(Some("Edit shortcut"));
        edit.set_valign(gtk::Align::Center);
        edit.add_css_class("flat");
        row.add_suffix(&edit);
        row.set_activatable_widget(Some(&edit));
        group.add(&row);
        let parent = window.downgrade();
        let config = config.clone();
        edit.connect_clicked(move |_| {
            if let Some(parent) = parent.upgrade() {
                edit_binding(&parent, action, &row, config.clone());
            }
        });
    }
    let gestures = adw::PreferencesGroup::builder()
        .title("Gestures and mouse controls")
        .build();
    let wm = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup("org.gnome.desktop.wm.preferences", true))
        .map(|s| gio::Settings::new_full(&s, gio::SettingsBackend::NONE, None));
    let modifier = wm
        .as_ref()
        .map(|s| s.string("mouse-button-modifier").to_string())
        .unwrap_or_else(|| "<Super>".into());
    let modifier = modifier
        .trim_matches(|c| c == '<' || c == '>')
        .replace("><", " + ");
    let swap = wm
        .as_ref()
        .is_some_and(|s| s.boolean("resize-with-right-button"));
    for (title, control) in [
        ("Move a window", format!("{modifier} + primary-button drag")),
        (
            "Resize from an edge or corner",
            format!(
                "{modifier} + {}-button drag",
                if swap { "secondary" } else { "middle" }
            ),
        ),
        (
            "Open the window menu",
            format!(
                "{modifier} + {} click",
                if swap { "middle" } else { "secondary" }
            ),
        ),
        (
            "Open the overview or applications",
            "Swipe vertically with three fingers. Reverse the swipe to go back.".into(),
        ),
        (
            "Switch workspaces or application pages",
            "Swipe horizontally with three fingers, or scroll over the workspace indicator.".into(),
        ),
        (
            "Open the application grid",
            "Press and release Super twice.".into(),
        ),
    ] {
        gestures.add(
            &adw::ActionRow::builder()
                .title(title)
                .subtitle(&control)
                .build(),
        );
    }
    for (title, control) in [
        (
            "Open application actions",
            "Secondary click or long-press a dash or application grid icon.",
        ),
        (
            "Open a new application window",
            "Middle-click a dash or application grid icon.",
        ),
        (
            "Move a preview to another workspace",
            "Drag the window preview onto a workspace dot.",
        ),
        (
            "Show the touch keyboard",
            "Swipe up from the bottom edge of the touchscreen.",
        ),
    ] {
        gestures.add(
            &adw::ActionRow::builder()
                .title(title)
                .subtitle(control)
                .build(),
        );
    }
    page.add(&gestures);
    page
}

fn parse_entry(entry: &gtk::Entry) -> Vec<String> {
    entry
        .text()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn validate(action: &shortcuts::Action, values: &[String], config: &Config) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for value in values {
        let chord = shortcuts::normalize(value).ok_or("Invalid modifier or key")?;
        let display_value = value.replace("Above_Tab", "grave");
        let (symbol, _) = gtk::accelerator_parse(&display_value).ok_or("Unknown key name")?;
        if chord.0 == 0 && symbol.to_unicode().is_some_and(|c| !c.is_control()) {
            return Err("Add a modifier to a typing key".into());
        }
        for other in shortcuts::actions()
            .iter()
            .filter(|other| other.id != action.id && !other.unavailable)
        {
            if shortcuts::effective(other, &config.shortcuts, config.tiling.keys)
                .iter()
                .filter_map(|binding| shortcuts::normalize(binding))
                .any(|binding| binding == chord)
            {
                return Err(format!("Already assigned to {}", other.title));
            }
        }
        if !seen.insert(chord) {
            return Err("Remove the duplicate shortcut".into());
        }
    }
    Ok(())
}

fn edit_binding(
    parent: &adw::ApplicationWindow,
    action: &'static shortcuts::Action,
    row: &adw::ActionRow,
    config: Rc<RefCell<Config>>,
) {
    let dialog = adw::MessageDialog::builder().transient_for(parent).modal(true)
        .heading(&action.title)
        .body("Record a key combination or type one, such as <Super>Home. Separate alternatives with commas. Leave blank to disable.")
        .build();
    let entry = gtk::Entry::new();
    entry.set_text(
        &shortcuts::effective(
            action,
            &config.borrow().shortcuts,
            config.borrow().tiling.keys,
        )
        .join(", "),
    );
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let record = gtk::ToggleButton::with_label("Record key combination");
    let error_label = gtk::Label::new(None);
    error_label.add_css_class("error");
    error_label.set_wrap(true);
    error_label.set_visible(false);
    content.append(&entry);
    content.append(&record);
    content.append(&error_label);
    let recording_window = dialog.downgrade();
    record.connect_toggled(move |button| {
        let Some(surface) = recording_window
            .upgrade()
            .and_then(|w| w.surface())
            .and_then(|surface| surface.downcast::<gtk::gdk::Toplevel>().ok())
        else {
            return;
        };
        if button.is_active() {
            surface.inhibit_system_shortcuts(None::<&gtk::gdk::Event>);
        } else {
            surface.restore_system_shortcuts();
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let destination = entry.clone();
    keys.connect_key_pressed(move |_, key, keycode, mods| {
        use gtk::{gdk, glib::Propagation};
        if !record.is_active() {
            return Propagation::Proceed;
        }
        if key == gdk::Key::Escape {
            record.set_active(false);
            return Propagation::Stop;
        }
        let mask = mods & gtk::accelerator_get_default_mod_mask();
        if gtk::accelerator_valid(key, mask) {
            let binding = if keycode == 49 {
                gtk::accelerator_name(gtk::gdk::Key::grave, mask).replace("grave", "Above_Tab")
            } else {
                gtk::accelerator_name(key, mask).to_string()
            };
            destination.set_text(&binding);
            record.set_active(false);
        }
        Propagation::Stop
    });
    dialog.add_controller(keys);
    dialog.set_extra_child(Some(&content));
    dialog.add_responses(&[
        ("cancel", "Cancel"),
        ("reset", "Use Default"),
        ("save", "Save"),
    ]);
    dialog.set_default_response(Some("save"));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("cancel");
    let weak_dialog = dialog.downgrade();
    let current = config.clone();
    entry.connect_changed(move |entry| {
        if let Some(dialog) = weak_dialog.upgrade() {
            let error = validate(action, &parse_entry(entry), &current.borrow()).err();
            dialog.set_response_enabled("save", error.is_none());
            error_label.set_visible(error.is_some());
            error_label.set_text(error.as_deref().unwrap_or_default());
        }
    });
    let row = row.clone();
    let parent = parent.downgrade();
    dialog.connect_response(None, move |_, response| {
        if response == "cancel" {
            return;
        }
        let values = if response == "reset" {
            shortcuts::defaults(action, config.borrow().tiling.keys)
        } else {
            parse_entry(&entry)
        };
        let update = (|| -> Result<Config, String> {
            let mut current = Config::load().map_err(|e| e.to_string())?;
            let previous = current.clone();
            validate(action, &values, &current)?;
            if values == shortcuts::defaults(action, current.tiling.keys) {
                current.shortcuts.remove(&action.id);
            } else {
                current.shortcuts.insert(action.id.clone(), values.clone());
            }
            current.save_changes(&previous).map_err(|e| e.to_string())
        })();
        match update {
            Ok(current) => {
                *config.borrow_mut() = current;
                row.set_subtitle(&binding_label(&values));
            }
            Err(message) => {
                if let Some(parent) = parent.upgrade() {
                    crate::settings_navigation::toast(&parent, adw::Toast::new(&message));
                }
            }
        }
    });
    dialog.present();
}
