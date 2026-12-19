mod idle;
mod queue_trace;
mod timer;
mod shutdown;
pub(crate) use shutdown::{handle_shutdown_signals, shutdown_requested};
pub(crate) use timer::ServiceTimer;

use crate::output_timing::{Admission, DEFAULT_REFRESH, FrameQueue, update_nested_mode};
use std::time::Duration;

use smithay::{
    backend::winit::{self, WinitEvent},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Logical, Rectangle, Transform},
};

use crate::Smallvil;

fn near_panel(frame: Rectangle<i32, Logical>, monitor: Rectangle<i32, Logical>) -> bool {
    frame.loc.y < monitor.loc.y + 32 + 5 && frame.overlaps(monitor)
}

fn window_near_panel(space: &smithay::desktop::Space<smithay::desktop::Window>, monitor: Rectangle<i32, Logical>) -> bool {
    space.elements_with_locations().rev().any(|(window, location)| {
        let frame = Rectangle::new(location, window.geometry().size);
        near_panel(frame, monitor)
            && !matches!(
                crate::dash::app_id(window).as_str(),
                "com.rastersoft.ding" | "com.rastersoft.dingtest" | "com.desktop.ding"
            )
    })
}

impl Smallvil {
    pub(crate) fn refresh_night_light(&mut self) -> Option<u16> {
        let temperature = self.shell.night_schedule.temperature(self.shell.config.night_light);
        if temperature != self.shell.night_temperature {
            self.shell.night_temperature = temperature;
            self.shell.invalidate_overlay();
            self.lock.invalidate();
        }
        temperature
    }

    /// A locked output consumes only its locker tree, including when its connector is offline.
    pub(crate) fn output_needs_scene_redraw(&self, output: &Output) -> bool {
        if self.lock.active {
            self.lock.needs_redraw(output)
        } else {
            !self.offline_outputs.contains(output)
        }
    }
}

