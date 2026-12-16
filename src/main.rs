#![allow(irrefutable_let_patterns)]

use strata_shell::{
    accents, accounts, backlight, bluetooth, config, pipeline, power_profiles, shortcuts,
    system_command, tiling_layout,
};
mod agenda;
mod app_grid;
mod app_folders;
mod app_menu;
mod app_window_actions;
mod app_session;
mod appearance_portal;
mod applications;
mod avatar;
mod calendar;
mod wall_clock;
mod panel;
mod translations;
mod clock_locations;
mod tile_preview;
mod tiling;
mod config_watch;
mod device_keys;
mod rfkill;
mod effects;
mod fonts;
mod handlers;
mod directory_watch;
mod output_scale;
mod output_timing;
mod output_color;
mod output_damage;
use strata_shell::session_data;
mod icon_theme;
mod icons;
mod image_effect;
mod island;
mod kawase;
mod kms;
mod presentation;
mod frame_callbacks;
mod magnifier;
mod notifications;
mod notification_sound;
use strata_shell::notification_time;
mod pipeline_gpu;
mod power;
mod quick_settings;
mod render_thread;
mod shell_components;
mod shell_ui;
mod shell_inspector;
mod shell_accessibility;
mod command_history;
mod run_dialog;
mod scene_motion;
mod screen_keyboard;
mod search_index;
mod search_text;
mod session_lock;
mod shell;
mod terminal;
mod workspace_lifetime;
mod theme;
mod transitions;
mod typography;
mod uninstall;
mod window_bindings;
mod window_outputs;
mod window_constraints;
mod xpm;

mod capture;
mod clipboard;
mod client_scene;
mod client_sync;
mod gpu_trace;
mod profiling;
mod osd;
mod audio_level;
mod dash;
mod forecast_range;
mod gestures;
mod grabs;
mod host_swipe;
mod input;
mod input_sources;
mod mouse_bindings;
mod state;
mod system_focus;
mod wallpaper;
mod weather;
mod window_menu;
mod window_picker;
mod window_switcher;
mod output_session;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
pub use state::Smallvil;

