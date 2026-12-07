use crate::backlight::{self, Change};
use adw::{gtk, prelude::*};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

pub fn group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Display").build();
    group.add(&crate::monitor_editor::row());
    let row = adw::ActionRow::builder().title("Screen brightness").build();
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0., 100., 1.);
    scale.set_width_request(150);
    scale.set_valign(gtk::Align::Center);
    scale.set_sensitive(false);
    scale.update_property(&[gtk::accessible::Property::Label("Screen brightness")]);
    row.add_suffix(&scale);
    group.add(&row);

    let pending = Rc::new(Cell::new(None));
    let syncing = Rc::new(Cell::new(false));
    scale.connect_value_changed({
        let pending = pending.clone();
        let syncing = syncing.clone();
        move |slider| {
            if !syncing.get() {
                pending.set(Some(slider.value().round() as u8));
            }
        }
    });
    let row = row.downgrade();
    let scale = scale.downgrade();
    gtk::glib::spawn_future_local(async move {
        let mut next_read = Instant::now();
        while row.upgrade().is_some() {
            let write = pending.take();
            if write.is_some() || Instant::now() >= next_read {
                let result = gtk::gio::spawn_blocking(move || {
                    let error = write.and_then(|v| backlight::set(Change::Percent(v)).err());
                    (backlight::read(), error)
                })
                .await;
                let (Some(row), Some(scale)) = (row.upgrade(), scale.upgrade()) else {
                    break;
                };
                if let Ok((level, error)) = result {
                    scale.set_sensitive(level.is_ok());
                    if pending.get().is_none() {
                        match level {
                            Ok(v) => {
                                syncing.set(true);
                                scale.set_value(v.into());
                                syncing.set(false);
                                row.set_subtitle(&error.unwrap_or_else(|| format!("{v}%")));
                            }
                            Err(_) => row.set_subtitle("Display backlight unavailable"),
                        }
                    }
                }
                next_read = Instant::now() + Duration::from_secs(3);
            }
            gtk::glib::timeout_future(Duration::from_millis(160)).await;
        }
    });
    group
}

