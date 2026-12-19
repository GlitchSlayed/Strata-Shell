//! Retain the last composited desktop in GLES so transitions include client
//! windows, live blur and popup contents in the same coordinate system.
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, Frame, Offscreen, Renderer, Texture,
            gles::{GlesError, GlesRenderer, GlesTarget, GlesTexProgram, GlesTexture, Uniform},
        },
    },
    utils::{Physical, Rectangle, Size, Transform},
};
use std::time::Instant;
mod workspace;
use workspace::Slide;
type Rect = Rectangle<i32, Physical>;
#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Desktop,
    Overview,
    Apps,
}
#[derive(Clone, Copy)]
pub struct View {
    page: Page,
    scale: f64,
    workspace_radius: f32,
    picker_workspace: Option<usize>,
    panel: Option<(crate::config::PanelSurface, crate::config::PanelStyle)>,
    folder: Option<FolderBounds>,
    folder_motion_allowed: bool,
    popup: Option<(bool, Rect)>,
    switcher: Option<Rect>,
    thumbnails: Option<Rect>,
}
impl View {
    pub fn workspace(scale: f64) -> Self {
        Self {
            page: Page::Desktop, scale, workspace_radius: 0., picker_workspace: None, panel: None,
            folder: None, folder_motion_allowed: false, popup: None, switcher: None, thumbnails: None,
        }
    }

    /// Desktop and popup geometry for a settled, untransformed shell raster.
    pub fn same_desktop_geometry(self, old: Self) -> bool {
        self.page == Page::Desktop && old.page == Page::Desktop
            && self.switcher == old.switcher
            && self.thumbnails == old.thumbnails
            && self.panel == old.panel && self.popup == old.popup && self.scale == old.scale
    }

    pub fn same_picker_geometry(self, old: Self) -> bool {
        let settled = |v: Self| {
            v.page == Page::Overview && v.picker_workspace.is_some()
                && v.folder.is_none() && v.popup.is_none()
                && v.switcher.is_none() && v.thumbnails.is_none()
        };
        settled(self) && settled(old) && self.picker_workspace == old.picker_workspace
            && self.workspace_radius == old.workspace_radius
            && self.panel == old.panel && self.scale == old.scale
    }

