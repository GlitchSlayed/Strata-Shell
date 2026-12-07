//! Ordered, live editing of the same typed effect stages the compositor renders.
use crate::{
    config::{BlurMethod, BlurProfile, BlurTarget, Config},
    pipeline::Stage,
};
use adw::{gtk, prelude::*};
use serde_json::{Value, json};
use std::{cell::RefCell, rc::Rc};

const EFFECTS: &[(&str, &str)] = &[
    ("luminosity", "Luminosity"),
    ("color", "Color blend"),
    ("noise", "Noise"),
    ("derivative", "Derivative"),
    ("pixelize", "Pixelize"),
    ("wave", "Wave"),
    ("refraction", "Liquid Glass"),
    ("corner", "Rounded corners"),
    ("downscale", "Downscale"),
    ("upscale", "Upscale"),
    ("rgb_to_hsl", "RGB to HSL"),
    ("hsl_to_rgb", "HSL to RGB"),
    ("image", "Image overlay"),
    ("dual_kawase_blur", "Dual Kawase blur"),
];
const BLENDS: &[&str] = &[
    "Normal",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "Plus darker",
    "Plus lighter",
    "Color dodge",
    "Color burn",
    "Hard light",
    "Soft light",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
];

#[derive(Clone)]
struct Editor {
    target: Option<BlurTarget>,
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
    list: gtk::glib::WeakRef<gtk::ListBox>,
    add: gtk::glib::WeakRef<gtk::Button>,
}

pub fn folder_controls(config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>) -> adw::PreferencesGroup {
    let folders = adw::PreferencesGroup::builder().title("App Folders")
        .description("Applies while app folder blur is enabled.").build();
    let behind = adw::SwitchRow::builder().title("Blur the grid behind folders")
        .subtitle("Extend the folder filter beyond the dialog edges")
        .active(config.borrow().blur_behind_folders).build();
    {
        let config = config.clone();
        let save = save.clone();
        behind.connect_active_notify(move |row| {
            config.borrow_mut().blur_behind_folders = row.is_active();
            save();
        });
    }
    folders.add(&behind);
    use crate::config::FolderStyle;
    let styles = [FolderStyle::Theme, FolderStyle::Transparent, FolderStyle::Light, FolderStyle::Dark, FolderStyle::Automatic];
    let style = adw::ComboRow::builder().title("Folder dialog style")
        .model(&gtk::StringList::new(&["Shell theme", "Transparent", "Light", "Dark", "Follow appearance"]))
        .selected(styles.iter().position(|style| *style == config.borrow().folder_style).unwrap() as u32).build();
    {
        let config = config.clone();
        let save = save.clone();
        style.connect_selected_notify(move |row| {
            if let Some(&choice) = styles.get(row.selected() as usize) {
                config.borrow_mut().folder_style = choice;
                save();
            }
        });
    }
    folders.add(&style);
    folders
}