pub fn graphics(
    config: Rc<std::cell::RefCell<crate::config::Config>>,
    save: Rc<dyn Fn()>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Graphics").build();
    let native = std::env::var_os("WAYLAND_DISPLAY")
        .and_then(|socket| strata_shell::native_display::status_path(&socket))
        .and_then(|path| strata_shell::native_display::RefreshStatus::read(&path).ok().map(|status| (path, status)));
    if native.is_none() {
        group.add(&nested_resolution_row(config.clone(), save.clone()));
    }
    let auto_label = match native.as_ref().map(|(_, s)| s.automatic_scale_120) {
        None => "Follow host".to_owned(),
        Some(None) => "Automatic".to_owned(),
        Some(Some(units)) => format!("Automatic ({})", scale_label(f64::from(units) / 120.)),
    };
    let scale = scale_row(&auto_label, config.clone(), save.clone());
    if native.is_some() {
        scale.set_title("Default display scale");
        scale.set_subtitle("Individual displays can override this in Configure Monitors");
    }
    group.add(&scale);
    let buffering = adw::SwitchRow::builder()
        .title("Dynamic triple buffering")
        .subtitle("Allow one extra scene buffer when rendering falls behind")
        .active(config.borrow().dynamic_triple_buffering)
        .build();
    {
        let (config, save) = (config.clone(), save.clone());
        buffering.connect_active_notify(move |r| {
            config.borrow_mut().dynamic_triple_buffering = r.is_active();
            save();
        });
    }
    group.add(&buffering);
    if let Some((path, status)) = native {
        let extra = status.extended_groups;
        if let Some(row) = native_refresh_row(path.clone(), status, config.clone(), save.clone()) {
            group.add(&row);
        }
        for index in 1..=extra {
            let path = strata_shell::native_display::group_path(&path, index);
            let Ok(status) = strata_shell::native_display::RefreshStatus::read(&path) else { break };
            if let Some(row) = native_refresh_row(path, status, config.clone(), save.clone()) {
                group.add(&row);
            }
        }
        return group;
    }
    let status = adw::ActionRow::builder()
        .title("Variable refresh rate")
        .subtitle("Checking the display host…")
        .build();
    group.add(&status);
    let weak = group.downgrade();
    gtk::glib::spawn_future_local(async move {
        let pending = Rc::new(std::cell::RefCell::new(std::collections::VecDeque::new()));
        let mut rows = Vec::new();
        let mut previous = None;
        let mut next = Instant::now();
        while let Some(group) = weak.upgrade() {
            if !group.is_mapped() && pending.borrow().is_empty() {
                drop(group);
                gtk::glib::timeout_future(Duration::from_millis(400)).await;
                continue;
            }
            drop(group);
            let change = pending.borrow_mut().pop_front();
            let applying = change.is_some();
            if applying || Instant::now() >= next {
                let result = gtk::gio::spawn_blocking(move || crate::vrr::refresh(change)).await;
                let Some(group) = weak.upgrade() else { break };
                match result {
                    Ok(Ok(outputs)) => {
                        if previous.as_ref() != Some(&outputs) || applying {
                            for row in rows.drain(..) {
                                group.remove(&row);
                            }
                            for output in &outputs {
                                let row = adw::SwitchRow::builder()
                                    .use_markup(false)
                                    .title(&output.name)
                                    .subtitle(&format!("{} · Host display", output.connector))
                                    .active(output.variable)
                                    .sensitive(output.switchable)
                                    .build();
                                let pending = pending.clone();
                                let connector = output.connector.clone();
                                row.connect_active_notify(move |row| {
                                    pending
                                        .borrow_mut()
                                        .push_back((connector.clone(), row.is_active()));
                                    row.set_sensitive(false);
                                });
                                group.add(&row);
                                rows.push(row);
                            }
                            previous = Some(outputs);
                        }
                        status.set_subtitle("Applies to the current host display session");
                    }
                    err => {
                        previous = None;
                        for row in rows.drain(..) {
                            group.remove(&row);
                        }
                        let message = if applying {
                            match err {
                                Ok(Err(e)) => e,
                                _ => "Display request interrupted".into(),
                            }
                        } else {
                            "The display host does not expose adaptive sync controls".into()
                        };
                        status.set_subtitle(&message);
                    }
                }
                next = Instant::now() + Duration::from_secs(if applying { 8 } else { 4 });
            }
            gtk::glib::timeout_future(Duration::from_millis(200)).await;
        }
    });
    group
}

fn nested_resolution_row(
    config: Rc<std::cell::RefCell<crate::config::Config>>,
    save: Rc<dyn Fn()>,
) -> adw::ComboRow {
    let sizes = [
        None,
        Some([1024, 640]),
        Some([1280, 720]),
        Some([1280, 800]),
        Some([1600, 900]),
        Some([1920, 1080]),
        Some([2560, 1440]),
        Some([3840, 2160]),
    ];
    let names =
        sizes.map(|s| s.map_or_else(|| "Use window size".into(), |[w, h]| format!("{w} × {h}")));
    let labels = names.iter().map(String::as_str).collect::<Vec<_>>();
    let resolution = adw::ComboRow::builder()
        .title("Nested window resolution")
        .subtitle("Requested size in device pixels")
        .model(&gtk::StringList::new(&labels))
        .selected(
            sizes
                .iter()
                .position(|v| *v == config.borrow().nested_resolution)
                .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
        )
        .build();
    {
        let config = config.clone();
        let save = save.clone();
        resolution.connect_selected_notify(move |r| {
            if let Some(v) = sizes.get(r.selected() as usize) {
                config.borrow_mut().nested_resolution = *v;
                save();
            }
        });
    }
    resolution
}

pub(crate) fn scale_label(scale: f64) -> String {
    let number = format!("{:.2}", scale * 100.);
    format!("{}%", number.trim_end_matches('0').trim_end_matches('.'))
}

