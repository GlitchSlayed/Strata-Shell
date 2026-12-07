use crate::bluetooth;
use adw::{gtk, prelude::*};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

enum Change {
    Power(String, bool),
    Connection(String, bool),
}

pub fn group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Bluetooth").build();
    let power = adw::SwitchRow::builder()
        .title("Bluetooth")
        .use_markup(false)
        .sensitive(false)
        .build();
    group.add(&power);
    let pending = Rc::new(RefCell::new(None));
    let adapter = Rc::new(RefCell::new(None::<bluetooth::Adapter>));
    power.connect_active_notify({
        let pending = pending.clone();
        let adapter = adapter.clone();
        move |row| {
            if let Some(a) = adapter
                .borrow()
                .as_ref()
                .filter(|a| a.powered != row.is_active())
            {
                pending.replace(Some(Change::Power(a.path.clone(), row.is_active())));
            }
        }
    });
    let group_ref = group.downgrade();
    let power = power.downgrade();
    gtk::glib::spawn_future_local(async move {
        let mut next = Instant::now();
        let mut rows = Vec::<adw::ActionRow>::new();
        while group_ref.upgrade().is_some() {
            let change = pending.take();
            if change.is_some() || Instant::now() >= next {
                let writing = change.is_some();
                if writing {
                    if let Some(group) = group_ref.upgrade() {
                        group.set_sensitive(false);
                    }
                }
                let result = gtk::gio::spawn_blocking(move || {
                    let error = change.and_then(|change| {
                        match change {
                            Change::Power(path, on) => bluetooth::power(&path, on),
                            Change::Connection(path, on) => bluetooth::connection(&path, on),
                        }
                        .err()
                    });
                    (bluetooth::read(), error)
                })
                .await;
                let (Some(group), Some(power)) = (group_ref.upgrade(), power.upgrade()) else {
                    break;
                };
                group.set_sensitive(true);
                if let Ok((state, error)) = result {
                    let changed = *adapter.borrow() != state;
                    adapter.replace(state.clone());
                    power.set_sensitive(state.is_some());
                    if pending.borrow().is_none() {
                        power.set_active(state.as_ref().is_some_and(|a| a.powered));
                    }
                    if let Some(e) = error {
                        power.set_subtitle(&e);
                    } else if state.is_none() {
                        power.set_subtitle("No available Bluetooth adapter");
                    } else {
                        power.set_subtitle("");
                    }
                    if changed {
                        for row in rows.drain(..) {
                            group.remove(&row);
                        }
                        if let Some(a) = state.filter(|a| a.powered) {
                            for dev in a.devices {
                                let row = adw::ActionRow::builder()
                                    .title(&dev.name)
                                    .use_markup(false)
                                    .subtitle(if dev.connected {
                                        "Connected"
                                    } else {
                                        "Disconnected"
                                    })
                                    .build();
                                let button = gtk::Button::with_label(if dev.connected {
                                    "Disconnect"
                                } else {
                                    "Connect"
                                });
                                button.set_valign(gtk::Align::Center);
                                let pending = pending.clone();
                                button.connect_clicked(move |_| {
                                    pending.replace(Some(Change::Connection(
                                        dev.path.clone(),
                                        !dev.connected,
                                    )));
                                });
                                row.add_suffix(&button);
                                row.set_activatable_widget(Some(&button));
                                group.add(&row);
                                rows.push(row);
                            }
                        }
                    }
                }
                next = Instant::now() + Duration::from_secs(3);
            }
            gtk::glib::timeout_future(Duration::from_millis(200)).await;
        }
    });
    group
}
