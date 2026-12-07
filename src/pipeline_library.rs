//! Named processing pipelines and live component assignments in Strata Settings.
use crate::{
    config::{BlurTarget, Config, PipelineSlot, SavedPipeline},
    pipeline_settings::{build, config_for_target},
};
use adw::{gtk, prelude::*};
use gtk::glib;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

struct Library {
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
    targets: Vec<(&'static str, Option<BlurTarget>)>,
    target: glib::WeakRef<adw::ComboRow>,
    choice: glib::WeakRef<adw::ComboRow>,
    alternate: glib::WeakRef<adw::ComboRow>,
    automatic: glib::WeakRef<adw::SwitchRow>,
    stack: glib::WeakRef<gtk::Stack>,
    ids: RefCell<Vec<String>>,
    updating: Cell<bool>,
}

pub fn install(
    group: &adw::PreferencesGroup,
    target: &adw::ComboRow,
    stack: &gtk::Stack,
    targets: &[(&'static str, Option<BlurTarget>)],
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
) {
    let choice = adw::ComboRow::builder()
        .title("Saved pipeline")
        .subtitle("Edits apply to every component using this pipeline.")
        .build();
    let automatic = adw::SwitchRow::builder()
        .title("Switch pipelines with appearance")
        .build();
    let alternate = adw::ComboRow::builder().build();
    group.add(&automatic);
    group.add(&choice);
    group.add(&alternate);
    let library = Rc::new(Library {
        config,
        save,
        targets: targets.to_vec(),
        target: target.downgrade(),
        choice: choice.downgrade(),
        alternate: alternate.downgrade(),
        automatic: automatic.downgrade(),
        stack: stack.downgrade(),
        ids: Default::default(),
        updating: Cell::new(false),
    });
    let transfers = adw::ExpanderRow::builder()
        .title("Blur my Shell pipelines")
        .build();
    for (label, import_file, assignments) in [
        ("Add built-in presets", false, false),
        ("Import pipelines from a settings file…", true, false),
        ("Import pipelines and component assignments…", true, true),
    ] {
        let row = adw::ActionRow::builder()
            .title(label)
            .activatable(true)
            .build();
        let lib = library.clone();
        row.connect_activated(move |row| {
            let Some(window) = row.root().and_downcast::<gtk::Window>() else {
                return;
            };
            let lib = lib.clone();
            glib::spawn_future_local(async move {
                let result = if import_file {
                    let chooser = gtk::FileChooserNative::new(
                        Some("Import Blur my Shell pipelines"),
                        Some(&window),
                        gtk::FileChooserAction::Open,
                        Some("Import"),
                        Some("Cancel"),
                    );
                    if chooser.run_future().await != gtk::ResponseType::Accept {
                        return;
                    }
                    let Some(file) = chooser.file() else { return };
                    match file.load_bytes_future().await {
                        Ok((bytes, _)) => crate::pipeline_import::read_import(&bytes, assignments),
                        Err(e) => Err(e.to_string()),
                    }
                } else {
                    crate::pipeline_import::bundled().map(crate::pipeline_import::Import::presets)
                };
                match result {
                    Ok(library) => {
                        let (count, changed) = library.apply(&mut lib.config.borrow_mut());
                        if count > 0 || changed > 0 {
                            (lib.save)();
                            lib.refresh();
                        }
                        let message = if changed > 0 {
                            format!("Updated assignments for {changed} of 7 components. New pipelines added: {count}.")
                        } else { match count {
                            0 => "These pipelines are already in your library".into(),
                            1 => "Added one saved pipeline".into(),
                            n => format!("Added {n} saved pipelines"),
                        }};
                        crate::settings_navigation::toast(&window, adw::Toast::new(&message));
                    }
                    Err(e) => {
                        let dialog = adw::MessageDialog::new(
                            Some(&window),
                            Some("Could not import pipelines"),
                            Some(&e),
                        );
                        dialog.add_response("close", "Close");
                        dialog.set_close_response("close");
                        dialog.choose_future().await;
                    }
                }
            });
        });
        transfers.add_row(&row);
    }
    let export=adw::ActionRow::builder().title("Export pipelines to a settings file…")
        .subtitle("Blur my Shell uses Dual Kawase for Gaussian profiles. Strata restores the original method on import.")
        .activatable(true).build();
    let lib = library.clone();
    export.connect_activated(move |row| {
        let Some(window) = row.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let contents = crate::pipeline_import::export(&lib.config.borrow());
        glib::spawn_future_local(async move {
            let result = async {
                let contents = contents?;
                let chooser = gtk::FileChooserNative::new(
                    Some("Export Blur my Shell pipelines"),
                    Some(&window),
                    gtk::FileChooserAction::Save,
                    Some("Export"),
                    Some("Cancel"),
                );
                chooser.set_current_name("strata-blur-pipelines.ini");
                if chooser.run_future().await != gtk::ResponseType::Accept {
                    return Ok(false);
                }
                let file = chooser.file().ok_or("Choose a destination file")?;
                file.replace_contents_future(
                    contents.into_bytes(),
                    None,
                    false,
                    gio::FileCreateFlags::NONE,
                )
                .await
                .map_err(|(_, e)| e.to_string())?;
                Ok::<_, String>(true)
            }
            .await;
            match result {
                Ok(true) => crate::settings_navigation::toast(
                    &window,
                    adw::Toast::new("Exported blur pipelines"),
                ),
                Ok(false) => {}
                Err(e) => {
                    let dialog = adw::MessageDialog::new(
                        Some(&window),
                        Some("Could not export pipelines"),
                        Some(&e),
                    );
                    dialog.add_response("close", "Close");
                    dialog.set_close_response("close");
                    dialog.choose_future().await;
                }
            }
        });
    });
    transfers.add_row(&export);
    group.add(&transfers);
    for (icon, title, rename) in [
        ("list-add-symbolic", "Save a copy", false),
        ("document-edit-symbolic", "Rename pipeline", true),
    ] {
        let button = action(&choice, icon, title);
        let lib = library.clone();
        button.connect_clicked(move |b| {
            let Some(target) = lib.component() else {
                return;
            };
            let parent = b.root().and_downcast::<gtk::Window>();
            let lib = lib.clone();
            glib::spawn_future_local(async move {
                lib.name_dialog(parent, target, rename).await;
            });
        });
        if rename {
            bind_has_selection(&choice, &button);
        }
    }
    let delete = action(&choice, "edit-delete-symbolic", "Delete pipeline");
    bind_has_selection(&choice, &delete);
    let lib = library.clone();
    delete.connect_clicked(move |b| {
        let Some(target) = lib.component() else {
            return;
        };
        let Some(id) = lib.config.borrow().linked_pipeline(target).cloned() else {
            return;
        };
        let parent = b.root().and_downcast::<gtk::Window>();
        let lib = lib.clone();
        glib::spawn_future_local(async move {
            lib.delete_dialog(parent, id).await;
        });
    });
    let lib = library.clone();
    automatic.connect_active_notify(move |row| {
        if lib.updating.get() {
            return;
        }
        let Some(target) = lib.component() else {
            return;
        };
        let mut cfg = lib.config.borrow_mut();
        if row.is_active() && !cfg.automatic_pipelines.contains_key(&target) {
            let mut factory =
                crate::pipeline_import::bundled().expect("valid bundled blur pipelines");
            for (slot, key) in [
                (PipelineSlot::Light, "pipeline_default_light"),
                (PipelineSlot::Dark, "pipeline_default"),
            ] {
                let id = if cfg.saved_pipelines.contains_key(key) {
                    key.to_owned()
                } else {
                    format!("bms-{key}")
                };
                cfg.saved_pipelines
                    .entry(id.clone())
                    .or_insert_with(|| factory.remove(key).expect("factory appearance preset"));
                cfg.links_mut(slot).entry(target).or_insert(id);
            }
        }
        cfg.automatic_pipelines.insert(target, row.is_active());
        drop(cfg);
        (lib.save)();
        lib.refresh();
    });
    for (row, other) in [(&choice, false), (&alternate, true)] {
        let lib = library.clone();
        row.connect_selected_notify(move |row| {
            if lib.updating.get() || row.selected() == gtk::INVALID_LIST_POSITION {
                return;
            }
            let Some(target) = lib.component() else {
                return;
            };
            let id = row
                .selected()
                .checked_sub(1)
                .and_then(|i| lib.ids.borrow().get(i as usize).cloned());
            let mut cfg = lib.config.borrow_mut();
            let slot = if other {
                alternate_slot(cfg.light)
            } else {
                cfg.pipeline_slot(target)
            };
            let links = cfg.links_mut(slot);
            if let Some(id) = id {
                links.insert(target, id);
            } else {
                links.remove(&target);
            }
            drop(cfg);
            (lib.save)();
            if !other {
                lib.show_editor();
            }
        });
    }
    let weak = Rc::downgrade(&library);
    let style = adw::StyleManager::default();
    let signal = style.connect_color_scheme_notify(move |_| {
        if let Some(lib) = weak.upgrade() {
            lib.refresh();
        }
    });
    let signal = RefCell::new(Some(signal));
    target.connect_destroy(move |_| {
        if let Some(id) = signal.borrow_mut().take() {
            style.disconnect(id);
        }
    });
    library.refresh();
    target.connect_selected_notify(move |_| library.refresh());
}

fn alternate_slot(light: bool) -> PipelineSlot {
    if light {
        PipelineSlot::Dark
    } else {
        PipelineSlot::Light
    }
}

fn action(row: &adw::ComboRow, icon: &str, title: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(title));
    button.set_valign(gtk::Align::Center);
    button.add_css_class("flat");
    row.add_suffix(&button);
    button
}
fn bind_has_selection(row: &adw::ComboRow, button: &gtk::Button) {
    row.bind_property("selected", button, "sensitive")
        .transform_to(|_, i: u32| Some(i != 0 && i != gtk::INVALID_LIST_POSITION))
        .sync_create()
        .build();
}

impl Library {
    fn component(&self) -> Option<BlurTarget> {
        self.targets
            .get(self.target.upgrade()?.selected() as usize)?
            .1
    }
    fn show_editor(&self) {
        let (Some(stack), Some(target_row)) = (self.stack.upgrade(), self.target.upgrade()) else {
            return;
        };
        let Some(&(label, target)) = self.targets.get(target_row.selected() as usize) else {
            return;
        };
        if let Some(old) = stack.child_by_name("shared") {
            stack.remove(&old);
        }
        let linked = target.is_some_and(|t| self.config.borrow().linked_pipeline(t).is_some());
        let key = if linked { "shared" } else { label };
        if stack.child_by_name(key).is_none() {
            let group = build(self.config.clone(), self.save.clone(), target, None);
            stack.add_named(&group, Some(key));
        }
        stack.set_visible_child_name(key);
    }
    fn refresh(&self) {
        let (Some(choice), Some(alternate), Some(automatic)) = (
            self.choice.upgrade(),
            self.alternate.upgrade(),
            self.automatic.upgrade(),
        ) else {
            return;
        };
        let target = self.component();
        self.updating.set(true);
        choice.set_visible(target.is_some());
        {
            let cfg = self.config.borrow();
            let mut presets: Vec<_> = cfg.saved_pipelines.iter().collect();
            presets.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.0.cmp(b.0)));
            let model = gtk::StringList::new(&["Component settings"]);
            for (_, p) in &presets {
                model.append(&p.name);
            }
            let auto = target.is_some_and(|t| cfg.pipeline_slot(t) != PipelineSlot::Manual);
            automatic.set_visible(target.is_some());
            automatic.set_active(auto);
            alternate.set_visible(auto);
            choice.set_title(if !auto {
                "Saved pipeline"
            } else if cfg.light {
                "Light style pipeline"
            } else {
                "Dark style pipeline"
            });
            choice.set_subtitle(if auto {
                "Current appearance. Edit this pipeline below."
            } else {
                "Edits apply to every component using this pipeline."
            });
            alternate.set_title(if cfg.light {
                "Dark style pipeline"
            } else {
                "Light style pipeline"
            });
            for (row, id) in [
                (&choice, target.and_then(|t| cfg.linked_pipeline(t))),
                (
                    &alternate,
                    target.and_then(|t| cfg.links(alternate_slot(cfg.light)).get(&t)),
                ),
            ] {
                let index = presets
                    .iter()
                    .position(|(k, _)| Some(*k) == id)
                    .map_or(0, |i| i as u32 + 1);
                row.set_model(Some(&model));
                row.set_selected(index);
            }
            *self.ids.borrow_mut() = presets.into_iter().map(|(id, _)| id.clone()).collect();
        }
        self.updating.set(false);
        self.show_editor();
    }

