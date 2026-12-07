use crate::power_profiles::{self, Profile};
use adw::{gtk, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

pub fn group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Power")
        .visible(false)
        .build();
    let row = adw::ComboRow::builder()
        .title("Power Mode")
        .use_markup(false)
        .build();
    group.add(&row);
    let choices = Rc::new(RefCell::new(Vec::<Profile>::new()));
    let syncing = Rc::new(Cell::new(false));
    let pending = Rc::new(Cell::new(None));
    row.connect_selected_notify({
        let choices = choices.clone();
        let pending = pending.clone();
        let syncing = syncing.clone();
        move |row| {
            if !syncing.get() {
                pending.set(choices.borrow().get(row.selected() as usize).copied());
            }
        }
    });
    let group_ref = group.downgrade();
    let row = row.downgrade();
    gtk::glib::spawn_future_local(async move {
        let mut next = Instant::now();
        while row.upgrade().is_some() {
            let choice = pending.take();
            if choice.is_some() || Instant::now() >= next {
                let update = gtk::gio::spawn_blocking(move || {
                    let error = choice.and_then(|p| power_profiles::set(p).err());
                    (power_profiles::read(), error)
                })
                .await;
                let (Some(group), Some(row)) = (group_ref.upgrade(), row.upgrade()) else {
                    break;
                };
                if let Ok((modes, error)) = update {
                    group.set_visible(modes.as_ref().is_some_and(|m| !m.supported.is_empty()));
                    if let Some(modes) = modes.filter(|_| pending.get().is_none()) {
                        syncing.set(true);
                        if *choices.borrow() != modes.supported {
                            let labels = modes
                                .supported
                                .iter()
                                .map(|p| p.label())
                                .collect::<Vec<_>>();
                            row.set_model(Some(&gtk::StringList::new(&labels)));
                            choices.replace(modes.supported.clone());
                        }
                        let current = modes
                            .supported
                            .iter()
                            .position(|p| Some(*p) == modes.active);
                        row.set_selected(current.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
                        row.set_subtitle(error.as_deref().unwrap_or(if current.is_none() {
                            "Custom"
                        } else {
                            ""
                        }));
                        syncing.set(false);
                    }
                }
                next = Instant::now() + Duration::from_secs(3);
            }
            gtk::glib::timeout_future(Duration::from_millis(200)).await;
        }
    });
    group
}
