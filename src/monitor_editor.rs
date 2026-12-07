mod modes;
use crate::display_layout::Layout;
use adw::{gtk, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub fn row() -> adw::ActionRow {
    let row = crate::settings_widgets::navigation_row("Configure monitors");
    row.set_subtitle(
        if strata_shell::native_display::monitors::current_path().is_some_and(|p| p.is_file()) {
            "Resolution, refresh rate and monitor positions"
        } else {
            "Resolution, refresh rate and arrangement on the GNOME host"
        },
    );
    row.connect_activated(|r| {
        let Some(parent) = r.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let window = adw::Window::builder()
            .transient_for(&parent)
            .modal(true)
            .title("Configure Monitors")
            .default_width(680)
            .default_height(540)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let header = adw::HeaderBar::new();
        content.append(&header);
        let view = gtk::Box::new(gtk::Orientation::Vertical, 12);
        view.set_halign(gtk::Align::Fill);
        view.set_margin_start(18);
        view.set_margin_end(18);
        view.set_margin_top(12);
        view.set_margin_bottom(12);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .child(&view)
            .build();
        content.append(&scroll);
        window.set_content(Some(&content));
        window.present();
        let status = gtk::Label::new(Some("Reading monitors…"));
        status.set_wrap(true);
        view.append(&status);
        gtk::glib::spawn_future_local(async move {
            match gio::spawn_blocking(Layout::load).await {
                Ok(Ok(layout)) => {
                    view.remove(&status);
                    Editor::build(view, header, window, layout);
                }
                Ok(Err(e)) => {
                    status.set_text(&format!("Monitor configuration is unavailable. {e}"))
                }
                Err(_) => status.set_text("The display service disconnected"),
            }
        });
    });
    row
}
struct Editor {
    layout: RefCell<Layout>,
    selected: Cell<usize>,
    map: gtk::DrawingArea,
    options: gtk::Box,
    message: gtk::Label,
    apply: gtk::Button,
    baseline: RefCell<Layout>,
    drag: Cell<Option<(usize, i32, i32, f64, i32, i32)>>,
}
fn coords(l: &Layout, w: i32, h: i32) -> (f64, f64, f64) {
    let (x, y, r, b) = l.bounds();
    let k = ((w as f64 - 40.) / (r - x).max(1) as f64)
        .min((h as f64 - 32.) / (b - y).max(1) as f64)
        .max(0.001);
    (
        k,
        (w as f64 - (r - x) as f64 * k) * 0.5 - x as f64 * k,
        (h as f64 - (b - y) as f64 * k) * 0.5 - y as f64 * k,
    )
}
impl Editor {
    fn build(view: gtk::Box, header: adw::HeaderBar, window: adw::Window, layout: Layout) {
        let map = gtk::DrawingArea::builder()
            .content_height(150)
            .hexpand(true)
            .build();
        map.add_css_class("card");
        view.append(&map);
        let options = gtk::Box::new(gtk::Orientation::Vertical, 8);
        view.append(&options);
        let message = gtk::Label::new(None);
        message.set_wrap(true);
        view.append(&message);
        let apply = gtk::Button::with_label("Apply Changes");
        apply.add_css_class("suggested-action");
        apply.set_halign(gtk::Align::End);
        header.pack_end(&apply);
        let selected = layout.enabled().next().unwrap_or(0);
        let e = Rc::new(Self {
            baseline: RefCell::new(layout.clone()),
            layout: RefCell::new(layout),
            selected: Cell::new(selected),
            map: map.clone(),
            options,
            message,
            apply: apply.clone(),
            drag: Cell::new(None),
        });
        // Own the model for precisely the lifetime of the window. Widget callbacks keep weak references.
        let owner = Rc::new(RefCell::new(Some(e.clone())));
        window.connect_destroy(move |_| {
            owner.borrow_mut().take();
        });
        let weak = Rc::downgrade(&e);
        map.set_draw_func(move |area, cr, w, h| {
            let Some(e) = weak.upgrade() else { return };
            let l = e.layout.borrow();
            let (k, ox, oy) = coords(&l, w, h);
            let colors = crate::settings_widgets::DiagramColors::for_widget(area);
            for i in l.enabled() {
                let m = &l.monitors[i];
                let (mw, mh) = l.extent(i);
                let (x, y) = e
                    .drag
                    .get()
                    .filter(|p| p.0 == i)
                    .map_or((m.x, m.y), |p| (p.4, p.5));
                let (x, y) = (ox + x as f64 * k, oy + y as f64 * k);
                cr.rectangle(
                    x + 1.,
                    y + 1.,
                    (mw as f64 * k - 2.).max(1.),
                    (mh as f64 * k - 2.).max(1.),
                );
                let ink = colors.set_fill(cr, i == e.selected.get() || l.mirrored);
                let _ = cr.fill();
                let label = if l.mirrored {
                    "Mirrored displays"
                } else {
                    &m.id
                };
                crate::settings_widgets::draw_diagram_label(
                    area,
                    cr,
                    (x + 8., y + 23.),
                    14.,
                    label,
                    ink,
                );
                if l.mirrored {
                    break;
                }
            }
        });
        let gesture = gtk::GestureDrag::new();
        let weak = Rc::downgrade(&e);
        gesture.connect_drag_begin(move |_, px, py| {
            let Some(e) = weak.upgrade() else { return };
            let l = e.layout.borrow();
            let (k, ox, oy) = coords(&l, e.map.width(), e.map.height());
            let selected = l.enabled().find(|&i| {
                let m = &l.monitors[i];
                let (w, h) = l.extent(i);
                let (x, y) = ((px - ox) / k, (py - oy) / k);
                x >= m.x as f64 && x < (m.x + w) as f64 && y >= m.y as f64 && y < (m.y + h) as f64
            });
            if let Some(i) = selected {
                let m = &l.monitors[i];
                let previous = e.selected.replace(i);
                if !l.mirrored {
                    e.drag.set(Some((i, m.x, m.y, k, m.x, m.y)));
                }
                drop(l);
                if previous != i {
                    e.refresh();
                }
            }
        });
        let weak = Rc::downgrade(&e);
        gesture.connect_drag_update(move |_, dx, dy| {
            let Some(e) = weak.upgrade() else { return };
            if let Some((i, x, y, k, _, _)) = e.drag.get() {
                e.drag.set(Some((
                    i,
                    x,
                    y,
                    k,
                    x + (dx / k).round() as i32,
                    y + (dy / k).round() as i32,
                )));
                e.map.queue_draw();
            }
        });
        let weak = Rc::downgrade(&e);
        gesture.connect_drag_end(move |_, dx, dy| {
            let Some(e) = weak.upgrade() else { return };
            if let Some((i, x, y, k, _, _)) = e.drag.take() {
                e.layout.borrow_mut().snap(
                    i,
                    x + (dx / k).round() as i32,
                    y + (dy / k).round() as i32,
                );
                e.refresh();
            }
        });
        map.add_controller(gesture);
        let weak = Rc::downgrade(&e);
        let win = window.downgrade();
        apply.connect_clicked(move |_| {
            let Some(e) = weak.upgrade() else { return };
            let model = e.layout.borrow().clone();
            let win = win.clone();
            e.options.set_sensitive(false);
            e.map.set_sensitive(false);
            e.apply.set_sensitive(false);
            e.message.set_text("Testing the monitor configuration…");
            gtk::glib::spawn_future_local(async move {
                match gio::spawn_blocking(move || model.apply()).await {
                    Ok(Ok(())) => {
                        if let Some(win) = win.upgrade() {
                            win.close();
                        }
                    }
                    other => {
                        e.options.set_sensitive(true);
                        e.map.set_sensitive(true);
                        e.refresh();
                        e.message.set_text(&match other {
                            Ok(Err(msg)) => msg,
                            _ => "Display request interrupted".into(),
                        });
                    }
                }
            });
        });
        let native = e.layout.borrow().native.clone();
        if let Some(session) = native {
            for (i, head) in session.heads.iter().enumerate() {
                let path = session.group_status_path(i);
                let names = head.connectors.clone();
                let weak = Rc::downgrade(&e);
                let read = move |absent: Vec<String>| {
                    let Some(e) = weak.upgrade() else { return };
                    let mut layout = e.layout.borrow_mut();
                    let Some(session) = &mut layout.native else { return };
                    if session.heads[i].disconnected != absent {
                        session.heads[i].disconnected = absent.clone();
                        drop(layout);
                        e.baseline.borrow_mut().native.as_mut().unwrap().heads[i].disconnected = absent;
                        e.refresh();
                    }
                };
                if let Some(monitor) = watch_connections(path, names, read) {
                    window.connect_destroy(move |_| { monitor.cancel(); });
                }
            }
        }
        e.refresh();
    }
    fn combo(
        self: &Rc<Self>,
        group: &adw::PreferencesGroup,
        title: &str,
        labels: &[String],
        index: usize,
        change: impl Fn(&mut Layout, usize, usize) -> Result<(), String> + 'static,
    ) {
        let names: Vec<_> = labels.iter().map(String::as_str).collect();
        let row = adw::ComboRow::builder()
            .title(title)
            .model(&gtk::StringList::new(&names))
            .selected(index as u32)
            .sensitive(labels.len() > 1)
            .build();
        let weak = Rc::downgrade(self);
        row.connect_selected_notify(move |r| {
            let Some(e) = weak.upgrade() else { return };
            let idx = r.selected() as usize;
            if idx >= labels_len(r) {
                return;
            }
            let mut draft = e.layout.borrow().clone();
            let result = change(&mut draft, e.selected.get(), idx);
            if let Err(msg) = result {
                e.message.set_text(&msg);
            } else {
                *e.layout.borrow_mut() = draft;
                e.message.set_text("");
            }
            e.refresh();
        });
        group.add(&row);
    }
    fn refresh(self: &Rc<Self>) {
        while let Some(c) = self.options.first_child() {
            self.options.remove(&c);
        }
        let l = self.layout.borrow();
        let i = self.selected.get();
        let m = &l.monitors[i];
        let group = adw::PreferencesGroup::new();
        self.options.append(&group);
        let labels = l
            .monitors
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if let Some(head) = l.native.as_ref().map(|s| &s.heads[i]) && !head.disconnected.is_empty() {
                    format!("{} ({} disconnected)", m.label, head.disconnected.join(", "))
                } else if l.native.is_some() {
                    m.label.clone()
                } else {
                    format!("{} ({})", m.label, m.id)
                }
            })
            .collect::<Vec<_>>();
        let weak = Rc::downgrade(self);
        self.combo(&group, "Monitor", &labels, i, move |_, _, j| {
            if let Some(e) = weak.upgrade() {
                e.selected.set(j);
            }
            Ok(())
        });
        if let Some(head) = l.native.as_ref().map(|s| &s.heads[i])
            && !head.disconnected.is_empty()
        {
            group.add(&adw::ActionRow::builder().title("Disconnected")
                .subtitle(head.disconnected.join(", ")).use_markup(false).build());
            self.apply.set_sensitive(false);
            self.map.queue_draw();
            return;
        }
        if l.native.is_none() && l.enabled().count() > 1 {
            self.combo(
                &group,
                "Arrangement",
                &["Extend displays".into(), "Mirror displays".into()],
                l.mirrored as usize,
                |l, i, j| {
                    if j == 1 {
                        let first = l.enabled().next().unwrap();
                        l.mirror(if l.monitors[i].enabled { i } else { first })?
                    } else {
                        l.mirrored = false;
                        l.row();
                    }
                    Ok(())
                },
            );
        }
        if m.enabled
            && !l.mirrored
            && let Some(anchor) = l
                .enabled()
                .filter(|&j| j != i)
                .max_by_key(|&j| l.monitors[j].primary)
        {
            use crate::display_layout::Side;
            let name = &l.monitors[anchor].id;
            let sides = [Side::Left, Side::Right, Side::Above, Side::Below];
            let mut choices = ["Left", "Right", "Above", "Below"]
                .map(String::from)
                .to_vec();
            let selected = sides
                .iter()
                .position(|&side| l.position_beside(i, anchor, side) == (m.x, m.y))
                .unwrap_or_else(|| {
                    choices.push("Custom position".into());
                    sides.len()
                });
            self.combo(
                &group,
                &format!("Position relative to {name}"),
                &choices,
                selected,
                move |layout, i, j| match sides.get(j) {
                    Some(&side) => layout.place_beside(i, anchor, side),
                    None => Ok(()),
                },
            );
        }
        if l.native.is_none() && (!m.enabled || l.enabled().count() > 1) {
            self.combo(
                &group,
                "Display",
                &["Off".into(), "On".into()],
                m.enabled as usize,
                |l, i, j| {
                    l.monitors[i].enabled = j == 1;
                    if !l.monitors[i].enabled && l.monitors[i].primary {
                        l.monitors[i].primary = false;
                        let next = l.enabled().next().unwrap();
                        l.monitors[next].primary = true;
                    }
                    if l.enabled().count() == 1 {
                        l.mirrored = false;
                    }
                    if l.mirrored {
                        let first = l.enabled().next().unwrap();
                        l.mirror(first)?
                    } else {
                        l.reflow();
                    }
                    Ok(())
                },
            );
        }
        if let Some(session) = &l.native {
            use strata_shell::native_display::scale;
            let (lw, lh) = l.extent(i);
            let inherited = session.inherited_scale(i);
            let mut steps: Vec<_> = (2..=16).map(|quarter| quarter * 30).collect();
            for units in [Some(inherited), m.native_scale_120].into_iter().flatten() {
                if !steps.contains(&units) { steps.push(units); }
            }
            steps.sort_unstable();
            let percent = |units| crate::display_settings::scale_label(scale::factor(units));
            let mut labels = vec![format!("Use display default ({})", percent(inherited))];
            labels.extend(steps.iter().copied().map(percent));
            let selected = m.native_scale_120.and_then(|n| steps.iter().position(|&v| v == n)).map_or(0, |j| j + 1);
            self.combo(&group, "Monitor scale", &labels, selected, move |layout, i, j| {
                layout.set_native_scale(i, j.checked_sub(1).map(|index| steps[index]))
            });
            modes::add(self,&group,session,i,l.monitors==self.baseline.borrow().monitors);
            group.add(
                &adw::ActionRow::builder()
                    .title("Logical size")
                    .subtitle(format!("{lw} × {lh}"))
                    .build(),
            );
        } else if m.enabled {
            let active = &m.modes[m.mode];
            let mut dims = Vec::new();
            for n in &m.modes {
                if !dims.contains(&(n.w, n.h)) {
                    dims.push((n.w, n.h));
                }
            }
            let index = dims
                .iter()
                .position(|d| *d == (active.w, active.h))
                .unwrap();
            let labels = dims
                .iter()
                .map(|(w, h)| format!("{w} × {h}"))
                .collect::<Vec<_>>();
            self.combo(&group, "Resolution", &labels, index, move |l, i, j| {
                l.set_resolution(i, dims[j])
            });
            let modes = m
                .modes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.w == active.w && n.h == active.h && n.scales.contains(&m.scale))
                .collect::<Vec<_>>();
            let index = modes
                .iter()
                .position(|(idx, _)| *idx == m.mode)
                .unwrap_or(0);
            let labels = modes
                .iter()
                .map(|(_, n)| {
                    format!(
                        "{:.2} Hz{}",
                        n.hz,
                        if n.variable { " · Variable" } else { "" }
                    )
                })
                .collect::<Vec<_>>();
            let ids = modes.iter().map(|(j, _)| *j).collect::<Vec<_>>();
            self.combo(&group, "Refresh rate", &labels, index, move |l, i, j| {
                l.monitors[i].mode = ids[j];
                Ok(())
            });
            let orientations = [
                "Normal",
                "90° counterclockwise",
                "180°",
                "90° clockwise",
                "Flipped",
                "Flipped, 90° counterclockwise",
                "Flipped, 180°",
                "Flipped, 90° clockwise",
            ]
            .map(String::from);
            self.combo(
                &group,
                "Orientation",
                &orientations,
                m.transform as usize,
                |l, i, j| l.set_orientation(i, j as u32),
            );
            let scales = active.scales.clone();
            let index = scales.iter().position(|v| *v == m.scale).unwrap_or(0);
            let labels = scales
                .iter()
                .map(|v| format!("{:.0}%", v * 100.))
                .collect::<Vec<_>>();
            self.combo(&group, "Monitor scale", &labels, index, move |l, i, j| {
                l.set_scale(i, scales[j])
            });
            if !l.mirrored && l.enabled().count() > 1 {
                let ids = l.enabled().collect::<Vec<_>>();
                let p = ids.iter().position(|i| l.monitors[*i].primary).unwrap_or(0);
                let labels = ids
                    .iter()
                    .map(|i| l.monitors[*i].id.clone())
                    .collect::<Vec<_>>();
                self.combo(&group, "Primary monitor", &labels, p, move |l, _, j| {
                    for (n, m) in l.monitors.iter_mut().enumerate() {
                        m.primary = n == ids[j];
                    }
                    Ok(())
                });
            }
        }
        self.apply.set_sensitive(
            self.options.is_sensitive()
                && l.native.as_ref().is_none_or(|s| s.heads.iter().all(|h| h.disconnected.is_empty()))
                && (l.monitors != self.baseline.borrow().monitors || l.mirrored != self.baseline.borrow().mirrored),
        );
        self.map.queue_draw();
    }
}
/// The compositor atomically replaces one small status file per scanout group.
fn watch_connections(
    path: std::path::PathBuf,
    names: Vec<String>,
    changed: impl Fn(Vec<String>) + 'static,
) -> Option<gio::FileMonitor> {
    let file = gio::File::for_path(&path);
    let monitor = file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE).ok()?;
    let refresh = move || {
        let absent = strata_shell::native_display::RefreshStatus::read(&path)
            .ok().filter(|s| s.connectors == names)
            .map_or_else(|| names.clone(), |s| s.disconnected);
        changed(absent);
    };
    refresh();
    monitor.connect_changed(move |_, _, _, _| refresh());
    Some(monitor)
}