pub fn panel_controls(panel_group: &adw::PreferencesGroup, config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>) {
    use crate::config::{PanelProximity, PanelStyle};
    let enabled = config.borrow().override_panel_background;
    let customize = adw::ExpanderRow::builder().title("Customize panel background")
        .subtitle("Apply blur styles, proximity and corner settings to the panel")
        .show_enable_switch(true).enable_expansion(enabled).expanded(enabled).build();
    {
        let config = config.clone();
        let save = save.clone();
        customize.connect_enable_expansion_notify(move |row| {
            config.borrow_mut().override_panel_background = row.enables_expansion();
            save();
        });
    }
    panel_group.add(&customize);
    let styles = [PanelStyle::Theme, PanelStyle::Automatic, PanelStyle::Transparent, PanelStyle::Light,
        PanelStyle::Dark, PanelStyle::Contrasted];
    let style = adw::ComboRow::builder().title("Panel background")
        .subtitle("Choose the fill over the panel blur")
        .model(&gtk::StringList::new(&["Shell theme", "Follow appearance", "Transparent", "Light", "Dark", "Contrasted controls"]))
        .selected(styles.iter().position(|s| *s == config.borrow().panel_style).unwrap() as u32)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        style.connect_selected_notify(move |row| {
            if let Some(&value) = styles.get(row.selected() as usize) {
                config.borrow_mut().panel_style = value;
                save();
            }
        });
    }
    customize.add_row(&style);
    let modes = [PanelProximity::Off, PanelProximity::Background, PanelProximity::Blur];
    let proximity = adw::ComboRow::builder()
        .title("Window proximity")
        .subtitle("Change the panel when a window is within five logical pixels")
        .model(&gtk::StringList::new(&["Off", "Use theme background near windows", "Only blur near windows"]))
        .selected(modes.iter().position(|m| *m == config.borrow().panel_proximity).unwrap() as u32)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        proximity.connect_selected_notify(move |row| {
            if let Some(&mode) = modes.get(row.selected() as usize) {
                config.borrow_mut().panel_proximity = mode;
                save();
            }
        });
    }
    let panel_radius = adw::SpinRow::with_range(0., 150., 1.);
    panel_radius.set_title("Corner radius");
    panel_radius.set_subtitle("Logical pixels, limited to half the panel height");
    panel_radius.set_value(f64::from(config.borrow().panel_corner_radius));
    {
        let config = config.clone();
        let save = save.clone();
        panel_radius.connect_value_notify(move |row| {
            config.borrow_mut().panel_corner_radius = row.value() as u8;
            save();
        });
    }
    customize.add_row(&panel_radius);
    let choices = crate::config::PanelCorners::CHOICES;
    let corners = adw::ComboRow::builder()
        .title("Rounded corners")
        .model(&gtk::StringList::new(&["All", "Top", "Bottom", "None"]))
        .selected(choices.iter().position(|c| *c == config.borrow().panel_corners).unwrap() as u32)
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        corners.connect_selected_notify(move |row| {
            if let Some(&value) = choices.get(row.selected() as usize) {
                config.borrow_mut().panel_corners = value;
                save();
            }
        });
    }
    customize.add_row(&corners);
    customize.add_row(&proximity);
    use crate::config::GradientEdge;
    let edges = [None, Some(GradientEdge::Top), Some(GradientEdge::Bottom)];
    let gradient = adw::ComboRow::builder()
        .title("Gradient away from windows")
        .subtitle("Shade one edge while panel blur is hidden")
        .model(&gtk::StringList::new(&["Off", "Darken top edge", "Darken bottom edge"]))
        .selected(edges.iter().position(|edge| *edge == config.borrow().panel_gradient).unwrap() as u32)
        .build();
    proximity.bind_property("selected", &gradient, "sensitive")
        .transform_to(|_, mode: u32| Some(mode == 2)).sync_create().build();
    {
        let config = config.clone();
        gradient.connect_selected_notify(move |row| {
            if let Some(&edge) = edges.get(row.selected() as usize) {
                config.borrow_mut().panel_gradient = edge;
                save();
            }
        });
    }
    customize.add_row(&gradient);
}

pub fn workspace_corners(config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>) -> adw::PreferencesGroup {
    let workspace_group = adw::PreferencesGroup::builder().title("Overview Workspace").build();
    workspace_group.add(&custom_corner_row("Custom corner radius", 30, config, save, |c| &mut c.workspace_corner_radius));
    workspace_group
}

pub fn popup_corners(config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Popup Corners").build();
    group.add(&custom_corner_row("Quick Settings corner radius", 36, config.clone(), save.clone(), |c| &mut c.quick_settings_corner_radius));
    group.add(&custom_corner_row("Calendar corner radius", 30, config, save, |c| &mut c.calendar_corner_radius));
    group
}

fn custom_corner_row(title: &str, initial: u8, config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>,
    setting: fn(&mut Config) -> &mut Option<u8>) -> adw::ExpanderRow {
    let custom_radius = *setting(&mut config.borrow_mut());
    let customize = adw::ExpanderRow::builder()
        .title(title)
        .subtitle("Use the shell theme’s corners when off")
        .show_enable_switch(true)
        .enable_expansion(custom_radius.is_some())
        .expanded(custom_radius.is_some())
        .build();
    let corners = adw::SpinRow::with_range(0., 150., 1.);
    corners.set_title("Radius in logical pixels");
    corners.set_value(f64::from(custom_radius.unwrap_or(initial)));
    {
        let config = config.clone();
        let save = save.clone();
        let corners = corners.clone();
        customize.connect_enable_expansion_notify(move |row| {
            *setting(&mut config.borrow_mut()) =
                row.enables_expansion().then(|| corners.value() as u8);
            save();
        });
    }
    {
        let config = config.clone();
        let save = save.clone();
        corners.connect_value_notify(move |row| {
            if setting(&mut config.borrow_mut()).is_some() {
                *setting(&mut config.borrow_mut()) = Some(row.value() as u8);
                save();
            }
        });
    }
    customize.add_row(&corners);
    customize
}

pub fn install(
    page: &adw::PreferencesPage,
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
    global_radius: &adw::SpinRow,
) {
    use BlurTarget::*;
    let targets = [
        ("Default pipeline", None),
        ("Top panel", Some(Panel)),
        ("Overview", Some(Overview)),
        ("Quick Settings", Some(QuickSettings)),
        ("Calendar", Some(Calendar)),
        ("Run Command", Some(RunDialog)),
        ("Window menu", Some(WindowMenu)),
        ("Window switcher", Some(Switcher)),
        ("Notification banner", Some(Notification)),
        ("App folder background", Some(AppFolder)),
    ];
    let selector = adw::PreferencesGroup::new();
    let target = adw::ComboRow::builder()
        .title("Apply blur to")
        .model(&gtk::StringList::new(&targets.map(|item| item.0)))
        .build();
    selector.add(&target);
    page.add(&selector);
    let stack = gtk::Stack::new();
    stack.set_vhomogeneous(false);
    let holder = adw::PreferencesGroup::new();
    holder.add(&stack);
    page.add(&holder);
    for (label, target) in targets {
        if target.is_some_and(|t| config.borrow().linked_pipeline(t).is_some()) {
            continue;
        }
        let group = build(config.clone(), save.clone(), target, Some(global_radius));
        stack.add_named(&group, Some(label));
    }
    crate::pipeline_library::install(&selector, &target, &stack, &targets, config, save);
}

