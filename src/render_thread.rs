//! Graphics resources are created, used and destroyed on this thread. The Wayland
//! dispatch loop bounds outstanding snapshots per output and stays available for input.
mod lock;
mod presentation;
mod display_modes;
use crate::{
    Smallvil,
    config::Config,
    client_sync::{Import, OutputImports},
    output_color::OutputColor,
    output_damage::DamageSet,
    transitions::Transitions,
    window_switcher::SavedWindow,
};
use smithay::{
    backend::{
        renderer::{
            Bind, Frame, ImportDma, Renderer,
            element::{
                memory::MemoryRenderBuffer,
                surface::SurfaceTreeSnapshot,
            },
        },
    },
    output::Output,
    reexports::calloop::channel::Sender,
    utils::{Physical, Rectangle, Size, Transform},
};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use crate::profiling::FrameOrigin;

type Error = Box<dyn std::error::Error>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeatherLayer {
    pub bounds: Rectangle<i32, Physical>,
    pub kind: i32,
    pub night: bool,
}

pub struct Scene {
    pub wallpaper:crate::wallpaper::Selection,
    pub osd: Option<crate::osd::Display>,
    pub scale: f64,
    pub logical: (i32, i32),
    pub tiling: crate::tiling::Preview,
    pub cycle_border:Option<crate::tiling_layout::Area>,
    pub focus_border: Option<crate::tiling_layout::Area>,
    pub mode: crate::scene_motion::View,
    // Consumed on the first composited draw. Retained animation frames use the imported stack.
    pub(crate) clients: Option<crate::client_scene::ClientScene>,
    pub windows: Vec<SavedWindow>,
    pub sticky: Vec<SavedWindow>,
    pub neighbor: Vec<SavedWindow>,
    pub fullscreen_backdrop: bool,
    pub neighbor_fullscreen_backdrop: bool,
    pub workspace: usize,
    pub workspace_peeks: [Option<crate::shell_ui::overview::WorkspacePeek>; 2],
    pub tiles: Vec<crate::window_picker::Tile>,
    pub switcher_art: [Arc<[crate::shell_ui::sprites::Page]>; 2],
    pub switcher_tiles:Vec<crate::window_picker::Tile>,
    pub config: Arc<Config>,
    pub theme: crate::theme::Theme,
    pub overview: bool,
    pub overview_blur: Option<crate::config::BlurTarget>,
    folder_grid: Option<Arc<crate::app_grid::Grid>>,
    pub folder_surface: Option<Rectangle<i32, Physical>>,
    pub preview: bool,
    pub panel_hidden: bool,
    pub shell_layer_empty: bool,
    pub panel_surface: crate::config::PanelSurface,
    panel_opacity: u8,
    pub panel_underlay: [u8; 4],
    pub blur_enabled: bool,
    pub animations_enabled: bool,
    pub dialog: bool,
    pub regions: crate::shell::BlurRegions,
    pub folder_backdrop: Option<MemoryRenderBuffer>,
    pub overview_chrome: Option<MemoryRenderBuffer>,
    pub banner_underlay: Option<MemoryRenderBuffer>,
    pub weather: Option<WeatherLayer>,
    pub revision: u64,
}
impl Scene {
    /// Stable desktop and picker layers can combine raster differences with foreground sprite damage.
    fn can_use_raster_damage(&self, old: &Self) -> bool {
        let stacked = self.banner_underlay.is_some();
        if stacked != old.banner_underlay.is_some() || self.dialog != old.dialog {
            return false;
        }
        // For a single raster the modal dim is stable while the dialog stays open.
        // A split raster also needs its lower layer tracked. Switcher thumbnails
        // and badges can change the backdrop independently of those pixels.
        // Picker clients have separate damage tracking. The shell raster only
        // covers chrome when both previews sample the same placed surface trees.
        let picker = self.overview && old.overview && self.preview && old.preview
            && !stacked && self.mode.same_picker_geometry(old.mode)
            && self.workspace_peeks == old.workspace_peeks
            && self.overview_blur == old.overview_blur
            && self.theme.dock_radius == old.theme.dock_radius
            && self.tiles.len() == old.tiles.len()
            && self.tiles.iter().zip(&old.tiles).all(|(a, b)| a.same_preview(b));
        let compatible = |scene: &Self| {
            let tracked = !stacked || (scene.regions.popup.is_some_and(|r| matches!(r.target,
                crate::config::BlurTarget::RunDialog | crate::config::BlurTarget::WindowMenu))
                && scene.switcher_tiles.is_empty() && scene.switcher_art.iter().all(|pages| pages.is_empty()));
            tracked && scene.overview_chrome.is_none()
                && scene.folder_backdrop.is_none()
                && (picker || (!scene.overview && scene.tiles.is_empty()))
                && scene.tiling == Default::default() && scene.focus_border.is_none() && scene.cycle_border.is_none()
        };
        compatible(self) && compatible(old) && (picker || self.mode.same_desktop_geometry(old.mode))
            && self.switcher_tiles.len() == old.switcher_tiles.len()
            && self.switcher_tiles.iter().zip(&old.switcher_tiles).all(|(a, b)| a.same_preview(b))
            && Arc::ptr_eq(&self.config, &old.config) && self.regions.popup == old.regions.popup
            && self.fullscreen_backdrop == old.fullscreen_backdrop
            && self.weather == old.weather
            && (self.weather.is_none() || self.animations_enabled == old.animations_enabled)
            && self.logical == old.logical && self.workspace == old.workspace
            && self.panel_surface == old.panel_surface && self.panel_hidden == old.panel_hidden
            && self.panel_underlay == old.panel_underlay && self.panel_opacity == old.panel_opacity
            && self.theme.panel_gradient_color == old.theme.panel_gradient_color
            && self.blur_enabled == old.blur_enabled && self.wallpaper == old.wallpaper
    }

    fn overview_behind_panel(&self) -> bool {
        self.overview && matches!(self.panel_surface, crate::config::PanelSurface::Transparent | crate::config::PanelSurface::Gradient(_))
    }

    pub fn panel_blur_visible(&self) -> bool {
        !self.panel_hidden && self.panel_opacity < 255 &&
            matches!(self.panel_surface, crate::config::PanelSurface::Pipeline | crate::config::PanelSurface::ThemeOverBlur)
    }

    pub fn overview_bounds(&self, size: Size<i32, Physical>) -> Rectangle<i32, Physical> {
        let top = if self.overview_behind_panel() || (self.panel_surface.uses_pipeline_fill() && self.config.panel_is_rounded()) {
            0
        } else {
            crate::output_scale::px(32, self.scale).min(size.h)
        };
        Rectangle::new((0, top).into(), (size.w, size.h - top).into())
    }

    fn folder_rect(grid: &crate::app_grid::Grid, scale: f64) -> Option<Rectangle<i32, Physical>> {
        grid.dialog.map(|rect| {
            let (x, y, w, h) = crate::output_scale::rect(rect, scale);
            Rectangle::new((x, y).into(), (w, h).into())
        })
    }

