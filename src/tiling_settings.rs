use crate::{
    config::Config,
    tiling_layout::{Layout, Modifier, Options, Tile},
};
use adw::{gtk, prelude::*};
use std::{cell::RefCell, rc::Rc};
type Model = Rc<RefCell<Config>>;
type Save = Rc<dyn Fn()>;
fn names(layouts: &[Layout]) -> gtk::StringList {
    gtk::StringList::new(&layouts.iter().map(|l| l.id.as_str()).collect::<Vec<_>>())
}
pub fn page(config: Model, save: Save) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Window Tiling")
        .icon_name("view-grid-symbolic")
        .build();
    let layouts = adw::PreferencesGroup::builder().title("Layouts").build();
    page.add(&layouts);
    let combo = adw::ComboRow::builder()
        .title("Default layout")
        .model(&names(&config.borrow().tiling.layouts))
        .selected(config.borrow().tiling.selected as u32)
        .build();
    layouts.add(&combo);
    let preview = gtk::DrawingArea::builder()
        .height_request(144)
        .margin_top(8)
        .margin_bottom(8)
        .build();
    layouts.add(&preview);
    let model = config.clone();
    preview.set_draw_func(move |_, cr, w, h| {
        let cfg = model.borrow();
        let o = &cfg.tiling;
        let Some(layout) = o.layouts.get(o.selected) else {
            return;
        };
        for tile in &layout.tiles {
            let r = tile.area(crate::tiling_layout::Area::from_size((w, h).into()), 6, 4);
            cr.set_source_rgb(0.55, 0.55, 0.55);
            cr.rectangle(
                r.loc.x as f64,
                r.loc.y as f64,
                r.size.w as f64,
                r.size.h as f64,
            );
            let _ = cr.fill();
        }
    });
    let model = config.clone();
    let write = save.clone();
    let area = preview.clone();
    combo.connect_selected_notify(move |row| {
        let id = row.selected() as usize;
        if id < model.borrow().tiling.layouts.len() {
            model.borrow_mut().tiling.selected = id;
            write();
            area.queue_draw();
        }
    });
    let edit = crate::settings_widgets::navigation_row("Edit layouts…");
    layouts.add(&edit);
    let cfg = config.clone();
    let write = save.clone();
    edit.connect_activated(move |row| {
        let Some(parent) = row.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let text = gtk::TextView::builder()
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .build();
        text.buffer()
            .set_text(&serde_json::to_string_pretty(&cfg.borrow().tiling.layouts).unwrap());
        let scroll = gtk::ScrolledWindow::builder()
            .child(&text)
            .min_content_height(200)
            .min_content_width(320)
            .build();
        let status = gtk::Label::builder().wrap(true).build();
        status.add_css_class("error");
        content.append(&scroll);
        content.append(&status);
        let dialog = adw::MessageDialog::builder()
            .transient_for(&parent)
            .modal(true)
            .heading("Edit layouts")
            .body("Select a tile to split it. Drag a divider to resize adjacent tiles.")
            .extra_child(&content)
            .build();
        let tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.prepend(&tools);
        let tile_number = gtk::SpinButton::with_range(1., 128., 1.);
        tile_number.set_tooltip_text(Some("Tile number"));
        tools.append(&tile_number);
        content.prepend(&edit_canvas(
            &text,
            &tile_number,
            cfg.borrow().tiling.selected,
        ));
        content.append(&file_buttons(&parent, &text, &status));
        for (label, vertical) in [("Split horizontally", false), ("Split vertically", true)] {
            let button = gtk::Button::with_label(label);
            tools.append(&button);
            let text = text.clone();
            let index = cfg.borrow().tiling.selected;
            let number = tile_number.clone();
            let status = status.clone();
            button.connect_clicked(move |_| {
                let buf = text.buffer();
                let raw = buf.text(&buf.start_iter(), &buf.end_iter(), false);
                let result = (|| -> Result<_, String> {
                    let mut layouts: Vec<Layout> =
                        serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                    let l = layouts.get_mut(index).ok_or("Selected layout is missing")?;
                    let group = l
                        .tiles
                        .iter()
                        .flat_map(|t| t.groups.iter())
                        .copied()
                        .max()
                        .unwrap_or(0)
                        .saturating_add(1);
                    let i = number.value_as_int() as usize - 1;
                    let t = l.tiles.get_mut(i).ok_or("Choose an existing tile number")?;
                    let mut other: Tile = t.clone();
                    if vertical {
                        t.width *= 0.5;
                        other.width = t.width;
                        other.x += t.width;
                    } else {
                        t.height *= 0.5;
                        other.height = t.height;
                        other.y += t.height;
                    }
                    t.groups.push(group);
                    other.groups.push(group);
                    l.tiles.insert(i + 1, other);
                    Ok(layouts)
                })();
                match result {
                    Ok(l) => {
                        buf.set_text(&serde_json::to_string_pretty(&l).unwrap());
                        status.set_label("");
                    }
                    Err(e) => status.set_label(&e),
                }
            });
        }
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("save", "Save Layouts");
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let cfg = cfg.clone();
        let write = write.clone();
        let combo = combo.clone();
        let preview = preview.clone();
        // Validate live so an invalid document stays open with the user's edits intact.
        let check = {
            let dialog = dialog.downgrade();
            let status = status.clone();
            move |buf: &gtk::TextBuffer| {
                let raw = buf.text(&buf.start_iter(), &buf.end_iter(), false);
                let valid = serde_json::from_str::<Vec<Layout>>(&raw)
                    .map_err(|e| e.to_string())
                    .and_then(|layouts| {
                        Options {
                            layouts,
                            ..Default::default()
                        }
                        .validate()
                    });
                if let Some(d) = dialog.upgrade() {
                    d.set_response_enabled("save", valid.is_ok());
                }
                status.set_label(&valid.err().unwrap_or_default());
            }
        };
        text.buffer().connect_changed(check);
        dialog.connect_response(Some("save"), move |_, _| {
            let b = text.buffer();
            let raw = b.text(&b.start_iter(), &b.end_iter(), false);
            if let Ok(layouts) = serde_json::from_str::<Vec<Layout>>(&raw) {
                let list = names(&layouts);
                let id = {
                    let mut m = cfg.borrow_mut();
                    let opt = &mut m.tiling;
                    opt.selected = opt.selected.min(layouts.len() - 1);
                    opt.layouts = layouts;
                    opt.selected
                };
                write();
                combo.set_model(Some(&list));
                combo.set_selected(id as u32);
                preview.queue_draw();
            }
        });
        dialog.present();
    });
    let drag = adw::PreferencesGroup::builder()
        .title("Drag to tile")
        .build();
    page.add(&drag);
    let mouse = adw::PreferencesGroup::builder()
        .title("Snap Assistant and screen edges")
        .build();
    page.add(&mouse);
    let windows = adw::PreferencesGroup::builder()
        .title("Window behavior")
        .build();
    page.add(&windows);
    type Flag = fn(&mut Options) -> &mut bool;
    let flags: [(_, _, Flag); 26] = [
        (&drag, "Suggest windows for remaining tiles", |o| {
            &mut o.suggest_layout
        }),
        (&mouse, "Suggest windows after using Snap Assistant", |o| {
            &mut o.suggest_snap
        }),
        (&mouse, "Suggest windows after edge tiling", |o| {
            &mut o.suggest_edges
        }),
        (
            &windows,
            "Include tiled groups in the window switcher",
            |o| &mut o.group_switcher,
        ),
        (
            &windows,
            "Raise the group on the current monitor only",
            |o| &mut o.raise_current_monitor,
        ),
        (&mouse, "Blur the Snap Assistant", |o| &mut o.snap_blur),
        (&drag, "Blur the selected tile", |o| &mut o.preview_blur),
        (&windows, "Outline the focused window", |o| &mut o.border),
        (&windows, "Rounded window outline", |o| &mut o.round_border),
        (&windows, "Use a custom outline color", |o| {
            &mut o.custom_border
        }),
        (&layouts, "Show layout indicator in the panel", |o| {
            &mut o.indicator
        }),
        (&windows, "Show tiling actions in the window menu", |o| {
            &mut o.menu
        }),
        (&drag, "Show the layout while dragging", |o| &mut o.enabled),
        (&drag, "Span multiple tiles", |o| &mut o.span),
        (&layouts, "Use the same layout on all workspaces", |o| {
            &mut o.sync_workspaces
        }),
        (&mouse, "Show Snap Assistant at the top edge", |o| {
            &mut o.snap
        }),
        (&mouse, "Use the layout selected in Snap Assistant", |o| {
            &mut o.snap_sync
        }),
        (&mouse, "Tile at screen edges", |o| &mut o.edges),
        (&mouse, "Maximize at the top edge", |o| &mut o.top_maximize),
        (&windows, "Restore window size when dragged out", |o| {
            &mut o.restore
        }),
        (&windows, "Tile new windows automatically", |o| {
            &mut o.auto_tile
        }),
        (&windows, "Raise tiled windows together", |o| {
            &mut o.raise_together
        }),
        (&windows, "Enable tiling keyboard shortcuts", |o| {
            &mut o.keys
        }),
        (&windows, "Wrap directional focus", |o| &mut o.wrap_focus),
        (&windows, "Focus tiled windows only", |o| &mut o.focus_tiled),
        (&windows, "Resize adjacent tiled windows together", |o| {
            &mut o.resize_together
        }),
    ];
    for (group, title, field) in flags {
        let row = adw::SwitchRow::builder()
            .title(title)
            .active(*field(&mut config.borrow_mut().tiling))
            .build();
        group.add(&row);
        let cfg = config.clone();
        let write = save.clone();
        row.connect_active_notify(move |r| {
            *field(&mut cfg.borrow_mut().tiling) = r.is_active();
            write();
        });
    }
    type Number = fn(&mut Options) -> &mut i32;
    let numbers: [(_, _, i32, i32, Number); 8] = [
        (&windows, "Window outline width (px)", 1, 12, |o| {
            &mut o.border_width
        }),
        (&mouse, "Snap Assistant animation (ms)", 0, 1000, |o| {
            &mut o.snap_time
        }),
        (&drag, "Tile preview animation (ms)", 0, 1000, |o| {
            &mut o.preview_time
        }),
        (&layouts, "Inner gap (px)", 0, 128, |o| &mut o.inner),
        (&layouts, "Outer gap (px)", 0, 128, |o| &mut o.outer),
        (&mouse, "Snap Assistant threshold (px)", 0, 256, |o| {
            &mut o.threshold
        }),
        (&mouse, "Edge activation distance (px)", 1, 128, |o| {
            &mut o.edge_offset
        }),
        (&mouse, "Corner activation height (%)", 1, 50, |o| {
            &mut o.quarter
        }),
    ];
    for (group, title, min, max, field) in numbers {
        let r = adw::SpinRow::with_range(min as f64, max as f64, 1.);
        r.set_title(title);
        r.set_value(*field(&mut config.borrow_mut().tiling) as f64);
        group.add(&r);
        let cfg = config.clone();
        let write = save.clone();
        r.connect_value_notify(move |r| {
            *field(&mut cfg.borrow_mut().tiling) = r.value() as i32;
            write();
        });
    }
    let rgb = config.borrow().tiling.border_color.map(|c| c as f32 / 255.);
    let picker = gtk::ColorButton::with_rgba(&gtk::gdk::RGBA::new(rgb[0], rgb[1], rgb[2], 1.));
    picker.set_title("Choose a window outline color");
    picker.set_use_alpha(false);
    picker.set_valign(gtk::Align::Center);
    let row = adw::ActionRow::builder()
        .title("Window outline color")
        .build();
    row.add_suffix(&picker);
    windows.add(&row);
    let cfg = config.clone();
    let write = save.clone();
    picker.connect_color_set(move |button| {
        let c = button.rgba();
        cfg.borrow_mut().tiling.border_color =
            [c.red(), c.green(), c.blue()].map(|v| (v * 255.).round() as u8);
        write();
    });
    let rows = crate::sanket_settings::Rows { config, save };
    use crate::tiling_layout::EdgeMode;
    rows.choice(
        &mouse,
        "Edge tiling mode",
        &[
            ("Halves and quarters", EdgeMode::Default),
            ("Layout columns", EdgeMode::Adaptive),
            ("Individual tiles", EdgeMode::Granular),
        ],
        |c| &mut c.tiling.edge_mode,
    );
    let keys = &[
        ("None", Modifier::None),
        ("Control", Modifier::Control),
        ("Alt", Modifier::Alt),
        ("Super", Modifier::Super),
        ("Secondary mouse button", Modifier::Secondary),
    ];
    rows.choice(&drag, "Activation modifier", keys, |c| {
        &mut c.tiling.activation
    });
    rows.choice(&drag, "Deactivation modifier", keys, |c| {
        &mut c.tiling.deactivation
    });
    rows.choice(&drag, "Span modifier", keys, |c| &mut c.tiling.span_key);
    page
}