pub(crate) fn build(
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
    target: Option<BlurTarget>,
    global_radius: Option<&adw::SpinRow>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Blur Processing")
        .description("Effects run from top to bottom after the background blur.")
        .build();
    let custom = adw::SwitchRow::builder()
        .title("Use a custom pipeline")
        .active(target.is_some_and(|t| config.borrow().blur_profile(t).is_some()))
        .build();
    if target.is_some_and(|t| config.borrow().linked_pipeline(t).is_none()) {
        group.add(&custom);
    }
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("boxed-list");
    group.add(&list);
    let chooser = adw::ComboRow::builder()
        .title("New effect")
        .model(&gtk::StringList::new(
            &EFFECTS
                .iter()
                .map(|(_, n)| *n)
                .chain(["Frosted glass"])
                .collect::<Vec<_>>(),
        ))
        .build();
    let add = button("list-add-symbolic", "Add effect");
    chooser.add_suffix(&add);
    group.add(&chooser);
    let editor = Editor {
        target,
        config,
        save,
        list: list.downgrade(),
        add: add.downgrade(),
    };
    let initial = match target {
        Some(t) => config_for_target(&editor.config.borrow(), t).method,
        None => editor.config.borrow().blur_method,
    };
    let method = adw::ComboRow::builder()
        .title("Blur method")
        .model(&gtk::StringList::new(&["Gaussian", "Dual Kawase"]))
        .selected(u32::from(initial == BlurMethod::DualKawase))
        .build();
    group.add(&method);
    if target.is_some() {
        custom
            .bind_property("active", &method, "sensitive")
            .sync_create()
            .build();
    }
    let edit_method = editor.clone();
    method.connect_selected_notify(move |row| {
        let mut cfg = edit_method.config.borrow_mut();
        let selected = if row.selected() == 1 {
            BlurMethod::DualKawase
        } else {
            BlurMethod::Gaussian
        };
        if let Some(t) = target {
            let Some(p) = cfg.edit_blur_profile(t) else {
                return;
            };
            p.method = selected;
        } else {
            cfg.blur_method = selected;
        }
        drop(cfg);
        (edit_method.save)();
    });
    if let Some(target) = target {
        let (min, max) = initial.radius_bounds();
        let radius = adw::SpinRow::with_range(min as f64, max as f64, 1.);
        bind_radius(&method, &radius);
        radius.set_title("Blur radius");
        let opacity = adw::SpinRow::with_range(0., 100., 1.);
        opacity.set_title("Background opacity (%)");
        let current = config_for_target(&editor.config.borrow(), target);
        radius.set_value(current.radius as f64);
        opacity.set_value((current.opacity as f64 * 100. / 255.).round());
        for (row, is_radius) in [(&radius, true), (&opacity, false)] {
            group.add(row);
            custom
                .bind_property("active", row, "sensitive")
                .sync_create()
                .build();
            let editor = editor.clone();
            row.connect_value_notify(move |r| {
                let mut cfg = editor.config.borrow_mut();
                if let Some(p) = cfg.edit_blur_profile(target) {
                    if is_radius {
                        p.radius = r.value() as f32;
                    } else {
                        p.opacity = (r.value() * 255. / 100.).round() as u8;
                    }
                    drop(cfg);
                    (editor.save)();
                }
            });
        }
        custom
            .bind_property("active", &chooser, "sensitive")
            .sync_create()
            .build();
        let editor = editor.clone();
        let remembered = RefCell::new(None);
        let method = method.clone();
        custom.connect_active_notify(move |s| {
            let mut cfg = editor.config.borrow_mut();
            if s.is_active() {
                let profile = remembered
                    .take()
                    .unwrap_or_else(|| config_for_target(&cfg, target));
                cfg.blur_profiles.insert(target, profile.clone());
                drop(cfg);
                method.set_selected(u32::from(profile.method == BlurMethod::DualKawase));
                radius.set_value(profile.radius as f64);
                opacity.set_value((profile.opacity as f64 * 100. / 255.).round());
            } else {
                *remembered.borrow_mut() = cfg.blur_profiles.remove(&target);
                drop(cfg);
            }
            (editor.save)();
            editor.refresh();
        });
    }
    if target.is_none()
        && let Some(radius) = global_radius
    {
        bind_radius(&method, radius);
    }
    editor.refresh();
    let choice = chooser.downgrade();
    add.connect_clicked(move |_| {
        let Some(row) = choice.upgrade() else { return };
        let stage = if let Some(&(kind, _)) = EFFECTS.get(row.selected() as usize) {
            serde_json::from_value(json!({"type":kind,"params":{}})).expect("registered stage")
        } else {
            Stage::Refraction(crate::pipeline::Refraction {
                blur_radius: 24.,
                corner_radius: 22.,
                refraction_style: 0.6,
                ..Default::default()
            })
        };
        let mut cfg = editor.config.borrow_mut();
        if let Some(stages) = editor.stages_mut(&mut cfg).filter(|s| s.len() < 32) {
            stages.push(stage);
            drop(cfg);
            (editor.save)();
            editor.refresh();
        }
    });
    group
}

