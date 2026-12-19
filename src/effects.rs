//! GPU-only background blur. Reuses offscreen textures; no framebuffer readback.
mod gaussian;
mod region;
use region::RegionLayer;
#[cfg(test)]
mod element_damage_tests;

use crate::config::{BlurMethod, BlurTarget, Config};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, Frame, Offscreen, Renderer, Texture,
            damage::OutputDamageTracker,
            element::{
                Element, RenderElement, memory::MemoryRenderBufferRenderElement,
                surface::WaylandSurfaceRenderElement, utils::CropRenderElement,
            },
            gles::{GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType},
        },
    },
    
    utils::{Physical, Rectangle, Size, Transform},
};

use crate::{output_damage::DamageSet, render_thread::Scene, shell_ui::raster_texture::PreparedRaster};
use smithay::backend::renderer::element::texture::TextureRenderElement;
smithay::backend::renderer::element::render_elements! {
    SceneElement<=GlesRenderer>;
    Client=WaylandSurfaceRenderElement<GlesRenderer>,
    FolderGrid=MemoryRenderBufferRenderElement<GlesRenderer>,
    Sliding=CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Wallpaper=TextureRenderElement<GlesTexture>,
}

// GNOME Shell 51 workspaceAnimation.js separates adjacent groups by 100 logical pixels.
fn append_sliding_workspaces(
    elements: &mut Vec<SceneElement>,
    clients: &crate::client_scene::PreparedClients,
    shell: &Scene,
    wallpapers: &crate::wallpaper::Wallpapers,
    size: Size<i32, Physical>,
    position: f64,
) {
    let output = Rectangle::from_size(size);
    let append_window = |elements: &mut Vec<SceneElement>,
                             window: &smithay::desktop::Window,
                             location: smithay::utils::Point<i32, smithay::utils::Logical>,
                             x: i32,
                             crop| {
        let surfaces = clients.elements(window, location, (x, 0).into(), shell.scale);
        elements.extend(
            surfaces
                .into_iter()
                .filter_map(|e| CropRenderElement::from_element(e, shell.scale, crop))
                .map(SceneElement::Sliding),
        );
    };
    for (window, loc) in &shell.sticky {
        append_window(elements, window, *loc, 0, output);
    }
    if shell.fullscreen_backdrop && shell.windows.last().is_some_and(|(window, _)| {
        shell.sticky.iter().any(|(sticky, _)| sticky == window)
    }) {
        return;
    }
    for index in position.floor() as usize..=position.ceil() as usize {
        let x = ((index as f64 - position) * (size.w as f64 + 100.*shell.scale)).round() as i32;
        let Some(crop) = Rectangle::new((x, 0).into(), size).intersection(output) else {
            continue;
        };
        let (windows, fullscreen) = if index == shell.workspace {
            (&shell.windows, shell.fullscreen_backdrop)
        } else {
            (&shell.neighbor, shell.neighbor_fullscreen_backdrop)
        };
        for (window, loc) in windows {
            if !shell.sticky.iter().any(|(w, _)| w == window) {
                append_window(elements, window, *loc, x, crop);
            }
        }
        if !fullscreen {
            elements.push(SceneElement::Wallpaper(
                wallpapers.element((x, 0, shell.logical.0, shell.logical.1)),
            ));
        }
    }
}

fn draw_preview_elements<E: RenderElement<GlesRenderer>>(
    frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
    scale: f64,
    elements: &[E],
    output: Rectangle<i32, Physical>,
    clip: Rectangle<i32, Physical>,
) -> Result<(), smithay::backend::renderer::gles::GlesError> {
    use smithay::backend::renderer::utils::draw_render_elements_in_damage;

    if elements.is_empty() {
        return Ok(());
    }
    if clip == output {
        draw_render_elements_in_damage::<GlesRenderer, _, _>(frame, scale, elements, &[output])?;
    } else {
        // The stage scissor bounds the writes. Keep the same texture coordinates
        // as a full repaint for fractional crops and transformed client buffers.
        let scale = scale.into();
        let intersecting: Vec<_> = elements.iter()
            .filter(|element| element.geometry(scale).overlaps(clip))
            .collect();
        if !intersecting.is_empty() {
            draw_render_elements_in_damage::<GlesRenderer, _, _>(frame, scale, &intersecting, &[output])?;
        }
    }
    Ok(())
}

type Bounds = (i32, i32, i32, i32);
#[derive(Default, Clone)]
struct WaveMotion {
    phase: f32,
    from: f32,
    to: f32,
    progress: f32,
    extent: f32,
}
impl WaveMotion {
    fn advance(
        &mut self,
        p: &crate::pipeline::Wave,
        bounds: Bounds,
        seconds: f32,
        animate: bool,
    ) -> bool {
        let target = bounds.2.max(bounds.3).max(1) as f32;
        let old = (self.phase, self.extent);
        if target != self.to {
            self.from = if self.extent == 0. {
                target
            } else {
                self.extent
            };
            self.to = target;
            self.progress = 0.;
        }
        if animate && p.flow_animation_enabled {
            self.phase = (self.phase + seconds * p.flow_speed_factor) % std::f32::consts::TAU;
        }
        self.progress = if animate && p.resize_duration > 0 {
            (self.progress + seconds * 1000. / p.resize_duration as f32).min(1.)
        } else {
            1.
        };
        self.extent = self.to + (self.from - self.to) * (1. - self.progress).powi(3);
        old != (self.phase, self.extent)
    }
}
#[cfg(feature = "vulkan")]
#[derive(Default)]
pub(crate) struct PanelWaves {
    last_tick: Option<std::time::Instant>,
    waves: Vec<(crate::pipeline::Wave, WaveMotion)>,
}

#[cfg(feature = "vulkan")]
impl PanelWaves {
    pub fn advance(&mut self, panel: Option<&mut crate::client_scene::PanelBlur>, width: i32,
        animate: bool, now: std::time::Instant) -> Option<std::time::Instant> {
        let Some(panel) = panel.filter(|p| p.first_wave().is_some()) else {
            self.waves.clear();
            self.last_tick = None;
            return None;
        };
        let period = std::time::Duration::from_secs_f64(1. / 30.);
        let delta = self.last_tick.map_or(std::time::Duration::ZERO, |last| now.saturating_duration_since(last));
        let tick = self.last_tick.is_none() || delta >= period;
        if tick { self.last_tick = Some(now); }
        panel.motion.clear();
        let mut active = false;
        for stage in &panel.effects {
            let PanelEffect::Wave(p) = stage else { continue };
            let index = panel.motion.len();
            if index == self.waves.len() {
                self.waves.push((p.clone(), WaveMotion::default()));
            }
            let (config, motion) = &mut self.waves[index];
            if config != p {
                *config = p.clone();
                *motion = WaveMotion::default();
            }
            motion.advance(p, (0, 0, width, panel.height), if tick { delta.as_secs_f32() } else { 0. }, animate);
            panel.motion.push((motion.phase, motion.extent));
            active |= p.flow_animation_enabled && p.flow_speed_factor != 0.
                || motion.extent != motion.to && motion.progress < 1.;
        }
        self.waves.truncate(panel.motion.len());
        if animate && active {
            Some(self.last_tick.unwrap() + period)
        } else {
            // Resuming after reduced motion must not advance by the idle interval.
            self.last_tick = None;
            None
        }
    }
}

struct Filtered {
    folder_surface: bool,
    owner: Option<BlurTarget>,
    bounds: Bounds,
    last_tick: std::time::Instant,
    motion: Vec<WaveMotion>,
    wave_input: Option<GlesTexture>,
    method: BlurMethod,
    radius: f32,
    stages: Vec<crate::pipeline::Stage>,
    texture: GlesTexture,
}

#[derive(Clone, Copy)]
struct Pipeline<'a> {
    method: BlurMethod,
    radius: f32,
    stages: &'a [crate::pipeline::Stage],
}

impl<'a> Pipeline<'a> {
    // Full-screen color adjustments leave the opaque parent scene directly sampleable.
    // Other stages use the composited backdrop, including the content under alpha masks.
    fn preserves_opaque_input(self) -> bool {
        use crate::pipeline::Stage;
        self.active().all(|stage| matches!(stage, Stage::Color(_) | Stage::Luminosity(_) | Stage::Noise(_)))
    }

    fn active(self) -> impl Iterator<Item = &'a crate::pipeline::Stage> {
        self.stages.iter().filter(|stage| stage.is_active())
    }
}

impl PartialEq for Pipeline<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.method == other.method && self.radius == other.radius
            && (std::ptr::eq(self.stages, other.stages) || self.active().eq(other.active()))
    }
}

impl Filtered {
    fn matches(&self, pipeline: Pipeline<'_>, owner: Option<BlurTarget>, folder_surface: bool) -> bool {
        self.folder_surface == folder_surface && self.owner == owner && self.method == pipeline.method && self.radius == pipeline.radius
            && self.stages.iter().eq(pipeline.active())
    }
}

