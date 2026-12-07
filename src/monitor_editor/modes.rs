//! Preview one scanout group's resolution and refresh rate before keeping the choice.
use super::{Editor, Layout};
use adw::{gtk, prelude::*};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use strata_shell::native_display::{mode::Mode, monitors::Session};

pub(super) fn add(
    editor: &Rc<Editor>,
    group: &adw::PreferencesGroup,
    session: &Session,
    index: usize,
    clean: bool,
) {
    let head = &session.heads[index];
    let current = Mode {
        width: head.pixels[0],
        height: head.pixels[1],
        refresh_mhz: head.refresh_mhz,
    };
    let choices = head.modes.clone();
    let labels = choices.iter().map(ToString::to_string).collect::<Vec<_>>();
    let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
    let row = adw::ComboRow::builder()
        .title("Resolution and refresh rate")
        .model(&model)
        .selected(choices.iter().position(|&m| m == current).unwrap_or(0) as u32)
        .sensitive(clean && choices.len() > 1)
        .build();
    group.add(&row);
    let button = gtk::Button::with_label("Preview");
    button.set_valign(gtk::Align::Center);
    button.set_sensitive(false);
    button.update_property(&[gtk::accessible::Property::Label("Preview display mode")]);
    let action = adw::ActionRow::builder().title("Test display mode").build();
    if !clean {
        action.set_subtitle("Apply the monitor positions before testing a mode.");
    }
    action.add_suffix(&button);
    group.add(&action);
    let current_index = row.selected();
    let weak_button = button.downgrade();
    row.connect_selected_notify(move |r| {
        if let Some(b) = weak_button.upgrade() {
            b.set_sensitive(clean && r.selected() != current_index);
        }
    });
    let session = session.clone();
    let weak = Rc::downgrade(editor);
    button.connect_clicked(move |b| {
        let Some(e) = weak.upgrade() else { return };
        let Some(window) = b.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let Some(&selected) = choices.get(row.selected() as usize) else {
            return;
        };
        e.options.set_sensitive(false);
        e.map.set_sensitive(false);
        e.message.set_text("Testing display mode…");
        let session = session.clone();
        gtk::glib::spawn_future_local(async move {
            let trial = gio::spawn_blocking(move || session.preview(index, selected)).await;
            let result = match trial {
                Ok(Ok(trial)) => {
                    let confirm = adw::MessageDialog::new(
                        Some(&window),
                        Some("Keep this display mode?"),
                        Some(&selected.to_string()),
                    );
                    confirm.add_response("revert", "Revert");
                    confirm.add_response("keep", "Keep Changes");
                    confirm.set_default_response(Some("revert"));
                    confirm.set_close_response("revert");
                    let deadline = trial.deadline;
                    let weak = confirm.downgrade();
                    let editor = Rc::downgrade(&e);
                    gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
                        let Some(dialog) = weak.upgrade() else {
                            return gtk::glib::ControlFlow::Break;
                        };
                        if !dialog.is_visible() {
                            return gtk::glib::ControlFlow::Break;
                        }
                        if editor.upgrade().is_some_and(|e| {
                            e.layout
                                .borrow()
                                .native
                                .as_ref()
                                .is_some_and(|s| !s.heads[index].disconnected.is_empty())
                        }) {
                            dialog.response("revert");
                            return gtk::glib::ControlFlow::Break;
                        }
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        let left = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
                        if left == 0 {
                            dialog.response("revert");
                            return gtk::glib::ControlFlow::Break;
                        }
                        dialog.set_body(&format!(
                            "{selected}\nPrevious mode returns in {left} seconds."
                        ));
                        gtk::glib::ControlFlow::Continue
                    });
                    let keep =
                        window.is_visible() && confirm.clone().choose_future().await == "keep";
                    confirm.close();
                    gio::spawn_blocking(move || trial.finish(keep))
                        .await
                        .map_err(|_| "The display worker disconnected".to_owned())
                        .and_then(|r| r)
                }
                Ok(Err(e)) => Err(e),
                Err(_) => Err("The display worker disconnected".into()),
            };
            match gio::spawn_blocking(Layout::load).await {
                Ok(Ok(layout)) => {
                    *e.baseline.borrow_mut() = layout.clone();
                    e.selected.set(index.min(layout.monitors.len() - 1));
                    *e.layout.borrow_mut() = layout;
                    e.options.set_sensitive(true);
                    e.map.set_sensitive(true);
                    e.message.set_text(&result.err().unwrap_or_default());
                    e.refresh();
                }
                _ => e
                    .message
                    .set_text("Display configuration changed. Reopen Displays."),
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_widgets::find;
    #[test]
    #[ignore = "requires the isolated VKMS display-mode session"]
    fn native_mode_dialog_previews_reverts_and_keeps() {
        assert_eq!(
            std::env::var("STRATA_TEST_NATIVE_MODES").as_deref(),
            Ok("1")
        );
        exercise(&["revert", "keep"]);
    }

    #[test]
    #[ignore = "requires the disposable dual-connector VKMS guest"]
    fn native_hotplug_reverts_the_open_dialog_and_recovers_controls() {
        assert_eq!(
            std::env::var("STRATA_TEST_NATIVE_HOTPLUG").as_deref(),
            Ok("1")
        );
        exercise(&["disconnect"]);
    }

    fn exercise(responses: &[&str]) {
        adw::init().unwrap();
        let layout = Layout::load().unwrap();
        let selected = layout
            .native
            .as_ref()
            .unwrap()
            .heads
            .iter()
            .position(|h| h.connectors.iter().any(|c| c == "Virtual-1"))
            .unwrap();
        let window = adw::Window::builder()
            .default_width(680)
            .default_height(540)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let header = adw::HeaderBar::new();
        let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&header);
        content.append(&view);
        window.set_content(Some(&content));
        Editor::build(view.clone(), header, window.clone(), layout);
        window.present();
        let find_combo = |title: &str| {
            find::<adw::ComboRow>(view.upcast_ref(), &|r| r.title() == title).unwrap()
        };
        find_combo("Monitor").set_selected(selected as u32);
        fn wait<T>(mut f: impl FnMut() -> Option<T>) -> T {
            let deadline = Instant::now() + Duration::from_secs(45);
            loop {
                if let Some(result) = f() {
                    return result;
                }
                assert!(Instant::now() < deadline, "Display-mode editor timed out");
                gtk::glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        for &response in responses {
            let combo = find_combo("Resolution and refresh rate");
            let labels = combo
                .model()
                .unwrap()
                .downcast::<gtk::StringList>()
                .unwrap();
            let index = (0..labels.n_items())
                .find(|&i| labels.string(i).unwrap().starts_with("640 × 480 at 59.94"))
                .unwrap();
            combo.set_selected(index);
            let preview = find::<gtk::Button>(view.upcast_ref(), &|b| {
                b.label().as_deref() == Some("Preview")
            })
            .unwrap();
            assert!(preview.is_sensitive());
            preview.emit_clicked();
            let confirm = wait(|| {
                gtk::Window::list_toplevels()
                    .into_iter()
                    .filter_map(|w| w.downcast::<adw::MessageDialog>().ok())
                    .find(|d| d.is_visible())
            });
            let during = Session::load().unwrap().unwrap();
            assert_eq!(
                during.heads[selected].pixels,
                [640, 480],
                "trial before {response}"
            );
            if response == "disconnect" {
                let cable = "/sys/kernel/config/vkms/dual/connectors/d0/status";
                std::fs::write(cable, "2").unwrap();
                wait(|| {
                    let row = find::<adw::ActionRow>(view.upcast_ref(), &|r| {
                        r.title() == "Disconnected"
                    })?;
                    (!confirm.is_visible()
                        && row.is_sensitive()
                        && row.subtitle().as_deref() == Some("Virtual-1"))
                    .then_some(())
                });
                assert!(
                    find::<adw::ComboRow>(view.upcast_ref(), &|r| r.title()
                        == "Resolution and refresh rate")
                    .is_none()
                );
                let offline = Session::load().unwrap().unwrap();
                assert_eq!(offline.heads[selected].pixels, [800, 600]);
                assert_eq!(offline.heads[selected].disconnected, ["Virtual-1"]);
                std::fs::write(cable, "1").unwrap();
                wait(|| {
                    find::<adw::ComboRow>(view.upcast_ref(), &|r| {
                        r.title() == "Resolution and refresh rate" && r.is_sensitive()
                    })
                });
            } else {
                confirm.response(response);
            }
            wait(|| {
                (view.is_sensitive()
                    && find_combo("Resolution and refresh rate").is_sensitive()
                    && find_combo("Resolution and refresh rate") != combo)
                    .then_some(())
            });
            let after = Session::load().unwrap().unwrap();
            assert_eq!(
                after.heads[selected].pixels,
                if response == "keep" {
                    [640, 480]
                } else {
                    [800, 600]
                }
            );
        }
        window.close();
    }
}