fn edit_canvas(text: &gtk::TextView, tile: &gtk::SpinButton, index: usize) -> gtk::DrawingArea {
    let canvas = gtk::DrawingArea::builder().height_request(150).build();
    let buffer = text.buffer();
    let read = {
        let buffer = buffer.clone();
        move || {
            let raw = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            serde_json::from_str::<Vec<Layout>>(&raw).ok()
        }
    };
    let selected = tile.clone();
    let layouts = read.clone();
    canvas.set_draw_func(move |area, cr, w, h| {
        let Some(all) = layouts() else { return };
        let Some(layout) = all.get(index) else { return };
        let colors = crate::settings_widgets::DiagramColors::for_widget(area);
        for (i, t) in layout.tiles.iter().enumerate() {
            let r = t.area(crate::tiling_layout::Area::from_size((w, h).into()), 5, 3);
            let ink = colors.set_fill(cr, i + 1 == selected.value_as_int() as usize);
            cr.rectangle(
                r.loc.x as f64,
                r.loc.y as f64,
                r.size.w as f64,
                r.size.h as f64,
            );
            let _ = cr.fill();
            crate::settings_widgets::draw_diagram_label(
                area, cr, ((r.loc.x + 8) as f64, (r.loc.y + 18) as f64),
                10., &(i + 1).to_string(), ink,
            );
        }
    });
    let canvas_weak = canvas.downgrade();
    tile.connect_value_changed(move |_| {
        if let Some(c) = canvas_weak.upgrade() {
            c.queue_draw();
        }
    });
    let canvas_weak = canvas.downgrade();
    buffer.connect_changed(move |_| {
        if let Some(c) = canvas_weak.upgrade() {
            c.queue_draw();
        }
    });
    let gesture = gtk::GestureDrag::new();
    let number = tile.clone();
    // Keep the original layout until release: shared boundaries move together and
    // every affected tile keeps positive dimensions.
    let drag = Rc::new(RefCell::new(
        None::<(Vec<Layout>, bool, f64, f64, f64, f64)>,
    ));
    let original = drag.clone();
    gesture.connect_drag_begin(move |g, x, y| {
        original.borrow_mut().take();
        let Some(widget) = g.widget() else { return };
        let (w, h) = (widget.width().max(1) as f64, widget.height().max(1) as f64);
        let Some(all) = read() else { return };
        let Some(layout) = all.get(index) else { return };
        let (px, py) = (x / w, y / h);
        let mut edge = None;
        for (i, t) in layout.tiles.iter().enumerate() {
            if px >= t.x && px < t.x + t.width && py >= t.y && py < t.y + t.height {
                number.set_value((i + 1) as f64);
            }
            for (vertical, line, dist, within) in [
                (
                    true,
                    t.x,
                    (t.x * w - x).abs(),
                    py >= t.y && py <= t.y + t.height,
                ),
                (
                    false,
                    t.y,
                    (t.y * h - y).abs(),
                    px >= t.x && px <= t.x + t.width,
                ),
            ] {
                if line > 0.001
                    && line < 0.999
                    && within
                    && dist < 7.
                    && edge.is_none_or(|(_, _, prior)| dist < prior)
                {
                    edge = Some((vertical, line, dist));
                }
            }
        }
        if let Some((vertical, line, _)) = edge {
            let scale = if vertical { w } else { h };
            let mut lo = -1f64;
            let mut hi = 1f64;
            for t in &layout.tiles {
                let (pos, len) = if vertical {
                    (t.x, t.width)
                } else {
                    (t.y, t.height)
                };
                if (pos - line).abs() < 0.00001 {
                    hi = hi.min(len * 0.95);
                }
                if (pos + len - line).abs() < 0.00001 {
                    lo = lo.max(-len * 0.95);
                }
            }
            *original.borrow_mut() = Some((all, vertical, line, scale, lo, hi));
        }
    });
    gesture.connect_drag_update(move |_, dx, dy| {
        let state = drag.borrow();
        let Some((all, vertical, line, scale, lo, hi)) = state.as_ref() else {
            return;
        };
        let delta = ((if *vertical { dx } else { dy }) / scale).clamp(*lo, *hi);
        let mut updated = all.clone();
        for t in &mut updated[index].tiles {
            let (pos, len) = if *vertical {
                (&mut t.x, &mut t.width)
            } else {
                (&mut t.y, &mut t.height)
            };
            if (*pos - line).abs() < 0.00001 {
                *pos += delta;
                *len -= delta;
            } else if (*pos + *len - line).abs() < 0.00001 {
                *len += delta;
            }
        }
        buffer.set_text(&serde_json::to_string_pretty(&updated).unwrap());
    });
    canvas.add_controller(gesture);
    canvas
}
fn file_buttons(parent: &gtk::Window, text: &gtk::TextView, status: &gtk::Label) -> gtk::Box {
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for (label, import) in [("Import Layouts…", true), ("Export Layouts…", false)] {
        let button = gtk::Button::with_label(label);
        buttons.append(&button);
        let parent = parent.downgrade();
        let text = text.clone();
        let status = status.clone();
        button.connect_clicked(move |_| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            let chooser = gtk::FileChooserNative::new(
                Some(label),
                Some(&parent),
                if import {
                    gtk::FileChooserAction::Open
                } else {
                    gtk::FileChooserAction::Save
                },
                Some(if import { "Import" } else { "Export" }),
                Some("Cancel"),
            );
            let filter = gtk::FileFilter::new();
            filter.add_pattern("*.json");
            chooser.add_filter(&filter);
            if !import {
                chooser.set_current_name("tiling-layouts.json");
            }
            let text = text.clone();
            let status = status.clone();
            chooser.connect_response(move |d, r| {
                if r == gtk::ResponseType::Accept
                    && let Some(file) = d.file()
                {
                    let b = text.buffer();
                    let status = status.clone();
                    gtk::glib::spawn_future_local(async move {
                        let result: Result<(), String> = async {
                            if import {
                                let (contents, _) = file
                                    .load_contents_future()
                                    .await
                                    .map_err(|e| e.to_string())?;
                                let layouts: Vec<Layout> =
                                    serde_json::from_slice(&contents).map_err(|e| e.to_string())?;
                                let o = Options {
                                    layouts,
                                    ..Default::default()
                                };
                                o.validate()?;
                                b.set_text(&serde_json::to_string_pretty(&o.layouts).unwrap());
                            } else {
                                let payload = b.text(&b.start_iter(), &b.end_iter(), false);
                                let layouts =
                                    serde_json::from_str(&payload).map_err(|e| e.to_string())?;
                                Options {
                                    layouts,
                                    ..Default::default()
                                }
                                .validate()?;
                                file.replace_contents_future(
                                    payload.as_bytes().to_vec(),
                                    None,
                                    false,
                                    gio::FileCreateFlags::NONE,
                                )
                                .await
                                .map_err(|(_, e)| e.to_string())?;
                            }
                            Ok(())
                        }
                        .await;
                        status.set_label(&result.err().unwrap_or_default());
                    });
                }
                d.destroy();
            });
            chooser.show();
        });
    }
    buttons
}