fn bind_radius(method: &adw::ComboRow, radius: &adw::SpinRow) {
    let radius = radius.clone();
    method.connect_selected_notify(move |row| {
        let method = if row.selected() == 1 {
            BlurMethod::DualKawase
        } else {
            BlurMethod::Gaussian
        };
        let (min, max) = method.radius_bounds();
        let value = radius.value().clamp(min as f64, max as f64);
        radius.adjustment().set_lower(min as f64);
        radius.adjustment().set_upper(max as f64);
        radius.set_value(value);
    });
}

pub(crate) fn config_for_target(cfg: &Config, target: BlurTarget) -> BlurProfile {
    cfg.blur_profile(target)
        .cloned()
        .unwrap_or_else(|| BlurProfile {
            method: cfg.blur_method,
            radius: cfg.blur_radius,
            effects: cfg.effects.clone(),
            ..Default::default()
        })
}

fn button(icon: &str, label: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_valign(gtk::Align::Center);
    b.set_tooltip_text(Some(label));
    b.add_css_class("flat");
    b
}

impl Editor {
    fn stages_mut<'a>(&self, cfg: &'a mut Config) -> Option<&'a mut Vec<Stage>> {
        match self.target {
            Some(t) => cfg.edit_blur_profile(t).map(|p| &mut p.effects),
            None => Some(&mut cfg.effects),
        }
    }
    fn refresh(&self) {
        let Some(list) = self.list.upgrade() else {
            return;
        };
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        let cfg = self.config.borrow();
        let stages: &[Stage] = match self.target {
            Some(t) => cfg.blur_profile(t).map_or(&[], |p| p.effects.as_slice()),
            None => &cfg.effects,
        };
        if let Some(add) = self.add.upgrade() {
            add.set_sensitive(stages.len() < 32);
        }
        list.set_visible(!stages.is_empty());
        for (index, stage) in stages.iter().enumerate() {
            let value = serde_json::to_value(stage).expect("serializable stage");
            let kind = value["type"].as_str().unwrap();
            let name = EFFECTS
                .iter()
                .find(|(id, _)| *id == kind)
                .expect("registered stage")
                .1;
            let row = adw::ExpanderRow::builder().title(name).build();
            for (icon, label, offset, available) in [
                ("go-up-symbolic", "Move earlier", -1, index > 0),
                (
                    "go-down-symbolic",
                    "Move later",
                    1,
                    index + 1 < stages.len(),
                ),
                ("edit-delete-symbolic", "Remove effect", 0, true),
            ] {
                let control = button(icon, label);
                control.set_sensitive(available);
                let editor = self.clone();
                control.connect_clicked(move |_| {
                    let mut config = editor.config.borrow_mut();
                    let Some(stages) = editor.stages_mut(&mut config) else {
                        return;
                    };
                    if stages.get(index).is_none() {
                        return;
                    }
                    if offset == 0 {
                        stages.remove(index);
                    } else if let Some(target) = index
                        .checked_add_signed(offset)
                        .filter(|&i| i < stages.len())
                    {
                        stages.swap(index, target);
                    }
                    drop(config);
                    (editor.save)();
                    editor.refresh();
                });
                row.add_suffix(&control);
            }
            if kind == "refraction" {
                for (label, fields) in [
                    (
                        "Refraction",
                        &[
                            "strength",
                            "refraction_style",
                            "edge_size",
                            "falloff",
                            "reach",
                            "blur_radius",
                            "backdrop_zoom",
                            "rgb_fringing",
                            "texture_repeat",
                        ][..],
                    ),
                    (
                        "Shape",
                        &[
                            "corner_radius",
                            "corners_top",
                            "corners_bottom",
                            "rim_width",
                        ],
                    ),
                    (
                        "Light and shadow",
                        &[
                            "gloss",
                            "specular_strength",
                            "fresnel_angle",
                            "fresnel_width",
                            "fresnel_two_sided",
                            "edge_shadow",
                            "edge_glow",
                            "shadow",
                        ],
                    ),
                    (
                        "Tint and opacity",
                        &["tint_color", "tint", "opacity_factor"],
                    ),
                ] {
                    let group = adw::ExpanderRow::builder().title(label).build();
                    for key in fields {
                        self.parameter(&group, index, kind, key, &value["params"][key]);
                    }
                    row.add_row(&group);
                }
            } else {
                for (key, value) in value["params"].as_object().unwrap() {
                    self.parameter(&row, index, kind, key, value);
                }
            }
            list.append(&row);
        }
    }
    fn change(&self, index: usize, kind: &str, key: &str, value: Value) {
        let mut config = self.config.borrow_mut();
        let Some(stage) = self.stages_mut(&mut config).and_then(|s| s.get_mut(index)) else {
            return;
        };
        let mut encoded = serde_json::to_value(&*stage).expect("serializable stage");
        if encoded["type"] != kind {
            return;
        }
        encoded["params"][key] = value;
        if let Ok(mut next) = serde_json::from_value::<Stage>(encoded) {
            next.normalize();
            *stage = next;
            drop(config);
            (self.save)();
        }
    }
    fn parameter(
        &self,
        row: &adw::ExpanderRow,
        index: usize,
        kind: &str,
        key: &str,
        value: &Value,
    ) {
        let editor = self.clone();
        let kawase = kind == "dual_kawase_blur";
        let (kind, field) = (kind.to_owned(), key.to_owned());
        let save = move |value| editor.change(index, &kind, &field, value);
        let choices: &[&str] = match key {
            "downsampling_mode" => &["Box average", "Triangular", "Center sample"],
            "texture_repeat" => &["Clamp to edge", "Mirror repeat"],
            "operation" => &["One-step derivative", "Two-step derivative", "Laplacian"],
            "blend_mode" => BLENDS,
            "image_mode" => &["Tile", "Stretch to monitor", "Fit monitor width"],
            _ => &[],
        };
        if !choices.is_empty() {
            let title = match key {
                "texture_repeat" => "Texture edges",
                "operation" => "Operation",
                "blend_mode" => "Blend mode",
                "image_mode" => "Image placement",
                _ => "Sampling",
            };
            let combo = adw::ComboRow::builder()
                .title(title)
                .model(&gtk::StringList::new(choices))
                .selected(value.as_u64().unwrap() as u32)
                .build();
            combo.connect_selected_notify(move |r| save(json!(r.selected())));
            row.add_row(&combo);
        } else if key == "image_path" {
            let file_row = adw::ActionRow::builder()
                .title("Overlay image")
                .subtitle(
                    value
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Choose an image"),
                )
                .build();
            file_row.set_use_markup(false);
            let choose = button("document-open-symbolic", "Choose an image");
            file_row.add_suffix(&choose);
            file_row.set_activatable_widget(Some(&choose));
            let weak_row = file_row.downgrade();
            let save = Rc::new(save);
            choose.connect_clicked(move |b| {
                let window = b.root().and_downcast::<gtk::Window>();
                let dialog = gtk::FileChooserNative::new(
                    Some("Choose an overlay image"),
                    window.as_ref(),
                    gtk::FileChooserAction::Open,
                    Some("Open"),
                    Some("Cancel"),
                );
                let filter = gtk::FileFilter::new();
                filter.set_name(Some("Images"));
                filter.add_pixbuf_formats();
                dialog.add_filter(&filter);
                let weak_row = weak_row.clone();
                let save = save.clone();
                gtk::glib::MainContext::default().spawn_local(async move {
                    if dialog.run_future().await == gtk::ResponseType::Accept
                        && let Some(path) = dialog.file().and_then(|f| f.path())
                        && let Some(path) = path.to_str()
                        && let Some(row) = weak_row.upgrade()
                    {
                        row.set_subtitle(path);
                        save(json!(path));
                    }
                    dialog.destroy();
                });
            });
            row.add_row(&file_row);
        } else if value.is_boolean() {
            let toggle = adw::SwitchRow::builder()
                .title(match key {
                    "flow_animation_enabled" => "Animate flow",
                    "straight_corners" => "Use straight corners",
                    "corners_top" => "Round top corners",
                    "corners_bottom" => "Round bottom corners",
                    "fresnel_two_sided" => "Two-sided Fresnel highlights",
                    _ => key,
                })
                .active(value.as_bool().unwrap())
                .build();
            toggle.connect_active_notify(move |r| save(json!(r.is_active())));
            row.add_row(&toggle);
        } else if key == "color" || key == "tint_color" {
            let rgba: [f32; 4] = serde_json::from_value(value.clone()).unwrap();
            let chooser = gtk::ColorButton::with_rgba(&gtk::gdk::RGBA::new(
                rgba[0], rgba[1], rgba[2], rgba[3],
            ));
            chooser.set_use_alpha(true);
            chooser.set_valign(gtk::Align::Center);
            chooser.connect_color_set(move |r| {
                let c = r.rgba();
                save(json!([c.red(), c.green(), c.blue(), c.alpha()]));
            });
            let entry = adw::ActionRow::builder()
                .title(if key == "color" {
                    "Blend color"
                } else {
                    "Glass tint color"
                })
                .build();
            entry.add_suffix(&chooser);
            entry.set_activatable_widget(Some(&chooser));
            row.add_row(&entry);
        } else {
            let (title, min, max, step) = match key {
                "blend" => ("Blend amount", 0., 1., 0.01),
                "radius" => ("Corner radius", 0., 1000., 0.5),
                "strength" => ("Refraction strength", 0., 1., 0.01),
                "blur_radius" => ("Glass blur radius", 0., 48., 0.01),
                "edge_size" => ("Edge size", 1., 500., 0.01),
                "falloff" => ("Refraction falloff", 0.25, 20., 0.01),
                "refraction_style" => ("Snell refraction mix", 0., 1., 0.01),
                "unscaled_radius" => ("Blur stage radius", 0., 200., 0.5),
                "corner_radius" if kawase => ("Corner radius", 0., 1000., 0.5),
                "corner_radius" => ("Glass corner radius", 0., 200., 0.01),
                "rim_width" => ("Rim width", 1., 6.5, 0.01),
                "reach" => ("Refraction reach", 0., 500., 0.01),
                "rgb_fringing" => ("Chromatic fringing", 0., 1., 0.01),
                "gloss" => ("Gloss", 0., 1., 0.01),
                "fresnel_angle" => ("Fresnel angle (degrees)", -180., 180., 0.01),
                "fresnel_width" => ("Fresnel width", 0.5, 6., 0.01),
                "specular_strength" => ("Specular highlight", 0., 1., 0.01),
                "edge_shadow" => ("Edge shadow", 0., 1., 0.01),
                "edge_glow" => ("Edge glow", 0., 1., 0.01),
                "tint" => ("Tint amount", 0., 1., 0.01),
                "backdrop_zoom" => ("Backdrop zoom", 0.1, 4., 0.01),
                "shadow" => ("Shadow", 0., 1., 0.01),
                "frequency" => ("Frequency", 0., 100., 0.1),
                "amplitude" => ("Amplitude", 0., 100., 0.1),
                "octaves" => ("Wave octaves", 0., 6., 1.),
                "vapor_octaves" => ("Vapor octaves", 0., 6., 1.),
                "vapor_speed" => ("Vapor speed", 0., 5., 0.05),
                "zoom" => ("Zoom", 0.5, 2., 0.01),
                "grain" => ("Grain", 0., 100., 0.1),
                "dispersion" => ("Color dispersion", 0., 100., 0.1),
                "saturation" => ("Saturation", 0., 2., 0.01),
                "brightness" if kawase => ("Brightness", 0., 1., 0.01),
                "brightness" => ("Brightness", 0., 2., 0.01),
                "flow_speed_factor" => ("Flow speed", 0., 5., 0.05),
                "resize_duration" => ("Resize duration (ms)", 0., 10000., 1.),
                "factor" | "divider" => ("Scale factor", 1., 50., 1.),
                "noise" => ("Noise strength", 0., 1., 0.01),
                "lightness" => ("Lightness", 0., 2., 0.01),
                "brightness_shift" => ("Brightness shift", -1., 1., 0.01),
                "brightness_multiplicator" => ("Brightness", 0., 2., 0.01),
                "contrast" => ("Contrast", 0., 2., 0.01),
                "contrast_center" => ("Contrast center", 0., 1., 0.01),
                "saturation_multiplicator" => ("Saturation", 0., 2., 0.01),
                "opacity_factor" => ("Opacity", 0., 1., 0.01),
                _ => return,
            };
            let control = adw::SpinRow::with_range(min, max, step);
            control.set_title(title);
            control.set_digits(if step == 1. { 0 } else { 2 });
            control.set_value(value.as_f64().unwrap());
            control.connect_value_notify(move |r| {
                save(if step == 1. {
                    json!(r.value() as i32)
                } else {
                    json!(r.value())
                })
            });
            row.add_row(&control);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn descendants(parent: &gtk::Widget) -> Vec<gtk::Widget> {
        let mut widgets = Vec::new();
        let mut child = parent.first_child();
        while let Some(widget) = child {
            widgets.extend(descendants(&widget));
            child = widget.next_sibling();
            widgets.push(widget);
        }
        widgets
    }
    #[test]
    #[ignore = "requires a GTK display"]
    fn folder_controls_save_styles_and_blur_extent_separately() {
        adw::init().unwrap();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let saves = Rc::new(std::cell::Cell::new(0));
        let count = saves.clone();
        let group = folder_controls(cfg.clone(), Rc::new(move || count.set(count.get() + 1)));
        let widgets = descendants(group.upcast_ref());
        let style = widgets.iter().find_map(|w| w.downcast_ref::<adw::ComboRow>()).unwrap();
        let extent = widgets.iter().find_map(|w| w.downcast_ref::<adw::SwitchRow>()).unwrap();
        assert_eq!(style.selected(), 0);
        assert!(extent.is_active());
        style.set_selected(4);
        extent.set_active(false);
        assert_eq!(saves.get(), 2);
        assert_eq!(cfg.borrow().folder_style, crate::config::FolderStyle::Automatic);
        assert!(!cfg.borrow().blur_behind_folders);
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn panel_corner_editor_preserves_radius_when_rounding_is_disabled() {
        adw::init().unwrap();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let group = adw::PreferencesGroup::new();
        panel_controls(&group, cfg.clone(), Rc::new(|| {}));
        let widgets = descendants(group.upcast_ref());
        let radius = widgets.iter().find_map(|w| w.downcast_ref::<adw::SpinRow>()).unwrap();
        let combo = |title| widgets.iter().filter_map(|w| w.downcast_ref::<adw::ComboRow>())
            .find(|row| row.title() == title).unwrap();
        let style = combo("Panel background");
        assert_eq!(style.selected(), 0);
        style.set_selected(5);
        assert_eq!(cfg.borrow().panel_style, crate::config::PanelStyle::Contrasted);
        let customize = widgets.iter().find_map(|w| w.downcast_ref::<adw::ExpanderRow>()).unwrap();
        customize.set_enable_expansion(false);
        assert!(!cfg.borrow().override_panel_background);
        assert_eq!(cfg.borrow().panel_style, crate::config::PanelStyle::Contrasted);
        customize.set_enable_expansion(true);
        let corners = combo("Rounded corners");
        let proximity = combo("Window proximity");
        let gradient = combo("Gradient away from windows");
        assert!(!gradient.is_sensitive());
        assert_eq!(proximity.selected(), 0);
        proximity.set_selected(2);
        assert_eq!(cfg.borrow().panel_proximity, crate::config::PanelProximity::Blur);
        assert!(gradient.is_sensitive());
        gradient.set_selected(2);
        assert_eq!(cfg.borrow().panel_gradient, Some(crate::config::GradientEdge::Bottom));
        proximity.set_selected(1);
        assert!(!gradient.is_sensitive());
        assert_eq!(gradient.selected(), 2);
        assert_eq!(cfg.borrow().panel_proximity, crate::config::PanelProximity::Background);
        assert_eq!(radius.value(), 0.);
        radius.set_value(47.);
        for (i, expected) in crate::config::PanelCorners::CHOICES.into_iter().enumerate().rev() {
            corners.set_selected(i as u32);
            assert_eq!(cfg.borrow().panel_corners, expected);
            assert_eq!(cfg.borrow().panel_corner_radius, 47);
        }
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn workspace_corner_editor_restores_theme_and_custom_values() {
        adw::init().unwrap();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let group = workspace_corners(cfg.clone(), Rc::new(|| {}));
        let widgets = descendants(group.upcast_ref());
        let toggle = widgets.iter().find_map(|w| w.downcast_ref::<adw::ExpanderRow>()).unwrap();
        let radius = widgets.iter().find_map(|w| w.downcast_ref::<adw::SpinRow>()).unwrap();
        assert!(!toggle.enables_expansion());
        toggle.set_enable_expansion(true);
        assert_eq!(cfg.borrow().workspace_corner_radius, Some(30));
        radius.set_value(0.);
        assert_eq!(cfg.borrow().workspace_corner_radius, Some(0));
        radius.set_value(150.);
        toggle.set_enable_expansion(false);
        assert_eq!(cfg.borrow().workspace_corner_radius, None);
        toggle.set_enable_expansion(true);
        assert_eq!(cfg.borrow().workspace_corner_radius, Some(150));
        let reopened = workspace_corners(cfg, Rc::new(|| {}));
        assert!(descendants(reopened.upcast_ref()).iter().any(|w|
            w.downcast_ref::<adw::SpinRow>().is_some_and(|r| r.value() == 150.)));
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn popup_corner_overrides_are_independent() {
        adw::init().unwrap();
        let config = Rc::new(RefCell::new(Config::default()));
        let group = popup_corners(config.clone(), Rc::new(|| {}));
        let widgets = descendants(group.upcast_ref());
        let row = |title: &str| widgets.iter().filter_map(|w| w.downcast_ref::<adw::ExpanderRow>())
            .find(|r| r.title() == title).unwrap();
        let quick = row("Quick Settings corner radius");
        let calendar = row("Calendar corner radius");
        quick.set_enable_expansion(true);
        assert_eq!(config.borrow().quick_settings_corner_radius, Some(36));
        assert_eq!(config.borrow().calendar_corner_radius, None);
        calendar.set_enable_expansion(true);
        quick.set_enable_expansion(false);
        assert_eq!(config.borrow().quick_settings_corner_radius, None);
        assert_eq!(config.borrow().calendar_corner_radius, Some(30));
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn calendar_editor_adds_reorders_and_restores_component_effects() {
        adw::init().unwrap();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let group = build(
            cfg.clone(),
            Rc::new(|| {}),
            Some(BlurTarget::Calendar),
            None,
        );
        let widgets = || descendants(group.upcast_ref());
        let custom = widgets()
            .into_iter()
            .find_map(|w| w.downcast::<adw::SwitchRow>().ok())
            .unwrap();
        custom.set_active(true);
        let method = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ComboRow>().ok())
            .find(|w| w.title() == "Blur method")
            .unwrap();
        let radius = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::SpinRow>().ok())
            .find(|w| w.title() == "Blur radius")
            .unwrap();
        method.set_selected(1);
        radius.set_value(180.);
        assert_eq!(
            cfg.borrow().blur_profiles[&BlurTarget::Calendar].radius,
            180.
        );
        method.set_selected(0);
        assert_eq!(radius.value(), 24.);
        assert_eq!(
            cfg.borrow().blur_profiles[&BlurTarget::Calendar].radius,
            24.
        );
        let new_effect = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ComboRow>().ok())
            .find(|w| w.title() == "New effect")
            .unwrap();
        let action = |name: &str| {
            widgets()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Button>().ok())
                .find(|b| b.tooltip_text().as_deref() == Some(name) && b.is_sensitive())
                .unwrap()
        };
        for kind in ["pixelize", "noise"] {
            new_effect.set_selected(EFFECTS.iter().position(|(id, _)| *id == kind).unwrap() as u32);
            action("Add effect").emit_clicked();
        }
        let factor = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::SpinRow>().ok())
            .find(|w| w.title() == "Scale factor")
            .unwrap();
        factor.set_value(19.);
        action("Move earlier").emit_clicked();
        let profile = cfg.borrow().blur_profiles[&BlurTarget::Calendar].clone();
        assert!(
            matches!(&profile.effects[..], [Stage::Noise(_),Stage::Pixelize(p)] if p.factor==19)
        );
        assert!(cfg.borrow().effects.is_empty());
        custom.set_active(false);
        assert!(
            !cfg.borrow()
                .blur_profiles
                .contains_key(&BlurTarget::Calendar)
        );
        custom.set_active(true);
        assert_eq!(cfg.borrow().blur_profiles[&BlurTarget::Calendar], profile);
        action("Remove effect").emit_clicked();
        assert_eq!(
            cfg.borrow().blur_profiles[&BlurTarget::Calendar]
                .effects
                .len(),
            1
        );
        new_effect.set_selected(EFFECTS.len() as u32);
        action("Add effect").emit_clicked();
        let glass_radius = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::SpinRow>().ok())
            .find(|w| w.title() == "Glass blur radius")
            .unwrap();
        assert_eq!(glass_radius.value(), 24.);
        glass_radius.set_value(36.);
        let two_sided = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::SwitchRow>().ok())
            .find(|w| w.title() == "Two-sided Fresnel highlights")
            .unwrap();
        two_sided.set_active(false);
        assert!(
            matches!(cfg.borrow().blur_profiles[&BlurTarget::Calendar].effects.last(), Some(Stage::Refraction(p)) if p.blur_radius==36. && !p.fresnel_two_sided)
        );
        new_effect.set_selected(EFFECTS.iter().position(|(id, _)| *id == "image").unwrap() as u32);
        action("Add effect").emit_clicked();
        let placement = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ComboRow>().ok())
            .find(|w| w.title() == "Image placement")
            .unwrap();
        placement.set_selected(2);
        assert!(
            matches!(cfg.borrow().blur_profiles[&BlurTarget::Calendar].effects.last(), Some(Stage::Image(p)) if p.image_mode == 2)
        );
        new_effect.set_selected(
            EFFECTS
                .iter()
                .position(|(id, _)| *id == "dual_kawase_blur")
                .unwrap() as u32,
        );
        action("Add effect").emit_clicked();
        let stage_radius = widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::SpinRow>().ok())
            .find(|w| w.title() == "Blur stage radius")
            .unwrap();
        assert_eq!(stage_radius.value(), 30.);
        stage_radius.set_value(117.);
        assert!(
            matches!(cfg.borrow().blur_profiles[&BlurTarget::Calendar].effects.last(),
            Some(Stage::DualKawaseBlur(p)) if p.unscaled_radius==117. && p.brightness==0.6)
        );
    }
}