fn pipeline(config: &Config, target: BlurTarget) -> Pipeline<'_> {
    match config.blur_profile(target) {
        Some(p) => Pipeline { method: p.method, radius: p.radius, stages: &p.effects },
        None => Pipeline { method: config.blur_method, radius: config.blur_radius, stages: &config.effects },
    }
}

// Extract the ordered passes before calculating the input footprint. A
// pixelize stage expands to the same two passes as the GLES pipeline.
#[derive(Clone, PartialEq)]
pub(crate) struct PanelKawase {
    pub levels: usize,
    pub blend: f32,
    pub brightness: f32,
    pub opacity: f32,
    pub radii: [f32; 2],
}

#[derive(Clone, PartialEq)]
pub(crate) enum PanelEffect {
    #[cfg(feature = "vulkan")]
    Image { config: crate::pipeline::Image, scale: f32, decoded: Option<crate::image_effect::Decoded> },
    Refraction(crate::pipeline::Refraction, f32),
    Wave(crate::pipeline::Wave),
    Kawase(PanelKawase),
    Noise(crate::pipeline::Noise),
    Derivative(crate::pipeline::Derivative),
    Corner([f32; 2]),
    Color(crate::pipeline::Color),
    Luminosity(crate::pipeline::Luminosity),
    RgbToHsl(f32),
    HslToRgb(f32),
    Scale { factor: i32, mode: Option<i32>, opacity: f32, compact: bool },
}

pub(crate) const PANEL_EFFECT_LIMIT: usize = 32;

type Filter = (BlurMethod, f32, Vec<PanelEffect>);

/// Return the base filter and a separate popup filter only when needed.
pub(crate) fn panel_filters(
    config: &Config, scale: f32, panel: bool, popup: Option<BlurTarget>,
) -> Option<(Filter, Option<Filter>)> {
    let base = pipeline(config, if panel { BlurTarget::Panel } else { popup? });
    let mut separate_popup = None;
    if let Some(target) = popup {
        let overlay = pipeline(config, target);
        // Surface-relative popup shaders need their own local coordinate origin.
        if overlay.active().any(uses_surface_bounds) { return None; }
        if overlay != base {
            separate_popup = Some(filter_passes(overlay, scale)?);
        }
    }
    Some((filter_passes(base, scale)?, separate_popup))
}

fn filter_passes(pipe: Pipeline<'_>, scale: f32) -> Option<Filter> {
    use crate::pipeline::Stage;
    if pipe.stages.len() > PANEL_EFFECT_LIMIT {
        return None;
    }
    let mut stages = Vec::new();
    for stage in pipe.active() {
        let pass = match stage {
            Stage::DualKawaseBlur(p) => {
                let (levels, blend) = if p.unscaled_radius > 0. && p.opacity_factor > 0. {
                    crate::kawase::configuration(p.unscaled_radius * scale)
                } else { (0, 1.) };
                let radius = if p.rounded() { p.corner_radius * scale } else { 0. };
                PanelEffect::Kawase(PanelKawase {
                    levels, blend, brightness: p.brightness, opacity: p.opacity_factor,
                    radii: [if p.corners_top { radius } else { 0. },
                            if p.corners_bottom { radius } else { 0. }],
                })
            }
            #[cfg(feature = "vulkan")]
            Stage::Image(p) => PanelEffect::Image { config: p.clone(), scale, decoded: None },
            Stage::Refraction(p) => {
                if p.blur_radius > 0. {
                    let (levels, blend) = crate::kawase::configuration(p.blur_radius * scale);
                    // Negative brightness selects the plain, undithered return pass.
                    stages.push(PanelEffect::Kawase(PanelKawase {
                        levels, blend, brightness: -1., opacity: 1., radii: [0.; 2],
                    }));
                }
                PanelEffect::Refraction(p.clone(), scale)
            }
            Stage::Wave(p) => PanelEffect::Wave(p.clone()),
            Stage::Noise(p) => PanelEffect::Noise(p.clone()),
            Stage::Derivative(p) => PanelEffect::Derivative(p.clone()),
            Stage::Corner(p) => {
                let radius = if p.straight_corners { 0. } else { p.radius * scale };
                PanelEffect::Corner([
                    if p.corners_top { radius } else { 0. },
                    if p.corners_bottom { radius } else { 0. },
                ])
            }
            Stage::Color(p) => PanelEffect::Color(p.clone()),
            Stage::Luminosity(p) => PanelEffect::Luminosity(p.clone()),
            Stage::RgbToHsl(p) => PanelEffect::RgbToHsl(p.opacity_factor),
            Stage::HslToRgb(p) => PanelEffect::HslToRgb(p.opacity_factor),
            Stage::Pixelize(p) => {
                let compact = p.opacity_factor == 1.;
                stages.push(PanelEffect::Scale {
                    factor: p.factor, mode: Some(p.downsampling_mode), opacity: p.opacity_factor, compact,
                });
                PanelEffect::Scale { factor: p.factor, mode: None, opacity: p.opacity_factor, compact }
            }
            Stage::Downscale(p) => PanelEffect::Scale {
                factor: p.divider, mode: Some(p.downsampling_mode), opacity: p.opacity_factor, compact: false,
            },
            Stage::Upscale(p) => PanelEffect::Scale {
                factor: p.factor, mode: None, opacity: p.opacity_factor, compact: false,
            },
            #[cfg(not(feature = "vulkan"))]
            Stage::Image(_) => return None,
        };
        stages.push(pass);
    }
    Some((pipe.method, pipe.radius * scale, stages))
}

fn uses_overview_backdrop(shell: &Scene, target: BlurTarget) -> bool {
    shell.overview_chrome.is_some() && !matches!(target, BlurTarget::Panel | BlurTarget::Overview | BlurTarget::AppFolder)
}
// Surface-relative uniforms or animation make these stages depend on the
// consumer's bounds. Other passes sample in output or source-image coordinates.
fn uses_surface_bounds(stage: &crate::pipeline::Stage) -> bool {
    use crate::pipeline::Stage::*;
    match stage {
        Wave(_) | Refraction(_) | Corner(_) | DualKawaseBlur(_) => true,
        Color(_) | Luminosity(_) | Noise(_) | Derivative(_) | Pixelize(_) | Downscale(_)
        | Upscale(_) | Image(_) | RgbToHsl(_) | HslToRgb(_) => false,
    }
}

fn reusable_refraction_input(active_stages: &[crate::pipeline::Stage]) -> bool {
    matches!(active_stages, [prefix @ .., crate::pipeline::Stage::Refraction(_)]
        if !prefix.iter().any(uses_surface_bounds))
}

fn cache_owner(
    shell: &Scene,
    target: BlurTarget,
    pipeline: Pipeline<'_>,
) -> Option<BlurTarget> {
    // The closing folder still samples its filtered grid while the overview is repainted.
    ((target == BlurTarget::AppFolder && (shell.animations_enabled || shell.folder_surface.is_some()))
        || (target == BlurTarget::Notification && shell.banner_underlay.is_some()) || uses_overview_backdrop(shell, target)
        || pipeline.active().any(uses_surface_bounds))
    .then_some(target)
}

pub(crate) fn gaussian_damage(bounds: Bounds, damage: Rectangle<i32, Physical>, radius: f32) -> Option<Bounds> {
    let halo = radius.ceil() as i32 + 2;
    let expanded: Rectangle<i32, Physical> = Rectangle::new((damage.loc.x - halo, damage.loc.y - halo).into(),
        (damage.size.w + 2 * halo, damage.size.h + 2 * halo).into());
    expanded.intersection(Rectangle::new((bounds.0, bounds.1).into(), (bounds.2, bounds.3).into()))
        .map(|r| (r.loc.x, r.loc.y, r.size.w, r.size.h))
}

pub struct Blur {
    tiles:Option<crate::tile_preview::Overlay>,
    kawase: Option<crate::kawase::Kawase>,
    folder_composite: Option<(GlesTexture, Rectangle<i32, Physical>)>,
    overview_backdrop: Option<GlesTexture>,
    overview_revision: u64,
    banner_backdrop: Option<GlesTexture>,
    banner_revision: u64,
    weather: Option<smithay::backend::renderer::gles::GlesPixelProgram>,
    panel_gradient: Option<smithay::backend::renderer::gles::GlesPixelProgram>,
    started: std::time::Instant,
    weather_sample: Option<std::time::Instant>,
    effects: crate::pipeline_gpu::Programs,
    pub(crate) rounded: GlesTexProgram,
    filtered: Vec<Filtered>,
    pub scene: GlesTexture,
    scratch: Option<GlesTexture>,
    // After a terminal refraction pass the ping-pong swap leaves its blurred input here.
    scratch_refraction: Option<(BlurTarget, bool)>,
    gaussian_program: Option<GlesTexProgram>,
    scene_elements: Vec<SceneElement>,
    tracker: OutputDamageTracker,
    picker_tracker: OutputDamageTracker,
    switcher_start:usize,
    picker_elements: Vec<crate::window_picker::PreviewElement>,
    pub size: Size<i32, Physical>,
    pub scale:f64,
}
// Gaussian and effect passes share one full-sized intermediate. Plain Kawase
// renders directly from its pyramid to the filtered output.
fn scratch_target<'a>(
    slot: &'a mut Option<GlesTexture>,
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
) -> Result<&'a mut GlesTexture, smithay::backend::renderer::gles::GlesError> {
    match slot {
        Some(texture) => Ok(texture),
        empty => Ok(empty.insert(renderer.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?)),
    }
}

