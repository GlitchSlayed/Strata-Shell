//! Route GApplication activation and remote command lines to the live preferences window.
use adw::{gtk, prelude::*};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use std::{cell::RefCell, rc::Rc};

#[derive(Debug)]
enum Request {
    Present,
    Panel(String),
    WeatherGallery,
}

struct SettingsWindow;

impl Component for SettingsWindow {
    type Init = adw::Application;
    type Input = Request;
    type CommandOutput = ();
    type Output = ();
    type Root = adw::ApplicationWindow;
    type Widgets = Controller<crate::accent_settings::AccentSettings>;

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title("Strata Settings")
            .default_width(980)
            .default_height(700)
            .build()
    }

    fn init(app: Self::Init, root: Self::Root, _: ComponentSender<Self>) -> ComponentParts<Self> {
        root.set_application(Some(&app));
        let widgets = crate::build_preferences(&root);
        ComponentParts {
            model: Self,
            widgets,
        }
    }

    fn update(&mut self, request: Request, _: ComponentSender<Self>, root: &Self::Root) {
        match request {
            Request::Present => {
                if let Some(active) = root.application().and_then(|app| app.active_window()) {
                    active.present();
                } else {
                    root.present();
                }
            }
            Request::Panel(name) => {
                root.present();
                let _ = gtk::prelude::WidgetExt::activate_action(
                    root,
                    "win.panel",
                    Some(&name.to_variant()),
                );
            }
            Request::WeatherGallery => {
                root.present();
                let _ = gtk::prelude::WidgetExt::activate_action(root, "sanket.gallery", None);
            }
        }
    }
}

pub(super) fn connect(app: &adw::Application) {
    let current = Rc::new(RefCell::new(None::<Controller<SettingsWindow>>));
    let open = {
        let current = current.clone();
        move |app: &adw::Application, request| {
            current
                .borrow_mut()
                .get_or_insert_with(|| SettingsWindow::builder().launch(app.clone()).detach())
                .emit(request);
        }
    };
    let activate = open.clone();
    app.connect_activate(move |app| activate(app, Request::Present));
    app.connect_command_line(move |app, line| {
        let options = line.options_dict();
        let request = if options.contains("weather-gallery") {
            Request::WeatherGallery
        } else if let Ok(Some(name)) = options.lookup::<String>("panel") {
            Request::Panel(name)
        } else if options.contains("power") {
            Request::Panel("Power".into())
        } else {
            Request::Present
        };
        open(app, request);
        gtk::glib::ExitCode::SUCCESS
    });
    app.connect_window_removed(move |_, window| {
        if current
            .borrow()
            .as_ref()
            .is_some_and(|c| c.widget().upcast_ref::<gtk::Window>() == window)
        {
            current.borrow_mut().take();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    #[test]
    #[ignore = "requires a GTK display and a private session bus"]
    fn remote_deep_links_reuse_the_preferences_window() {
        const TEST: &str = "settings_window::tests::remote_deep_links_reuse_the_preferences_window";
        const PEER: &str = "STRATA_TEST_SETTINGS_PEER";
        let app = crate::application();
        if let Ok(id) = std::env::var(PEER) {
            app.set_application_id(Some(&id));
            let args: Vec<String> =
                serde_json::from_str(&std::env::var("STRATA_TEST_SETTINGS_ARGS").unwrap()).unwrap();
            assert_eq!(app.run_with_args(&args), gtk::glib::ExitCode::SUCCESS);
            return;
        }
        let id = format!("io.strata.Tests.Settings.p{}", std::process::id());
        app.set_application_id(Some(&id));
        app.register(gio::Cancellable::NONE).unwrap();
        assert!(!app.is_remote());
        app.activate();
        fn wait(mut until: impl FnMut() -> bool) {
            let end = Instant::now() + Duration::from_secs(15);
            while !until() {
                assert!(Instant::now() < end, "timed out waiting for Settings");
                gtk::glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        wait(|| app.windows().iter().any(|w| w.is_visible()));
        let main = app.windows()[0].clone();
        let stack = crate::settings_widgets::find::<gtk::Stack>(main.upcast_ref(), &|stack| {
            stack.child_by_name("Power").is_some()
        })
        .unwrap();
        let send = |args: &[&str]| {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", TEST])
                .env(PEER, &id)
                .env(
                    "STRATA_TEST_SETTINGS_ARGS",
                    serde_json::to_string(args).unwrap(),
                )
                .spawn()
                .unwrap();
            wait(|| child.try_wait().unwrap().is_some());
            assert!(child.wait().unwrap().success());
        };
        send(&["strata-settings", "--power"]);
        wait(|| stack.visible_child_name().as_deref() == Some("Power"));
        send(&["strata-settings", "--panel", "Appearance"]);
        wait(|| stack.visible_child_name().as_deref() == Some("Appearance"));
        assert_eq!(app.windows(), vec![main.clone()]);
        send(&["strata-settings", "--weather-gallery"]);
        let gallery = || {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .find(|w| w.is_visible() && w.transient_for().as_ref() == Some(&main))
        };
        wait(|| gallery().is_some());
        gallery().unwrap().close();
        main.close();
        wait(|| !app.windows().contains(&main));
        app.activate();
        wait(|| app.windows().iter().any(|w| w != &main && w.is_visible()));
        for window in app.windows() {
            window.close();
        }
    }
}