    async fn name_dialog(&self, parent: Option<gtk::Window>, target: BlurTarget, rename: bool) {
        let (slot, original, initial, profile) = {
            let cfg = self.config.borrow();
            let original = cfg.linked_pipeline(target).cloned();
            let source = original.as_ref().and_then(|id| cfg.saved_pipelines.get(id));
            if rename && source.is_none() {
                return;
            }
            let initial = source.map_or_else(
                || "New pipeline".to_owned(),
                |s| {
                    if rename {
                        s.name.clone()
                    } else {
                        format!("{} (copy)", s.name)
                    }
                },
            );
            (
                cfg.pipeline_slot(target),
                original,
                initial,
                config_for_target(&cfg, target),
            )
        };
        let dialog = adw::MessageDialog::new(
            parent.as_ref(),
            Some(if rename {
                "Rename pipeline"
            } else {
                "Save a pipeline copy"
            }),
            None,
        );
        let entry = gtk::Entry::builder()
            .text(initial)
            .activates_default(true)
            .build();
        dialog.set_extra_child(Some(&entry));
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let weak = dialog.downgrade();
        entry.connect_changed(move |e| {
            if let Some(d) = weak.upgrade() {
                d.set_response_enabled("save", !e.text().trim().is_empty());
            }
        });
        entry.select_region(0, -1);
        if dialog.choose_future().await.as_str() != "save" {
            return;
        }
        let name = entry.text().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let mut cfg = self.config.borrow_mut();
        if rename {
            let Some(p) = original.and_then(|id| cfg.saved_pipelines.get_mut(&id)) else {
                return;
            };
            p.name = name;
        } else {
            let id = glib::uuid_string_random().to_string();
            cfg.saved_pipelines
                .insert(id.clone(), SavedPipeline { name, profile });
            cfg.links_mut(slot).insert(target, id);
        }
        drop(cfg);
        (self.save)();
        self.refresh();
    }
    async fn delete_dialog(self: &Rc<Self>, parent: Option<gtk::Window>, id: String) {
        let (name, users) = {
            let cfg = self.config.borrow();
            let Some(p) = cfg.saved_pipelines.get(&id) else {
                return;
            };
            let users: Vec<_> = self
                .targets
                .iter()
                .filter_map(|(label, t)| {
                    t.filter(|t| {
                        [
                            PipelineSlot::Manual,
                            PipelineSlot::Light,
                            PipelineSlot::Dark,
                        ]
                        .iter()
                        .any(|&slot| cfg.links(slot).get(t) == Some(&id))
                    })
                    .map(|_| *label)
                })
                .collect();
            (p.name.clone(), users.join(", "))
        };
        let dialog = adw::MessageDialog::new(
            parent.as_ref(),
            Some(&format!("Delete “{name}”?")),
            Some(&format!(
                "This removes assignments to “{name}” from {users}."
            )),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        if dialog.choose_future().await.as_str() != "delete" {
            return;
        }
        let mut cfg = self.config.borrow_mut();
        let Some(preset) = cfg.saved_pipelines.remove(&id) else {
            return;
        };
        let mut users = Vec::new();
        for slot in [
            PipelineSlot::Manual,
            PipelineSlot::Light,
            PipelineSlot::Dark,
        ] {
            cfg.links_mut(slot).retain(|&target, linked| {
                if *linked == id {
                    users.push((slot, target));
                    false
                } else {
                    true
                }
            });
        }
        drop(cfg);
        (self.save)();
        self.refresh();
        if let Some(window) = parent {
            let toast = adw::Toast::builder()
                .title("Pipeline deleted")
                .button_label("Undo")
                .build();
            let lib = self.clone();
            toast.connect_button_clicked(move |_| {
                let mut cfg = lib.config.borrow_mut();
                cfg.saved_pipelines.insert(id.clone(), preset.clone());
                for &(slot, t) in &users {
                    cfg.links_mut(slot).entry(t).or_insert_with(|| id.clone());
                }
                drop(cfg);
                (lib.save)();
                lib.refresh();
            });
            crate::settings_navigation::toast(&window, toast);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::settings_widgets::find;

    #[test]
    #[ignore = "requires a GTK display"]
    fn appearance_assignments_follow_style_and_restore_manual_selection() {
        adw::init().unwrap();
        let page = adw::PreferencesPage::new();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let radius = adw::SpinRow::with_range(1., 24., 1.);
        crate::pipeline_settings::install(&page, cfg.clone(), Rc::new(|| {}), &radius);
        let root = page.upcast_ref();
        let combo = |label: &str| find::<adw::ComboRow>(root, &|r| r.title() == label).unwrap();
        let auto =
            find::<adw::SwitchRow>(root, &|r| r.title() == "Switch pipelines with appearance")
                .unwrap();
        assert!(!auto.is_visible());
        combo("Apply blur to").set_selected(1);
        auto.set_active(true);
        let target = BlurTarget::Panel;
        let light = "bms-pipeline_default_light";
        let dark = "bms-pipeline_default";
        assert_eq!(cfg.borrow().light_pipeline_links[&target], light);
        assert_eq!(cfg.borrow().linked_pipeline(target).unwrap(), dark);
        let dark_selection = combo("Dark style pipeline").selected();
        let light_selection = combo("Light style pipeline").selected();
        assert_ne!(light_selection, dark_selection);
        combo("Light style pipeline").set_selected(0);
        assert_eq!(cfg.borrow().linked_pipeline(target).unwrap(), dark);
        assert!(!cfg.borrow().light_pipeline_links.contains_key(&target));
        let style = adw::StyleManager::default();
        style.set_color_scheme(adw::ColorScheme::ForceDark);
        cfg.borrow_mut().light = true;
        style.set_color_scheme(adw::ColorScheme::ForceLight);
        let light_row = combo("Light style pipeline");
        assert_eq!(light_row.selected(), 0);
        assert!(light_row.subtitle().unwrap().contains("Current appearance"));
        light_row.set_selected(light_selection);
        assert_eq!(cfg.borrow().linked_pipeline(target).unwrap(), light);
        auto.set_active(false);
        assert_eq!(combo("Saved pipeline").selected(), 0);
        combo("Saved pipeline").set_selected(dark_selection);
        auto.set_active(true);
        assert_eq!(cfg.borrow().linked_pipeline(target).unwrap(), light);
        auto.set_active(false);
        assert_eq!(cfg.borrow().linked_pipeline(target).unwrap(), dark);
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn library_editor_shares_renames_duplicates_and_deletes() {
        adw::init().unwrap();
        let window = adw::PreferencesWindow::new();
        let page = adw::PreferencesPage::new();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let radius = adw::SpinRow::with_range(1., 24., 1.);
        crate::pipeline_settings::install(&page, cfg.clone(), Rc::new(|| {}), &radius);
        window.add(&page);
        window.present();
        let root = page.upcast_ref();
        let combo = |label: &str| find::<adw::ComboRow>(root, &|r| r.title() == label).unwrap();
        let button = |label: &str| {
            find::<gtk::Button>(root, &|b| b.tooltip_text().as_deref() == Some(label)).unwrap()
        };
        let drain = || {
            let ctx = glib::MainContext::default();
            while ctx.iteration(false) {}
        };
        let respond = |title: &str, name: Option<&str>, response: &str| {
            drain();
            let dialog = gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<adw::MessageDialog>().ok())
                .find(|d| d.heading().as_deref() == Some(title))
                .unwrap();
            if let Some(name) = name {
                dialog
                    .extra_child()
                    .unwrap()
                    .downcast::<gtk::Entry>()
                    .unwrap()
                    .set_text(name);
            }
            dialog.response(response);
            drain();
        };
        let target = combo("Apply blur to");
        target.set_selected(1);
        button("Save a copy").emit_clicked();
        respond("Save a pipeline copy", Some("Frosted"), "save");
        let first = cfg.borrow().pipeline_links[&BlurTarget::Panel].clone();
        target.set_selected(4);
        combo("Saved pipeline").set_selected(1);
        let stack = find::<gtk::Stack>(root, &|s| s.child_by_name("shared").is_some()).unwrap();
        let active = stack.visible_child().unwrap();
        let radius = find::<adw::SpinRow>(&active, &|r| r.title() == "Blur radius").unwrap();
        radius.set_value(19.);
        assert_eq!(
            cfg.borrow().blur_profile(BlurTarget::Panel).unwrap().radius,
            19.
        );
        button("Rename pipeline").emit_clicked();
        respond("Rename pipeline", Some("Night"), "save");
        assert_eq!(cfg.borrow().saved_pipelines[&first].name, "Night");
        button("Save a copy").emit_clicked();
        respond("Save a pipeline copy", Some("Day"), "save");
        let copy = cfg.borrow().pipeline_links[&BlurTarget::Calendar].clone();
        assert_ne!(first, copy);
        assert_eq!(cfg.borrow().saved_pipelines[&copy].profile.radius, 19.);
        cfg.borrow_mut()
            .dark_pipeline_links
            .insert(BlurTarget::Panel, copy.clone());
        button("Delete pipeline").emit_clicked();
        respond("Delete “Day”?", None, "cancel");
        assert!(cfg.borrow().saved_pipelines.contains_key(&copy));
        button("Delete pipeline").emit_clicked();
        respond("Delete “Day”?", None, "delete");
        assert!(
            !cfg.borrow()
                .pipeline_links
                .contains_key(&BlurTarget::Calendar)
        );
        assert_eq!(cfg.borrow().pipeline_links[&BlurTarget::Panel], first);
        assert!(
            !cfg.borrow()
                .dark_pipeline_links
                .contains_key(&BlurTarget::Panel)
        );
        let undo = find::<gtk::Button>(window.upcast_ref(), &|b| {
            b.label().as_deref() == Some("Undo")
        })
        .unwrap();
        undo.emit_clicked();
        drain();
        assert_eq!(cfg.borrow().pipeline_links[&BlurTarget::Calendar], copy);
        assert_eq!(cfg.borrow().dark_pipeline_links[&BlurTarget::Panel], copy);
        let bundled =
            find::<adw::ActionRow>(root, &|r| r.title() == "Add built-in presets").unwrap();
        bundled.emit_by_name::<()>("activated", &[]);
        drain();
        assert_eq!(cfg.borrow().saved_pipelines.len(), 8);
        let combo = combo("Saved pipeline");
        let model = combo
            .model()
            .unwrap()
            .downcast::<gtk::StringList>()
            .unwrap();
        let index = (0..model.n_items())
            .find(|&i| model.string(i).as_deref() == Some("Vapor Glass"))
            .unwrap();
        combo.set_selected(index);
        assert!(matches!(
            &cfg.borrow()
                .blur_profile(BlurTarget::Calendar)
                .unwrap()
                .effects[..],
            [
                crate::pipeline::Stage::Luminosity(_),
                crate::pipeline::Stage::Wave(_),
                crate::pipeline::Stage::Refraction(_),
                crate::pipeline::Stage::Noise(_)
            ]
        ));
        // Exercise GtkFileChooserNative's in-process save dialog on a test display.
        // Portal-backed choosers belong to a separate process.
        let export_row = find::<adw::ActionRow>(root, &|r| {
            r.title() == "Export pipelines to a settings file…"
        })
        .unwrap();
        export_row.emit_by_name::<()>("activated", &[]);
        drain();
        if let Some(chooser) = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::FileChooserDialog>().ok())
            .find(|d| d.is_visible())
        {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("round-trip.ini");
            chooser
                .set_current_folder(Some(&gio::File::for_path(dir.path())))
                .unwrap();
            chooser.set_current_name("round-trip.ini");
            drain();
            chooser.response(gtk::ResponseType::Accept);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
            // The chooser can create an empty destination before the asynchronous
            // GFile replacement finishes. Wait for the exported bytes.
            let expected = crate::pipeline_import::export(&cfg.borrow()).unwrap();
            while std::fs::read(&path).ok().as_deref() != Some(expected.as_bytes())
                && std::time::Instant::now() < until
            {
                drain();
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let exported =
                crate::pipeline_import::from_file(&std::fs::read(&path).unwrap()).unwrap();
            assert!(exported.values().any(|p| p.name == "Night"));
        }
        window.close();
    }
}