pub(crate) fn rounded_program(renderer: &mut GlesRenderer) -> Result<GlesTexProgram, smithay::backend::renderer::gles::GlesError> {
    renderer.compile_offscreen_texture_shader(
        include_str!("../assets/shaders/rounded.frag"),
        &[
            UniformName::new("output_height", UniformType::_1f),
            UniformName::new("region", UniformType::_4f),
            UniformName::new("radius", UniformType::_1f),
        ],
    )
}

impl Blur {
    /// Publish one weather phase for every damage clip drawn before the next tick.
    pub fn advance_weather(&mut self, scene: &Scene, now: std::time::Instant) -> Option<Rectangle<i32, Physical>> {
        let layer = scene.weather?;
        if !scene.animations_enabled || !scene.config.weather_animated {
            return None;
        }
        if self.weather_sample.is_some_and(|last| now.duration_since(last) < std::time::Duration::from_millis(32)) {
            return None;
        }
        self.weather_sample = Some(now);
        Some(layer.bounds)
    }

    pub fn animating(&self, scene: &Scene) -> bool {
        scene.animations_enabled && (
            self.tiles.as_ref().is_some_and(|tiles| tiles.animating())
            || scene.weather.is_some() && scene.config.weather_animated
            || self.filtered.iter().any(|entry| {
                entry.stages.iter().zip(&entry.motion).any(|(stage, motion)| {
                    matches!(stage, crate::pipeline::Stage::Wave(wave) if
                        wave.flow_animation_enabled && wave.flow_speed_factor != 0.
                        || motion.extent != motion.to && motion.progress < 1.)
                })
            })
        )
    }