#[cfg(feature = "vulkan")]
mod vulkan;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-vulkan")) {
        #[cfg(feature = "vulkan")]
        return vulkan::check(std::env::args_os().skip(2));
        #[cfg(not(feature = "vulkan"))]
        return Err("Vulkan support requires building with --features vulkan".into());
    }
    // GLib reads month names from LC_TIME and alternative digits from LC_CTYPE.
    // Initialize process locales before starting any workers.
    unsafe {
        libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        libc::setlocale(libc::LC_TIME, c"".as_ptr());
        libc::setlocale(libc::LC_MESSAGES, c"".as_ptr());
    }
    notification_time::bind_catalog();
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--profile-kms-outputs")) {
        return kms::native::output_profile::run(std::env::args_os().skip(2));
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-kms")) {
        let mut args = std::env::args_os().skip(2);
        let path = args.next().ok_or("Usage: strata-shell --check-kms CARD [CONNECTOR]")?;
        let output = args.next();
        if args.next().is_some() { return Err("Usage: strata-shell --check-kms CARD [CONNECTOR]".into()); }
        return kms::run(std::path::Path::new(&path), output.as_deref());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--open-run-path")) {
        let line = std::env::args().nth(2).ok_or("missing path")?;
        std::process::exit(run_dialog::open_path(&line));
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--session-client")) {
        return Ok(app_session::start_client()?);
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--launch-desktop")) {
        let id = std::env::args().nth(2).ok_or("missing desktop entry ID")?;
        app_session::run_desktop_entry(&id, None)?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref()==Some(std::ffi::OsStr::new("--install-style")){return theme::install_style(std::path::Path::new(&std::env::args_os().nth(2).ok_or("missing stylesheet")?));}
    if std::env::args().nth(1).as_deref()==Some("--startup-apps"){
        use gio::prelude::*;
        for (_,app) in strata_shell::startup::entries(){
            if app.shows_in(None) && let Err(e)=app.launch(&[],gio::AppLaunchContext::NONE){eprintln!("Startup application {}: {e}",app.name());}
        }
        return Ok(())
    }
    if std::env::args().nth(1).as_deref() == Some("--desktop-action") {
        let mut args = std::env::args().skip(2);
        let id = args.next().ok_or("missing desktop entry ID")?;
        let action = args.next().ok_or("missing desktop action")?;
        return app_session::run_desktop_entry(&id, Some(&action));
    }
    if std::env::args().nth(1).as_deref() == Some("--appearance-portal") {
        return appearance_portal::serve(false);
    }
    if std::env::args().nth(1).as_deref()==Some("--session-settings-portal") {return appearance_portal::serve(true);}
    if std::env::args().any(|arg| arg == "--help") {
        println!(
            "Strata Shell (Wayland)\nUsage: strata-shell [--vulkan-present | --vulkan-sampled-present] [--check-vulkan --bridge | --check-vulkan --sampled-bridge | --check-vulkan [--nested] [--composition | --dmabuf] [DRM_NODE]] [--kms CARD CONNECTOR [--mirror CONNECTOR]... [--extend CONNECTOR [--mirror CONNECTOR]...]...] [--fullscreen] [--command EXECUTABLE] [--overview] [--quick-settings] [--calendar] [--run-dialog] [--search TEXT] [--allow-software-rendering] [--shared-session-bus] [--inspect]\nNested mode requires a Wayland host. --kms presents on an active DRM connector. --extend places another logical monitor to its right. Use --profile-kms-outputs CARD CONNECTOR CONNECTOR [--frames N] on a dedicated test card to profile independent native presentation. See README.md for controls."
        );
        return Ok(());
    }
    let blit_present = std::env::args_os().any(|arg| arg == "--vulkan-present");
    let sampled_present = std::env::args_os().any(|arg| arg == "--vulkan-sampled-present");
    if blit_present && sampled_present {
        return Err("choose only one Vulkan presentation method".into());
    }
    if blit_present || sampled_present {
        if !cfg!(feature = "vulkan") {
            return Err("Vulkan presentation requires building with --features vulkan".into());
        }
        if std::env::args_os().any(|arg| arg == "--kms") {
            return Err("Vulkan presentation requires a nested Wayland session".into());
        }
    }
    let kms = kms::native::Selection::parse(std::env::args_os().skip(1))?
        .map(kms::native::Connector::open_session).transpose()?.unwrap_or_default();
    if kms.is_empty() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Err(
            "Nested mode requires an existing Wayland session (WAYLAND_DISPLAY is unset).".into(),
        );
    }
    init_logging();

    let mut event_loop: EventLoop<Smallvil> = EventLoop::try_new()?;
    profiling::start(event_loop.get_signal())?;

    let display: Display<Smallvil> = Display::new()?;

    let shared_bus = std::env::args().any(|arg| arg == "--shared-session-bus");
    let mut state = Smallvil::new(&mut event_loop, display, shared_bus, if !kms.is_empty() { "seat0" } else { "winit" });
    if std::env::args().any(|arg| arg == "--inspect") {
        shell_inspector::start(&event_loop, &state.socket_name)?;
    }
    state.kms_profile = kms::client_profile::ClientProfile::configured(kms.first().map(AsRef::as_ref));
    state.shell.rfkill.start();
    state.shell.overview = std::env::args().any(|arg| arg == "--overview");
    state.shell.quick_open = std::env::args().any(|arg| arg == "--quick-settings");
    state.shell.calendar_open = std::env::args().any(|arg| arg == "--calendar");
    if let Some(query) = std::env::args().skip_while(|arg| arg != "--search").nth(1) {
        state.shell.overview = true;
        state.shell.query = query;
    }

    if std::env::args().any(|arg| arg == "--applications") {
        state.shell.overview = true;
        state.shell.grid_open = true;
    }
    if std::env::args().any(|arg| arg == "--run-dialog") {
        state.open_run_dialog();
    }
    if kms.is_empty() {
        crate::output_session::init_output(&mut event_loop, &mut state, None, 0)?;
    } else {
        let extended_groups = kms.len() - 1;
        for connector in &kms {
            crate::output_session::init_output(&mut event_loop, &mut state, Some(connector.clone()), extended_groups)?;
        }
        if let Err(error) = kms::native::hotplug::install(&event_loop.handle(), kms) {
            eprintln!("Native display hotplug notifications unavailable: {error}");
        }
        state.arrange_native_outputs(None);
    }

    if !shared_bus {
        match app_session::Session::start(&state.socket_name) {
            Ok(session) => state.app_session = Some(session),
            Err(e) => eprintln!("Strata app appearance integration unavailable: {e}"),
        }
    }
    match notifications::Service::new(
        state
            .app_session
            .as_ref()
            .map(app_session::Session::address),
        state.shell.config.keep_pinned,
    ) {
        Ok(service) => state.shell.notifications = Some(service),
        Err(error) => eprintln!("Strata notification service unavailable: {error}"),
    }
    state.shell.weather.address = state.app_session.as_ref().map(|s| s.address().to_string());
    state.shell.agenda = agenda::Agenda::new(
        state
            .app_session
            .as_ref()
            .map(app_session::Session::address),
    )
    .ok();
    // Child processes receive this socket through Command::env in launch().
    eprintln!(
        "Strata Wayland socket: {}",
        state.socket_name.to_string_lossy()
    );

    if !strata_shell::startup::entries().is_empty(){
        state.spawn_program(std::env::current_exe()?.to_str().ok_or("invalid executable path")?,&["--startup-apps".into()],None)?;
    }
    // Spawn a test client, that will run under Smallvil
    if let Some(command) = std::env::args().skip_while(|s| s != "--command").nth(1) {
        state.launch(&command);
    }

    let accessibility = shell_accessibility::start(&event_loop, &state, shared_bus)
        .inspect_err(|error| eprintln!("Strata shell accessibility unavailable: {error}"))
        .ok();
    event_loop.run(None, &mut state, |state| {
        let all_offline = state.offline_outputs.len() == state.output_hosts.len();
        if let Err(error) = state.output_service.update(&state.loop_handle, all_offline, state.lock.needs_service()) {
            state.renderer_failure = Some(format!("Could not schedule session services: {error}"));
            state.loop_signal.stop();
        }
        // Smithay can apply many synchronized surfaces in one dispatch.
        if state.take_client_redraw_request() {
            for (output, host) in &state.output_hosts {
                if state.output_needs_scene_redraw(output) {
                    host.redraw();
                }
            }
        }
        if let Some(bridge) = &accessibility { bridge.refresh(state); }
        // Protocol replies, configure events and buffer releases can arrive without a frame.
        let _ = state.display_handle.flush_clients();
    })?;

    if let Some(error)=state.renderer_failure.take(){return Err(error.into());}
    Ok(())
}

fn init_logging() {
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }
}
