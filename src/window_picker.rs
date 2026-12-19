//! Overview previews use each client's surface tree, including obscured windows.
use crate::Smallvil;
use crate::shell_ui::entity::{Dirty, Entity, Subscription};
use smithay::wayland::shell::xdg::ToplevelSurface;
use smithay::{
    backend::renderer::{
        element::{
            surface::WaylandSurfaceRenderElement,
            utils::{CropRenderElement, RescaleRenderElement},
        },
        gles::GlesRenderer,
    },
    desktop::Window,
    utils::{IsAlive, Logical, Physical, Point, Rectangle},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

pub type PreviewElement =
    CropRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Style {
    pub workspace_radius: f32,
    pub icon_size: i32,
    pub close_size: i32,
    pub title_spacing: i32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            workspace_radius: 30.,
            icon_size: 64,
            close_size: 40,
            title_spacing: 6,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Tile {
    pub window: Window,
    pub rect: Rectangle<i32, Physical>,
    pub title: String,
    pub app_id: String,
    scale: f64,
    layers: std::sync::Arc<[(Window, Point<i32, Logical>)]>,
}

pub struct Controls {
    pub badge: Rectangle<i32, Physical>,
    pub close: Rectangle<i32, Physical>,
    pub caption_y: i32,
}
impl Controls {
    pub fn new(rect: Rectangle<i32, Physical>, style: Style) -> Self {
        let badge = style
            .icon_size
            .clamp(16, 128)
            .min(rect.size.w.max(1))
            .min((rect.size.h / 2).max(1));
        let close = style
            .close_size
            .clamp(16, 64)
            .min(rect.size.w.max(1))
            .min(rect.size.h.max(1));
        let bottom = rect.loc.y + rect.size.h;
        let badge_rect = Rectangle::new(
            (
                rect.loc.x + (rect.size.w - badge) / 2,
                bottom - badge * 7 / 10,
            )
                .into(),
            (badge, badge).into(),
        );
        Self {
            badge: badge_rect,
            close: Rectangle::new(
                (rect.loc.x + rect.size.w - close / 2, rect.loc.y - close / 2).into(),
                (close, close).into(),
            ),
            caption_y: badge_rect.loc.y + badge + style.title_spacing.clamp(0, 24),
        }
    }
    fn close_hit(&self, point: (i32, i32)) -> bool {
        let radius = self.close.size.w as f64 / 2.;
        let dx = (point.0 - self.close.loc.x) as f64 + 0.5 - radius;
        let dy = (point.1 - self.close.loc.y) as f64 + 0.5 - radius;
        dx * dx + dy * dy <= radius * radius
    }
}

type Metadata = (String, String);

struct Caption {
    value: Entity<Metadata>,
    changes: Subscription<Metadata>,
}

impl Caption {
    fn read(top: &ToplevelSurface) -> Metadata {
        with_states(top.wl_surface(), |s| {
            let role = s.data_map.get::<XdgToplevelSurfaceData>().unwrap().lock().unwrap();
            let title = crate::window_switcher::window_title(role.title.as_deref(), role.app_id.as_deref());
            (title.chars().take(96).collect(), role.app_id.clone().unwrap_or_default())
        })
    }

    fn new(top: &ToplevelSurface) -> Self {
        let value = Entity::new(Self::read(top));
        let changes = value.subscribe(Dirty::PAINT | Dirty::ACCESSIBILITY);
        Self { value, changes }
    }
}

impl Cache {
    pub(crate) fn metadata_changed(&mut self, top: &ToplevelSurface) {
        if let Some((_, caption)) = self.captions.iter_mut()
            .find(|(window, _)| window.toplevel() == Some(top))
        {
            self.pending_captions = true;
            let next = Caption::read(top);
            caption.value.update(|old, cx| {
                if *old != next {
                    *old = next;
                    cx.invalidate(Dirty::PAINT | Dirty::ACCESSIBILITY);
                }
            });
        }
    }

    pub(crate) fn retire(&mut self, top: &ToplevelSurface) {
        self.captions.retain(|window, _| window.toplevel() != Some(top));
        if self.closing.as_ref().is_some_and(|w| w.toplevel() == Some(top)) {
            self.closing = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn observe(&self, window: &Window) -> Subscription<Metadata> {
        self.captions[window].value.subscribe(Dirty::all())
    }
}

#[derive(Default)]
pub struct Cache {
    captions: std::collections::HashMap<Window, Caption>,
    pending_captions: bool,
    sources: Vec<(Window, Rectangle<i32, Logical>, Window)>,
    observed: Vec<(Window, Rectangle<i32, Logical>, Window)>,
    screen: (i32, i32),
    style: Style,
    pub dirty: bool,
    pub closing: Option<Window>,
}

struct Row {
    indices: Vec<usize>,
    width: f64,
    height: f64,
}

type Slot = (usize, Rectangle<i32, Physical>, f64);

// Score row arrangements using GNOME 51's relative weights for scale and occupied area.
// The gaps reserve space for Strata's caption and close control at the current output size.
fn layout(
    area: Rectangle<i32, Physical>,
    bounds: &[Rectangle<i32, Logical>],
    monitor_h: i32,
    style: Style,
) -> Vec<Slot> {
    if bounds.is_empty() || area.size.w < 2 || area.size.h < 2 {
        return Vec::new();
    }
    let dims: Vec<_> = bounds
        .iter()
        .map(|r| {
            let boost = 1.5 - 0.5 * (r.size.h as f64 / monitor_h.max(1) as f64).clamp(0., 1.);
            (r.size.w as f64 * boost, r.size.h as f64 * boost, boost)
        })
        .collect();
    let mut order: Vec<_> = (0..bounds.len()).collect();
    order.sort_by_key(|&i| bounds[i].loc.y as i64 * 2 + bounds[i].size.h as i64);
    let total: f64 = dims.iter().map(|d| d.0).sum();
    let mut best = None;
    let mut previous_columns = usize::MAX;
    for n in 1..=bounds.len() {
        let columns = bounds.len().div_ceil(n);
        if columns == previous_columns {
            break;
        }
        previous_columns = columns;
        let ideal = total / n as f64;
        let mut rows = Vec::with_capacity(n);
        let mut cursor = 0;
        for ri in 0..n {
            let mut row = Row {
                indices: Vec::new(),
                width: 0.,
                height: 0.,
            };
            while cursor < order.len() {
                let i = order[cursor];
                let width = row.width + dims[i].0;
                if ri + 1 < n
                    && !row.indices.is_empty()
                    && (order.len() - cursor <= n - ri - 1
                        || (width - ideal).abs() > (row.width - ideal).abs())
                {
                    break;
                }
                row.indices.push(i);
                row.width = width;
                row.height = row.height.max(dims[i].1);
                cursor += 1;
            }
            row.indices
                .sort_by_key(|&i| bounds[i].loc.x as i64 * 2 + bounds[i].size.w as i64);
            rows.push(row);
        }
        let gap_x = (style.close_size.clamp(16, 64) as f64 * 0.5 + 6.)
            .min(area.size.w as f64 / (2 * columns) as f64);
        let reserved = style.icon_size.clamp(16, 128) as f64 * 0.3
            + style.title_spacing.clamp(0, 24) as f64
            + 25.;
        let gap_y = (reserved + style.close_size.clamp(16, 64) as f64 * 0.5)
            .min(area.size.h as f64 / (2 * n) as f64);
        let height: f64 = rows.iter().map(|r| r.height).sum();
        let mut scale = ((area.size.h as f64 - gap_y * n as f64) / height).min(0.95);
        for r in &rows {
            scale = scale.min(
                ((area.size.w as f64 - gap_x * r.indices.len().saturating_sub(1) as f64) / r.width)
                    .max(0.),
            );
        }
        let used_h = height * scale + gap_y * (n - 1) as f64;
        let used_w = rows
            .iter()
            .map(|r| r.width * scale + gap_x * r.indices.len().saturating_sub(1) as f64)
            .fold(0., f64::max);
        let score = scale + 0.1 * (used_h * used_w) / (area.size.w as f64 * area.size.h as f64);
        if best
            .as_ref()
            .is_some_and(|(old, _, _, _, _, _)| score <= *old)
        {
            break;
        }
        best = Some((score, rows, scale, gap_x, gap_y, used_h));
    }
    let Some((_, rows, scale, gap_x, gap_y, used_h)) = best else {
        return Vec::new();
    };
    let mut y = area.loc.y as f64 + (area.size.h as f64 - used_h) / 2.;
    let mut slots = Vec::with_capacity(bounds.len());
    for row in rows {
        let mut x = area.loc.x as f64
            + (area.size.w as f64
                - row.width * scale
                - gap_x * row.indices.len().saturating_sub(1) as f64)
                / 2.;
        for i in row.indices {
            let s = (scale * dims[i].2).min(0.95);
            let w = (bounds[i].size.w as f64 * s).round().max(1.) as i32;
            let h = (bounds[i].size.h as f64 * s).round().max(1.) as i32;
            let px = x + (dims[i].0 * scale - w as f64) / 2.;
            let py = y + (row.height * scale - h as f64) / 2.;
            slots.push((
                i,
                Rectangle::new((px.round() as i32, py.round() as i32).into(), (w, h).into()),
                s,
            ));
            x += dims[i].0 * scale + gap_x;
        }
        y += row.height * scale + gap_y;
    }
    slots
}

impl Smallvil {
    fn picker_accepts_input(&self) -> bool {
        let shell = &self.shell;
        !self.lock.active
            && shell.overview
            && !shell.grid_open
            && shell.query.is_empty()
            && !shell.calendar_open
            && !shell.quick_open
            && shell.layout_chooser.is_none()
            && shell.run_dialog.is_none()
            && shell.window_menu.is_none()
            && shell.app_menu.is_none()
            && shell.switcher.is_none()
            && shell.capture_ui.is_none()
            && shell.power_menu.is_none()
    }

    pub fn refresh_picker(&mut self, size: (i32, i32)) {
        if self.shell.preview_drag.is_some() && !self.picker_accepts_input() {
            self.shell.preview_drag = None;
            self.shell.invalidate_overlay();
        }
        if !(self.shell.overview && !self.shell.grid_open && self.shell.query.is_empty()) {
            self.shell.picker_cache.closing = None;
            self.shell.picker_cache.captions.clear();
            self.shell.picker_cache.pending_captions = false;
            if !self.shell.tiles.is_empty() {
                self.shell.tiles.clear();
                self.shell.picker_cache.sources.clear();
                self.shell.picker_cache.observed.clear();
                self.shell.picker_controls_visible = false;
                self.shell.tile_selection = 0;
                self.shell.invalidate_overlay();
            }
            return;
        }
        let (x, y, w, h) = crate::shell::Shell::preview(size.0, size.1);
        let area = Rectangle::new(
            (x + 10, y + 10).into(),
            ((w - 20).max(0), (h - 20).max(0)).into(),
        );
        let mut observed = std::mem::take(&mut self.shell.picker_cache.observed);
        observed.clear();
        let sources = self
            .space
            .elements()
            .rev()
            .filter_map(|w| self.space.element_location(w).map(|loc| (w, loc)))
            .chain(
                self.shell.minimized[self.shell.workspace]
                    .iter()
                    .rev()
                    .map(|(w, loc)| (w, *loc)),
            )
            .filter(|(w, _)| w.alive() && !w.geometry().is_empty())
            .map(|(w, loc)| {
                (
                    w.clone(),
                    Rectangle::new(loc, w.geometry().size),
                    self.preview_root(w).clone(),
                )
            });
        observed.extend(sources);
        let style = self.shell.theme.window_picker;
        let cache = &mut self.shell.picker_cache;
        cache.observed = observed;
        if !cache.dirty
            && cache.screen == size
            && cache.style == style
            && cache.sources == cache.observed
        {
            cache.observed.clear();
            if !std::mem::take(&mut cache.pending_captions) {
                return;
            }
            let mut changed = false;
            for tile in &mut self.shell.tiles {
                if let Some(caption) = cache.captions.get_mut(&tile.window)
                    && caption.changes.take().is_some_and(|dirty| !dirty.is_empty())
                {
                    let (title, app_id) = caption.value.read();
                    tile.title.clone_from(title);
                    tile.app_id.clone_from(app_id);
                    changed = true;
                }
            }
            if changed {
                self.shell.invalidate_overlay();
            }
            return;
        }
        std::mem::swap(&mut cache.sources, &mut cache.observed);
        cache.observed.clear();
        cache.pending_captions = false;
        cache.dirty = false;
        cache.screen = size;
        cache.style = style;
        // Keep the foremost member's slot in the stack, and draw its entire family there.
        let mut indices = std::collections::HashMap::new();
        let mut roots = Vec::new();
        let mut bounds: Vec<Rectangle<i32, Logical>> = Vec::new();
        let mut layers: Vec<Vec<(Window, Point<i32, Logical>)>> = Vec::new();
        for (window, rect, root) in &cache.sources {
            let i = *indices.entry(root).or_insert_with(|| {
                roots.push(root);
                bounds.push(*rect);
                layers.push(Vec::new());
                roots.len() - 1
            });
            bounds[i] = bounds[i].merge(*rect);
            layers[i].push((window.clone(), rect.loc));
        }
        cache.captions.retain(|window, _| indices.contains_key(window));
        let tiles: Vec<_> = layout(area, &bounds, size.1, style)
            .into_iter()
            .filter_map(|(i, rect, scale)| {
                let window = roots[i];
                let top = window.toplevel()?;
                let caption = cache.captions.entry(window.clone())
                    .or_insert_with(|| Caption::new(top));
                caption.changes.take();
                let (title, app_id) = caption.value.read().clone();
                Some(Tile {
                    window: window.clone(),
                    layers: std::mem::take(&mut layers[i])
                        .into_iter()
                        .map(|(w, loc)| (w, loc - bounds[i].loc))
                        .collect(),
                    rect,
                    scale,
                    app_id,
                    title,
                })
            })
            .collect();
        if let Some(closing) = &cache.closing {
            match tiles.iter().find(|t| &t.window == closing) {
                Some(tile) if tile.layers.len() > 1 => {
                    cache.closing = None;
                    let window = tile.window.clone();
                    self.shell.overview = false;
                    self.shell.invalidate_overlay();
                    self.activate_selected_window(&window);
                    return;
                }
                None => cache.closing = None,
                _ => {}
            }
        }
        if self.shell.tiles != tiles {
            let previous = self
                .shell
                .tiles
                .get(self.shell.tile_selection)
                .map(|t| &t.window);
            self.shell.tile_selection = tiles
                .iter()
                .position(|t| Some(&t.window) == previous)
                .unwrap_or_else(|| self.shell.tile_selection.min(tiles.len().saturating_sub(1)));
            if self.shell.preview_drag.as_ref().is_some_and(|drag| {
                !tiles.iter().any(|tile| tile.window == drag.window)
            }) {
                self.shell.preview_drag = None;
            }
            self.shell.tiles = tiles;
            self.shell.invalidate_overlay();
        }
    }

    pub fn step_picker(&mut self, key: u32, shift: bool) {
        if !self.picker_accepts_input() {
            return;
        }
        use smithay::input::keyboard::keysyms;
        let shell = &mut self.shell;
        let count = shell.tiles.len();
        if count == 0 {
            return;
        }
        let current = shell.tile_selection.min(count - 1);
        let reverse = matches!(
            key,
            keysyms::KEY_Left | keysyms::KEY_Up | keysyms::KEY_ISO_Left_Tab
        ) || (key == keysyms::KEY_Tab && shift);
        shell.tile_selection = if !shell.picker_controls_visible {
            if reverse { count - 1 } else { 0 }
        } else if matches!(key, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab) {
            (current + if reverse { count - 1 } else { 1 }) % count
        } else {
            let horizontal = matches!(key, keysyms::KEY_Left | keysyms::KEY_Right);
            let center = |tile: &Tile| {
                let r = tile.rect;
                let x = r.loc.x as i64 * 2 + r.size.w as i64;
                let y = r.loc.y as i64 * 2 + r.size.h as i64;
                if horizontal { (x, y) } else { (y, x) }
            };
            let (a, b) = center(&shell.tiles[current]);
            shell
                .tiles
                .iter()
                .enumerate()
                .filter_map(|(i, tile)| {
                    let (x, y) = center(tile);
                    let forward = if reverse { a - x } else { x - a };
                    let lateral = (y - b).abs();
                    (forward > 0 && lateral <= forward)
                        .then_some((forward * forward + lateral * lateral, i))
                })
                .min()
                .map_or(current, |(_, i)| i)
        };
        shell.picker_controls_visible = true;
        shell.invalidate_overlay();
    }

    pub fn picker_hit(&self, point: (i32, i32)) -> Option<(usize, bool)> {
        if !self.picker_accepts_input() {
            return None;
        }
        let style = self.shell.theme.window_picker;
        if let Some(tile) = self
            .shell
            .tiles
            .get(self.shell.tile_selection)
            .filter(|_| self.shell.picker_controls_visible)
        {
            if tile.can_close() && Controls::new(tile.rect, style).close_hit(point) {
                return Some((self.shell.tile_selection, true));
            }
        }
        self.shell
            .tiles
            .iter()
            .position(|t| {
                t.rect.contains(point) || Controls::new(t.rect, style).badge.contains(point)
            })
            .map(|i| (i, false))
    }
    pub fn close_tile(&mut self, index: usize) {
        if !self.picker_accepts_input() {
            return;
        }
        if let Some(tile) = self.shell.tiles.get(index)
            && tile.can_close()
            && let Some(top) = tile.window.toplevel()
        {
            self.shell.picker_cache.closing = Some(tile.window.clone());
            top.send_close();
        }
    }
    pub fn choose_tile(&mut self, index: usize) {
        if !self.picker_accepts_input() {
            return;
        }
        if let Some(tile) = self.shell.tiles.get(index).filter(|t| t.window.alive()) {
            let window = tile.window.clone();
            self.activate_selected_window(&window);
            self.shell.overview = false;
        }
    }
}

pub struct Drag {
    pub window: Window,
    pub start: (i32, i32),
    pub point: (i32, i32),
    pub bounds: Rectangle<i32, Physical>,
}
impl Drag {
    pub fn moved(&self) -> bool {
        (self.point.0 - self.start.0)
            .abs()
            .max((self.point.1 - self.start.1).abs())
            >= 8
    }
}
impl Smallvil {
    pub fn drop_preview(&mut self, size: (i32, i32), point: (i32, i32)) {
        let Some(mut drag) = self.shell.preview_drag.take() else {
            return;
        };
        drag.point = point;
        self.shell.invalidate_overlay();
        if !self.picker_accepts_input() || !drag.window.alive() {
            return;
        }
        if !drag.moved() {
            self.activate_selected_window(&drag.window);
            self.shell.overview = false;
            return;
        }
        let strip = crate::app_grid::PageIndicators::workspaces(size, self.shell.parked.len(), self.shell.workspace);
        let Some(dest) = self.shell.workspace_peek_at(size, point)
            .or_else(|| strip.drop_target(point.0, point.1)) else { return; };
        let from = self.shell.workspace;
        if from == dest || self.shell.sticky.contains(&drag.window) {
            return;
        }
        self.move_window_to_workspace(&drag.window,dest);
    }
}
impl Tile {
    /// Project the parked desktop onto the adjacent card without remapping
    /// any Wayland surface. Keep a small inset inside the rounded cutout, and
    /// never import a parked window whose tree misses the exposed strip.
    pub(crate) fn workspace(
        page: crate::shell_ui::overview::WorkspacePeek,
        viewport: crate::window_outputs::OutputViewport<'_>,
        state: &Smallvil,
    ) -> Option<Self> {
        let mut layers: Vec<_> = state
            .space
            .elements()
            .rev()
            .filter(|w| state.shell.sticky.contains(*w))
            .filter_map(|w| state.space.element_location(w).map(|loc| (w.clone(), loc)))
            .chain(state.shell.parked[page.index].iter().rev().cloned())
            .filter(|(w, _)| w.alive())
            .collect();
        viewport.project_stack(state, &mut layers);
        let size = viewport.geometry.size;
        let (x, y, w, h) = page.bounds;
        // The largest square inside a quarter-circle starts at (1 - 1/√2)r.
        let radius = state
            .shell
            .theme
            .window_picker
            .workspace_radius
            .clamp(0., w.min(h) as f32 * 0.5);
        let inset = (radius * (1. - std::f32::consts::FRAC_1_SQRT_2)).ceil() as i32;
        let rect = Rectangle::new(
            (x + inset, y + inset).into(),
            (w - 2 * inset, h - 2 * inset).into(),
        );
        let scale = (f64::from(rect.size.w) / f64::from(size.w))
            .min(f64::from(rect.size.h) / f64::from(size.h));
        layers.retain(|(window, loc)| {
            let mut bbox = window.bbox_with_popups();
            bbox.loc += *loc - window.geometry().loc;
            bbox.overlaps(Rectangle::from_size(size))
                && f64::from(rect.loc.x) + f64::from(bbox.loc.x) * scale < f64::from(size.w) + 1.
                && f64::from(rect.loc.x) + f64::from(bbox.loc.x + bbox.size.w) * scale > -1.
        });
        Some(Self {
            window: layers.first()?.0.clone(),
            rect,
            scale,
            title: String::new(),
            app_id: String::new(),
            layers: layers.into(),
        })
    }

    pub fn thumbnail(window: &Window, mut bounds: Rectangle<i32, Physical>) -> Option<Self> {
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 {
            return None;
        }
        let scale = (f64::from(bounds.size.w) / f64::from(size.w))
            .min(f64::from(bounds.size.h) / f64::from(size.h))
            .min(1.);
        let width = ((f64::from(size.w) * scale).round() as i32).max(1);
        let height = ((f64::from(size.h) * scale).round() as i32).max(1);
        bounds.loc.x += (bounds.size.w - width) / 2;
        bounds.loc.y += (bounds.size.h - height) / 2;
        bounds.size = (width, height).into();
        Some(Self {
            window: window.clone(),
            rect: bounds,
            scale,
            title: String::new(),
            app_id: String::new(),
            layers: std::sync::Arc::new([(window.clone(), (0, 0).into())]),
        })
    }
    pub fn can_close(&self) -> bool {
        self.layers.len() == 1 && self.window.alive()
    }
    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.layers.iter().map(|(window, _)| window)
    }

    /// Client pixels have their own damage tracker. Captions can change without
    /// changing the ordered surface inputs, placement, crop or sampling scale.
    pub(crate) fn same_preview(&self, other: &Self) -> bool {
        self.window == other.window && self.rect == other.rect && self.scale == other.scale
            && self.layers == other.layers
    }

    pub(crate) fn elements(&self, clients: &crate::client_scene::PreparedClients, scale: f64) -> Vec<PreviewElement> {
        let (x, y, w, h) = crate::output_scale::rect(
            (
                self.rect.loc.x,
                self.rect.loc.y,
                self.rect.size.w,
                self.rect.size.h,
            ),
            scale,
        );
        let clip = Rectangle::new((x, y).into(), (w, h).into());
        let origin = clip.loc;
        let mut elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = Vec::new();
        for (w, offset) in self.layers.iter() {
            elements.extend(clients.elements(w, *offset, origin, scale));
        }
        elements
            .into_iter()
            .filter_map(|e| {
                CropRenderElement::from_element(
                    RescaleRenderElement::from_element(e.with_linear_filter_damage(), origin, self.scale),
                    scale,
                    clip,
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::renderer::{
        element::{Element, Id},
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    };
    use smithay::utils::{Buffer, Scale};

    struct SampleSurface(Id);

    impl Element for SampleSurface {
        fn id(&self) -> &Id { &self.0 }
        fn current_commit(&self) -> CommitCounter { CommitCounter::default() }
        fn src(&self) -> Rectangle<f64, Buffer> { Rectangle::from_size((23., 23.).into()) }
        fn geometry(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
            Rectangle::from_size((23, 23).into())
        }
        fn damage_since(&self, _: Scale<f64>, _: Option<CommitCounter>) -> DamageSet<i32, Physical> {
            DamageSet::from_slice(&[Rectangle::new((19, 0).into(), (1, 23).into())])
        }
        fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
            OpaqueRegions::from_slice(&[
                Rectangle::new((1, 0).into(), (3, 23).into()),
                Rectangle::new((8, 8).into(), (1, 1).into()),
            ])
        }
    }

    #[test]
    fn scaled_preview_occludes_only_whole_pixels_inside_its_opaque_region() {
        let scaled = RescaleRenderElement::from_element(SampleSurface(Id::new()), (0, 0).into(), 0.5);
        // The opaque strip projects to [12/23, 48/23). One whole column fits.
        // The isolated opaque texel covers no complete output pixel.
        let opaque = scaled.opaque_regions(1.0.into());
        assert_eq!(&opaque[..], &[Rectangle::new((1, 0).into(), (1, 12).into())]);
    }

    #[test]
    fn fractional_thumbnail_damage_reaches_the_first_visible_column_after_cropping() {
        let scaled = RescaleRenderElement::from_element(SampleSurface(Id::new()), (0, 0).into(), 0.5);
        // The 23 texels are drawn into 12 columns. Texel 19 overlaps columns 9 and 10.
        let crop = Rectangle::new((10, 0).into(), (2, 12).into());
        let visible = CropRenderElement::from_element(scaled, 1.0, crop).unwrap();
        let damage = visible.damage_since(1.0.into(), None);
        assert_eq!(&damage[..], &[Rectangle::from_size((1, 12).into())]);
    }

    #[test]
    fn close_control_hit_follows_visible_circle() {
        let controls = Controls::new(
            Rectangle::new((50, 40).into(), (160, 120).into()),
            Style::default(),
        );
        assert!(controls.close_hit((210, 40)));
        assert!(controls.close_hit((210, 21)));
        assert!(!controls.close_hit((190, 20)));
        assert!(controls.badge.contains((130, 160)));
        assert!(controls.caption_y > controls.badge.loc.y + controls.badge.size.h);
    }

    #[test]
    fn portrait_and_landscape_slots_remain_separate() {
        let area = Rectangle::new((20, 40).into(), (900, 430).into());
        let slots = layout(
            area,
            &[(1200, 480), (230, 620), (610, 480)].map(|size| Rectangle::from_size(size.into())),
            640,
            Style::default(),
        );
        assert_eq!(slots.len(), 3);
        for (i, (_, r, s)) in slots.iter().enumerate() {
            assert_eq!(area.intersection(*r), Some(*r));
            assert!(*s <= 1.);
            for (_, other, _) in &slots[i + 1..] {
                assert!(r.intersection(*other).is_none());
            }
        }
    }
}