fn labels_len(row: &adw::ComboRow) -> usize {
    row.model().map_or(0, |m| m.n_items() as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_widgets::find;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "requires the isolated mixed-scale VKMS session"]
    fn native_monitor_scale_stages_applies_and_reopens() {
        let wanted = std::env::var("STRATA_TEST_NATIVE_SCALE").unwrap();
        adw::init().unwrap();
        let layout = Layout::load().unwrap();
        let stale = layout.native.clone().unwrap();
        let window = adw::Window::new();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let header = adw::HeaderBar::new();
        let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&header);
        content.append(&view);
        window.set_content(Some(&content));
        Editor::build(view.clone(), header.clone(), window.clone(), layout);
        window.present();
        let combo = |title: &str| find::<adw::ComboRow>(view.upcast_ref(), &|r| r.title() == title).unwrap();
        combo("Monitor").set_selected(1);
        let row = combo("Monitor scale");
        let names = row.model().unwrap().downcast::<gtk::StringList>().unwrap();
        let index = (0..names.n_items()).find(|&i| names.string(i).unwrap().as_str() == wanted).unwrap();
        row.set_selected(index);
        let apply = find::<gtk::Button>(header.upcast_ref(), &|b| b.label().as_deref() == Some("Apply Changes")).unwrap();
        assert!(apply.is_sensitive());
        let staged = Layout::load().unwrap().native.unwrap();
        assert_eq!(staged.heads, stale.heads);
        assert_eq!(staged.scale_override(1), stale.scale_override(1));
        apply.emit_clicked();
        let deadline = Instant::now() + Duration::from_secs(45);
        while window.is_visible() {
            assert!(Instant::now() < deadline, "Display scale was not confirmed");
            gtk::glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
        let fresh = Layout::load().unwrap().native.unwrap();
        let expected = if index == 0 { None } else { Some(150) };
        assert_eq!(fresh.scale_override(1), expected);
        assert_eq!(fresh.scale_override(0), stale.scale_override(0));
        assert_eq!(fresh.heads[0], stale.heads[0]);
        assert!(stale.apply(&stale.heads.iter().map(|h| h.origin).collect::<Vec<_>>()).is_err());
    }

    /// The VKMS fixture starts with the secondary output above the primary.
    #[test]
    #[ignore = "requires the isolated two-output Strata VKMS session"]
    fn native_position_control_applies_and_reopens() {
        assert_eq!(
            std::env::var("STRATA_TEST_NATIVE_ARRANGEMENT").as_deref(),
            Ok("1")
        );
        adw::init().unwrap();
        let layout = Layout::load().unwrap();
        assert!(layout.native.is_some());
        assert_eq!(layout.monitors.len(), 2);
        let stale = layout.native.clone().unwrap();
        let window = adw::Window::new();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let header = adw::HeaderBar::new();
        let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&header);
        content.append(&view);
        window.set_content(Some(&content));
        Editor::build(view.clone(), header.clone(), window.clone(), layout);
        window.present();
        let combo = |title: &str| find::<adw::ComboRow>(view.upcast_ref(), &|r| r.title() == title);
        assert!(combo("Arrangement").is_none());
        let apply = find::<gtk::Button>(header.upcast_ref(), &|b| {
            b.label().as_deref() == Some("Apply Changes")
        })
        .unwrap();
        assert!(!apply.is_sensitive());
        combo("Monitor").unwrap().set_selected(1);
        let position = combo("Position relative to Virtual-2").unwrap();
        assert_eq!(position.selected(), 2);
        position.set_selected(0);
        assert!(apply.is_sensitive());
        apply.emit_clicked();
        let end = Instant::now() + Duration::from_secs(25);
        while window.is_visible() {
            assert!(
                Instant::now() < end,
                "The editor did not confirm the new arrangement"
            );
            gtk::glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            stale
                .apply(&[[0, 0], [0, -600]])
                .unwrap_err()
                .contains("monitors changed")
        );
        let current = Layout::load().unwrap();
        assert_eq!((current.monitors[1].x, current.monitors[1].y), (-800, 0));
    }
}