    pub fn overview_filter_bounds(&self, size: Size<i32, Physical>) -> Rectangle<i32, Physical> {
        if self.overview_blur == Some(crate::config::BlurTarget::AppFolder) && !self.config.blur_behind_folders
            && let Some(rect) = self.folder_grid.as_ref().and_then(|grid| Self::folder_rect(grid, self.scale))
        {
            return rect;
        }
        self.overview_bounds(size)
    }

    pub fn snapshot(
        state: &Smallvil,
        viewport: crate::window_outputs::OutputViewport<'_>,
        neighbor: Option<usize>,
        config: Arc<Config>,
        mut windows: Vec<SavedWindow>,
        focus_border: Option<crate::tiling_layout::Area>,
        callbacks: &mut crate::frame_callbacks::visibility::SnapshotCallbacks,
    ) -> Self {
        let s = &state.shell;
        let size = (viewport.geometry.size.w, viewport.geometry.size.h);
        let cycle_border = state.direct_cycle_preview(&mut windows).and_then(|r| viewport.local_rect(r));
        let fullscreen_backdrop = viewport.project_stack(state, &mut windows);
        let controls = viewport.shell_controls;
        let overview = controls && s.overview;
        let regions = if controls {
            let logical = s.blur_regions(size);
            let physical = |r: crate::shell::BlurRegion| {
                (s.blur_theme(r.target).backdrop(true)[3] < 255).then(|| r.physical(viewport.scale))
            };
            crate::shell::BlurRegions { popup: logical.popup.and_then(physical), banner: logical.banner.and_then(physical) }
        } else {
            Default::default()
        };
        let panel_surface = config.panel_surface(overview, s.blur_enabled(), s.window_near_panel);
        let theme = if overview { crate::theme::Theme::new(false, config.accent) } else { s.theme };
        let overview_blur = overview.then(|| s.overview_blur_target()).flatten();
        let folder_grid = (overview_blur == Some(crate::config::BlurTarget::AppFolder))
            .then(|| s.components.grid(size.0, size.1, s.theme.app_grid, true));
        let folder_surface = (overview_blur == Some(crate::config::BlurTarget::AppFolder)
            && config.blur_behind_folders && config.blur_profile(crate::config::BlurTarget::AppFolder).is_none_or(|p| p.opacity < 255)
            && theme.folder_dialog(&config, true).backdrop(false)[3] < 255)
            .then(|| folder_grid.as_ref().and_then(|grid| Self::folder_rect(grid, viewport.scale))).flatten();
        let capture_desktop = !overview || neighbor.is_some();
        let mut neighbor: Vec<SavedWindow> = neighbor
            .into_iter()
            .flat_map(|i| s.parked[i].iter().rev().cloned())
            .collect();
        let neighbor_fullscreen_backdrop = viewport.project_stack(state, &mut neighbor);
        let switcher_tiles: Vec<_> = s
            .switcher
            .iter()
            .filter(|_| controls)
            .flat_map(|sw| sw.preview_windows(size, s.theme.switcher))
            .filter_map(|(w, bounds)| crate::window_picker::Tile::thumbnail(w, bounds))
            .collect();
        let mut clients = crate::client_scene::ClientScene::default();
        if capture_desktop {
            for (window, _) in windows.iter().chain(&neighbor) {
                clients.capture(window, callbacks);
            }
        }
        let workspace_peeks = if overview {
            s.workspace_peeks(size)
        } else {
            [None; 2]
        };
        let mut tiles = if controls {
            s.tiles.clone()
        } else {
            Vec::new()
        };
        // Side cards stay out of picker selection and caption/close controls.
        tiles.extend(
            workspace_peeks
                .into_iter()
                .flatten()
                .filter_map(|page| crate::window_picker::Tile::workspace(page, viewport, state)),
        );
        for tile in tiles.iter().chain(&switcher_tiles) {
            for window in tile.windows() {
                clients.capture(window, callbacks);
            }
        }
        Self {
            folder_surface,
            folder_grid,
            overview_blur,
            panel_surface,
            panel_underlay: if overview { theme.overview_fill(&config, overview_blur) } else { [0; 4] },
            panel_opacity: theme.panel_fill(&config, panel_surface)[3],
            blur_enabled: controls && s.blur_enabled(),
            osd: controls.then(|| s.osd.clone()).flatten(),wallpaper:s.wallpaper.clone(),
            scale: viewport.scale,
            logical: size,
            tiling: viewport.tiling_preview(&s.tiling_preview),
            cycle_border,
            focus_border: focus_border.filter(|_| cycle_border.is_none()).and_then(|r| viewport.local_rect(r)),
            mode: if controls { crate::scene_motion::View::from_shell(s, size, viewport.scale) }
                else { crate::scene_motion::View::workspace(viewport.scale) },
            sticky: windows
                .iter()
                .filter(|(w, _)| s.sticky.contains(w))
                .cloned()
                .collect(),
            windows,
            workspace: s.workspace,
            workspace_peeks,
            clients: Some(clients),
            neighbor,
            fullscreen_backdrop,
            neighbor_fullscreen_backdrop,
            tiles,
            switcher_art: if controls { [s.switcher_icons.pages(), s.switcher_caption.pages()] } else { Default::default() },
            switcher_tiles,
            config,
            theme: s.theme,
            overview,
            preview: s.query.is_empty() && !s.grid_open,
            panel_hidden: !controls || s.panel_hidden,
            shell_layer_empty: !controls || s.panel_hidden && s.panel_only() && s.focus.panel.is_none() && !s.recording,
            animations_enabled: s.animations_enabled,
            dialog: controls && s.run_dialog.is_some(),
            regions,
            folder_backdrop: controls.then(|| s.folder_backdrop.clone()).flatten(),
            overview_chrome: controls.then(|| s.overview_chrome.clone()).flatten(),
            banner_underlay: controls.then(|| s.banner_underlay.clone()).flatten(),
            revision: s.revision,
            weather: controls.then(|| s.weather_rect(size)).flatten()
                .zip(s.weather.report.as_ref())
                .filter(|_| {
                    s.run_dialog.is_none() && s.switcher.is_none() && s.window_menu.is_none()
                })
                .map(|((x, y, width, height), f)| {
                    let left = if s.calendar_preferences.layout.rtl {
                        x + width - 12 - crate::weather::SCENE_WIDTH
                    } else { x + 12 };
                    let extent = crate::weather::SCENE_HEIGHT;
                    let origin_x = left + (crate::weather::SCENE_WIDTH - extent) / 2;
                    let origin_y = y + (height - extent) / 2;
                    let (x, y, w, h) = crate::output_scale::rect((origin_x, origin_y, extent, extent), viewport.scale);
                    WeatherLayer {
                        bounds: Rectangle::new((x, y).into(), (w, h).into()),
                        kind: crate::weather::kind(&f.icon),
                        night: f.icon.contains("night"),
                    }
                }),
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
pub struct OutputView {
    pub magnification: f64,
    pub focus: (f64, f64),
    pub color: OutputColor,
}

pub struct Desktop {
    pub direct: Option<crate::kms::native::Candidate>,
    #[cfg(feature = "vulkan")]
    pub sampled_client: Option<crate::client_scene::SampledScene>,
    pub scene: Scene,
    pub buffer: Option<MemoryRenderBuffer>,
    pub transitions: Option<Transitions>,
    pub motion: Option<crate::gestures::WorkspaceMotion>,
    pub view: OutputView,
    pub capture: Option<crate::capture::Request>,
}
pub enum Content {
    Offline,
    Desktop(Box<Desktop>),
    Lock(Option<Arc<SurfaceTreeSnapshot>>, crate::session_lock::LockUpdate, Option<u16>),
}
pub struct Request {
    pub adaptive_sync: Option<bool>,
    pub allow_lookahead: bool,
    pub track_windows: bool,
    pub scale: f64,
    pub size: Size<i32, Physical>,
    pub content: Content,
}
impl Request {
    fn can_overlap(&self) -> bool {
        // A sampled native client writes the next shared slot directly.
        // Unlike a GLES stage, it cannot be prepared during its retiring flip.
        #[cfg(feature = "vulkan")]
        if matches!(&self.content, Content::Desktop(d) if d.sampled_client.is_some()) {
            return false;
        }
        self.allow_lookahead && matches!(&self.content, Content::Desktop(desktop)
            if desktop.scene.config.dynamic_triple_buffering && desktop.capture.is_none() && desktop.direct.is_none())
    }
}

#[derive(Default)]
pub struct Done {
    pub(crate) callback_clock: crate::output_timing::CallbackClock,
    pub windows: Option<crate::frame_callbacks::visibility::PresentedWindows>,
    pub cost: crate::output_timing::FrameCost,
    /// Set once the output represents the lock frame. Records whether all mapped
    /// attachments imported successfully and can be reused on a later commit.
    pub presented_lock_tree: Option<bool>,
    pub capture: Option<Result<crate::capture::Captured, String>>,
}
enum RenderMessage { Frame(Request, Option<Instant>), Import(Import), Display(display_modes::Request), ModeSaved(display_modes::Request, Result<(),String>), AssetsReady }

pub struct Worker {
    pub software_renderer: bool,
    trace_queue: bool,
    sender: Option<Arc<mpsc::Sender<RenderMessage>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Worker {
    pub fn importer(&self) -> impl Fn(Import) + use<> {
        let sender = Arc::downgrade(self.sender.as_ref().unwrap());
        move |request| {
            if let Some(sender) = sender.upgrade() {
                let _ = sender.send(RenderMessage::Import(request));
            }
        }
    }

    pub fn send(&self, frame: Request) -> bool {
        let queued_at = self.trace_queue.then(Instant::now);
        self.sender.as_ref().unwrap().send(RenderMessage::Frame(frame, queued_at)).is_ok()
    }
    pub fn new(
        host: crate::presentation::Host,
        output: Output,
        index: usize,
        done: Sender<Result<Done, String>>,
    ) -> Result<(Self, OutputImports), Error> {
        // Dispatch limits outstanding snapshots. Asset completions share the mailbox
        // so a sleeping renderer wakes even when the last snapshot was static.
        let (sender, receiver) = mpsc::channel();
        let sender = Arc::new(sender);
        let mode_sender = Arc::downgrade(&sender);
        let weak = mode_sender.clone();
        let wake_assets = Arc::new(move || {
            if let Some(sender) = weak.upgrade() {
                let _ = sender.send(RenderMessage::AssetsReady);
            }
        });
        let (ready, startup) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("strata-render".into())
            .spawn(move || {
                let (mut render, software_renderer) = match Render::new(host, output, index, wake_assets, done.clone()) {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = ready.send(Err(e.to_string()));
                        return;
                    }
                };
                let capabilities = OutputImports::query(&mut render.backend, index == 0);
                if ready.send(Ok((capabilities, render.trace.is_some(), software_renderer))).is_err() {
                    return;
                }
                let mut queued = None;
                let mut frame_start = Instant::now();
                loop {
                    render.expire_mode();
                    let refresh = render
                        .output
                        .current_mode()
                        .map_or(crate::output_timing::DEFAULT_REFRESH, |m| m.refresh);
                    let period = crate::output_timing::frame_period(refresh);
                    let wake = if render.animate {
                        Some(period.saturating_sub(frame_start.elapsed()))
                    } else {
                        render.animation_deadline.map(|t| t.saturating_duration_since(Instant::now()))
                    };
                    let wake = match render.trial.as_ref().and_then(display_modes::Trial::deadline) {
                        Some(deadline) => {let until=deadline.saturating_duration_since(Instant::now()); Some(wake.map_or(until,|w|w.min(until)))},
                        None=>wake,
                    };
                    let message = if let Some(next) = queued.take() {
                        Some(next)
                    } else if let Some(delay) = wake {
                        match receiver.recv_timeout(delay) {
                            Ok(message) => Some(message),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match receiver.recv() {
                            Ok(message) => Some(message),
                            Err(_) => break,
                        }
                    };
                    let origin = match message {
                        Some(RenderMessage::Frame(frame, queued_at)) => {
                            frame_start = Instant::now();
                            if let Err(error) = render.dispatch(frame, frame_start, queued_at, &receiver, &mut queued) {
                                let _ = done.send(Err(error.to_string()));
                                break;
                            }
                            continue;
                        }
                        Some(RenderMessage::Display(request)) => {render.display_request(request,&mode_sender);continue;}
                        Some(RenderMessage::ModeSaved(request,result)) => {render.mode_saved(request,result);continue;}
                        Some(RenderMessage::Import(request)) => {
                            let valid = render.backend.renderer().import_dmabuf(&request.buffer, None).is_ok();
                            request.finish(valid);
                            // Sustained imports must still service the independent animation clock.
                            if !(render.animate && frame_start.elapsed() >= period
                                || render.animation_deadline.is_some_and(|t| Instant::now() >= t)) {
                                continue;
                            }
                            FrameOrigin::Animation
                        }
                        Some(RenderMessage::AssetsReady) if !render.images.loading() => continue,
                        Some(RenderMessage::AssetsReady) => FrameOrigin::Asset,
                        None if render.trial.as_ref().and_then(display_modes::Trial::deadline).is_some_and(|end|Instant::now() >= end) => continue,
                        None => FrameOrigin::Animation,
                    };
                    frame_start = Instant::now();
                    if let Err(error) = render.advance_retained(origin) {
                        let _ = done.send(Err(error.to_string()));
                        break;
                    }
                }
            })?;
        let mut worker = Self {
            trace_queue: false,
            software_renderer: false,
            sender: Some(sender),
            thread: Some(thread),
        };
        let (capabilities, trace_queue, software_renderer) = startup.recv()??;
        worker.software_renderer = software_renderer;
        worker.trace_queue = trace_queue;
        Ok((worker, capabilities))
    }
}
struct Render {
    mode_changed: Option<smithay::reexports::calloop::ping::Ping>,
    trial: Option<display_modes::Trial>,
    feedback: Sender<Result<Done, String>>,
    presenter: std::cell::OnceCell<Option<presentation::Presenter>>,
    overlay_texture: crate::shell_ui::raster_texture::RasterTexture,
    banner_underlay_texture: crate::shell_ui::raster_texture::RasterTexture,
    lock_frames: lock::LockFrames,
    force_full_composition: bool,
    previous_wait: Duration,
    images: crate::image_effect::Images,
    trace: Option<crate::profiling::FrameTrace>,
    gpu_trace: Option<Box<crate::gpu_trace::GpuTrace>>,
    prepared_clients: crate::client_scene::PreparedClients,
    retained: Option<(Box<Desktop>, Size<i32, Physical>)>,
    #[cfg(feature = "vulkan")]
    panel_waves: crate::effects::PanelWaves,
    animate: bool,
    stage: crate::scene_motion::Stage,
    backend: crate::presentation::Graphics,
    output: Output,
    papers: Option<crate::wallpaper::Wallpapers>,
    blur: Option<crate::effects::Blur>,
    lens: crate::magnifier::Lens,
    transitions: Transitions,
    last_popup_footprint: Option<crate::output_damage::Region>,
    indicator_presented: bool,
    opaque_panel_revision: Option<u64>,
    last_osd: Option<(Instant, u8, crate::output_damage::Region)>,
    output_damage: crate::output_damage::DamageHistory,
    animation_deadline: Option<Instant>,
    last: Option<(Option<u64>, Size<i32, Physical>)>,
    view: Option<OutputView>,
}
impl Render {
    fn new(host: crate::presentation::Host, output: Output, index: usize, wake_assets: Arc<dyn Fn() + Send + Sync>, feedback: Sender<Result<Done, String>>) -> Result<(Self, bool), Error> {
        let mode_changed = match &host {
            crate::presentation::Host::Kms(_, ping) => Some(ping.clone()),
            crate::presentation::Host::Nested(_) => None,
        };
        let mut backend = host.graphics()?;
        let software_renderer = match &mut backend {
            #[cfg(feature = "vulkan")]
            crate::presentation::Graphics::Vulkan(vulkan) => crate::presentation::check_renderer(&mut vulkan.renderer)?,
            crate::presentation::Graphics::Nested(nested) => crate::presentation::check_renderer(nested.renderer())?,
            crate::presentation::Graphics::Kms(native) => native.software_renderer,
        };
        let trace = crate::profiling::FrameTrace::open(index);
        let gpu_trace = trace.as_ref().and_then(|_| crate::profiling::output_path("STRATA_PROFILE_GPU", index))
            .and_then(|path| crate::gpu_trace::GpuTrace::open(path.as_ref(), backend.renderer())
                .inspect_err(|e| eprintln!("Could not start GLES timer trace: {e}")).ok().flatten())
            .map(Box::new);
        Ok((Self {
            mode_changed,
            feedback,
            trial:None,
            presenter: Default::default(),
            overlay_texture: Default::default(),
            banner_underlay_texture: Default::default(),
            lock_frames: Default::default(),
            force_full_composition: std::env::var_os("STRATA_PROFILE_FULL_COMPOSITION").as_deref()
                == Some(std::ffi::OsStr::new("1")),
            previous_wait: Duration::ZERO,
            images: crate::image_effect::Images::new(wake_assets),
            retained: None,
            prepared_clients: Default::default(),
            #[cfg(feature = "vulkan")]
            panel_waves: Default::default(),
            animate: false,
            stage: Default::default(),
            trace,
            gpu_trace,
            backend,
            output,
            papers: None,
            blur: None,
            lens: Default::default(),
            transitions: Default::default(),
            last_popup_footprint: None,
            indicator_presented: false,
            opaque_panel_revision: None,
            last_osd: None,
            output_damage: Default::default(),
            animation_deadline: None,
            last: None,
            view: None,
        }, software_renderer))
    }
    fn stop_trace(&mut self) {
        self.trace = None;
        if let Some(mut timer) = self.gpu_trace.take() { timer.close(self.backend.renderer()); }
    }

    fn record_skipped(&mut self, origin: FrameOrigin, view: crate::scene_motion::View, scale: f64,
        start: Option<Instant>, scene_end: Option<Instant>, compose_end: Option<Instant>, stage_clips: &[crate::output_damage::Region], uploads: crate::profiling::FrameUploads) {
        if let (Some(trace), Some(start), Some(scene_end), Some(end)) = (&mut self.trace, start, scene_end, compose_end)
            && let Err(error) = trace.record(origin, view.profile_label(), self.output.current_mode().map_or(60000, |m| m.refresh),
                scale, false, [start, scene_end, end, end], [0, 0], stage_clips, Default::default(), uploads)
        {
            eprintln!("Could not write frame trace: {error}");
            self.stop_trace();
        }
    }

    fn release_client_elements(&mut self) {
        self.prepared_clients.clear();
        // Preview draws borrow the old generation through their own texture handles.
        // Release them before importing the next attachment into its surface cache.
        if let Some(blur) = &mut self.blur {
            blur.clear_previews();
        }
    }

    /// The presentation clock continues even while the dispatch thread is building new shell content.
    fn advance_retained(&mut self, origin: FrameOrigin) -> Result<(), Error> {
        let Some((desktop, size)) = self.retained.take() else {
            return Ok(());
        };
        if self.backend.window_size() != size {
            self.release_client_elements();
            self.prepared_clients = Default::default();
            self.animation_deadline = None;
            self.animate = false;
            return Ok(());
        }
        self.draw_desktop(desktop, size, origin, false, false)?;
        Ok(())
    }
    #[cfg(feature = "vulkan")]
    fn retain_sampled(&mut self, desktop: Box<Desktop>, size: Size<i32, Physical>,
        fading: bool, deadline: Option<Instant>) {
        // Indicator fades run at output cadence. Waves and holds only wake
        // at their next deadline, including after a skipped presentation.
        self.animate = fading;
        self.animation_deadline = deadline;
        self.retained = (fading || deadline.is_some() || self.images.loading()).then_some((desktop, size));
    }

    fn discard_desktop(&mut self) {
        self.retained = None;
        self.overlay_texture = Default::default();
        self.banner_underlay_texture = Default::default();
        self.lens = Default::default();
        self.animation_deadline = None;
        self.last_osd = None;
        self.opaque_panel_revision = None;
        self.indicator_presented = false;
        self.output_damage = Default::default();
        self.animate = false;
        self.stage = Default::default();
        self.last = None;
        self.transitions = Transitions::default();
        self.last_popup_footprint = None;
        self.view = None;
    }
    fn draw(&mut self, request: Request, origin: FrameOrigin) -> Result<Done, Error> {
        self.release_client_elements();
        let defer_flip = request.can_overlap();
        let size = request.size;
        let mut done = Done::default();
        if !matches!(request.content, Content::Offline) {
            if matches!(&self.backend, crate::presentation::Graphics::Kms(k) if k.size() != size) {
                return Ok(done);
            }
            if let crate::presentation::Graphics::Kms(native) = &self.backend
                && native.refresh_policy_changed(request.adaptive_sync)
            {
                self.finish_waiting()?;
                if let crate::presentation::Graphics::Kms(native) = &mut self.backend {
                    native.set_adaptive_sync(request.adaptive_sync);
                }
            }
        }
        #[cfg(feature = "vulkan")]
        if !matches!(&request.content, Content::Desktop(_)) {
            self.panel_waves = Default::default();
        }
        let desktop = match request.content {
            Content::Offline => {
                self.images.clear();
                self.discard_desktop();
                self.blur = None;
                self.papers = None;
                self.lock_frames = Default::default();
                // A preview can roll back while dispatch is draining earlier frames.
                let actual = self.backend.window_size();
                let result = self.draw_session_surface(None, lock::Pass::Offline, actual, request.scale, None, origin, &mut done);
                if let Err(error) = result {
                    if !lock::unavailable_output(error.as_ref()) {
                        return Err(error);
                    }
                    eprintln!("Could not blank disconnected output {}: {error}", self.output.name());
                }
                return Ok(done);
            }
            Content::Lock(surface, update, temperature) => {
                self.prepared_clients = Default::default();
                let draw = update != crate::session_lock::LockUpdate::Unchanged || self.last.is_some()
                    || self.backend.client_active();
                if self.last.is_some() || update == crate::session_lock::LockUpdate::Full {
                    self.images.suspend();
                    if let Some(blur) = &mut self.blur { blur.release_filter_workspace(); }
                }
                // Dropped GLES resources can be reclaimed when the secure frame finishes,
                // even if the locker stays idle until unlock.
                self.discard_desktop();
                if draw {
                    self.draw_session_surface(surface.as_deref(), lock::Pass::Locked(update), size, request.scale, temperature, origin, &mut done)?;
                }
                return Ok(done);
            }
            Content::Desktop(d) => { self.lock_frames = Default::default(); d },
        };
        self.draw_desktop(desktop, size, origin, request.track_windows, defer_flip)
    }
    fn draw_desktop(
        &mut self,
        mut desktop: Box<Desktop>,
        size: Size<i32, Physical>,
        origin: FrameOrigin,
        track_windows: bool,
        defer_flip: bool,
    ) -> Result<Done, Error> {
        let trace_start = self.trace.as_ref().map(|_| Instant::now());
        let scene = &desktop.scene;
        #[cfg(feature = "vulkan")]
        if !self.force_full_composition && let Some(client) = &mut desktop.sampled_client {
            if client.filters[0].is_some() {
                self.images.resolve_filters(self.backend.renderer(), &mut client.filters);
            } else {
                self.images.clear();
            }
        }
        #[cfg(feature = "vulkan")]
        let wave_deadline = self.panel_waves.advance(
            desktop.sampled_client.as_mut().and_then(|client| client.filters[0].as_mut()),
            size.w, scene.animations_enabled, Instant::now(),
        );
        #[cfg(feature = "vulkan")]
        if let Some(client) = &mut desktop.sampled_client
            && client.backdrop == crate::client_scene::SampledBackdrop::Wallpaper
        {
            // A maximized window may leave only an opaque panel exposed.
            // Prove that on the worker before skipping the wallpaper upload.
            if client.panel_covers_gap && desktop.buffer.as_ref().is_some_and(|buffer| {
                self.opaque_panel_revision == Some(scene.revision)
                    || buffer.memory().chunks_exact(4).all(|p| p[3] == 255)
            }) {
                client.backdrop = crate::client_scene::SampledBackdrop::Blended;
            } else {
                client.wallpaper = Some(crate::wallpaper::Background {
                    selection: scene.wallpaper.clone(),
                    light: scene.config.light,
                    viewport: size.into(),
                    // Match TextureRenderElement's physical edges before clipping
                    // the rounded logical workspace to the actual output.
                    destination: (
                        crate::output_scale::px(scene.logical.0, scene.scale),
                        crate::output_scale::px(scene.logical.1, scene.scale),
                    ),
                    logical: scene.logical,
                });
            }
        }
        if let Some(next) = desktop.transitions.take() {
            self.transitions = next;
        }
        if let crate::presentation::Graphics::Kms(native) = &mut self.backend {
            if let Some(client) = &desktop.direct
                && self.stage.allows_direct_scanout(scene.mode) && !self.transitions.active()
            {
                let result = native.direct(client)?;
                if !matches!(result, crate::kms::native::Direct::Compose) {
                    // KMS owns the displayed attachments. A confirmed client frame
                    // has no shell animation to advance and needs no GLES fallback tree.
                    self.retained = None;
                    self.prepared_clients = Default::default();
                    if let Some(blur) = &mut self.blur {
                        blur.clear_previews();
                    }
                    let mut done = Done::default();
                    if let crate::kms::native::Direct::Flipped(_, wait) = result {
                        done.cost.flip_wait = wait;
                        done.callback_clock = crate::output_timing::CallbackClock::PageFlip;
                    }
                    self.overlay_texture = Default::default();
                    self.banner_underlay_texture = Default::default();
                    if track_windows {
                        done.windows = scene.windows.first().map(|(window, _)|
                            crate::frame_callbacks::visibility::PresentedWindows::Fullscreen(window.clone()));
                    }
                    self.animate = false;
                    self.animation_deadline = None;
                    self.last_osd = None;
                    self.opaque_panel_revision = None;
                    self.indicator_presented = false;
                    if let (Some(trace), Some(start)) = (&mut self.trace, trace_start) {
                        let submitted = matches!(result, crate::kms::native::Direct::Flipped(..));
                        if let Err(error) = trace.record(origin, if client.has_overlay() { "overlay-scanout" } else { "direct-scanout" },
                            self.output.current_mode().map_or(60000, |m| m.refresh), scene.scale, submitted,
                            [start, start, start, start], [0, 0], &[], Default::default(), Default::default()) {
                            eprintln!("Could not write direct-scanout trace: {error}");
                            self.stop_trace();
                        }
                    }
                    return Ok(done);
                }
            }
        }
        #[cfg(feature = "vulkan")]
        let indicator = scene.osd.as_ref().and_then(|display| {
            display.alpha(Instant::now(), scene.animations_enabled).map(|alpha| (display, alpha))
        });
        #[cfg(feature = "vulkan")]
        let indicator_frame = indicator.map(|(display, alpha)| {
            (display.started, alpha, display.bounds(size, scene.scale))
        });
        #[cfg(feature = "vulkan")]
        let hold = indicator.and_then(|(display, alpha)| {
            let deadline = display.hold_until();
            (alpha == 255 && deadline > Instant::now()).then_some(deadline)
        });
        #[cfg(feature = "vulkan")]
        let fading = indicator.is_some() && hold.is_none();
        #[cfg(feature = "vulkan")]
        let deadline = hold.into_iter().chain(wave_deadline).min();
        // Dispatch can publish identical snapshots during the hold. Keep
        // the fade deadline and the latest snapshot without a redundant flip.
        #[cfg(feature = "vulkan")]
        if self.last_osd == indicator_frame && !self.force_full_composition
            && self.stage.allows_direct_scanout(scene.mode) && !self.transitions.active()
            && let Some(client) = &desktop.sampled_client
            && (match &self.backend {
                crate::presentation::Graphics::Vulkan(presenter) =>
                    presenter.client_unchanged(client, desktop.view.color),
                crate::presentation::Graphics::Kms(native) => (client.panel.is_some() || indicator_frame.is_some())
                    && native.holds_stack(client, indicator_frame.map(|f| f.2), desktop.view.color),
                _ => false,
            })
        {
            let mut done = Done::default();
            if track_windows {
                done.windows = Some(crate::frame_callbacks::visibility::PresentedWindows::Sampled(
                    client.layers.iter().map(|layer| layer.surface.clone()).collect(),
                ));
            }
            self.record_skipped(origin, scene.mode, scene.scale, trace_start, trace_start, trace_start, &[], Default::default());
            self.retain_sampled(desktop, size, fading, deadline);
            return Ok(done);
        }
        #[cfg(feature = "vulkan")]
        if !self.force_full_composition
            && self.stage.allows_direct_scanout(scene.mode) && !self.transitions.active()
            && let Some(client) = &desktop.sampled_client
            && (match (indicator, client.panel, desktop.buffer.as_ref()) {
                (Some((display, alpha)), None, _) =>
                    self.backend.stage_indicator(size, scene.scale, display, alpha)?,
                (feedback, Some((bounds, _)), Some(buffer)) =>
                    self.backend.stage_panel(size, buffer, bounds, scene.scale, feedback)?,
                (None, None, _) => true,
                _ => false,
            })
            && let Some(presented) = self.backend.present_client(client,
                indicator_frame.map(|(_, _, bounds)| bounds), size, desktop.view.color)?
        {
            use crate::client_scene::SampledBackdrop;
            let route = if client.panel.is_some() && indicator.is_some() {
                "vulkan-desktop-indicator"
            } else if client.wallpaper.is_some() {
                "vulkan-wallpaper-stack"
            } else if client.panel.is_some() {
                "vulkan-panel-stack"
            } else if !client.fullscreen {
                "vulkan-window-stack"
            } else if indicator.is_some() {
                "vulkan-fullscreen-indicator"
            } else if client.backdrop == SampledBackdrop::Letterboxed {
                "vulkan-fullscreen-letterbox"
            } else if client.backdrop == SampledBackdrop::Blended {
                "vulkan-fullscreen-blended"
            } else if client.layers.iter().any(|layer| layer.is_solid()) {
                if client.layers.len() == 1 { "vulkan-fullscreen-solid" } else { "vulkan-fullscreen-solid-tree" }
            } else {
                match (client.staged().count(), client.layers.len()) {
                    (0, 1) => "vulkan-fullscreen-client",
                    (0, _) => "vulkan-fullscreen-prime-tree",
                    (1, 1) => "vulkan-fullscreen-shm",
                    (n, total) if n == total => "vulkan-fullscreen-shm-tree",
                    _ => "vulkan-fullscreen-mixed",
                }
            };
            let client_pixels = presented.pixels;
            let uploads = crate::profiling::FrameUploads {
                client_shm: presented.upload,
                ..Default::default()
            };
            // Returning to shell composition must not reuse the retained GLES
            // picture or its damage history from before this client frame.
            let was_indicator = self.indicator_presented;
            self.discard_desktop();
            self.last_osd = indicator_frame;
            self.opaque_panel_revision = (client.panel_covers_gap && client.wallpaper.is_none()).then_some(scene.revision);
            self.prepared_clients = Default::default();
            if let Some(blur) = &mut self.blur { blur.clear_previews(); }
            let mut done = Done::default();
            done.cost.flip_wait = presented.flip_wait;
            done.callback_clock = self.backend.submitted_clock();
            if track_windows {
                done.windows = Some(crate::frame_callbacks::visibility::PresentedWindows::Sampled(
                    client.layers.iter().map(|layer| layer.surface.clone()).collect(),
                ));
            }
            if let (Some(trace), Some(start)) = (&mut self.trace, trace_start) {
                if let Err(error) = trace.record(origin, route,
                    self.output.current_mode().map_or(60000, |m| m.refresh), scene.scale, true,
                    [start, start, start, start], client_pixels, &[], Default::default(), uploads) {
                    eprintln!("Could not write Vulkan fullscreen trace: {error}");
                    self.stop_trace();
                }
            }
            if indicator.is_some() {
                if self.trace.is_some() && !was_indicator {
                    eprintln!("Vulkan indicator foreground presented");
                }
                self.indicator_presented = true;
            }
            self.retain_sampled(desktop, size, fading, deadline);
            return Ok(done);
        }
        if let crate::presentation::Graphics::Kms(native) = &mut self.backend {
            if native.client_active() {
                // The retained stage predates the client scanout. Rebuild it before
                // capturing, animating or displaying any shell layer above that client.
                self.last = None;
                self.stage = Default::default();
                self.view = None;
                self.last_popup_footprint = None;
                self.output_damage = Default::default();
            }
        }
        self.opaque_panel_revision = None;
        let done = self.compose_desktop(&mut desktop, size, origin, track_windows, defer_flip, trace_start)?;
        self.retained = Some((desktop, size));
        Ok(done)
    }

    fn compose_desktop(
        &mut self,
        desktop: &mut Desktop,
        size: Size<i32, Physical>,
        origin: FrameOrigin,
        track_windows: bool,
        defer_flip: bool,
        trace_start: Option<Instant>,
    ) -> Result<Done, Error> {
        let mut done = Done::default();
        let rect = Rectangle::from_size(size);
        let scene = &mut desktop.scene;
        let buffer = &desktop.buffer;
        let view = desktop.view;
        let capture = desktop.capture.take();
        let now = Instant::now();
        let position = desktop.motion.and_then(|m| m.sample(now));
        if let Some(timer) = &mut self.gpu_trace { timer.begin(self.backend.renderer()); }
        if self
            .blur
            .as_ref()
            .is_none_or(|b| b.size != size || b.scale != scene.scale)
        {
            self.stage = Default::default();
            self.last_popup_footprint = None;
            self.last = None;
            match &mut self.blur {
                Some(blur) => blur.reconfigure(self.backend.renderer(), scene.scale, size)?,
                None => self.blur = Some(crate::effects::Blur::new(self.backend.renderer(), scene.scale, size)?),
            }
        }
        let blur = self.blur.as_mut().unwrap();
        let papers = match self.papers.as_mut() {
            Some(papers) => { papers.update(self.backend.renderer(), scene.config.light,&scene.wallpaper,size.into())?; papers }
            None => self.papers.insert(crate::wallpaper::Wallpapers::new(self.backend.renderer(),scene.config.light,&scene.wallpaper,size.into())?),
        };
        if let Some(clients) = scene.clients.take() {
            // A window hidden on the desktop may still be sampled in a moving
            // workspace or an independently positioned picker or switcher thumbnail.
            let stationary_stack = (!scene.overview && desktop.motion.is_none()
                && scene.tiles.is_empty() && scene.switcher_tiles.is_empty() && scene.windows.len() > 1)
                .then_some((scene.windows.as_slice(), size));
            clients.prepare(self.backend.renderer(), scene.scale, stationary_stack, &mut self.prepared_clients);
        }
        let underlay = match &scene.banner_underlay {
            Some(buffer) => Some(self.banner_underlay_texture.prepare(self.backend.renderer(), buffer)?),
            None => {
                self.banner_underlay_texture = Default::default();
                None
            }
        };
        let mut uploads = crate::profiling::FrameUploads {
            banner_underlay: underlay.as_ref().map(|layer| layer.upload).unwrap_or_default(),
            ..Default::default()
        };
        let shell_layer = (!scene.shell_layer_empty).then_some(scene.revision);
        let shell_changed = self.last != Some((shell_layer, size));
        let raster_baseline = self.retained.as_ref().filter(|(old, old_size)| {
            shell_changed && *old_size == size && old.motion.is_none() && desktop.motion.is_none()
                && self.last == Some((Some(old.scene.revision), size)) && scene.can_use_raster_damage(&old.scene)
        });
        let lower_damage = underlay.as_ref().and_then(|layer| layer.damage.as_ref())
            .filter(|_| raster_baseline.is_some() && !self.force_full_composition);
        let (mut scene_damage, visible) = blur.update(self.backend.renderer(), scene, &self.prepared_clients,
            papers, position, &mut self.images, underlay.as_ref(), lower_damage)?;
        done.windows = track_windows.then_some(visible);
        if let Some(area) = blur.advance_weather(scene, now)
            && let Some(visible) = area.intersection(rect)
        {
            scene_damage.add(visible);
        }
        let osd = scene.osd.as_ref().and_then(|display| {
            let alpha = display.alpha(now, scene.animations_enabled)?;
            Some((display, alpha))
        });
        let old_osd = self.last_osd;
        let osd_frame = osd.map(|(d, alpha)| (d.started, alpha, d.bounds(size, scene.scale)));
        let osd_changed = self.last_osd != osd_frame;
        self.last_osd = osd_frame;
        self.animation_deadline = osd.and_then(|(display, alpha)| {
            let hold = display.hold_until();
            (alpha == 255 && hold > now).then_some(hold)
        });
        let scene_animating = self.stage.active()
            || self.transitions.active()
            || desktop.motion.is_some_and(|m| m.moving(now))
            || blur.animating(scene);
        self.animate = scene_animating || (osd.is_some() && self.animation_deadline.is_none());
        let scene_done = trace_start.map(|_| Instant::now());
        let transition = self.transitions.frame(scene.config.animation_speed);
        let popup_footprint = transition.footprint(scene.scale, rect);
        // Moving, reversing and expiring crops must restore their former pixels.
        for area in self.last_popup_footprint.into_iter().chain(popup_footprint) {
            scene_damage.add(area);
        }
        let compose = !scene_damage.as_slice().is_empty() || shell_changed;
        if !compose && !osd_changed && !self.stage.active() && capture.is_none() && self.view == Some(view) {
            self.record_skipped(origin, scene.mode, scene.scale, trace_start, scene_done, scene_done, &[], uploads);
            return Ok(done);
        }
        if let Some(timer) = &mut self.gpu_trace { timer.mark(self.backend.renderer(), 1); }
        let overlay = buffer.as_ref().filter(|_| compose)
            .map(|buffer| self.overlay_texture.prepare(self.backend.renderer(), buffer)).transpose()?;
        uploads.overlay = overlay.as_ref().map(|layer| layer.upload).unwrap_or_default();
        let raster_damage = overlay.as_ref().and_then(|prepared| prepared.damage.as_ref())
            .zip(raster_baseline).filter(|_| transition.layers.is_empty() && transition.clear.is_empty()
                && (underlay.is_none() || lower_damage.is_some()));
        if let Some((raster, (old, _))) = raster_damage {
            for area in raster.as_slice() {
                if let Some(area) = area.intersection(rect) { scene_damage.add(area); }
            }
            for (before, after) in old.scene.switcher_art.iter().zip(&scene.switcher_art) {
                crate::shell_ui::sprites::damage_between(before, after, rect, &mut scene_damage);
            }
            if scene.regions.banner != old.scene.regions.banner {
                for region in old.scene.regions.banner.iter().chain(scene.regions.banner.iter()) {
                    let (x, y, w, h) = region.rect;
                    let area = Rectangle::new((x, y).into(), (w, h).into());
                    if let Some(area) = area.intersection(rect) { scene_damage.add(area); }
                }
            }
        }
        // A new shell revision can carry only semantic changes. A compatible
        // raster and foreground diff establishes that the retained stage is
        // already current. Accept its revision for the next diff, and leave
        // buffer-age history at the last actual presentation.
        if raster_damage.is_some() && scene_damage.as_slice().is_empty()
            && !self.force_full_composition && !self.animate && !osd_changed
            && position.is_none() && capture.is_none() && self.view == Some(view)
            && overlay.as_ref().is_some_and(|layer| layer.upload.calls == 0)
        {
            self.last = Some((shell_layer, size));
            let checked = trace_start.map(|_| Instant::now());
            self.record_skipped(origin, scene.mode, scene.scale, trace_start, scene_done, checked, &[], uploads);
            return Ok(done);
        }
        // Keep damage in scene coordinates until the retained stage has been updated.
        let settled_picker = scene.overview && scene.preview && (!shell_changed || raster_damage.is_some())
            && scene.switcher_tiles.is_empty() && transition.layers.is_empty() && transition.clear.is_empty();
        let partial = if !self.force_full_composition && (!shell_changed || raster_damage.is_some()) && !self.stage.active() && capture.is_none()
            && position.is_none() && (!scene.overview || settled_picker)
            && self.view == Some(view) && (view.magnification == 1. || osd.is_none())
        {
            // Even a stationary translucent indicator must have its background
            // restored before drawing it again over a changed client.
            for (_, _, r) in old_osd.into_iter().chain(osd_frame) {
                if let Some(clipped) = r.intersection(rect) { scene_damage.add(clipped); }
            }
            (!scene_damage.as_slice().is_empty() && scene_damage.as_slice() != [rect]).then_some(scene_damage)
        } else { None };
        // Keep sprites in GLES when a later GLES pass needs their pixels.
        // The sampled presenter can adjust the entire scene after the sprites.
        let adjustment = self.backend.display_adjustment(view.color);
        let had_foreground = self.stage.foreground.is_some();
        let foreground = (compose || had_foreground)
            && scene.switcher_art.iter().any(|pages| !pages.is_empty())
            && !scene.overview && !scene.dialog && !scene_animating
            && scene.banner_underlay.is_none() && scene.regions.banner.is_none()
            && transition.layers.is_empty() && transition.clear.is_empty()
            && position.is_none() && capture.is_none()
            && view.magnification == 1. && (!view.color.active() || adjustment.is_some())
            && self.stage.allows_direct_scanout(scene.mode)
            && self.backend.stage_switcher(size, &scene.switcher_art, scene.scale, osd)?;
        // Indicators sit above the completed stage, including any animated
        // content. Capture and magnification need them in the GLES target.
        let late_indicator = if foreground {
            osd.is_some()
        } else if let Some((display, alpha)) = osd
            && capture.is_none() && view.magnification == 1.
        {
            self.backend.stage_indicator(size, scene.scale, display, alpha)?
        } else {
            false
        };
        if had_foreground && !foreground {
            self.stage.restore_foreground(self.backend.renderer(), size)?;
        }
        // On a route change the two retained targets disagree about which
        // layers are baked in. Establish a new full baseline exactly once.
        let partial = partial.filter(|_| had_foreground == foreground);
        let mut repair = DamageSet::from(rect);
        let retained_output = self.backend.retains_composition(size);
        let (gpu, mut fb) = self.backend.bind(size)?;
        let speed = scene.config.animation_speed;
        self.stage
            .prepare(gpu, size, scene.mode, scene.animations_enabled, speed, &blur.rounded)?;
        let partial = partial.filter(|_| !self.stage.active());
        self.stage.update_folder_background((scene.animations_enabled &&
            scene.overview_blur == Some(crate::config::BlurTarget::AppFolder)).then(|| {
            let texture = blur.filtered_texture(scene, crate::config::BlurTarget::AppFolder).unwrap_or(&blur.scene);
            (texture.clone(), scene.panel_underlay)
        }));
        let mut stage_clips = DamageSet::default();
        let mut transition_draws = Default::default();
        if compose {
            let kept_target = self.stage
                .acquire_for_repaint(gpu, size, scene.config.dynamic_triple_buffering)?;
            let sources = transition.prepare_sources(|source| self.overlay_texture.source(gpu, source))?;
            let mut target = gpu.bind(self.stage.target())?;
            stage_clips = partial.as_ref().filter(|_| kept_target)
                .map_or_else(|| rect.into(), DamageSet::composition_clips);
            transition_draws = blur.present(
                gpu,
                &mut target,
                overlay.as_ref(),
                underlay.as_ref(),
                &sources,
                &transition,
                foreground,
                stage_clips.as_slice(),
                scene,
                papers,
            )?;
            self.last_popup_footprint = popup_footprint;
        }
        if let Some(timer) = &mut self.gpu_trace { timer.mark(gpu, 2); }
        let composed = trace_start.map(|_| Instant::now());
        let viewport = crate::magnifier::Viewport::new(size, view.magnification, view.focus);
        let damage = partial.as_ref().map_or_else(|| rect.into(), |changed| viewport.project(changed));
        let zoom_layers = view.magnification > 1. && (self.stage.active() || osd.is_some());
        if !zoom_layers { self.lens = Default::default(); }
        if damage.as_slice().is_empty() {
            // The stage must keep offscreen client changes for the next pan. The
            // host still displays the correct crop, so preserve its buffer history.
            drop(fb);
            self.record_skipped(origin, scene.mode, scene.scale, trace_start, scene_done, composed, stage_clips.as_slice(), uploads);
            return Ok(done);
        }
        if zoom_layers {
            let tex = self.lens.target(gpu, size)?;
            {
                let mut target = gpu.bind(tex)?;
                self.stage.draw(gpu, &mut target, size, speed, &blur.rounded)?;
                if let Some((d,alpha)) = osd { d.draw(gpu, &mut target, size, scene.scale, alpha)?; }
            }
            self.lens.draw(gpu, &mut fb, &viewport)?;
        } else {
            if partial.is_some() || view.magnification > 1. {
                repair = self.stage.restore(gpu, &mut fb, &viewport, &damage, &self.output_damage, retained_output)?;
            } else {
                self.stage.draw(gpu, &mut fb, size, speed, &blur.rounded)?;
            }
            if !late_indicator && let Some((d, alpha)) = osd {
                d.draw(gpu, &mut fb, size, scene.scale, alpha)?;
            }
        }
        if let Some(request) = capture {
            done.capture = Some(
                request
                    .read(gpu, &fb, (size.w, size.h), scene.scale)
                    .map_err(|e| e.to_string()),
            );
            drop(gpu.render(&mut fb, size, Transform::Flipped180)?.finish()?);
        }
        if view.color.active() && adjustment.is_none() {
            let mut frame = gpu.render(&mut fb, size, Transform::Flipped180)?;
            view.color.draw(&mut frame, rect, repair.as_slice())?;
            drop(frame.finish()?);
        }
        if let Some(timer) = &mut self.gpu_trace { timer.mark(gpu, 3); }
        drop(fb);
        let output_done = trace_start.map(|_| Instant::now());
        let pixels = damage.pixels();
        self.finish_waiting()?;
        if foreground || late_indicator {
            done.cost.flip_wait = self.backend.submit_sprites(damage.as_slice(), defer_flip, adjustment)?;
            if foreground && late_indicator && self.trace.is_some() && (!had_foreground || !self.indicator_presented) {
                eprintln!("Vulkan switcher and indicator presented together");
            }
            if late_indicator && self.trace.is_some() && !self.indicator_presented {
                eprintln!("Vulkan indicator foreground presented");
            }
        } else {
            done.cost.flip_wait = self.backend.submit(damage.as_slice(), defer_flip, adjustment)?;
        }
        self.indicator_presented = late_indicator;
        if foreground {
            self.stage.foreground = Some(scene.switcher_art.clone());
            if !had_foreground && self.trace.is_some() {
                eprintln!("Vulkan switcher foreground presented");
            }
        }
        done.callback_clock = self.backend.submitted_clock();
        self.output_damage.presented(damage);
        if let (Some(timer), Some(trace)) = (&mut self.gpu_trace, &self.trace) {
            timer.submitted(trace.next_id());
        }
        if let (Some(trace), Some(start), Some(scene_end), Some(compose_end), Some(output_end)) =
            (&mut self.trace, trace_start, scene_done, composed, output_done)
            && let Err(error) = trace.record(origin, scene.mode.profile_label(), self.output.current_mode().map_or(60000, |m| m.refresh),
                scene.scale, true, [start, scene_end, compose_end, output_end], [pixels, repair.pixels()], stage_clips.as_slice(), transition_draws, uploads)
        {
            eprintln!("Could not record submitted frame: {error}");
            self.stop_trace();
        }
        self.last = Some((shell_layer, size));
        self.view = Some(view);
        self.animate |= self.stage.active();
        Ok(done)
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        // Return any outstanding flip before the backend restores its original planes.
        let _ = self.finish_waiting();
        self.stop_trace();
    }
}