    pub fn new(
        renderer: &mut GlesRenderer,
        scale:f64,
        size: Size<i32, Physical>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self {
            scale,
            tiles:None,
            kawase: None,
            folder_composite: None,
            overview_backdrop: None,
            overview_revision: 0,
            banner_backdrop: None,
            banner_revision: 0,
            effects: Default::default(),
            weather: None,
            panel_gradient: None,
            started: std::time::Instant::now(),
            weather_sample: None,
            rounded: rounded_program(renderer)?,
            filtered: Vec::with_capacity(4),
            // The completed desktop has an opaque wallpaper. Sample it as an
            // opaque base even if a client wrote fractional alpha inside its opacity hint.
            scene: renderer.create_buffer(Fourcc::Xbgr8888, (size.w, size.h).into())?,
            scratch: None,
            scratch_refraction: None,
            gaussian_program: None,
            scene_elements: Vec::new(),
            tracker: OutputDamageTracker::new(size,scale,Transform::Flipped180),
            picker_tracker: OutputDamageTracker::new(size,scale,Transform::Flipped180),
            switcher_start:0,
            picker_elements: Vec::new(),
            size,
        })
    }
    pub(crate) fn clear_previews(&mut self) {
        self.picker_elements.clear();
        self.switcher_start = 0;
    }

    /// Release temporary filter buffers while keeping the finished textures and their
    /// damage history. An unchanged desktop can use the cached result on its first frame.
    pub(crate) fn release_filter_workspace(&mut self) {
        self.scratch = None;
        self.scratch_refraction = None;
        if let Some(pyramid) = &mut self.kawase { pyramid.clear_targets(); }
    }

    /// Keep linked programs across output changes. Rebuild geometry-dependent
    /// caches even for a scale change with an unchanged physical framebuffer.
    pub fn reconfigure(&mut self, renderer: &mut GlesRenderer, scale: f64, size: Size<i32, Physical>)
        -> Result<(), smithay::backend::renderer::gles::GlesError>
    {
        if size != self.size {
            self.scene = renderer.create_buffer(Fourcc::Xbgr8888, (size.w, size.h).into())?;
            self.release_filter_workspace();
        }
        if let Some(tiles) = &mut self.tiles { tiles.reset_geometry(); }
        self.filtered.clear();
        self.scratch_refraction = None;
        self.folder_composite = None;
        self.overview_backdrop = None;
        self.banner_backdrop = None;
        self.clear_previews();
        self.tracker = OutputDamageTracker::new(size, scale, Transform::Flipped180);
        self.picker_tracker = OutputDamageTracker::new(size, scale, Transform::Flipped180);
        self.size = size;
        self.scale = scale;
        Ok(())
    }

    pub(crate) fn update(
        &mut self,
        renderer: &mut GlesRenderer,
        shell: &Scene,
        clients: &crate::client_scene::PreparedClients,
        wallpapers: &crate::wallpaper::Wallpapers,
        workspace_position: Option<f64>,
        images: &mut crate::image_effect::Images,
        banner_underlay: Option<&PreparedRaster>,
        lower_damage: Option<&DamageSet>,
    ) -> Result<(DamageSet, crate::frame_callbacks::visibility::PresentedWindows), Box<dyn std::error::Error>> {
        if matches!(shell.panel_surface, crate::config::PanelSurface::Gradient(_)) && self.panel_gradient.is_none() {
            self.panel_gradient = Some(renderer.compile_custom_pixel_shader(
                include_str!("../assets/shaders/panel-gradient.frag"),
                &[
                    UniformName::new("bottom", UniformType::_1f),
                    UniformName::new("radii", UniformType::_2f),
                    UniformName::new("underlay", UniformType::_4f),
                    UniformName::new("gradient_color", UniformType::_4f),
                ],
            )?);
        }
        if shell.weather.is_some() && self.weather.is_none() {
            self.weather = Some(renderer.compile_custom_pixel_shader(
                include_str!("../assets/shaders/weather.frag"),
                &[
                    UniformName::new("phase", UniformType::_1f),
                    UniformName::new("kind", UniformType::_1i),
                    UniformName::new("night", UniformType::_1i),
                ],
            )?);
        }
        // Take only the empty allocation. An import, bind or draw error drops any
        // newly collected client attachments as the frame unwinds.
        let mut elements = std::mem::take(&mut self.scene_elements);
        if let Some(position) = workspace_position {
            append_sliding_workspaces(&mut elements, clients, shell, wallpapers, self.size, position);
        } else {
            if !shell.overview {
                for (window, loc) in &shell.windows {
                    let surfaces = clients.elements(window, *loc, (0, 0).into(), shell.scale);
                    elements.extend(surfaces.into_iter().map(SceneElement::Client));
                }
            }
            if let Some(grid) = &shell.folder_backdrop {
                let element = MemoryRenderBufferRenderElement::from_buffer(
                    renderer, (0., 0.), grid, None, None, Some(shell.logical.into()),
                    smithay::backend::renderer::element::Kind::Unspecified,
                )?;
                elements.push(SceneElement::FolderGrid(element));
            }
            if shell.overview || !shell.fullscreen_backdrop {
                elements.push(SceneElement::Wallpaper(
                    wallpapers.element((0, 0, shell.logical.0, shell.logical.1)),
                ));
            }
        }
        let mut fb = renderer.bind(&mut self.scene)?;
        let mut raw_damage = DamageSet::default();
        let rendered = self.tracker.render_output(renderer, &mut fb, 1, &elements, [0., 0., 0., 1.])?;
        if let Some(rects) = rendered.damage {
            for rect in rects { raw_damage.add(*rect); }
        }
        let desktop = rendered.states;
        // Keep storage for a comparable frame. Closing a large tree releases its
        // oversized list even if the compositor subsequently goes idle.
        if elements.capacity() / 2 <= elements.len() {
            elements.clear();
            self.scene_elements = elements;
        } else {
            drop(elements);
        }
        let changed = !raw_damage.as_slice().is_empty();
        drop(fb);
        self.picker_elements.clear();
        for tile in &shell.tiles {
            self.picker_elements.extend(tile.elements(clients, shell.scale));
        }
        self.switcher_start=self.picker_elements.len();
        for tile in &shell.switcher_tiles{self.picker_elements.extend(tile.elements(clients, shell.scale));}
        let (picker_damage, previews) = self.picker_tracker.damage_output(1, &self.picker_elements)?;
        let picker_changed = picker_damage.is_some();
        if self.tiles.is_none() && (shell.cycle_border.is_some() || shell.focus_border.is_some() || shell.tiling != Default::default()) {
            self.tiles = Some(crate::tile_preview::Overlay::new(renderer)?);
        }
        let tiles_changed = match &mut self.tiles {
            Some(tiles) => tiles.update(renderer, &mut self.kawase, &self.scene, self.size, shell, changed)?,
            None => false,
        };
        let cfg = &shell.config;
        let overview = shell.overview_filter_bounds(self.size);
        // Filter the parent grid first. The dialog consumes that texture before any overlaid popups.
        let outer = shell.overview_blur.filter(|&target| overview.size.h > 0 &&
            cfg.blur_profile(target).is_none_or(|p| p.opacity < 255));
        let targets = [
            (shell.panel_blur_visible().then_some(BlurTarget::Panel), false),
            (outer, false),
            (outer.filter(|_| shell.folder_surface.is_some()), true),
            (shell.regions.popup.map(|r| r.target), false),
            (shell.regions.banner.map(|r| r.target), false),
        ];
        let image_paths = targets.iter().filter_map(|&(target, _)| target)
            .flat_map(|target| pipeline(cfg, target).active())
            .filter_map(|stage| match stage {
                crate::pipeline::Stage::Image(p) => Some(p.image_path.as_str()),
                _ => None,
            });
        let images_loaded = images.update(renderer, image_paths);
        if shell.folder_surface.is_none() { self.folder_composite = None; }
        let was_stacked = self.banner_backdrop.is_some();
        if shell.banner_underlay.is_none() || shell.regions.banner.is_none() { self.banner_backdrop = None; }
        let was_overview = self.overview_backdrop.is_some();
        if shell.overview_chrome.is_none() {
            self.overview_backdrop = None;
        }
        self.filtered.retain(|entry| {
            targets.iter().any(|&(t, inner)| {
                let Some(t) = t else { return false };
                let pipe = pipeline(cfg, t);
                entry.matches(pipe, cache_owner(shell, t, pipe), inner)
            })
        });
        let now = std::time::Instant::now();
        let full = Rectangle::from_size(self.size);
        // A stacked banner can filter the switcher, and overview and switcher
        // previews may belong to different layers. Standalone thumbnails use
        // the physical damage from the preview tracker directly.
        let stacked_switcher = !shell.switcher_tiles.is_empty()
            && (shell.banner_underlay.is_some() || was_stacked || self.switcher_start != 0);
        let mut output_damage = if tiles_changed || (picker_changed && stacked_switcher) {
            full.into()
        } else {
            raw_damage.clone()
        };
        if let Some(rects) = picker_damage {
            for &rect in rects {
                output_damage.add(rect);
            }
        }
        let mut refreshed = false;
        let mut backdrop_redrawn = false;
        let mut folder_grid_changed = false;
        for (index, &(ref target, folder_surface)) in targets.iter().enumerate() {
            let Some(target) = target else { continue };
            let pipe = pipeline(cfg, *target);
            let Pipeline { method, radius, .. } = pipe;
            let owner = cache_owner(shell, *target, pipe);
            if !folder_surface && owner.is_none()
                && targets[..index]
                    .iter()
                    .any(|&(t, inner)| !inner && t.is_some_and(|t| pipeline(cfg, t) == pipe && cache_owner(shell, t, pipe) == owner))
            {
                continue;
            }
            let target_bounds = |target| match target {
                BlurTarget::Panel => Some((0, 0, self.size.w, self.size.h.min(crate::output_scale::px(32, shell.scale)))),
                BlurTarget::Overview | BlurTarget::AppFolder => Some((overview.loc.x, overview.loc.y, overview.size.w, overview.size.h)),
                _ => shell.regions.iter().find(|r| r.target == target).map(|r| r.rect),
            };
            let mut bounds = owner.and_then(target_bounds).unwrap_or((0, 0, self.size.w, self.size.h));
            let region_blur = method == BlurMethod::Gaussian && pipe.active().next().is_none();
            if folder_surface {
                let r = shell.folder_surface.unwrap();
                bounds = (r.loc.x, r.loc.y, r.size.w, r.size.h);
            } else if region_blur {
                // A shared texture must cover every visible consumer of this pipeline.
                let output = Rectangle::from_size(self.size);
                let visible = targets.iter().filter_map(|&(t, inner)| if inner { None } else { t }).filter(|&t|
                    pipeline(cfg, t) == pipe && cache_owner(shell, t, pipe) == owner
                ).filter_map(|t| {
                    let (x,y,w,h) = target_bounds(t)?;
                    Rectangle::new((x,y).into(),(w,h).into()).intersection(output)
                }).reduce(Rectangle::merge);
                if let Some(r) = visible { bounds = (r.loc.x,r.loc.y,r.size.w,r.size.h); }
            }
            let mut source_changed = changed
                || (!images_loaded.is_empty() && pipe.active().any(|stage| {
                    matches!(stage, crate::pipeline::Stage::Image(p) if images_loaded.contains(&p.image_path))
                }));
            if uses_overview_backdrop(shell, *target) {
                if !backdrop_redrawn && (!was_overview
                    || changed
                    || picker_changed
                    || refreshed
                    || self.overview_revision != shell.revision)
                {
                    let mut texture = match self.overview_backdrop.take() {
                        Some(tex) => tex,
                        None => renderer
                            .create_buffer(Fourcc::Abgr8888, (self.size.w, self.size.h).into())?,
                    };
                    let chrome = MemoryRenderBufferRenderElement::from_buffer(
                        renderer,
                        (0., 0.),
                        shell.overview_chrome.as_ref().unwrap(),
                        None,
                        None,
                        None,
                        smithay::backend::renderer::element::Kind::Unspecified,
                    )?;
                    let mut fb = renderer.bind(&mut texture)?;
                    let mut frame = renderer.render(&mut fb, self.size, Transform::Flipped180)?;
                    self.draw_scene(&mut frame, shell, wallpapers, Rectangle::from_size(self.size))?;
                    chrome.draw(
                        &mut frame,
                        chrome.src(),
                        chrome.geometry(1.0.into()),
                        &[Rectangle::from_size(self.size)],
                        &[],
                        None,
                    )?;
                    drop(frame.finish()?);
                    drop(fb);
                    self.overview_backdrop = Some(texture);
                    self.overview_revision = shell.revision;
                    backdrop_redrawn = true;
                }
                source_changed |= backdrop_redrawn;
            } else if was_overview && self.overview_backdrop.is_none() {
                source_changed = true;
            }
            let stacked = *target == BlurTarget::Notification && banner_underlay.is_some();
            // The lower raster is the only possible change when the lower scene,
            // client stack, filters and preview geometry all match the previous frame.
            let backdrop_damage = lower_damage.filter(|_| stacked && was_stacked && !changed
                && !picker_changed && !refreshed && !tiles_changed && !backdrop_redrawn);
            if let Some(underlay) = banner_underlay.filter(|_| stacked)
                && (!was_stacked || changed || picker_changed || refreshed || tiles_changed || self.banner_revision != shell.revision)
            {
                let clip = match backdrop_damage {
                    Some(damage) => damage.bounds().and_then(|area| area.intersection(full)),
                    None => Some(full),
                };
                if let Some(clip) = clip {
                    let mut texture = match self.banner_backdrop.take() {
                        Some(texture) => texture,
                        None => renderer.create_buffer(Fourcc::Abgr8888, (self.size.w, self.size.h).into())?,
                    };
                    let badges = crate::shell_ui::sprites::prepare_pages(renderer, shell.switcher_art.iter().flat_map(|pages| pages.iter()), &[clip])?;
                    let mut fb = renderer.bind(&mut texture)?;
                    let mut frame = renderer.render(&mut fb, self.size, Transform::Flipped180)?;
                    if clip != full {
                        frame.with_context(|gl| unsafe {
                            gl.Scissor(clip.loc.x, self.size.h - clip.loc.y - clip.size.h, clip.size.w, clip.size.h);
                        })?;
                    }
                    self.draw_popup_base(&mut frame, shell, wallpapers, clip)?;
                    underlay.draw(&mut frame, &[clip])?;
                    self.draw_switcher_clients(&mut frame, shell, &badges, clip)?;
                    drop(frame.finish()?);
                    drop(fb);
                    self.banner_backdrop = Some(texture);
                    output_damage.add(clip);
                    source_changed = true;
                }
                self.banner_revision = shell.revision;
            } else if *target == BlurTarget::Notification && was_stacked && !stacked {
                source_changed = true;
            }
            let source = if folder_surface {
                source_changed |= folder_grid_changed;
                self.folder_input(renderer, shell, pipe, overview, &mut source_changed)?
            } else if stacked {
                self.banner_backdrop.as_ref().unwrap().clone()
            } else if uses_overview_backdrop(shell, *target) {
                self.overview_backdrop.as_ref().unwrap().clone()
            } else {
                self.scene.clone()
            };
            let mut created = false;
            let entry = if let Some(entry) = self.filtered.iter_mut().find(|entry| entry.matches(pipe, owner, folder_surface)) {
                entry
            } else {
                let stages: Vec<_> = pipe.active().cloned().collect();
                // A normalized Gaussian or Kawase blur of the opaque desktop stays
                // opaque. An unshared backdrop or an effect stage can supply alpha
                // or swap this allocation with the RGBA scratch texture.
                let format = if owner.is_none() && !folder_surface && stages.is_empty()
                    && source.format() == Some(Fourcc::Xbgr8888)
                {
                    Fourcc::Xbgr8888
                } else {
                    Fourcc::Abgr8888
                };
                self.filtered.push(Filtered {
                    folder_surface,
                    method,
                    radius,
                    owner,
                    bounds,
                    last_tick: now,
                    motion: if stages
                        .iter()
                        .any(|s| matches!(s, crate::pipeline::Stage::Wave(_)))
                    {
                        vec![Default::default(); stages.len()]
                    } else {
                        Vec::new()
                    },
                    stages,
                    wave_input: None,
                    texture: renderer
                        .create_buffer(format, (self.size.w, self.size.h).into())?,
                });
                created = true;
                self.filtered.last_mut().unwrap()
            };
            let stages = &entry.stages;
            let first_wave = stages
                .iter()
                .position(|s| matches!(s, crate::pipeline::Stage::Wave(_)));
            if region_blur && !source_changed && !created {
                let (x,y,w,h) = entry.bounds;
                if x <= bounds.0 && y <= bounds.1 && x+w >= bounds.0+bounds.2 && y+h >= bounds.1+bounds.3 {
                    bounds = entry.bounds;
                }
            }
            // A simple Gaussian has a bounded footprint in both the raw scene
            // and a retained banner backdrop with known device-pixel changes.
            let input_damage = if stacked {
                backdrop_damage
            } else {
                (!was_stacked && !was_overview && !uses_overview_backdrop(shell, *target) && changed)
                    .then_some(&raw_damage)
            };
            let paint_damage = if let Some(input_damage) = input_damage
                && region_blur && !created && entry.bounds == bounds && !folder_surface
            {
                let mut affected = DamageSet::default();
                for &dirty in input_damage.as_slice() {
                    if let Some((x, y, w, h)) = gaussian_damage(bounds, dirty, radius * shell.scale as f32) {
                        affected.add(Rectangle::new((x, y).into(), (w, h).into()));
                    }
                }
                if affected.as_slice().is_empty() { continue; }
                Some(affected)
            } else { None };
            let previous_bounds = entry.bounds;
            let mut redraw = source_changed || entry.bounds != bounds;
            entry.bounds = bounds;
            let delta = now.duration_since(entry.last_tick);
            if first_wave.is_some()
                && (delta.as_secs_f32() >= 1.0 / 30.0 || entry.wave_input.is_none() || redraw)
            {
                entry.last_tick = now;
                for (stage, motion) in stages.iter().zip(&mut entry.motion) {
                    if let crate::pipeline::Stage::Wave(p) = stage {
                        redraw |= motion.advance(
                            p,
                            bounds,
                            delta.as_secs_f32(),
                            shell.animations_enabled,
                        );
                    }
                }
            }
            let rebuild = created
                || source_changed
                || (first_wave.is_some() && entry.wave_input.is_none())
                || (redraw && first_wave.is_none());
            if !redraw && !rebuild {
                continue;
            }
            let refraction = reusable_refraction_input(stages)
                .then_some((*target, folder_surface));
            // Every filter that reaches this point may overwrite scratch. Take the tag
            // before issuing GL work so an error cannot leave a stale input advertised.
            let previous_input = self.scratch_refraction.take();
            let reuse_input = refraction.is_some() && previous_input == refraction && !created && !source_changed;
            folder_grid_changed |= *target == BlurTarget::AppFolder && !folder_surface;
            refreshed = true;
            if let Some(affected) = &paint_damage {
                for &dirty in affected.as_slice() { output_damage.add(dirty); }
            } else if refraction == Some((BlurTarget::Notification, false)) && !shell.overview
                && !stacked && !was_stacked && !was_overview && shell.regions.popup.is_none()
            {
                // The shader can sample anywhere, but its only consumer paints inside
                // the notification. Raw client damage is already in output_damage.
                for (x, y, w, h) in [previous_bounds, bounds] {
                    if let Some(area) = Rectangle::new((x, y).into(), (w, h).into()).intersection(full) {
                        output_damage.add(area);
                    }
                }
            } else {
                output_damage = full.into();
            }
            let rect = Rectangle::from_size(self.size);
            let src = Rectangle::from_size(self.scene.size().to_f64());
            // Stage lengths are configured in logical pixels. GLES samples the
            // physical framebuffer, including the halo around a partial redraw.
            let output_scale = shell.scale as f32;
            if reuse_input {
                // Restore the same input/output roles as just before the previous
                // refraction draw. The final pass swaps them back on success.
                let scratch = scratch_target(&mut self.scratch, renderer, self.size)?;
                std::mem::swap(&mut entry.texture, scratch);
            } else if rebuild {
                let radius = radius * output_scale;
                if method == BlurMethod::DualKawase {
                    crate::kawase::Kawase::get(&mut self.kawase,renderer)?
                        .render(renderer, &source, &mut entry.texture, radius)?;
                } else {
                    let kernel = gaussian::Kernel::new(radius);
                    let program = match &mut self.gaussian_program {
                        Some(program) => program,
                        slot @ None => slot.insert(gaussian::compile(renderer)?),
                    };
                    let scratch = scratch_target(&mut self.scratch, renderer, self.size)?;
                    let scratch_input = scratch.clone();
                    // Offscreen texture coordinates grow up. Expand the first pass
                    // vertically for the second pass's 25 taps and linear filtering.
                    let (horizontal, vertical) = if region_blur {
                        let (x, y, w, h) = bounds;
                        let affected = paint_damage.unwrap_or_else(|| Rectangle::new((x, y).into(), (w, h).into()).into());
                        let strips = |halo: i32| {
                            let mut pass = DamageSet::default();
                            for dirty in affected.as_slice() {
                                let strip = Rectangle::new(
                                    (dirty.loc.x - 2, self.size.h - dirty.loc.y - dirty.size.h - halo).into(),
                                    (dirty.size.w + 4, dirty.size.h + 2 * halo).into(),
                                );
                                if let Some(clipped) = strip.intersection(rect) { pass.add(clipped); }
                            }
                            pass
                        };
                        (strips(radius.ceil() as i32 + 3), strips(2))
                    } else { (rect.into(), rect.into()) };
                    for (input, target, direction, damage) in [
                        (
                            &source,
                            scratch,
                            [1. / self.size.w as f32, 0.],horizontal,
                        ),
                        (
                            &scratch_input,
                            &mut entry.texture,
                            [0., 1. / self.size.h as f32],vertical,
                        ),
                    ] {
                        let mut fb = renderer.bind(target)?;
                        let mut frame = renderer.render(&mut fb, self.size, Transform::Normal)?;
                        frame.render_texture_from_to(
                            input,
                            src,
                            rect,
                            damage.as_slice(),
                            std::slice::from_ref(&rect),
                            Transform::Normal,
                            1.,
                            Some(program),
                            &kernel.uniforms(direction),
                        )?;
                        drop(frame.finish()?); // Same GL context: command ordering provides pass-to-pass synchronization.
                    }
                }
            }
            let start = if reuse_input {
                // Scratch already contains every preceding pass and the glass preblur.
                stages.len() - 1
            } else if rebuild {
                0
            } else {
                first_wave.unwrap()
            };
            for (index, stage) in stages.iter().enumerate().skip(start) {
                let image = if let crate::pipeline::Stage::Image(p) = stage {
                    let Some(image) = images.get(&p.image_path) else {
                        continue;
                    };
                    image.bind(renderer)?;
                    Some(image)
                } else {
                    None
                };
                let scratch = scratch_target(&mut self.scratch, renderer, self.size)?;
                if let crate::pipeline::Stage::DualKawaseBlur(p) = stage {
                    crate::kawase::Kawase::get(&mut self.kawase,renderer)?.render_stage(
                        renderer,
                        &entry.texture,
                        scratch,
                        p,
                        bounds,
                        output_scale,
                    )?;
                    std::mem::swap(&mut entry.texture, scratch);
                    continue;
                }
                if Some(index) == first_wave && rebuild {
                    let cached =
                        match &mut entry.wave_input {
                            Some(texture) => texture,
                            None => entry.wave_input.insert(renderer.create_buffer(
                                Fourcc::Abgr8888,
                                (self.size.w, self.size.h).into(),
                            )?),
                        };
                    std::mem::swap(&mut entry.texture, cached);
                }
                if let crate::pipeline::Stage::Refraction(glass) = stage
                    && !reuse_input && glass.blur_radius > 0.
                {
                    crate::kawase::Kawase::get(&mut self.kawase,renderer)?.render(
                        renderer,
                        &entry.texture,
                        scratch,
                        glass.blur_radius * output_scale,
                    )?;
                    std::mem::swap(&mut entry.texture, scratch);
                }
                let motion = entry
                    .motion
                    .get(index)
                    .map_or((0., 1.), |m| (m.phase, m.extent));
                // Only the visible crop is consumed when a surface-local shader ends the pipeline.
                let damage = if index + 1 == stages.len()
                    && matches!(
                        stage,
                        crate::pipeline::Stage::Wave(_)
                            | crate::pipeline::Stage::Refraction(_)
                            | crate::pipeline::Stage::Corner(_)
                    ) {
                    let (x, y, w, h) = bounds;
                    Rectangle::new((x, self.size.h - y - h).into(), (w, h).into())
                        .intersection(rect)
                        .unwrap_or_default()
                } else {
                    rect
                };
                for (program, uniforms) in
                    crate::pipeline_gpu::Programs::passes(stage, (self.size.w, self.size.h), bounds, output_scale, motion, image)
                {
                    let input = if first_wave == Some(index) {
                        entry.wave_input.as_ref().unwrap().clone()
                    } else {
                        entry.texture.clone()
                    };
                    let program = self.effects.get(renderer,program)?;
                    let mut target = renderer.bind(scratch)?;
                    let mut frame = renderer.render(&mut target, self.size, Transform::Normal)?;
                    // Keep intermediate FBO coordinates identical between processing stages.
                    frame.render_texture_from_to(
                        &input,
                        src,
                        rect,
                        &[damage],
                        &[damage],
                        Transform::Normal,
                        1.,
                        Some(program),
                        &uniforms,
                    )?;
                    drop(frame.finish()?);
                    drop(target);
                    std::mem::swap(&mut entry.texture, scratch);
                }
            }
            self.scratch_refraction = refraction;
        }
        Ok((output_damage, crate::frame_callbacks::visibility::PresentedWindows::Composited {
            desktop, previews,
        }))
    }
    fn folder_input(&mut self, renderer: &mut GlesRenderer, shell: &Scene, pipe: Pipeline<'_>,
        overview: Rectangle<i32, Physical>, source_changed: &mut bool,
    ) -> Result<GlesTexture, Box<dyn std::error::Error>> {
        let grid = self.filtered_texture(shell, BlurTarget::AppFolder)
            .ok_or("missing filtered parent grid for the folder surface")?.clone();
        let full = Rectangle::from_size(self.size);
        if overview == full && pipe.preserves_opaque_input() {
            self.folder_composite = None;
            Ok(grid)
        } else {
            // A mask can expose the raw scene through the first pass. Outside the
            // overview bounds the backdrop also comes directly from the raw scene.
            let composite = match &mut self.folder_composite {
                Some((texture, previous)) => {
                    *source_changed |= *previous != overview;
                    *previous = overview;
                    texture
                }
                None => {
                    *source_changed = true;
                    &mut self.folder_composite.insert((renderer.create_buffer(Fourcc::Abgr8888,
                        (self.size.w, self.size.h).into())?, overview)).0
                }
            };
            if *source_changed {
                let mut fb = renderer.bind(composite)?;
                let mut frame = renderer.render(&mut fb, self.size, Transform::Normal)?;
                let src = Rectangle::from_size(self.scene.size().to_f64());
                frame.render_texture_from_to(&self.scene, src, full, &[full], &[full],
                    Transform::Normal, 1., None, &[])?;
                let visible = Rectangle::new((overview.loc.x, self.size.h - overview.loc.y - overview.size.h).into(), overview.size);
                frame.render_texture_from_to(&grid, src, full, &[visible], &[],
                    Transform::Normal, 1., None, &[])?;
                drop(frame.finish()?);
            }
            Ok(composite.clone())
        }
    }
    pub(crate) fn filtered_texture(&self, shell: &Scene, target: BlurTarget) -> Option<&GlesTexture> {
        self.layer_texture(shell, target, false)
    }
    fn layer_texture(&self, shell: &Scene, target: BlurTarget, folder_surface: bool) -> Option<&GlesTexture> {
        let pipe = pipeline(&shell.config, target);
        let owner = cache_owner(shell, target, pipe);
        self.filtered.iter().find(|entry| entry.matches(pipe, owner, folder_surface))
            .map(|e| &e.texture)
    }

    fn draw_scene(
        &self,
        frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
        shell: &Scene,
        wallpapers: &crate::wallpaper::Wallpapers,
        clip: Rectangle<i32, Physical>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let rect = Rectangle::from_size(self.size);
        let src = Rectangle::from_size(self.scene.size().to_f64());
        frame.render_texture_from_to(
            &self.scene,
            src,
            rect,
            &[rect],
            &[],
            Transform::Flipped180,
            1.,
            None,
            &[],
        )?;
        let panel_height = crate::output_scale::px(32,shell.scale).min(self.size.h);
        let panel = Rectangle::from_size((self.size.w, panel_height).into());
        for (target, area, enabled, folder_surface) in [
            (
                shell.overview_blur.unwrap_or(BlurTarget::Overview),
                shell.overview_filter_bounds(self.size),
                shell.overview_blur.is_some(), false,
            ),
            (BlurTarget::AppFolder, shell.folder_surface.unwrap_or_default(), shell.folder_surface.is_some(), true),
            (
                BlurTarget::Panel,
                panel,
                shell.panel_blur_visible(), false,
            ),
        ] {
            if !shell.blur_enabled || !enabled || area.is_empty() || !area.overlaps(clip) {
                continue;
            }
            let Some(texture) = self.layer_texture(shell, target, folder_surface) else {
                continue;
            };
            let crop = Rectangle::new(
                (area.loc.x as f64, (self.size.h - area.loc.y - area.size.h) as f64).into(),
                (area.size.w as f64, area.size.h as f64).into(),
            );
            let radius = if target == BlurTarget::Panel && shell.panel_surface == crate::config::PanelSurface::Pipeline {
                shell.config.panel_radius_px(area.size.w, area.size.h, shell.scale)
            } else if target == BlurTarget::AppFolder && (folder_surface || !shell.config.blur_behind_folders) {
                shell.theme.dock_radius * shell.scale as f32
            } else { 0. };
            // Extend the mask past a square edge. The texture destination still clips at the panel.
            let corners = shell.config.panel_corners;
            let above = if target != BlurTarget::Panel || corners.top() { 0. } else { radius };
            let below = if target != BlurTarget::Panel || corners.bottom() { 0. } else { radius };
            let clip = [
                Uniform::new("output_height", self.size.h as f32),
                Uniform::new("region", [area.loc.x as f32, area.loc.y as f32 - above, area.size.w as f32, area.size.h as f32 + above + below]),
                Uniform::new("radius", radius),
            ];
            frame.render_texture_from_to(
                texture,
                crop,
                area,
                &[Rectangle::from_size(area.size)],
                &[],
                Transform::Flipped180,
                1.,
                (radius > 0.).then_some(&self.rounded),
                if radius > 0. { &clip } else { &[] },
            )?;
        }
        if !shell.panel_hidden && panel_height > 0 && panel.overlaps(clip)
            && let (crate::config::PanelSurface::Gradient(edge), Some(program)) = (shell.panel_surface, &self.panel_gradient)
        {
            let area = panel;
            let radius = shell.config.panel_radius_px(self.size.w, panel_height, shell.scale);
            let corners = shell.config.panel_corners;
            frame.render_pixel_shader_to(
                program, Rectangle::from_size((self.size.w as f64, panel_height as f64).into()),
                area, (self.size.w, panel_height).into(), None, 1.,
                &[
                    Uniform::new("bottom", if edge == crate::config::GradientEdge::Bottom { 1. } else { 0. }),
                    Uniform::new("radii", [if corners.top() {radius} else {0.}, if corners.bottom() {radius} else {0.}]),
                    Uniform::new("underlay", shell.panel_underlay.map(|c| f32::from(c) / 255.)),
                    Uniform::new("gradient_color", shell.theme.panel_gradient_color.map(|c| f32::from(c) / 255.)),
                ],
            )?;
        }
        if shell.dialog {
            frame.draw_solid(rect, &[rect], [0., 0., 0., 0.32].into())?;
        }
        if shell.overview && shell.preview {
            let active = crate::shell::Shell::preview(shell.logical.0, shell.logical.1);
            for logical in std::iter::once(active).chain(
                shell
                    .workspace_peeks
                    .iter()
                    .flatten()
                    .map(|page| page.bounds),
            ) {
                let preview = crate::output_scale::rect(logical, shell.scale);
                if preview.2 <= 0 || preview.3 <= 0 { continue; }
                let paper = wallpapers.element( (preview.0,preview.1,logical.2,logical.3));
                let dst = paper.geometry(shell.scale.into());
                frame.override_default_tex_program(
                    self.rounded.clone(),
                    vec![
                        Uniform::new("output_height", self.size.h as f32),
                        Uniform::new(
                            "region",
                            [
                                preview.0 as f32,
                                preview.1 as f32,
                                preview.2 as f32,
                                preview.3 as f32,
                            ],
                        ),
                        Uniform::new(
                            "radius",
                            shell
                                .theme
                                .window_picker
                                .workspace_radius.mul_add(shell.scale as f32,0.)
                                .max(0.)
                                .min(preview.2.min(preview.3) as f32 * 0.5),
                        ),
                    ],
                );
                <_ as RenderElement<GlesRenderer>>::draw(
                    &paper,
                    frame,
                    paper.src(),
                    dst,
                    &[Rectangle::from_size(dst.size)],
                    &[],
                    None,
                )?;
                frame.clear_tex_program_override();
            }
        }
        draw_preview_elements(frame, shell.scale, &self.picker_elements[..self.switcher_start], rect, clip)?;
        Ok(())
    }
    fn draw_switcher_clients(&self, frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
        shell: &Scene, badges: &[crate::shell_ui::sprites::PreparedPage<'_>], clip: Rectangle<i32, Physical>) -> Result<(), Box<dyn std::error::Error>> {
        draw_preview_elements(frame, shell.scale, &self.picker_elements[self.switcher_start..],
            Rectangle::from_size(self.size), clip)?;
        for badge in badges { badge.draw(frame, clip)?; }
        Ok(())
    }

    fn draw_popup_base(&self, frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
        shell: &Scene, wallpapers: &crate::wallpaper::Wallpapers, clip: Rectangle<i32, Physical>) -> Result<(), Box<dyn std::error::Error>> {
        let popup = self.region_layer(shell, shell.regions.popup.as_ref());
        if let Some(layer) = &popup && layer.covers(clip) {
            layer.draw(frame, &self.rounded, self.size.h, clip)?;
            return Ok(());
        }
        let rect = Rectangle::from_size(self.size);
        let src = Rectangle::from_size(self.scene.size().to_f64());
        if let Some(base) = &self.overview_backdrop {
            frame.render_texture_from_to(
                base,
                src,
                rect,
                &[rect],
                &[],
                Transform::Flipped180,
                1.,
                None,
                &[],
            )?;
        } else {
            self.draw_scene(frame, shell, wallpapers, clip)?;
        }
        if let Some(tiles) = &self.tiles { tiles.draw(frame,self.size,shell,&self.rounded)?; }
        if let Some(layer) = popup { layer.draw(frame, &self.rounded, self.size.h, clip)?; }
        Ok(())
    }

    fn region_layer(&self, shell: &Scene, region: Option<&crate::shell::BlurRegion>) -> Option<RegionLayer<'_>> {
        let region = region?;
        let (x, y, w, h) = region.rect;
        Some(RegionLayer {
            texture: self.filtered_texture(shell, region.target)?,
            area: Rectangle::new((x, y).into(), (w, h).into()),
            radius: region.radius,
        })
    }

    pub fn present(
        &self,
        renderer: &mut GlesRenderer,
        framebuffer: &mut <GlesRenderer as smithay::backend::renderer::RendererSuper>::Framebuffer<
            '_,
        >,
        overlay: Option<&PreparedRaster>,
        banner_underlay: Option<&PreparedRaster>,
        sources: &crate::transitions::PreparedSources<GlesTexture>,
        transition: &crate::transitions::Frame,
        late_badges: bool,
        clips: &[crate::output_damage::Region],
        shell: &Scene,
        wallpapers: &crate::wallpaper::Wallpapers,
    ) -> Result<crate::transitions::DrawCounts, Box<dyn std::error::Error>> {
        let mut counts = crate::transitions::DrawCounts {
            sources: sources.count(),
            textured_layers: transition.layers.len(),
            ..Default::default()
        };
        let rect = Rectangle::from_size(self.size);
        let badges = if !late_badges && self.banner_backdrop.is_none() {
            crate::shell_ui::sprites::prepare_pages(renderer, shell.switcher_art.iter().flat_map(|pages| pages.iter()), clips)?
        } else { Vec::new() };
        let mut frame = renderer.render(framebuffer, self.size, Transform::Flipped180)?;
        let clears = transition.clear_regions(shell.scale, rect);
        let overlay_damage = (!clears.is_empty()).then(|| rect.subtract_rects(clears.iter().copied()));
        let banner = self.region_layer(shell, shell.regions.banner.as_ref());
        for clip in clips {
            if *clip != rect {
                // This frame paints into a retained texture with Flipped180 projection.
                // The GLES scissor is framebuffer-relative and starts at its bottom edge.
                frame.with_context(|gl| unsafe {
                    gl.Scissor(clip.loc.x, self.size.h - clip.loc.y - clip.size.h,
                        clip.size.w, clip.size.h);
                })?;
            }
            if !banner.as_ref().is_some_and(|layer| layer.covers(*clip)) {
                if let Some(base) = &self.banner_backdrop {
                    frame.render_texture_from_to(base, Rectangle::from_size(base.size().to_f64()), rect, &[rect], &[], Transform::Flipped180, 1., None, &[])?;
                } else {
                    self.draw_popup_base(&mut frame, shell, wallpapers, *clip)?;
                    if let Some(lower) = banner_underlay {
                        lower.draw(&mut frame, &[rect])?;
                        self.draw_switcher_clients(&mut frame, shell, &badges, *clip)?;
                    }
                }
            }
            if let Some(layer) = &banner { layer.draw(&mut frame, &self.rounded, self.size.h, *clip)?; }
            if let Some(overlay) = overlay {
                overlay.draw(&mut frame, overlay_damage.as_deref().unwrap_or(std::slice::from_ref(&rect)))?;
            }
            if shell.banner_underlay.is_none() {
                self.draw_switcher_clients(&mut frame, shell, &badges, *clip)?;
            }
            if !clears.is_empty() {
                let [r, g, b, a] = shell
                    .theme
                    .for_blur_target(&shell.config, if transition.quick { BlurTarget::QuickSettings } else { BlurTarget::Calendar })
                    .backdrop(shell.blur_enabled && if transition.quick { shell.config.blur_quick_settings } else { shell.config.blur_calendar })
                    .map(|c| c as f32 / 255.);
                frame.draw_solid(rect, &clears, [r * a, g * a, b * a, a].into())?;
                counts.calls += 1;
                counts.regions += clears.len();
            }
            for patch in &transition.layers {
                patch.draw(
                    &mut frame,
                    sources,
                    shell.scale,
                    &self.rounded,
                    shell.theme.quick_settings.toggle_radius,
                )?;
                counts.calls += 1;
                counts.regions += patch.damage.as_ref().map_or(1, |damage| damage.len());
            }
            if let (Some(layer), Some(program)) = (shell.weather, &self.weather)
                && layer.bounds.overlaps(*clip)
            {
                let extent = f64::from(crate::weather::SCENE_HEIGHT);
                let phase = if shell.config.weather_animated && shell.animations_enabled {
                    self.weather_sample.unwrap_or(self.started).saturating_duration_since(self.started).as_secs_f32()
                        * shell.config.animation_speed
                } else {
                    0.1
                };
                frame.render_pixel_shader_to(
                    program,
                    Rectangle::from_size((extent, extent).into()),
                    layer.bounds,
                    (layer.bounds.size.w, layer.bounds.size.h).into(),
                    None,
                    1.,
                    &[
                        Uniform::new("kind", layer.kind),
                        Uniform::new("night", i32::from(layer.night)),
                        Uniform::new("phase", phase),
                    ],
                )?;
            }
        }
        drop(frame.finish()?);
        Ok(counts)
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;
    #[cfg(feature = "vulkan")]
    #[test]
    fn popup_filter_shares_matching_passes_and_splits_independent_profiles() {
        let mut config = Config::default();
        let popup = BlurTarget::QuickSettings;
        let filters = |config: &Config| panel_filters(config, 1.25, true, Some(popup));
        assert!(filters(&config).unwrap().1.is_none());
        config.blur_profiles.insert(popup, crate::config::BlurProfile {
            radius: config.blur_radius + 5., ..Default::default()
        });
        let (base, separate) = filters(&config).unwrap();
        assert_eq!(base.1, config.blur_radius * 1.25);
        assert_eq!(separate.unwrap().1, (config.blur_radius + 5.) * 1.25);
        assert!(panel_filters(&config, 1.25, false, Some(popup)).unwrap().1.is_none());
        config.blur_profiles.clear();
        config.effects.push(crate::pipeline::Stage::Refraction(Default::default()));
        assert!(filters(&config).is_none());
        assert!(panel_filters(&config, 1.25, true, None).is_some());
    }

    #[cfg(feature = "vulkan")]
    #[test]
    fn panel_wave_deadline_pauses_and_resumes_without_jumping() {
        use std::time::{Duration, Instant};
        let mut clock = PanelWaves::default();
        let mut panel = crate::client_scene::PanelBlur {
            motion: Vec::new(), method: BlurMethod::Gaussian, radius: 8.,
            output_height: 800, height: 40, popup: None, radii: [0.; 2],
            effects: vec![PanelEffect::Wave(Default::default())],
        };
        let now = Instant::now();
        let next = clock.advance(Some(&mut panel), 1280, true, now).unwrap();
        assert_eq!(panel.motion, [(0., 1280.)]);
        assert_eq!(clock.advance(Some(&mut panel), 1280, true, now + Duration::from_millis(5)), Some(next));
        clock.advance(Some(&mut panel), 1280, true, next);
        let phase = panel.motion[0].0;
        assert!(phase > 0.);
        assert_eq!(clock.advance(Some(&mut panel), 1280, false, next), None);
        assert!(clock.advance(Some(&mut panel), 1280, true, next + Duration::from_secs(60)).is_some());
        assert_eq!(panel.motion[0].0, phase);
        assert_eq!(clock.advance(None, 1280, true, next), None);
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn output_changes_preserve_programs_and_replace_only_changed_targets() {
        use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
        let mut gpu = EGLDevice::enumerate().unwrap().find_map(|device| {
            let display = unsafe { EGLDisplay::new(device) }.ok()?;
            let context = EGLContext::new(&display).ok()?;
            unsafe { GlesRenderer::new(context) }.ok()
        }).expect("GLES device");
        let size = (65, 49).into();
        let mut blur = Blur::new(&mut gpu, 1., size).unwrap();
        assert!(blur.scratch.is_none());
        let intermediate = scratch_target(&mut blur.scratch, &mut gpu, size).unwrap().clone();
        let original = blur.scene.tex_id();
        blur.gaussian_program = Some(gaussian::compile(&mut gpu).unwrap());
        blur.overview_backdrop = Some(blur.scene.clone());
        blur.reconfigure(&mut gpu, 1.5, size).unwrap();
        assert_eq!(original, blur.scene.tex_id());
        assert_eq!(intermediate.tex_id(), blur.scratch.as_ref().unwrap().tex_id());
        assert!(blur.overview_backdrop.is_none());
        let resized = (79, 43).into();
        blur.reconfigure(&mut gpu, 1.5, resized).unwrap();
        assert_eq!(blur.scene.size(), (79, 43).into());
        assert!(blur.scratch.is_none());
        assert_ne!(original, blur.scene.tex_id());
        let replacement = scratch_target(&mut blur.scratch, &mut gpu, resized).unwrap();
        assert_eq!(replacement.size(), (79, 43).into());
        assert_ne!(intermediate.tex_id(), replacement.tex_id());
        assert!(blur.gaussian_program.is_some());
        // A lock discards the temporary workspace. The next desktop still has
        // its source and composited backdrop, and can reuse its linked shaders.
        let source = blur.scene.tex_id();
        blur.overview_backdrop = Some(blur.scene.clone());
        blur.scratch_refraction = Some((BlurTarget::Panel, false));
        blur.release_filter_workspace();
        assert!(blur.scratch.is_none() && blur.scratch_refraction.is_none());
        assert_eq!(blur.scene.tex_id(), source);
        assert_eq!(blur.overview_backdrop.as_ref().unwrap().tex_id(), source);
        assert!(blur.gaussian_program.is_some());
    }

    #[test]
    #[ignore = "requires EGL/GLES with RGBA readback"]
    fn retained_desktop_sample_overwrites_previous_stage_pixels() {
        use smithay::backend::{
            egl::{EGLContext, EGLDevice, EGLDisplay},
            renderer::ExportMem,
        };
        let device = EGLDevice::enumerate().unwrap().next().unwrap();
        let display = unsafe { EGLDisplay::new(device) }.unwrap();
        let context = EGLContext::new(&display).unwrap();
        let mut gpu = unsafe { GlesRenderer::new(context) }.unwrap();
        let mut blur = Blur::new(&mut gpu, 1., (3, 2).into()).unwrap();
        for size in [(3, 2), (5, 4)] {
            let size = size.into();
            blur.reconfigure(&mut gpu, 1., size).unwrap();
            let whole = Rectangle::from_size(size);
            {
                let mut fb = gpu.bind(&mut blur.scene).unwrap();
                let mut frame = gpu.render(&mut fb, size, Transform::Normal).unwrap();
                // A client opacity hint can cause a raw alpha byte below one to
                // land in the fully composed desktop. Its RGB is already resolved.
                frame.clear([0.25, 0., 0., 0.5].into(), &[whole]).unwrap();
                drop(frame.finish().unwrap());
            }
            let tex_size = blur.scene.size();
            let mut stage = gpu.create_buffer(Fourcc::Abgr8888, tex_size).unwrap();
            {
                let mut fb = gpu.bind(&mut stage).unwrap();
                let mut frame = gpu.render(&mut fb, size, Transform::Normal).unwrap();
                frame.clear([0., 1., 0., 1.].into(), &[whole]).unwrap();
                frame.render_texture_from_to(
                    &blur.scene, Rectangle::from_size(tex_size.to_f64()), whole,
                    &[whole], &[], Transform::Normal, 1., None, &[],
                ).unwrap();
                drop(frame.finish().unwrap());
            }
            let map = gpu.copy_texture(&stage, Rectangle::from_size(tex_size), Fourcc::Abgr8888).unwrap();
            assert!(gpu.map_texture(&map).unwrap().chunks_exact(4).all(|p| p == [64, 0, 0, 255]));
        }
    }

    #[test]
    fn wave_stops_for_reduced_motion_and_eases_resizing() {
        let mut state = WaveMotion::default();
        let p = crate::pipeline::Wave::default();
        state.advance(&p, (0, 0, 200, 100), 0., true);
        assert_eq!(state.extent, 200.);
        assert!(state.advance(&p, (0, 0, 400, 100), 0.5, true));
        assert_eq!(state.extent, 375.);
        assert_eq!(state.phase, 0.25);
        state.advance(&p, (0, 0, 400, 100), 0.5, false);
        assert_eq!(state.extent, 400.);
        assert_eq!(state.phase, 0.25);
        assert!(!state.advance(&p, (0, 0, 400, 100), 3., false));
    }
}

#[cfg(test)]
mod pipeline_cache_tests {
    use super::*;
    use crate::pipeline::*;

    #[test]
    fn gaussian_damage_reaches_adjacent_surfaces_and_clips_to_the_consumer() {
        let panel = (0, 0, 1200, 40);
        let at = |y| Rectangle::new((20, y).into(), (80, 10).into());
        assert_eq!(gaussian_damage(panel, at(80), 8.), None);
        assert_eq!(gaussian_damage(panel, at(48), 8.), Some((10, 38, 100, 2)));
        assert_eq!(gaussian_damage(panel, at(0), 8.), Some((10, 0, 100, 20)));
    }

    #[test]
    fn folder_input_composites_active_masks() {
        let pipe = Pipeline { method: BlurMethod::Gaussian, radius: 12., stages: &[] };
        assert!(pipe.preserves_opaque_input());
        let tint = [Stage::Color(Color { color: [1., 0., 0., 0.5], ..Default::default() })];
        assert!(Pipeline { stages: &tint, ..pipe }.preserves_opaque_input());
        let masked = [tint[0].clone(), Stage::Corner(Corner::default())];
        assert!(!Pipeline { stages: &masked, ..pipe }.preserves_opaque_input());
    }

    #[test]
    fn refraction_can_resume_only_after_an_output_relative_prefix() {
        let glass = Stage::Refraction(Refraction::default());
        let color = Stage::Color(Color::default());
        assert!(reusable_refraction_input(std::slice::from_ref(&glass)));
        assert!(reusable_refraction_input(&[
            color.clone(), Stage::Pixelize(Pixelize::default()), Stage::Image(Image::default()), glass.clone(),
        ]));
        assert!(!reusable_refraction_input(&[]));
        assert!(!reusable_refraction_input(&[glass.clone(), color]));
        for local in [
            Stage::Corner(Corner::default()), Stage::Wave(Wave::default()),
            Stage::DualKawaseBlur(DualKawaseBlur::default()), glass.clone(),
        ] {
            assert!(!reusable_refraction_input(&[local, glass.clone()]));
        }
    }

    #[test]
    fn geometry_classification_matches_the_gles_pass_uniforms() {
        // Image and the custom Kawase stage use external textures and have GPU replay coverage.
        for stage in [
            Stage::Color(Default::default()), Stage::Luminosity(Default::default()),
            Stage::Noise(Default::default()), Stage::Derivative(Default::default()),
            Stage::Pixelize(Default::default()), Stage::Downscale(Default::default()),
            Stage::Upscale(Default::default()), Stage::RgbToHsl(Default::default()),
            Stage::HslToRgb(Default::default()), Stage::Corner(Default::default()),
            Stage::Wave(Default::default()), Stage::Refraction(Default::default()),
        ] {
            let passes = |bounds| crate::pipeline_gpu::Programs::passes(
                &stage, (800, 600), bounds, 1.25, (0., 1.), None,
            ).collect::<Vec<_>>();
            let uniforms_changed = passes((30, 40, 250, 80)) != passes((50, 65, 180, 140));
            assert_eq!(uses_surface_bounds(&stage), uniforms_changed, "{stage:?}");
        }
    }

    #[test]
    fn cache_compares_visible_stages_in_render_order() {
        let tint = Stage::Color(Color { color: [0., 1., 0., 0.5], ..Default::default() });
        let glass = Stage::Refraction(Refraction { opacity_factor: 0., blur_radius: 8., ..Default::default() });
        let mask = Stage::DualKawaseBlur(DualKawaseBlur { opacity_factor: 0., corner_radius: 12., ..Default::default() });
        let saved = [
            Stage::Pixelize(Pixelize { opacity_factor: 0., ..Default::default() }),
            tint.clone(),
            Stage::Downscale(Downscale { divider: 1, ..Default::default() }),
            glass.clone(),
            Stage::Image(Image::default()),
            mask.clone(),
        ];
        let visible = [tint.clone(), glass.clone(), mask.clone()];
        let reversed = [mask, glass, tint];
        let pipe = Pipeline { method: BlurMethod::Gaussian, radius: 12., stages: &saved };
        assert!(pipe == Pipeline { stages: &visible, ..pipe });
        assert!(pipe != Pipeline { stages: &reversed, ..pipe });
    }
}