pub fn init_output(
    event_loop: &mut EventLoop<Smallvil>,
    state: &mut Smallvil,
    kms: Option<std::sync::Arc<crate::kms::native::Connector>>,
    extended_groups: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::render_thread::{Content, Desktop, OutputView, Request, Scene, Worker};
    use smithay::reexports::winit::dpi::{PhysicalSize, Size as HostSize};
    use smithay::reexports::winit::{dpi::LogicalSize, window::WindowAttributes};
    use std::{cell::RefCell, rc::Rc, sync::Arc};
    let mut requested_resolution = state.shell.config.nested_resolution;
    let initial_size = requested_resolution.map_or(
        HostSize::Logical(LogicalSize::new(1280., 800.)),
        |[w, h]| PhysicalSize::new(w, h).into(),
    );
    use crate::presentation::Host;
    let index = state.output_hosts.len();
    let primary = index == 0;
    if primary { shutdown::install(event_loop)?; }
    if let Some(path) = strata_shell::native_display::status_path(&state.socket_name) {
        if let Some(connector) = &kms {
            connector.attach_display_status(strata_shell::native_display::group_path(&path, index), extended_groups);
        } else {
            // The socket name can be reused after a native session exits uncleanly.
            let _ = std::fs::remove_file(path);
        }
    }
    let (host, window_events, redraw_events, output_name, physical) = if let Some(connector) = kms {
        let (ping, events) = smithay::reexports::calloop::ping::make_ping()?;
        let name = connector.name.clone();
        let physical = connector.physical.clone();
        (
            Host::Kms(connector, ping),
            None,
            Some(events),
            name,
            physical,
        )
    } else {
        let (window, events) = winit::init_host(
            WindowAttributes::default()
                .with_surface_size(initial_size)
                .with_fullscreen(std::env::args_os().any(|a| a == "--fullscreen").then_some(
                    smithay::reexports::winit::monitor::Fullscreen::Borderless(None),
                ))
                .with_title("Strata Shell — nested Wayland")
                .with_visible(true),
        )?;
        let physical = PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Smithay".into(),
            model: "Winit".into(),
            serial_number: "Unknown".into(),
        };
        (
            Host::Nested(window),
            Some(events),
            None,
            "winit".to_string(),
            physical,
        )
    };
    let mode = Mode {
        size: host.size(),
        refresh: host.refresh().unwrap_or(DEFAULT_REFRESH),
    };
    let output = Output::new(output_name.clone(), physical);
    let scale = host.scale(&state.shell.config);
    if primary { state.output_scale = scale; }
    let x = state.space.outputs().filter_map(|o| state.space.output_geometry(o))
        .map(|r| r.loc.x + r.size.w).max().unwrap_or(0);
    let origin = (x, 0);
    let _global = output.create_global::<Smallvil>(&state.display_handle);
    if let Host::Kms(connector,_) = &host { for candidate in connector.supported_modes(){output.add_mode(candidate);} }
    output.set_preferred(mode);
    output.change_current_state(
        Some(mode),
        Some(if window_events.is_some() {
            Transform::Flipped180
        } else {
            Transform::Normal
        }),
        Some(smithay::output::Scale::Fractional(scale)),
        Some(origin.into()),
    );

    state.space.map_output(&output, origin);
    if primary { state.shell_output = Some(output.clone()); }
    state.output_hosts.push((output.clone(), host.clone()));
    state.sync_lock_outputs();

    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    let mut host_swipe = if let Host::Nested(window) = &host {
        match (
            window.window().display_handle()?.as_raw(),
            window.window().window_handle()?.as_raw(),
        ) {
            (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) => {
                Some(unsafe { crate::host_swipe::HostSwipe::new(display, surface) })
            }
            _ => None,
        }
    } else {
        None
    };
    let (feedback, finished) = smithay::reexports::calloop::channel::channel();
    let (worker, imports) = Worker::new(host.clone(), output.clone(), index, feedback)?;
    if matches!(&host,Host::Kms(..)) && let Some(path)=strata_shell::native_display::status_path(&state.socket_name) {
        if let Err(error)=worker.install_mode_control(&event_loop.handle(),&strata_shell::native_display::group_path(&path,index)){
            eprintln!("Native mode control unavailable on {output_name}: {error}");
        }
    }
    if primary { imports.advertise(state, worker.importer()); }
    let switcher_rendering = crate::shell::SwitcherRendering::for_device(worker.software_renderer);
    let callbacks = crate::frame_callbacks::pacing::OutputCallbacks::new(&output);
    let completed_callbacks = callbacks.clone();
    let window_callbacks = callbacks.clone();
    if primary {
        let token = timer::install(event_loop, &output, &host, &callbacks)?;
        if matches!(host, Host::Kms(..)) { state.output_service.register(token); }
    }
    struct Feedback {
        admission: Admission,
        callbacks: crate::frame_callbacks::visibility::SnapshotCallbacks,
        lock_generation: Option<u64>,
    }
    let pending = Rc::new(RefCell::new(std::collections::VecDeque::<Feedback>::new()));
    let extra_frames = Rc::new(std::cell::Cell::new(FrameQueue::default()));
    let load = extra_frames.clone();
    let mut queue_trace = queue_trace::Trace::open(&output.name(), index);
    let deferred = Rc::new(std::cell::Cell::new(false));
    let retry = deferred.clone();
    let waiting = pending.clone();
    let completed_output = output.clone();
    let completed_host = host.clone();
    event_loop
        .handle()
        .insert_source(finished, move |event, _, state| {
            use smithay::reexports::calloop::channel::Event;
            let result = match event {
                Event::Msg(Ok(done)) => done,
                Event::Msg(Err(e)) => {
                    state.renderer_failure = Some(format!("Strata renderer: {e}"));
                    state.loop_signal.stop();
                    return;
                }
                Event::Closed => {
                    state
                        .renderer_failure
                        .get_or_insert_with(|| "Strata renderer disconnected".into());
                    state.loop_signal.stop();
                    return;
                }
            };
            let Some(frame) = waiting.borrow_mut().pop_front() else {
                return;
            };
            let mut queue = load.get();
            queue.presented(frame.admission.mode, result.cost);
            if let Some(trace) = &mut queue_trace {
                let dynamic = state.shell.config.dynamic_triple_buffering;
                let limit = queue.capacity(frame.admission.mode, dynamic);
                if let Err(error) = trace.record(frame.admission.mode, result.cost, dynamic, limit, waiting.borrow().len(), result.callback_clock) {
                    eprintln!("Could not record output queue: {error}");
                    queue_trace = None;
                }
            }
            load.set(queue);
            if frame.admission.lock_epoch == state.lock.epoch && frame.lock_generation.is_none_or(|generation| {
                result.presented_lock_tree.is_some_and(|complete| state.confirm_lock_frame(&completed_output, generation, complete))
            }) {
                frame.callbacks.complete(result.windows.as_ref(), &completed_callbacks, state, result.callback_clock);
            }
            if !state.lock.active {
                if let Some(result) = result
                    .capture
                    .filter(|_| frame.admission.lock_epoch == state.lock.epoch)
                {
                    if let Err(e) = result
                        .map_err(|e| -> Box<dyn std::error::Error> { e.into() })
                        .and_then(|c| state.finish_capture(c))
                    {
                        eprintln!("Capture: {e}");
                        state.capture.stop();
                        state.shell.recording = false;
                        state.shell.invalidate_overlay();
                    }
                }
            }
            if retry.replace(false) {
                completed_host.redraw();
            }
        })?;
    let mut idle_desktop = idle::IdleDesktop::default();
    let mut submitted_lock = None;
    let mut blanked_size = None;
    let mut last_revision = None;
    let mut config = Arc::new(state.shell.config.clone());
    let mut transitions = crate::transitions::Transitions::default();
    let native_lookahead = matches!(&host, Host::Kms(..))
        && std::env::var_os("STRATA_PROFILE_KMS_SERIAL").as_deref() != Some(std::ffi::OsStr::new("1"));
    let allow_scanout = matches!(&host, Host::Kms(..)) && std::env::var_os("STRATA_PROFILE_KMS_COMPOSE_ONLY").as_deref() != Some(std::ffi::OsStr::new("1"));
    let allow_sample = cfg!(feature = "vulkan") && match &host {
        Host::Nested(..) => std::env::args_os().any(|arg| arg == "--vulkan-sampled-present"),
        Host::Kms(..) => allow_scanout && std::env::args_os().any(|arg| arg == "--vulkan-kms-present"),
    };
    let window_host = host.clone();
    let window_output = output.clone();
    let mut redraw = move |state: &mut Smallvil| {
        let primary = state.has_shell_controls(&output);
        let offline = state.offline_outputs.contains(&output);
        let exclusive = offline || state.lock.active || (primary && state.capture.due());
        let frame_mode = output.current_mode().unwrap_or(mode);
        let limit = extra_frames
            .get()
            .capacity(frame_mode, state.shell.config.dynamic_triple_buffering);
        let admission = Admission { mode: frame_mode, lock_epoch: state.lock.epoch, exclusive };
        {
            let frames = pending.borrow();
            if !admission.allows(limit, frames.iter().map(|frame| frame.admission)) {
                deferred.set(true);
                return;
            }
        }
        // Also drain replies here when a wake source could not be installed.
        state.apply_output_settings();
        if requested_resolution != state.shell.config.nested_resolution {
            requested_resolution = state.shell.config.nested_resolution;
            if let Some([w, h]) = requested_resolution
                && let Host::Nested(host) = &host
            {
                let _ = host
                    .window()
                    .request_surface_size(PhysicalSize::new(w, h).into());
            }
        }
        let kms_mode=match &host { Host::Kms(connector,_)=>Some(connector.current_mode()), Host::Nested(_)=>None };
        let size=kms_mode.map_or_else(||host.size(),|m|m.size);
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        // A client-requested host resize can take effect before a Resized event.
        if let Some(next)=kms_mode && next!=frame_mode {
            let previous=state.space.output_geometry(&output).unwrap();
            output.change_current_state(Some(next),None,None,None);
            callbacks.mode_changed(state);
            if next.size != frame_mode.size {
                state.arrange_native_outputs(Some((&output,previous)));
                state.output_geometry_changed(&output,previous.size);
                state.lock.invalidate();
                idle_desktop.invalidate();
                submitted_lock=None;
                state.shell.invalidate_overlay();
                last_revision=None;
            }
        } else if matches!(&host,Host::Nested(_)) && frame_mode.size != size {
            let previous = state.space.output_geometry(&output).unwrap().size;
            if update_nested_mode(&output, size, host.refresh()) { callbacks.mode_changed(state); }
            state.output_geometry_changed(&output, previous);
        }
        let frame_mode = output.current_mode().unwrap_or(frame_mode);
        let scale = host.scale(&state.shell.config);
        let scale_changed = scale != output.current_scale().fractional_scale();
        if scale_changed {
            let previous = state.space.output_geometry(&output).unwrap();
            if primary {
                state.output_scale = scale;
                state.refresh_nested_cursor();
            }
            output.change_current_state(
                None,
                None,
                Some(smithay::output::Scale::Fractional(scale)),
                None,
            );
            state.arrange_native_outputs(Some((&output, previous)));
            state.output_geometry_changed(&output, previous.size);
            state.shell.invalidate_overlay();
            transitions = Default::default();
            last_revision = None;
        }
        if primary || scale_changed || state.space.outputs().nth(1).is_none() {
            state.refresh_window_scales(scale_changed);
        }
        let Some(viewport) = crate::window_outputs::OutputViewport::mapped(state, &output) else { return };
        let logical = viewport.geometry.size;
        let temperature = state.refresh_night_light();
        if state.lock.active { state.poll_locker(); }
        if state
            .pending_raise
            .as_ref()
            .is_some_and(|(_, at)| std::time::Instant::now() >= *at)
            && let Some((w, _)) = state.pending_raise.take()
            && !state.lock.active
            && !state.shell.overview
            && !state.shell.quick_open
            && !state.shell.calendar_open
            && state.pointer_preferences.auto_raise()
            && state.pointer_preferences.focus_mode() != "click"
            && let Some(kb) = state.seat.get_keyboard()
            && !kb.is_grabbed()
            && let Some(ptr) = state.seat.get_pointer()
            && !ptr.is_grabbed()
            && state
                .window_under(ptr.current_location())
                .is_some_and(|(v, _)| v == &w)
            && w.toplevel()
                .is_some_and(|t| kb.current_focus().as_ref() == Some(t.wl_surface()))
        {
            state.space.raise_element(&w, true);
        }
        let mut frame = Feedback {
            admission,
            callbacks: Default::default(),
            lock_generation: None,
        };
        let adaptive_sync = match &host {
            Host::Kms(output, _) => state.shell.config.native_adaptive_sync.get(&output.name).copied(),
            Host::Nested(..) => None,
        };
        let content = if offline && !state.lock.active {
            if blanked_size == Some(size) {
                return;
            }
            blanked_size = Some(size);
            idle_desktop.invalidate();
            submitted_lock = None;
            transitions = Default::default();
            last_revision = None;
            Content::Offline
        } else if state.lock.active {
            blanked_size = None;
            let lock_state = (state.lock.epoch, adaptive_sync);
            let same_output = submitted_lock == Some(lock_state);
            let Some((generation, update, snapshot)) = state.lock.prepare(&output, !same_output, &mut frame.callbacks.lock_surface) else {
                state.refresh_output_membership();
                state.popups.cleanup();
                return;
            };
            frame.lock_generation = Some(generation);
            if same_output && update == crate::session_lock::LockUpdate::Unchanged {
                // Exclusive lock frames are confirmed before dispatch gets here.
                callbacks.completed(frame.callbacks.lock_surface, state, crate::output_timing::CallbackClock::Timer);
                state.refresh_output_membership();
                state.popups.cleanup();
                return;
            }
            submitted_lock = Some(lock_state);
            idle_desktop.invalidate();
            last_revision = None;
            transitions = Default::default();
            Content::Lock(snapshot, update, temperature)
        } else {
            blanked_size = None;
            if state
                .app_hold
                .is_some_and(|(start, _)| start.elapsed() >= Duration::from_millis(500))
            {
                if let Some((_, p)) = state.app_hold.take()
                    && state.app_menu_at(p, false)
                {
                    state.touch_target = None;
                }
            }

            if let Some((layout, variant, options)) = state.input_sources.updated() {
                let config = smithay::input::keyboard::XkbConfig {
                    layout: &layout,
                    variant: &variant,
                    options,
                    ..Default::default()
                };
                if let Err(e) = state
                    .seat
                    .get_keyboard()
                    .unwrap()
                    .set_xkb_config(state, config)
                {
                    eprintln!("Keyboard layout: {e}");
                }
                if state.shell.screen_keyboard.visible {
                    state.refresh_keycaps();
                }
            }
            state.poll_switcher();
            let fullscreen = (!primary || (!state.shell.overview && !state.shell.quick_open
                && !state.shell.calendar_open && state.shell.focus.panel.is_none()))
                && !state.shell.fullscreen_restore.is_empty()
                && state.space.elements_with_locations().rev().find(|(w, p)| !w.bbox().is_empty()
                    && viewport.includes(state, w, *p)).is_some_and(|(front, _)| {
                    state
                        .shell
                        .fullscreen_restore.get(front).is_some_and(|placement| placement.output == output)
                });
            if primary && fullscreen != state.shell.panel_hidden {
                state.shell.panel_hidden = fullscreen;
                state.shell.invalidate_overlay();
            }
            state.reconcile_workspaces();
            state.poll_terminal_install();
            if state.shell.overview {
                state.refresh_dash();
                state.poll_app_menu_actions();
            }
            state.update_attached_dialogs();
            let near = primary && state.shell.config.override_panel_background
                && state.shell.config.panel_proximity != crate::config::PanelProximity::Off
                && state.shell.config.blur_panel
                && state.shell.config.blur
                && state
                    .space
                    .output_geometry(&output)
                    .is_some_and(|monitor| window_near_panel(&state.space, monitor));
            if primary && near != state.shell.window_near_panel {
                state.shell.window_near_panel = near;
                state.shell.invalidate_overlay();
            }
            if primary { state.refresh_picker((logical.w, logical.h)); }
            let cursor = state.seat.get_pointer().unwrap().current_location() - viewport.geometry.loc.to_f64();
            state.shell.set_switcher_rendering(switcher_rendering);
            let buffer = primary.then(|| state.shell.buffer(
                &output_name,
                logical.w,
                logical.h,
                state.space.elements().count(),
                scale,
                (cursor.x.floor() as i32, cursor.y.floor() as i32),
            ));
            let workspace_motion = state.swipe_workspace().and_then(|current| {
                state.gestures.workspace_motion(
                    current,
                    state.shell.parked.len(),
                    state.shell.animations_enabled,
                )
            });
            let neighbor=workspace_motion.and_then(|m|m.sample(std::time::Instant::now())).map(|p|if p<state.shell.workspace as f64 {p.floor()}else{p.ceil()} as usize)
            .filter(|i|*i!=state.shell.workspace);
            let key = (state.shell.revision, size);
            let update = if last_revision != Some(key) {
                if *config != state.shell.config {
                    config = Arc::new(state.shell.config.clone());
                }
                last_revision = Some(key);
                buffer.as_ref().map(|buffer| {
                    transitions.update(&state.shell, (logical.w, logical.h), scale, buffer);
                    transitions.clone()
                })
            } else {
                None
            };
            let factor = state.magnifier.factor();
            let view = OutputView {
                magnification: factor,
                focus: if factor > 1. {
                    (cursor.x * scale, cursor.y * scale)
                } else {
                    (0., 0.)
                },
                color: crate::output_color::OutputColor::new(state.output_brightness, temperature),
            };
            let capture = if primary && state.capture.due() {
                match state.capture_request() {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("Capture: {e}");
                        state.capture.stop();
                        state.shell.recording = false;
                        state.shell.invalidate_overlay();
                        None
                    }
                }
            } else {
                None
            };
            let focus_border = state.focus_border();
            let cacheable = state.shell.can_reuse_scene_snapshot() && workspace_motion.is_none()
                && capture.is_none() && !state.capture.recording();
            let revision = cacheable.then(|| idle::DesktopRevision {
                    shell: state.shell.revision,
                    // Picker tiles and side cards can display clients on an empty workspace.
                    clients: if state.space.elements().len() == 0 && !state.shell.overview { 0 } else { state.client_scene_revision },
                    workspace: state.shell.workspace,
                    origin: viewport.geometry.loc,
                    mode: frame_mode,
                    adaptive_sync,
                    scale,
                    view,
                    focus_border,
            });
            let Some(windows) = idle_desktop.windows_for_snapshot(&state.space, revision) else {
                state.refresh_output_membership();
                state.popups.cleanup();
                return;
            };
            let scene = Scene::snapshot(
                state,
                viewport,
                neighbor,
                config.clone(),
                windows,
                focus_border,
                &mut frame.callbacks,
            );
            // Fullscreen describes the live stack. A direct cycle can put a
            // floating candidate over that fullscreen root in the snapshot.
            // Sample the whole projected stack and keep it off direct scanout.
            let cycling = state.shell.switcher.as_ref().is_some_and(|sw| sw.direct.is_some());
            // Even an opaque banner needs its shell raster over fullscreen.
            // Never drop it when its blur profile requires the GLES fallback.
            let banner = primary && state.shell.has_banner();
            let sample_stack = allow_sample && (!fullscreen || cycling || banner);
            let simple_shell = allow_sample && state.shell.can_sample_panel_raster()
                && scene.weather.is_none() && !state.shell.recording && state.shell.power_menu.is_none();
            let hidden_overlay = simple_shell && !banner && scene.panel_hidden && state.shell.focus.panel.is_none()
                && (scene.osd.is_some() || cycling);
            let shell_raster = simple_shell && primary && (banner || (!fullscreen && !scene.panel_hidden));
            let blur_panel = shell_raster && scene.blur_enabled && scene.panel_blur_visible();
            // Quick Settings and Calendar suppress banners. Stacked rasters
            // are excluded by can_sample_panel_raster.
            let popup = scene.regions.popup.or(scene.regions.banner);
            let needs_filter = shell_raster && (blur_panel || popup.is_some());
            let panel_filter = needs_filter.then(|| crate::effects::panel_filters(
                &scene.config, scale as f32, blur_panel, popup.map(|region| region.target),
            )).flatten();
            let shell_raster = shell_raster && (!needs_filter || panel_filter.is_some());
            let eligible = (allow_scanout || allow_sample)
                && (fullscreen || shell_raster || (allow_sample && !primary))
                && scene.tiling == Default::default()
                && (scene.shell_layer_empty || hidden_overlay || shell_raster) && !state.capture.recording()
                && capture.is_none() && workspace_motion.is_none() && view.magnification == 1.
                && ((scene.cycle_border.is_none() && scene.focus_border.is_none())
                    || sample_stack);
            let direct = scene.windows.first().filter(|_| eligible && fullscreen && !cycling && scene.shell_layer_empty
                && allow_scanout && !view.color.active()).and_then(|(win, loc)| {
                crate::kms::native::Candidate::window(win, *loc, logical, size, scale)
            });
            #[cfg(feature = "vulkan")]
            let sampled_client = (eligible && allow_sample).then_some(()).and_then(|_| {
                if sample_stack {
                    let panel = if shell_raster {
                        let raster = buffer.as_ref()?.memory().size();
                        Some((smithay::utils::Rectangle::from_size((raster.w, raster.h).into()), scene.revision))
                    } else { None };
                    let mut stack = scene.clients.as_ref()?.sampled_stack(
                        &scene.windows, logical, size, scale, scene.fullscreen_backdrop, panel,
                    )?;
                    stack.focus = crate::tile_preview::window_outline(&scene).map(|outline| (outline, scale));
                    if panel.is_some() {
                        use crate::config::PanelSurface;
                        let height = crate::output_scale::px(32, scale).min(size.h);
                        let radius = if scene.panel_surface == PanelSurface::ThemeOverBlur {
                            0.
                        } else {
                            scene.config.panel_radius_px(size.w, height, scale)
                        };
                        let corners = scene.config.panel_corners;
                        let radii = [
                            if corners.top() { radius } else { 0. },
                            if corners.bottom() { radius } else { 0. },
                        ];
                        if !scene.panel_hidden && let PanelSurface::Gradient(edge) = scene.panel_surface {
                            stack.gradient = Some(crate::client_scene::PanelGradient {
                                height, radii,
                                bottom: edge == crate::config::GradientEdge::Bottom,
                                color: scene.theme.panel_gradient_color,
                            });
                        }
                        if let Some(((method, radius, effects), separate_popup)) = panel_filter {
                            stack.filters[0] = Some(crate::client_scene::PanelBlur {
                                height: if blur_panel { height } else { 0 },
                                popup: popup.filter(|_| separate_popup.is_none()),
                                radii, method, radius, effects, output_height: size.h, motion: Vec::new(),
                            });
                            if let Some((method, radius, effects)) = separate_popup {
                                stack.filters[1] = Some(crate::client_scene::PanelBlur {
                                    height: 0, popup, radii: [0.; 2], method, radius, effects,
                                    output_height: size.h, motion: Vec::new(),
                                });
                            }
                        }
                    }
                    return Some(stack);
                }
                let (win, loc) = scene.windows.first()?;
                // Match the normal desktop scene: a sole fullscreen stack
                // omits wallpaper and clears to black beneath its surfaces.
                let black = scene.fullscreen_backdrop && scene.windows.len() == 1
                    && !scene.overview && scene.folder_backdrop.is_none();
                scene.clients.as_ref()?.fullscreen_sampled(win, *loc, logical, size, scale, black)
            });
            Content::Desktop(Box::new(Desktop {
                direct,
                #[cfg(feature = "vulkan")]
                sampled_client,
                scene,
                buffer,
                transitions: update,
                motion: workspace_motion,
                view,
                capture,
            }))
        };
        if worker.send(Request {
            adaptive_sync,
            allow_lookahead: native_lookahead && limit > 1 && !exclusive,
            track_windows: frame.callbacks.needs_visibility(),
            content,
            size,
            scale,
        }) {
            pending.borrow_mut().push_back(frame)
        } else {
            state.loop_signal.stop();
        }
        state.refresh_output_membership();
        state.popups.cleanup();
    };
    if let Some(events) = window_events {
        event_loop
            .handle()
            .insert_source(events, move |event, _, state| {
                if let Some(swipe) = &mut host_swipe {
                    swipe.dispatch(state);
                }
                match event {
                    WinitEvent::Resized { size, .. } => {
                        let previous = state.space.output_geometry(&window_output).unwrap().size;
                        if update_nested_mode(&window_output, size, window_host.refresh()) {
                            window_callbacks.mode_changed(state);
                        }
                        if size.w > 0 && size.h > 0 {
                            state.output_geometry_changed(&window_output, previous);
                        }
                    }
                    WinitEvent::CursorApplied { serial, applied } => {
                        state.cursor_applied(serial, applied, &window_callbacks);
                    }
                    WinitEvent::Focus(false) => {
                        state.release_nested_keyboard();
                        state.shell.island.cancel_drag();
                        state.close_window_menu();
                        state.last_client_key = None;
                        state.finish_switch(false);
                        state.adjust_window(smithay::input::keyboard::keysyms::KEY_Escape, false);
                        state.cancel_client_touches();
                        state.touch_target = None;
                        state.keyboard_edge = None;
                        state.app_hold = None;
                        state.shell.preview_drag = None;
                        state.shell.app_menu = None;
                        state.gestures = Default::default();
                    }
                    WinitEvent::Input(event) => {
                        state.process_input_event(&window_output, event);
                        window_host.redraw();
                    }
                    WinitEvent::Redraw => redraw(state),
                    WinitEvent::CloseRequested => state.loop_signal.stop(),
                    _ => (),
                }
            })?;
    } else if let Some(events) = redraw_events {
        event_loop
            .handle()
            .insert_source(events, move |_, _, state| redraw(state))?;
    }

    Ok(())
}

#[cfg(test)]
mod panel_tests {
    use super::*;

    #[test]
    fn proximity_uses_the_output_origin_and_a_five_pixel_margin() {
        let monitor = Rectangle::new((1200, 100).into(), (800, 600).into());
        let near = |x, y| near_panel(Rectangle::new((x, y).into(), (240, 200).into()), monitor);
        assert!(near(1300, 132));
        assert!(near(1300, 136));
        assert!(!near(1300, 137));
        assert!(!near(2000, 130));
        assert!(!near(1300, -101));
    }
}