    pub fn profile_label(self) -> &'static str {
        if let Some((quick, _)) = self.popup { return if quick { "quick-settings" } else { "calendar" }; }
        if self.switcher.is_some() { return "switcher"; }
        if self.folder.is_some() { return "folder"; }
        match self.page { Page::Desktop => "desktop", Page::Overview => "overview", Page::Apps => "apps" }
    }

    pub fn from_shell(s: &crate::shell::Shell, size: (i32, i32), scale: f64) -> Self {
        let page = if !s.overview {
            Page::Desktop
        } else if s.grid_open {
            Page::Apps
        } else {
            Page::Overview
        };
        let popup = if s.quick_open {
            Some((true, s.quick_layout(size).bounds))
        } else if s.calendar_open {
            Some((false, s.calendar_rect(size.0, size.1)))
        } else {
            None
        };
        let popup = popup.and_then(|(id, (x, y, w, h))| {
            let mut rect = Rect::new((x, y).into(), (w, h).into());
            if let Some(l) = s.island_layout(size) {
                let (x, y, w, h) = l.rect;
                rect = rect.merge(Rect::new((x, y).into(), (w, h).into()));
            }
            Some((id, rect.intersection(Rect::from_size(size.into()))?))
        });
        let popup = popup.map(|(kind, r)| {
            let (x, y, w, h) =
                crate::output_scale::rect((r.loc.x, r.loc.y, r.size.w, r.size.h), scale);
            (kind, Rect::new((x, y).into(), (w, h).into()))
        });
        let switcher = s.switcher.as_ref().filter(|sw| sw.popup_visible());
        let physical = |page: crate::window_switcher::Page| {
            let (x, y, w, h) = crate::output_scale::rect(page.bounds(), scale);
            let (width, height) = (
                crate::output_scale::px(size.0, scale),
                crate::output_scale::px(size.1, scale),
            );
            Rect::new((x, y).into(), (w, h).into())
                .intersection(Rect::from_size((width, height).into()))
        };
        let folder_motion_allowed = page == Page::Apps
            && s.query.is_empty()
            && popup.is_none()
            && switcher.is_none()
            && s.run_dialog.is_none()
            && s.app_menu.is_none()
            && s.window_menu.is_none()
            && s.capture_ui.is_none();
        let folder = folder_motion_allowed
            .then(|| {
                let physical = |rect| {
                    let (x, y, w, h) = crate::output_scale::rect(rect, scale);
                    Rect::new((x, y).into(), (w, h).into())
                };
                let source = physical(s.folder_source_cell(size)?);
                let grid = s.components.grid(size.0, size.1, s.theme.app_grid, true);
                Some(FolderBounds {
                    source,
                    dialog: physical(grid.dialog?),
                    radius: s.theme.dock_radius * scale as f32,
                })
            })
            .flatten();
        Self {
            page,
            folder_motion_allowed,
            folder,
            panel: (s.blur_enabled() && s.config.blur_panel && !s.panel_hidden).then(|| {
                let surface = s
                    .config
                    .panel_surface(s.overview, true, s.window_near_panel);
                (surface, s.config.effective_panel_style(surface))
            }),
            popup,
            switcher: switcher.and_then(|sw| physical(sw.layout(size, s.theme.switcher))),
            thumbnails: switcher
                .and_then(|sw| sw.member_page(size, s.theme.switcher))
                .and_then(physical),
            scale,
            picker_workspace: s.unobstructed_picker().then_some(s.workspace),
            workspace_radius: s.theme.window_picker.workspace_radius * scale as f32,
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
struct FolderBounds {
    source: Rect,
    dialog: Rect,
    radius: f32,
}

#[derive(Clone, Copy)]
struct FolderZoom {
    bounds: FolderBounds,
    open: bool,
    initial: FolderPose,
}

#[derive(Clone, Copy)]
struct FolderPose {
    extent: f32,
    opacity: f32,
    shade: f32,
}

impl FolderZoom {
    fn new(bounds: FolderBounds, open: bool) -> Self {
        let value = if open { 0. } else { 1. };
        Self {
            bounds,
            open,
            initial: FolderPose {
                extent: value,
                opacity: value,
                shade: value,
            },
        }
    }

    fn sample(self, fraction: f32) -> FolderPose {
        let target = if self.open { 1. } else { 0. };
        let expo = if fraction >= 1. {
            1.
        } else {
            1. - 2f32.powf(-10. * fraction)
        };
        let quad = 1. - (1. - fraction).powi(2);
        let interpolate = |start, ease| start + (target - start) * ease;
        FolderPose {
            extent: interpolate(self.initial.extent, expo),
            opacity: interpolate(self.initial.opacity, if self.open { expo } else { quad }),
            shade: interpolate(self.initial.shade, quad),
        }
    }

    fn destination(self, extent: f32) -> Rect {
        let from = self.bounds.source;
        let to = self.bounds.dialog;
        let lerp = |a: i32, b: i32| (a as f32 + (b - a) as f32 * extent).round() as i32;
        Rect::new(
            (lerp(from.loc.x, to.loc.x), lerp(from.loc.y, to.loc.y)).into(),
            (
                lerp(from.size.w, to.size.w).max(1),
                lerp(from.size.h, to.size.h).max(1),
            )
                .into(),
        )
    }
}

#[derive(Clone, Copy)]
enum Motion {
    Folder(FolderZoom),
    Popup(Rect, bool),
    SwitcherFade(Rect, Option<Rect>),
    Overview(bool),
    Workspace(Slide),
    Grid(bool),
    Blend,
}
impl Motion {
    fn between(a: View, b: View) -> Option<Self> {
        if a.page != b.page {
            return Some(if a.page == Page::Desktop || b.page == Page::Desktop {
                Self::Overview(a.page == Page::Desktop)
            } else {
                Self::Grid(b.page == Page::Apps)
            });
        }
        if let (Some(from), Some(to)) = (a.picker_workspace, b.picker_workspace)
            && from != to
        {
            return Some(Self::Workspace(Slide::new(from, to)));
        }
        if a.folder_motion_allowed && b.folder_motion_allowed {
            match (a.folder, b.folder) {
                (None, Some(bounds)) => return Some(Self::Folder(FolderZoom::new(bounds, true))),
                (Some(bounds), None) => return Some(Self::Folder(FolderZoom::new(bounds, false))),
                _ => {}
            }
        }
        match (a.popup, b.popup) {
            (None, Some((_, r))) => Some(Self::Popup(r, true)),
            (Some((_, r)), None) => Some(Self::Popup(r, false)),
            (Some((a, _)), Some((b, _))) if a != b => Some(Self::Blend),
            _ => match (a.switcher, b.switcher) {
                (Some(main), None) => Some(Self::SwitcherFade(main, a.thumbnails)),
                (_, Some(_)) if a.thumbnails.is_none() => {
                    b.thumbnails.map(|r| Self::SwitcherFade(r, None))
                }
                (_, Some(_)) if b.thumbnails.is_none() => {
                    a.thumbnails.map(|r| Self::SwitcherFade(r, None))
                }
                _ => None,
            },
        }
    }
    fn progress(self, seconds: f32, speed: f32) -> f32 {
        let (duration, exponent) = match self {
            Self::Folder(_) => return (seconds * speed / 0.200).clamp(0., 1.),
            Self::Workspace(slide) => return slide.progress(f64::from(seconds) * f64::from(speed)),
            Self::SwitcherFade(..) => (0.100, 2),
            Self::Popup(..) => (0.150, 2),
            _ => (0.250, 3),
        };
        let fraction = (seconds * speed / duration).clamp(0., 1.);
        1. - (1. - fraction).powi(exponent)
    }
}
/// GNOME St theme nodes use ease-in-out quadratic for CSS style transitions.
const PANEL_SECONDS: f32 = 0.5;

fn panel_opacity(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    if t < 0.5 {
        1. - 2. * t * t
    } else {
        2. * (1. - t).powi(2)
    }
}

struct PanelFade {
    from: GlesTexture,
    started: Instant,
    from_surface: Option<(crate::config::PanelSurface, crate::config::PanelStyle)>,
    initial_phase: f32,
    last_phase: f32,
}

impl PanelFade {
    fn capture(
        gpu: &mut GlesRenderer,
        size: Size<i32, Physical>,
        height: i32,
        current: &GlesTexture,
        previous: Option<&Self>,
        old_surface: Option<(crate::config::PanelSurface, crate::config::PanelStyle)>,
        new_surface: Option<(crate::config::PanelSurface, crate::config::PanelStyle)>,
    ) -> Result<Self, GlesError> {
        let reversing = previous.is_some_and(|fade| fade.from_surface == new_surface);
        let initial_phase = previous
            .filter(|_| reversing)
            .map_or(0., |fade| 1. - fade.last_phase);
        let strip = Rect::from_size((size.w, height).into());
        let mut from = gpu.create_buffer(Fourcc::Abgr8888, (size.w, height).into())?;
        {
            let mut target = gpu.bind(&mut from)?;
            let mut frame = gpu.render(&mut target, strip.size, Transform::Flipped180)?;
            let src = Rectangle::new(
                (0., f64::from(size.h - height)).into(),
                (f64::from(size.w), f64::from(height)).into(),
            );
            frame.render_texture_from_to(
                current,
                src,
                strip,
                &[strip],
                &[strip],
                Transform::Flipped180,
                1.,
                None,
                &[],
            )?;
            if let Some(fade) = previous.filter(|_| !reversing) {
                fade.paint(&mut frame, panel_opacity(fade.last_phase))?;
            }
            drop(frame.finish()?);
        }
        Ok(Self {
            from,
            started: Instant::now(),
            from_surface: if previous.is_none() || reversing {
                old_surface
            } else {
                None
            },
            initial_phase,
            last_phase: initial_phase,
        })
    }

    fn paint(
        &self,
        frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
        alpha: f32,
    ) -> Result<(), GlesError> {
        let size = self.from.size();
        let dst = Rect::from_size((size.w, size.h).into());
        frame.render_texture_from_to(
            &self.from,
            Rectangle::from_size(size.to_f64()),
            dst,
            &[dst],
            &[],
            Transform::Flipped180,
            alpha,
            None,
            &[],
        )?;
        Ok(())
    }
}

#[derive(Default)]
pub struct Stage {
    view: Option<View>,
    current: Option<GlesTexture>,
    old: Option<GlesTexture>,
    folder_background: Option<(GlesTexture, [u8; 4])>,
    pub foreground: Option<[std::sync::Arc<[crate::shell_ui::sprites::Page]>; 2]>,
    panel_fade: Option<PanelFade>,
    motion: Option<(Motion, Instant)>,
    sampled: smithay::backend::renderer::sync::SyncPoint,
    spare: Vec<(GlesTexture, smithay::backend::renderer::sync::SyncPoint)>,
}
impl Stage {
    /// Reconstitute the previous scene before a transition captures it, or
    /// before a later operation needs every layer in the GLES target.
    pub fn restore_foreground(&mut self, gpu: &mut GlesRenderer, size: Size<i32, Physical>) -> Result<(), GlesError> {
        let Some(pages) = self.foreground.take() else { return Ok(()); };
        let Some(target) = &mut self.current else { return Ok(()); };
        if target.width() != size.w as u32 || target.height() != size.h as u32 {
            return Ok(());
        }
        let clip = Rect::from_size(size);
        let badges = crate::shell_ui::sprites::prepare_pages(
            gpu, pages.iter().flat_map(|p| p.iter()), &[clip],
        )?;
        let mut fb = gpu.bind(target)?;
        let mut frame = gpu.render(&mut fb, size, Transform::Flipped180)?;
        for badge in badges {
            badge.draw(&mut frame, clip)?;
        }
        self.sampled = frame.finish()?;
        Ok(())
    }

    pub fn update_folder_background(&mut self, background: Option<(GlesTexture, [u8; 4])>) {
        if self.view.is_some_and(|view| view.folder.is_some())
            || !matches!(self.motion, Some((Motion::Folder(_), _)))
        {
            self.folder_background = background;
        }
    }
    pub fn allows_direct_scanout(&self, next: View) -> bool {
        !self.active() && self.view.is_none_or(|previous| Motion::between(previous, next).is_none())
    }
    pub fn active(&self) -> bool {
        self.motion.is_some() || self.panel_fade.is_some()
    }
    pub fn prepare(
        &mut self,
        gpu: &mut GlesRenderer,
        size: Size<i32, Physical>,
        next: View,
        enabled: bool,
        speed: f32,
        rounded: &GlesTexProgram,
    ) -> Result<(), GlesError> {
        if self
            .current
            .as_ref()
            .is_none_or(|t| t.width() != size.w as u32 || t.height() != size.h as u32)
        {
            *self = Self::default();
        }
        let previous = self.view.replace(next);
        if !enabled || next.panel.is_none() {
            self.panel_fade = None;
        } else if previous.is_some_and(|view| view.panel.is_some() && view.panel != next.panel)
            && let Some(current) = &self.current
        {
            let height = crate::output_scale::px(32, next.scale).min(size.h);
            self.panel_fade = Some(PanelFade::capture(
                gpu,
                size,
                height,
                current,
                self.panel_fade.as_ref(),
                previous.and_then(|view| view.panel),
                next.panel,
            )?);
        }
        let change = previous.and_then(|v| Motion::between(v, next));
        // A newly revealed switcher takes input immediately. Retire a previous dismissal.
        if previous.is_some_and(|v| v.switcher.is_none() && next.switcher.is_some())
            && matches!(self.motion, Some((Motion::SwitcherFade(..), _)))
        {
            self.motion = None;
            self.old = None;
        }
        // Old and new page textures must share the same physical card bounds.
        let card_changed = previous.is_some_and(|v| {
            v.scale != next.scale || v.workspace_radius != next.workspace_radius
        });
        if !enabled
            || (card_changed && (matches!(self.motion, Some((Motion::Workspace(_), _)))
                || matches!(change, Some(Motion::Workspace(_)))))
            || (change.is_none()
                && !next.folder_motion_allowed
                && matches!(self.motion, Some((Motion::Folder(_), _))))
            || (change.is_none()
                && next.picker_workspace.is_none()
                && matches!(self.motion, Some((Motion::Workspace(_), _))))
        {
            self.motion = None;
            self.old = None;
        } else if let Some(mut motion) = change {
            let mut reverse_page = false;
            if let Motion::Workspace(slide) = &mut motion
                && let Some((running, started)) = self.motion
            {
                let previous_slide = match running {
                    Motion::Workspace(last) => {
                        Some((last, started.elapsed().as_secs_f64() * f64::from(speed)))
                    }
                    _ => None,
                };
                reverse_page = slide.interrupt(previous_slide);
            }
            if reverse_page {
                std::mem::swap(&mut self.current, &mut self.old);
            } else if let Motion::Folder(next) = &mut motion
                && let Some((previous @ Motion::Folder(last), started)) = self.motion
                && last.bounds == next.bounds
                && last.open != next.open
            {
                next.initial =
                    last.sample(previous.progress(started.elapsed().as_secs_f32(), speed));
                std::mem::swap(&mut self.current, &mut self.old);
            } else if self.motion.is_some() {
                // Capture the visible intermediate frame so a reversal starts at its current position.
                let mut frozen = gpu.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?;
                {
                    let mut fb = gpu.bind(&mut frozen)?;
                    self.draw(gpu, &mut fb, size, speed, rounded)?;
                }
                self.old = Some(frozen);
            } else {
                std::mem::swap(&mut self.current, &mut self.old);
            }
            self.motion = Some((motion, Instant::now()));
        }
        if self.current.is_none() {
            self.current = Some(gpu.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?);
        }
        Ok(())
    }
    /// Acquire a writable target. A rotated target requires a full composition before sampling.
    /// Returns true when the previous scene is still present in the acquired target.
    pub fn acquire_for_repaint(
        &mut self,
        gpu: &mut GlesRenderer,
        size: Size<i32, Physical>,
        dynamic: bool,
    ) -> Result<bool, GlesError> {
        if !dynamic {
            self.spare.clear();
            return Ok(true);
        }
        if self.sampled.is_reached() {
            return Ok(true);
        }
        let next = if let Some(i) = self.spare.iter().position(|(_, fence)| fence.is_reached()) {
            self.spare.swap_remove(i).0
        } else if self.spare.len() < 2 {
            gpu.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?
        } else {
            // GLES preserves command order on this context. Reuse the oldest busy target.
            self.spare.remove(0).0
        };
        if let Some(previous) = self.current.replace(next) {
            self.spare
                .push((previous, std::mem::take(&mut self.sampled)));
        }
        Ok(false)
    }
    pub fn target(&mut self) -> &mut GlesTexture {
        self.current.as_mut().unwrap()
    }
    /// Sample the retained stage over current and historical damage in output coordinates.
    pub fn restore(&mut self, gpu: &mut GlesRenderer, target: &mut GlesTarget<'_>,
        viewport: &crate::magnifier::Viewport, changed: &crate::output_damage::DamageSet, history: &crate::output_damage::DamageHistory, retained_output: bool) -> Result<crate::output_damage::DamageSet, GlesError> {
        let whole = viewport.output;
        let mut frame = gpu.render(target, whole.size, Transform::Flipped180)?;
        let age = if retained_output { Some(1) } else { frame.surface_buffer_age() };
        let repair = history.repair(changed, age, whole);
        viewport.draw(&mut frame, self.current.as_ref().unwrap(), repair.as_slice())?;
        self.sampled = frame.finish()?;
        Ok(repair)
    }

    pub fn draw(
        &mut self,
        gpu: &mut GlesRenderer,
        target: &mut GlesTarget<'_>,
        size: Size<i32, Physical>,
        speed: f32,
        rounded: &GlesTexProgram,
    ) -> Result<(), GlesError> {
        let whole = Rect::from_size(size);
        let current = self.current.as_ref().unwrap();
        let mut frame = gpu.render(target, size, Transform::Flipped180)?;
        let paint = |frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
                     texture: &GlesTexture,
                     r: Rect,
                     dst: Rect,
                     alpha: f32,
                     mask: Option<(Rect, f32)>| {
            let (bounds, radius) = mask.unwrap_or((dst, 0.));
            let src = Rectangle::new(
                (r.loc.x as f64, (size.h - r.loc.y - r.size.h) as f64).into(),
                (r.size.w as f64, r.size.h as f64).into(),
            );
            // Stage textures contain a fully composed desktop over opaque wallpaper.
            let damage = [Rect::from_size(dst.size)];
            let clip = [
                Uniform::new("output_height", size.h as f32),
                Uniform::new(
                    "region",
                    [
                        bounds.loc.x as f32,
                        bounds.loc.y as f32,
                        bounds.size.w as f32,
                        bounds.size.h as f32,
                    ],
                ),
                Uniform::new(
                    "radius",
                    radius.min(bounds.size.w.min(bounds.size.h) as f32 * 0.5),
                ),
            ];
            frame.render_texture_from_to(
                texture,
                src,
                dst,
                &damage,
                if alpha == 1. && radius == 0. {
                    &damage
                } else {
                    &[]
                },
                Transform::Flipped180,
                alpha,
                (radius > 0.).then_some(rounded),
                if radius > 0. { &clip } else { &[] },
            )
        };
        paint(&mut frame, current, whole, whole, 1., None)?;
        if let (Some((motion, t)), Some(old)) = (self.motion, self.old.as_ref()) {
            let p = motion.progress(t.elapsed().as_secs_f32(), speed);
            let scale = self.view.map_or(1., |v| v.scale);
            let panel = crate::output_scale::px(32, scale).min(size.h);
            let area = Rect::new((0, panel).into(), (size.w, size.h - panel).into());
            if p >= 1. {
                self.motion = None;
                self.old = None;
                if self.view.is_some_and(|view| view.folder.is_none()) {
                    self.folder_background = None;
                }
            } else {
                match motion {
                    Motion::Folder(zoom) => {
                        let pose = zoom.sample(p);
                        let dialog = zoom.bounds.dialog;
                        let (grid, folder) = if zoom.open {
                            (old, current)
                        } else {
                            (current, old)
                        };
                        // Reconstruct the parent page under the moving dialog from the retained grid.
                        paint(&mut frame, grid, area, area, 1., None)?;
                        for strip in area.subtract_rect(dialog) {
                            paint(&mut frame, folder, strip, strip, pose.shade, None)?;
                        }
                        if let Some((texture, tint)) = &self.folder_background {
                            let [r, g, b, alpha] = tint.map(|channel| channel as f32 / 255.);
                            let fill = alpha * pose.shade;
                            // Composite the tinted GLES backdrop at the same opacity as the outer page.
                            if fill < 1. {
                                let weight = pose.shade * (1. - alpha) / (1. - fill);
                                paint(&mut frame, texture, dialog, dialog, weight, None)?;
                            }
                            frame.draw_solid(
                                dialog,
                                &[Rect::from_size(dialog.size)],
                                [r * fill, g * fill, b * fill, fill].into(),
                            )?;
                        }
                        let dst = zoom.destination(pose.extent);
                        let radius =
                            zoom.bounds.radius * dst.size.w as f32 / dialog.size.w.max(1) as f32;
                        paint(
                            &mut frame,
                            folder,
                            dialog,
                            dst,
                            pose.opacity,
                            Some((dst, radius)),
                        )?;
                    }
                    Motion::SwitcherFade(main, thumbnails) => {
                        paint(&mut frame, old, main, main, 1. - p, None)?;
                        if let Some(row) = thumbnails {
                            paint(&mut frame, old, row, row, 1. - p, None)?;
                        }
                    }
                    Motion::Popup(r, open) => {
                        let amount = if open { p } else { 1. - p };
                        if open {
                            paint(&mut frame, old, r, r, 1., None)?;
                        }
                        let inset = (r.size.w as f32 * 0.02 * (1. - amount)).round() as i32;
                        let height = (r.size.h as f32 * (0.96 + 0.04 * amount)).round() as i32;
                        let dst = Rect::new(
                            (r.loc.x + inset, r.loc.y).into(),
                            ((r.size.w - 2 * inset).max(1), height.max(1)).into(),
                        );
                        paint(
                            &mut frame,
                            if open { current } else { old },
                            r,
                            dst,
                            amount,
                            None,
                        )?;
                    }
                    Motion::Overview(open) if area.size.h > 0 => {
                        let (x, y, w, h) = crate::output_scale::rect(
                            crate::shell::Shell::preview(
                                (size.w as f64 / scale).round() as i32,
                                (size.h as f64 / scale).round() as i32,
                            ),
                            scale,
                        );
                        let amount = if open { p } else { 1. - p };
                        if !open {
                            paint(&mut frame, old, area, area, 1., None)?;
                        }
                        let lerp =
                            |a: i32, b: i32| (a as f32 + (b - a) as f32 * amount).round() as i32;
                        let dst = Rect::new(
                            (lerp(0, x), lerp(area.loc.y, y)).into(),
                            (lerp(size.w, w).max(1), lerp(area.size.h, h).max(1)).into(),
                        );
                        // Fade out the overview underneath the expanding desktop on close.
                        if !open {
                            paint(&mut frame, current, area, area, p, None)?;
                        }
                        let radius = self.view.map_or(0., |v| v.workspace_radius) * amount;
                        paint(
                            &mut frame,
                            if open { old } else { current },
                            area,
                            dst,
                            1. - amount,
                            Some((dst, radius)),
                        )?;
                    }
                    Motion::Workspace(slide) => {
                        let logical = (
                            (size.w as f64 / scale).round() as i32,
                            (size.h as f64 / scale).round() as i32,
                        );
                        let (x, y, w, h) = crate::output_scale::rect(
                            crate::shell::Shell::preview(logical.0, logical.1),
                            scale,
                        );
                        let viewport = Rect::new((x, y).into(), (w, h).into());
                        let direction = if slide.forward() != crate::typography::right_to_left() {
                            1
                        } else {
                            -1
                        };
                        // Side cards can appear or disappear at the ends. Crossfade
                        // only their row; the search entry, dock and panel stay put.
                        for (left, width) in [(0, x), (x + w, size.w - x - w)] {
                            if width > 0 && h > 0 {
                                let edge = Rect::new((left, y).into(), (width, h).into());
                                paint(&mut frame, old, edge, edge, 1. - p, None)?;
                            }
                        }
                        let distance = (p * w as f32).round() as i32;
                        for (texture, shift) in [
                            (old, -direction * distance),
                            (current, direction * (w - distance)),
                        ] {
                            let mut translated = viewport;
                            translated.loc.x += shift;
                            if let Some(visible) = translated.intersection(viewport) {
                                let mut src = visible;
                                src.loc.x -= shift;
                                let radius = self.view.map_or(0., |v| v.workspace_radius);
                                paint(
                                    &mut frame,
                                    texture,
                                    src,
                                    visible,
                                    1.,
                                    Some((viewport, radius)),
                                )?;
                            }
                        }
                    }
                    Motion::Grid(open) if area.size.h > 0 => {
                        paint(&mut frame, old, area, area, 1. - p, None)?;
                        let shift = ((1. - p) * area.size.h as f32 * 0.08).round() as i32;
                        let dy = if open { shift } else { -shift };
                        let mut dst = area;
                        dst.loc.y += dy;
                        if let Some(clip) = dst.intersection(area) {
                            let mut src = clip;
                            src.loc.y -= dy;
                            paint(&mut frame, current, src, clip, p, None)?;
                        }
                    }
                    _ => paint(&mut frame, old, whole, whole, 1. - p, None)?,
                }
            }
        }
        if let Some(fade) = &mut self.panel_fade {
            let phase = (fade.initial_phase
                + fade.started.elapsed().as_secs_f32() * speed / PANEL_SECONDS)
                .min(1.);
            let alpha = panel_opacity(phase);
            if alpha > 0. {
                fade.paint(&mut frame, alpha)?;
                fade.last_phase = phase;
            } else {
                self.panel_fade = None;
            }
        }
        self.sampled = frame.finish()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn overview_transition_rounds_all_four_corners() {
        use smithay::backend::renderer::{ExportMem, ImportMem};
        let mut gpu = crate::presentation::test_gpu(true);
        let (w, h) = (640, 480);
        let size = (w, h).into();
        let red = gpu
            .import_memory(
                &[255, 0, 0, 255].repeat((w * h) as usize),
                Fourcc::Abgr8888,
                (w, h).into(),
                false,
            )
            .unwrap();
        let blue = gpu
            .import_memory(
                &[0, 0, 255, 255].repeat((w * h) as usize),
                Fourcc::Abgr8888,
                (w, h).into(),
                false,
            )
            .unwrap();
        let rounded = crate::effects::rounded_program(&mut gpu).unwrap();
        let mut stage = Stage {
            view: Some(View {
                page: Page::Overview,
                panel: None,
                scale: 1.,
                folder_motion_allowed: false,
                folder: None,
                popup: None,
                switcher: None,
                thumbnails: None,
                workspace_radius: 150.,
                picker_workspace: None,
            }),
            current: Some(blue),
            old: Some(red),
            motion: Some((
                Motion::Overview(true),
                Instant::now() - std::time::Duration::from_secs(100),
            )),
            ..Default::default()
        };
        let mut output = gpu.create_buffer(Fourcc::Abgr8888, (w, h).into()).unwrap();
        // Advance a fifth of the animation duration. Slow time keeps readback deterministic.
        {
            let mut framebuffer = gpu.bind(&mut output).unwrap();
            stage
                .draw(&mut gpu, &mut framebuffer, size, 0.0005, &rounded)
                .unwrap();
        }
        let mapping = gpu
            .copy_texture(
                &output,
                Rectangle::from_size((w, h).into()),
                Fourcc::Abgr8888,
            )
            .unwrap();
        let pixels = gpu.map_texture(&mapping).unwrap();
        let red_at = |x: i32, y: i32| pixels[((y * w + x) * 4) as usize];
        let xs: Vec<_> = (0..w).filter(|&x| red_at(x, h / 2) > 80).collect();
        let ys: Vec<_> = (0..h).filter(|&y| red_at(w / 2, y) > 80).collect();
        for (x, dx) in [(xs[0], 1), (*xs.last().unwrap(), -1)] {
            for (y, dy) in [(ys[0], 1), (*ys.last().unwrap(), -1)] {
                let distance = (0..40)
                    .find(|d| red_at(x + dx * d, y + dy * d) > 80)
                    .unwrap();
                assert!(
                    (19..=24).contains(&distance),
                    "corner at ({x}, {y}) starts at {distance}"
                );
            }
        }
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn panel_reversal_resumes_from_the_last_drawn_phase() {
        use crate::config::{GradientEdge, PanelSurface};
        let mut gpu = crate::presentation::test_gpu(true);
        let rounded = crate::effects::rounded_program(&mut gpu).unwrap();
        let size = (160, 100).into();
        let mut stage = Stage::default();
        let mut view = View {
            page: Page::Desktop,
            scale: 1.25,
            workspace_radius: 30.,
            picker_workspace: None,
            folder_motion_allowed: false,
            folder: None,
            popup: None,
            switcher: None,
            thumbnails: None,
            panel: Some((
                PanelSurface::Gradient(GradientEdge::Top),
                crate::config::PanelStyle::Theme,
            )),
        };
        stage
            .prepare(&mut gpu, size, view, true, 1., &rounded)
            .unwrap();
        let old = view;
        view.panel = Some((PanelSurface::Pipeline, crate::config::PanelStyle::Dark));
        stage
            .prepare(&mut gpu, size, view, true, 1., &rounded)
            .unwrap();
        let fade = stage.panel_fade.as_mut().unwrap();
        assert_eq!(fade.from.height(), 40);
        assert_eq!(fade.initial_phase, 0.);
        fade.last_phase = 0.25;
        stage
            .prepare(&mut gpu, size, old, true, 1., &rounded)
            .unwrap();
        let reversed = stage.panel_fade.as_ref().unwrap();
        assert_eq!(reversed.initial_phase, 0.75);
        assert_eq!(reversed.from_surface, view.panel);
        stage
            .prepare(&mut gpu, size, old, false, 1., &rounded)
            .unwrap();
        assert!(!stage.active());
        view.panel = Some((PanelSurface::Pipeline, crate::config::PanelStyle::Light));
        stage
            .prepare(&mut gpu, size, view, false, 1., &rounded)
            .unwrap();
        let light = view.panel;
        view.panel = Some((PanelSurface::Pipeline, crate::config::PanelStyle::Dark));
        stage
            .prepare(&mut gpu, size, view, true, 1., &rounded)
            .unwrap();
        assert_eq!(stage.panel_fade.as_ref().unwrap().from_surface, light);
        view.panel = None;
        stage
            .prepare(&mut gpu, size, view, true, 1., &rounded)
            .unwrap();
        assert!(!stage.active());
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn busy_frames_rotate_three_gles_targets() {
        use smithay::backend::renderer::sync::{Fence, Interrupted};
        use std::os::fd::OwnedFd;
        #[derive(Debug)]
        struct Busy;
        impl Fence for Busy {
            fn is_signaled(&self) -> bool {
                false
            }
            fn wait(&self) -> Result<(), Interrupted> {
                panic!("render thread must not wait on the CPU")
            }
            fn is_exportable(&self) -> bool {
                false
            }
            fn export(&self) -> Option<OwnedFd> {
                None
            }
        }
        let mut gpu = crate::presentation::test_gpu(true);
        let mut stage = Stage::default();
        let size = (96, 64).into();
        let rounded = crate::effects::rounded_program(&mut gpu).unwrap();
        stage
            .prepare(
                &mut gpu,
                size,
                View {
                    page: Page::Desktop,
                    panel: None,
                    scale: 1.,
                    workspace_radius: 30.,
                    picker_workspace: None,
                    folder_motion_allowed: false,
                    folder: None,
                    popup: None,
                    switcher: None,
                    thumbnails: None,
                },
                true,
                1.,
                &rounded,
            )
            .unwrap();
        let first = stage.target().tex_id();
        let mut textures = std::collections::HashSet::from([first]);
        assert!(stage.acquire_for_repaint(&mut gpu, size, true).unwrap());
        assert_eq!(stage.target().tex_id(), first);
        for _ in 0..12 {
            stage.sampled = Busy.into();
            assert!(!stage.acquire_for_repaint(&mut gpu, size, true).unwrap());
            textures.insert(stage.target().tex_id());
        }
        assert_eq!(textures.len(), 3);
        assert_eq!(stage.spare.len(), 2);
        assert!(stage.acquire_for_repaint(&mut gpu, size, false).unwrap());
        assert!(stage.spare.is_empty());
    }
    #[test]
    fn panel_styles_use_the_gnome_half_second_quadratic_curve() {
        for (time, alpha) in [
            (0., 1.),
            (0.125, 0.875),
            (0.25, 0.5),
            (0.375, 0.125),
            (0.5, 0.),
            (1., 0.),
        ] {
            assert_eq!(panel_opacity(time / PANEL_SECONDS), alpha);
            assert_eq!(panel_opacity(1. - time / PANEL_SECONDS), 1. - alpha);
        }
    }

    #[test]
    fn folder_zoom_uses_the_cell_bounds_and_resumes_from_an_intermediate_pose() {
        let bounds = FolderBounds {
            source: Rect::new((150, 128).into(), (120, 88).into()),
            dialog: Rect::new((444, 140).into(), (392, 360).into()),
            radius: 24.,
        };
        let open = FolderZoom::new(bounds, true);
        assert_eq!(open.destination(open.sample(0.).extent), bounds.source);
        assert_eq!(open.destination(open.sample(1.).extent), bounds.dialog);
        let middle = open.sample(0.5);
        assert_eq!(middle.extent, 0.96875);
        assert_eq!(middle.shade, 0.75);
        let close = FolderZoom {
            initial: middle,
            ..FolderZoom::new(bounds, false)
        };
        assert_eq!(close.sample(0.).extent, middle.extent);
        assert_eq!(close.sample(0.).opacity, middle.opacity);
        assert_eq!(close.destination(close.sample(1.).extent), bounds.source);
        assert_eq!(Motion::Folder(close).progress(0.4, 0.25), 0.5);
    }

    #[test]
    fn picker_repaint_requires_matching_unobstructed_views() {
        let picker = View {
            page: Page::Overview,
            picker_workspace: Some(1),
            workspace_radius: 37.5,
            ..View::workspace(1.25)
        };
        let rect = Rect::new((200, 32).into(), (320, 240).into());
        assert!(picker.same_picker_geometry(picker));
        for changed in [
            View { page: Page::Apps, ..picker },
            View { page: Page::Desktop, ..picker },
            View { picker_workspace: None, ..picker },
            View { picker_workspace: Some(2), ..picker },
            View { workspace_radius: 30., ..picker },
            View { scale: 1., ..picker },
            View { popup: Some((true, rect)), ..picker },
            View { switcher: Some(rect), ..picker },
            View { thumbnails: Some(rect), ..picker },
        ] {
            assert!(!picker.same_picker_geometry(changed));
            assert!(!changed.same_picker_geometry(picker));
        }
    }

    #[test]
    fn popup_timing_and_overview_transitions_follow_the_view() {
        let rect = Rect::new((200, 32).into(), (320, 240).into());
        let desktop = View {
            page: Page::Desktop,
            panel: None,
            scale: 1.,
            workspace_radius: 30.,
            picker_workspace: None,
            folder_motion_allowed: false,
            folder: None,
            popup: None,
            switcher: None,
            thumbnails: None,
        };
        let group = View {
            switcher: Some(rect),
            ..desktop
        };
        let row = Rect::new((10, 280).into(), (400, 100).into());
        let expanded = View {
            thumbnails: Some(row),
            ..group
        };
        assert!(group.same_desktop_geometry(group));
        assert!(!desktop.same_desktop_geometry(group));
        assert!(!group.same_desktop_geometry(desktop));
        assert!(expanded.same_desktop_geometry(expanded));
        assert!(!expanded.same_desktop_geometry(group));
        assert!(!group.same_desktop_geometry(expanded));
        assert!(!expanded.same_desktop_geometry(View { thumbnails: Some(rect), ..expanded }));
        assert!(!group.same_desktop_geometry(View { switcher: Some(row), ..group }));
        assert!(Motion::between(desktop, group).is_none());
        assert!(
            matches!(Motion::between(expanded, desktop), Some(Motion::SwitcherFade(r, Some(t))) if r == rect && t == row)
        );
        for (a, b) in [(group, expanded), (expanded, group)] {
            let fade = Motion::between(a, b).unwrap();
            assert!(matches!(fade, Motion::SwitcherFade(r, None) if r == row));
            assert_eq!(fade.progress(0.05, 1.), 0.75);
            assert_eq!(fade.progress(0.10, 1.), 1.);
        }
        let quick = View {
            popup: Some((true, rect)),
            ..desktop
        };
        let open = Motion::between(desktop, quick).unwrap();
        assert!(matches!(open, Motion::Popup(_, true)));
        assert!(matches!(
            Motion::between(quick, desktop),
            Some(Motion::Popup(_, false))
        ));
        assert!((open.progress(0.075, 1.) - 0.75).abs() < 0.0001);
        assert_eq!(open.progress(0.075, 2.), 1.);
        assert!(Motion::between(quick, quick).is_none());
        assert!(matches!(
            Motion::between(
                desktop,
                View {
                    page: Page::Overview,
                    ..desktop
                }
            ),
            Some(Motion::Overview(true))
        ));
    }
}