fn scale_row(
    automatic: &str,
    config: Rc<std::cell::RefCell<crate::config::Config>>,
    save: Rc<dyn Fn()>,
) -> adw::ComboRow {
    let current = config.borrow().output_scale;
    let mut values: Vec<_> = (4..=16).map(|quarters| f64::from(quarters) / 4.).collect();
    if let Some(scale) = current.filter(|value| value.is_finite() && (0.5..=4.).contains(value))
        && !values.contains(&scale)
    {
        values.push(scale);
        values.sort_by(f64::total_cmp);
    }
    let labels = gtk::StringList::new(&[automatic]);
    for &value in &values {
        labels.append(&scale_label(value));
    }
    let row = adw::ComboRow::builder()
        .title("Display scale")
        .model(&labels)
        .selected(values.iter().position(|&value| Some(value) == current).map_or(0, |i| i as u32 + 1))
        .build();
    row.connect_selected_notify(move |row| {
        let selected = row.selected();
        let scale = if selected == 0 {
            None
        } else if let Some(&value) = values.get(selected as usize - 1) {
            Some(value)
        } else {
            return;
        };
        config.borrow_mut().output_scale = scale;
        save();
    });
    row
}

fn native_refresh_row(
    path: std::path::PathBuf,
    initial: strata_shell::native_display::RefreshStatus,
    config: Rc<std::cell::RefCell<crate::config::Config>>,
    save: Rc<dyn Fn()>,
) -> Option<adw::ComboRow> {
    use strata_shell::native_display::RefreshStatus;
    let primary = initial.connectors.first()?.clone();
    let selected = match config.borrow().native_adaptive_sync.get(&primary) {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    let row = adw::ComboRow::builder()
        .title("Variable refresh rate")
        .use_markup(false)
        .model(&gtk::StringList::new(&[
            "Use initial display state",
            "Enabled",
            "Disabled",
        ]))
        .selected(selected)
        .build();
    let connectors = initial.connectors.clone();
    let update = move |row: &adw::ComboRow, status: &RefreshStatus| {
        let same_output = status.connectors == connectors;
        row.set_sensitive(same_output && status.supported && status.disconnected.is_empty());
        if !status.disconnected.is_empty() {
            row.set_subtitle(&format!("Disconnected · {}", status.disconnected.join(", ")));
            return;
        }
        let state = match (same_output, status.supported, status.enabled) {
            (false, _, _) => "Output changed",
            (_, false, _) => "Adaptive sync unavailable",
            (_, _, Some(true)) => "Enabled on display",
            (_, _, Some(false)) => "Disabled on display",
            (_, _, None) => "Displays have different states",
        };
        let mut subtitle = format!("{} · {state}", status.connectors.join(" + "));
        if let Some(error) = &status.error {
            subtitle.push_str(" · ");
            subtitle.push_str(error);
        }
        row.set_subtitle(&subtitle);
    };
    update(&row, &initial);
    row.connect_selected_notify(move |r| {
        let mut conf = config.borrow_mut();
        match r.selected() {
            0 => conf.native_adaptive_sync.remove(&primary),
            1 => conf.native_adaptive_sync.insert(primary.clone(), true),
            2 => conf.native_adaptive_sync.insert(primary.clone(), false),
            _ => return,
        };
        drop(conf);
        save();
    });
    let file = gtk::gio::File::for_path(&path);
    let weak = row.downgrade();
    let refresh = move || {
        let Some(row) = weak.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        if let Ok(status) = RefreshStatus::read(&path) {
            update(&row, &status);
        } else {
            row.set_sensitive(false);
            row.set_subtitle("Display status unavailable");
        }
        gtk::glib::ControlFlow::Continue
    };
    if let Ok(monitor) = file.monitor_file(
        gtk::gio::FileMonitorFlags::NONE,
        gtk::gio::Cancellable::NONE,
    ) {
        // Include any change between reading the snapshot and subscribing.
        let _ = refresh();
        monitor.connect_changed(move |_, _, _, _| {
            let _ = refresh();
        });
        row.connect_destroy(move |_| {
            monitor.cancel();
        });
    } else {
        gtk::glib::timeout_add_seconds_local(2, refresh);
    }
    Some(row)
}

pub fn night_light(
    config: Rc<std::cell::RefCell<crate::config::Config>>,
    save: Rc<dyn Fn()>,
) -> (
    adw::PreferencesGroup,
    impl Fn(strata_shell::night_light::Preferences),
) {
    use strata_shell::night_light::Preferences;
    let group = adw::PreferencesGroup::builder()
        .title("Night Light")
        .build();
    let enabled = adw::SwitchRow::builder()
        .title("Night Light")
        .subtitle("Warm the colors on the Strata display")
        .build();
    let scheduled = adw::ComboRow::builder()
        .title("Schedule")
        .model(&gtk::StringList::new(&[
            "Always",
            "Sunset to Sunrise",
            "Manual",
        ]))
        .build();
    let temperature = adw::SpinRow::with_range(1700., 6500., 100.);
    temperature.set_title("Color temperature (K)");
    group.add(&enabled);
    group.add(&scheduled);
    group.add(&temperature);
    let times = ["From", "Until"].map(|title| {
        let row = adw::SpinRow::with_range(0., 1439., 1.);
        row.set_title(title);
        row.set_numeric(false);
        row.set_wrap(true);
        row.connect_output(|row| {
            let m = row.value() as u16;
            row.set_text(&format!("{:02}:{:02}", m / 60, m % 60));
            true
        });
        row.connect_input(|row| {
            use chrono::Timelike;
            Some(
                chrono::NaiveTime::parse_from_str(row.text().trim(), "%H:%M")
                    .map(|t| f64::from(t.hour() * 60 + t.minute()))
                    .map_err(|_| ()),
            )
        });
        row.set_sensitive(false);
        group.add(&row);
        row
    });
    {
        let (config, save) = (config.clone(), save.clone());
        enabled.connect_active_notify(move |r| {
            let mut c = config.borrow_mut();
            if c.night_light.enabled != r.is_active() {
                c.night_light.enabled = r.is_active();
                drop(c);
                save();
            }
        });
    }
    {
        let (config, save, times) = (config.clone(), save.clone(), times.clone());
        scheduled.connect_selected_notify(move |r| {
            let selected = r.selected();
            let solar = selected == 1;
            for row in &times {
                row.set_sensitive(selected != 0);
            }
            r.set_subtitle(if solar {
                "Uses GNOME’s last known location, or the times below if unavailable"
            } else {
                ""
            });
            let mut c = config.borrow_mut();
            if (c.night_light.scheduled, c.night_light.solar_schedule) != (selected != 0, solar) {
                c.night_light.scheduled = selected != 0;
                c.night_light.solar_schedule = solar;
                drop(c);
                save();
            }
        });
    }
    for (row, field) in [
        (
            &temperature,
            (|p| &mut p.kelvin) as fn(&mut Preferences) -> &mut u16,
        ),
        (&times[0], |p| &mut p.start),
        (&times[1], |p| &mut p.end),
    ] {
        let (config, save) = (config.clone(), save.clone());
        row.connect_value_notify(move |r| {
            let mut c = config.borrow_mut();
            let value = field(&mut c.night_light);
            if *value != r.value() as u16 {
                *value = r.value() as u16;
                drop(c);
                save();
            }
        });
    }
    let sync = move |p: Preferences| {
        enabled.set_active(p.enabled);
        scheduled.set_selected(if !p.scheduled {
            0
        } else if p.solar_schedule {
            1
        } else {
            2
        });
        temperature.set_value(p.kelvin.into());
        times[0].set_value(p.start.into());
        times[1].set_value(p.end.into());
    };
    let initial = config.borrow().night_light;
    sync(initial);
    (group, sync)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a GTK display"]
    fn display_scale_preserves_a_custom_fraction_and_can_return_to_automatic() {
        adw::init().unwrap();
        let config = Rc::new(std::cell::RefCell::new(crate::config::Config::default()));
        config.borrow_mut().output_scale = Some(4. / 3.);
        let saves = Rc::new(Cell::new(0));
        let counter = saves.clone();
        let row = scale_row("Automatic (133.33%)", config.clone(), Rc::new(move || counter.set(counter.get() + 1)));
        let model = row.model().unwrap().downcast::<gtk::StringList>().unwrap();
        assert_eq!(model.string(row.selected()).as_deref(), Some("133.33%"));
        assert_eq!(model.string(0).as_deref(), Some("Automatic (133.33%)"));
        row.set_selected(1);
        assert_eq!(config.borrow().output_scale, Some(1.));
        row.set_selected(0);
        assert_eq!(config.borrow().output_scale, None);
        assert_eq!(saves.get(), 2);
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn native_refresh_editor_tracks_accepted_state_and_saves_policy() {
        use strata_shell::native_display::RefreshStatus;
        adw::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("display.json");
        let mut status = RefreshStatus {
            disconnected: Vec::new(),
            extended_groups: 0,
            connectors: vec!["DP-1".into()],
            automatic_scale_120: Some(180),
            supported: true,
            enabled: Some(false),
            error: None,
        };
        status.publish(&path).unwrap();
        let config = Rc::new(std::cell::RefCell::new(crate::config::Config::default()));
        let saves = Rc::new(Cell::new(0));
        let counter = saves.clone();
        let row = native_refresh_row(
            path.clone(),
            status.clone(),
            config.clone(),
            Rc::new(move || counter.set(counter.get() + 1)),
        )
        .unwrap();
        assert_eq!(row.selected(), 0);
        assert!(row.subtitle().unwrap().contains("Disabled on display"));
        row.set_selected(1);
        assert_eq!(config.borrow().native_adaptive_sync["DP-1"], true);
        assert!(row.subtitle().unwrap().contains("Disabled on display"));
        status.error = Some("Driver rejected this mode".into());
        status.publish(&path).unwrap();
        let context = gtk::glib::MainContext::default();
        context.block_on(async {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !row
                .subtitle()
                .unwrap()
                .contains("Driver rejected this mode")
            {
                assert!(Instant::now() < deadline);
                gtk::glib::timeout_future(Duration::from_millis(20)).await;
            }
        });
        row.set_selected(2);
        assert_eq!(config.borrow().native_adaptive_sync["DP-1"], false);
        row.set_selected(0);
        assert!(config.borrow().native_adaptive_sync.is_empty());
        assert_eq!(saves.get(), 3);
    }
    #[test]
    #[ignore = "requires a GTK display"]
    fn night_light_schedule_editor_accepts_minute_precision() {
        adw::init().unwrap();
        let config = Rc::new(std::cell::RefCell::new(crate::config::Config::default()));
        let saves = Rc::new(Cell::new(0));
        let count = saves.clone();
        let (group, sync) =
            night_light(config.clone(), Rc::new(move || count.set(count.get() + 1)));
        let mut stack = vec![group.upcast::<gtk::Widget>()];
        let mut controls = Vec::new();
        while let Some(widget) = stack.pop() {
            let mut child = widget.first_child();
            while let Some(w) = child {
                child = w.next_sibling();
                stack.push(w);
            }
            if let Ok(row) = widget.downcast::<adw::PreferencesRow>() {
                controls.push(row);
            }
        }
        let row = |title: &str| {
            controls
                .iter()
                .find(|r| r.title() == title)
                .unwrap()
                .clone()
        };
        let from = row("From").downcast::<adw::SpinRow>().unwrap();
        assert!(!from.is_sensitive());
        let schedule = row("Schedule").downcast::<adw::ComboRow>().unwrap();
        schedule.set_selected(1);
        assert!(config.borrow().night_light.solar_schedule);
        schedule.set_selected(2);
        assert!(!config.borrow().night_light.solar_schedule);
        assert!(from.is_sensitive());
        from.set_text("19:47");
        from.update();
        assert_eq!(config.borrow().night_light.start, 19 * 60 + 47);
        row("Color temperature (K)")
            .downcast::<adw::SpinRow>()
            .unwrap()
            .set_value(3500.);
        assert_eq!(config.borrow().night_light.kelvin, 3500);
        config.borrow_mut().night_light.enabled = true;
        let current = config.borrow().night_light;
        sync(current);
        assert!(
            row("Night Light")
                .downcast::<adw::SwitchRow>()
                .unwrap()
                .is_active()
        );
        assert_eq!(saves.get(), 4);
    }
}
