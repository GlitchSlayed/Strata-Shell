//! Snapshot the candidate order for one modifier-held switching gesture.
use crate::{Smallvil, config::WindowSwitcherMode, shell_ui::{caption::CaptionSlot, icon::IconSlot}};
use std::time::{Duration, Instant};

const POPUP_DELAY: Duration = Duration::from_millis(150);
const NO_MODIFIER_TIMEOUT: Duration = Duration::from_millis(1500);
use smithay::{
    desktop::Window,
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

pub type SavedWindow = (Window, Point<i32, Logical>);

pub struct Entry {
    pub members: Vec<(Window, String)>,
    pub group: Vec<Window>,
    pub window: Window,
    title: Option<String>,
    pub icon: String,
}

impl Entry {
    pub fn title(&self) -> &str {
        self.title
            .as_deref()
            .or_else(|| self.members.first().map(|(_, title)| title.as_str()))
            .unwrap_or("Window")
    }

    /// Return whether this switcher item can still be activated.
    fn retain_after_close(&mut self, top: &smithay::wayland::shell::xdg::ToplevelSurface) -> bool {
        if !self.members.is_empty() {
            self.members
                .retain(|(window, _)| window.toplevel() != Some(top));
            let Some((first, _)) = self.members.first() else {
                return false;
            };
            self.window = first.clone();
        } else if !self.group.is_empty() {
            self.group.retain(|window| window.toplevel() != Some(top));
            if self.group.len() < 2 {
                return false;
            }
            self.window = self.group[0].clone();
        } else if self.window.toplevel() == Some(top) {
            return false;
        }
        true
    }

    fn update_window_title(
        &mut self,
        top: &smithay::wayland::shell::xdg::ToplevelSurface,
        title: &str,
    ) -> Option<TitleChange> {
        let (label, change) = if self.members.is_empty() {
            if !self.group.is_empty() || self.window.toplevel() != Some(top) {
                return None;
            }
            (self.title.as_mut()?, TitleChange { primary: true, member: None })
        } else {
            let (index, (_, label)) = self.members.iter_mut().enumerate()
                .find(|(_, (window, _))| window.toplevel() == Some(top))?;
            // Without a desktop-file name the first member also supplies the application caption.
            (label, TitleChange { primary: self.title.is_none() && index == 0, member: Some(index) })
        };
        if label == title {
            return None;
        }
        title.clone_into(label);
        Some(change)
    }
}

struct TitleChange {
    primary: bool,
    member: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TitleExposure {
    Hidden,
    Accessible,
    Painted,
}

pub fn window_title<'a>(title: Option<&'a str>, app_id: Option<&'a str>) -> &'a str {
    title
        .filter(|s| !s.is_empty())
        .or_else(|| app_id.filter(|s| !s.is_empty()))
        .unwrap_or("Window")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DirectCycle {
    Windows,
    Application,
}
impl DirectCycle {
    fn binding(action: &str) -> Option<(Self, bool)> {
        match action {
            "cycle-windows" => Some((Self::Windows, false)),
            "cycle-windows-backward" => Some((Self::Windows, true)),
            "cycle-group" => Some((Self::Application, false)),
            "cycle-group-backward" => Some((Self::Application, true)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PointerTarget {
    Outside,
    Background,
    Item(usize, Option<usize>),
}

pub struct Switcher {
    pub suggestion: Option<(usize, crate::tiling_layout::Area)>,
    pub entries: Vec<Entry>,
    pub selected: usize,
    pub hold: u8,
    pub member: Option<usize>,
    pub window_mode: bool,
    pub direct: Option<DirectCycle>,
    pub display: WindowSwitcherMode,
    display_settings: Option<gio::Settings>,
    preview_since: Option<std::time::Instant>,
    previews_open: bool,
    reveal_at: Option<Instant>,
    accept_at: Option<Instant>,
    last_modifiers: u8,
    hover_enabled_at: std::time::Instant,
    pending_hover: Option<(usize, std::time::Instant)>,
    pressed_item: Option<(usize, Option<usize>)>,
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(default)]
pub struct SwitcherStyle {
    pub cell_width: i32,
    pub thumbnail_size: i32,
    pub icon_size: i32,
    pub cycle_border_width: f32,
    pub selection_radius: f32,
    pub selection_border_width: f32,
    pub selection_fill_opacity: u8,
}
impl Default for SwitcherStyle {
    fn default() -> Self {
        Self {
            cell_width: 112,
            thumbnail_size: 256,
            icon_size: 96,
            cycle_border_width: 5.,
            selection_radius: 12.,
            selection_border_width: 2.,
            selection_fill_opacity: 38,
        }
    }
}

impl SwitcherStyle {
    fn application_item(self, available: i32, applications: usize) -> (i32, i32) {
        let max_icon = self.icon_size.clamp(16, 128);
        let padding = (self.cell_width.clamp(64, 320) - max_icon).max(16);
        let mut item = (max_icon, max_icon + padding);
        // Keep custom icon sizes as the first choice, then use GNOME's smaller steps.
        for icon in [96, 64, 48, 32, 22] {
            if applications <= (available.max(0) / item.1) as usize {
                break;
            }
            if icon < item.0 {
                item = (icon, icon + padding);
            }
        }
        item
    }
}

pub struct Page {
    pub first: usize,
    pub count: usize,
    pub cell: i32,
    pub icon: i32,
    height: i32,
    rtl: bool,
    pub left: i32,
    pub top: i32,
}
impl Page {
    pub fn bounds(&self) -> (i32, i32, i32, i32) {
        (self.left, self.top, self.cell * self.count as i32 + 16, self.height)
    }

    fn contains_index(&self, index: usize) -> bool {
        (self.first..self.first + self.count).contains(&index)
    }

    fn range(selected: usize, total: usize, capacity: usize) -> (usize, usize) {
        let count = total.min(capacity);
        let first = (selected / capacity * capacity).min(total - count);
        (first, count)
    }

    pub fn draw_overflow(
        &self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        total: usize,
        color: [u8; 4],
    ) {
        let before = self.first > 0;
        let after = self.first + self.count < total;
        let right = self.left + self.cell * self.count as i32 + 16;
        let center_y = self.top + (self.icon + 48) / 2;
        for (left, visible) in [
            (true, if self.rtl { after } else { before }),
            (false, if self.rtl { before } else { after }),
        ] {
            if !visible {
                continue;
            }
            for i in 0..4 {
                let x = if left {
                    self.left + 2 + i
                } else {
                    right - 3 - i
                };
                crate::theme::rounded(pixels, size, (x, center_y - i, 1, i * 2 + 1), 0., color);
            }
        }
    }

    pub fn column(&self, index: usize) -> usize {
        if self.rtl {
            self.count - 1 - index
        } else {
            index
        }
    }
    pub fn cell_bounds(&self, local: usize, window_mode: bool) -> (i32, i32, i32, i32) {
        let bottom = self.height.min(self.icon + if window_mode { 22 } else { 50 });
        (self.left + 8 + self.column(local) as i32 * self.cell, self.top + 6, self.cell, bottom - 6)
    }

    pub fn icon_slot(&self, local: usize) -> IconSlot {
        let x = self.left + 8 + self.column(local) as i32 * self.cell;
        IconSlot {
            origin: (x + self.cell / 2 - self.icon / 2, self.top + 15),
            extent: self.icon as u16,
        }
    }

    pub fn badge_slot(&self, local: usize) -> IconSlot {
        let (x, y) = self.icon_slot(local).origin;
        let extent = (self.icon * 3 / 8).max(1);
        let offset = self.icon - extent;
        IconSlot {
            origin: (x + if self.rtl { 0 } else { offset }, y + offset),
            extent: extent as u16,
        }
    }

    pub fn app_caption(&self, local: usize) -> CaptionSlot {
        let x = self.left + 8 + self.column(local) as i32 * self.cell;
        CaptionSlot {
            // Between the application icon and the group indicator.
            bounds: (x, self.top + self.icon + 15, self.cell, 35),
            text_y: self.top + self.icon + 24,
            text_width: self.cell - 8,
        }
    }

    pub fn window_caption(&self) -> CaptionSlot {
        let (_, _, width, _) = self.bounds();
        let start = self.icon + 15;
        CaptionSlot {
            bounds: (self.left, self.top + start, width, self.height - start),
            text_y: self.top + self.icon + 24,
            text_width: (width - 16).max(1),
        }
    }

    pub fn member_caption(&self, local: usize) -> CaptionSlot {
        let x = self.left + 8 + self.column(local) as i32 * self.cell;
        let start = self.icon + 10;
        CaptionSlot {
            bounds: (x, self.top + start, self.cell, self.height - start),
            text_y: self.top + self.icon + 16,
            text_width: self.cell - 12,
        }
    }

    fn hit(&self, point: (i32, i32), window_mode: bool) -> Option<usize> {
        let x = point.0 - self.left - 8;
        if !(0..self.count as i32 * self.cell).contains(&x)
        {
            return None;
        }
        let local = self.column((x / self.cell) as usize);
        let (_, top, _, height) = self.cell_bounds(local, window_mode);
        (top..top + height).contains(&point.1).then_some(self.first + local)
    }
}
fn display_mode(
    settings: Option<&gio::Settings>,
    fallback: WindowSwitcherMode,
) -> WindowSwitcherMode {
    use gio::prelude::SettingsExt;
    let Some(s) = settings else { return fallback };
    let value = s.string("app-icon-mode");
    WindowSwitcherMode::CHOICES
        .into_iter()
        .find(|(_, key, _)| *key == value.as_str())
        .map_or(fallback, |(mode, _, _)| mode)
}
impl crate::shell::Shell {
    fn switcher_title_exposure(&self, index: usize, change: &TitleChange, size: (i32, i32)) -> TitleExposure {
        let Some(sw) = self.switcher.as_ref().filter(|sw| sw.popup_visible()) else {
            return TitleExposure::Hidden;
        };
        if change.primary && sw.layout(size, self.theme.switcher).contains_index(index) {
            return if sw.window_mode && index != sw.selected {
                TitleExposure::Accessible
            } else {
                TitleExposure::Painted
            };
        }
        if index == sw.selected && let Some(member) = change.member
            && sw.member_page(size, self.theme.switcher).is_some_and(|page| page.contains_index(member))
        {
            return TitleExposure::Painted;
        }
        TitleExposure::Hidden
    }
}

impl Switcher {
    pub fn popup_visible(&self) -> bool {
        self.direct.is_none() && self.reveal_at.is_none()
    }

    pub fn modifiers_changed(&mut self, mask: u8) {
        if self.last_modifiers != mask && self.accept_at.is_some() {
            self.accept_at = Some(Instant::now() + NO_MODIFIER_TIMEOUT);
        }
        self.last_modifiers = mask;
    }

    pub fn refresh_display(&mut self, fallback: WindowSwitcherMode) -> bool {
        if !self.window_mode {
            return false;
        }
        let mode = display_mode(self.display_settings.as_ref(), fallback);
        if mode == self.display {
            return false;
        }
        self.display = mode;
        true
    }

    pub fn member_page(&self, size: (i32, i32), style: SwitcherStyle) -> Option<Page> {
        if !self.previews_open && self.member.is_none() {
            return None;
        }
        let selected = self.member.unwrap_or(0);
        let count = self.entries[self.selected].members.len();
        let primary = self.layout(size, style);
        let thumbnail = style.thumbnail_size.clamp(32, 512);
        let cell = (thumbnail + 16).min((size.0 - 16).max(1));
        let capacity = ((size.0 - 16) / cell).max(1) as usize;
        let (first, count) = Page::range(selected, count, capacity);
        let column = primary.column(self.selected - primary.first) as i32;
        let center = primary.left + 8 + primary.cell * column + primary.cell / 2;
        let row_width = cell * count as i32 + 16;
        let spare = (size.0 - row_width).max(0);
        let margin = 8.min(spare / 2);
        let left = (center - row_width / 2).clamp(margin, spare - margin);
        let top = primary.top + primary.icon + 62;
        let icon = (size.1 - top - 54).clamp(1, thumbnail).min((cell - 16).max(1));
        Some(Page {
            rtl: crate::typography::right_to_left(),
            first,
            count,
            cell,
            left,
            top,
            icon,
            height: icon + 48,
        })
    }
    pub fn preview_windows(
        &self,
        size: (i32, i32),
        style: SwitcherStyle,
    ) -> Vec<(
        &Window,
        smithay::utils::Rectangle<i32, smithay::utils::Physical>,
    )> {
        use smithay::utils::Rectangle;
        if !self.popup_visible() {
            return Vec::new();
        }
        if let Some(p) = self.member_page(size, style) {
            return self.entries[self.selected]
                .members
                .iter()
                .skip(p.first)
                .take(p.count)
                .enumerate()
                .map(|(i, (w, _))| {
                    (
                        w,
                        Rectangle::new(
                            (p.left + 16 + p.column(i) as i32 * p.cell, p.top + 10).into(),
                            ((p.cell - 16).max(1), p.icon).into(),
                        ),
                    )
                })
                .collect();
        }
        if self.window_mode && self.display != WindowSwitcherMode::AppIconOnly {
            let p = self.layout(size, style);
            return self
                .entries
                .iter()
                .skip(p.first)
                .take(p.count)
                .enumerate()
                .map(|(i, e)| {
                    let x = p.left + 8 + p.column(i) as i32 * p.cell + (p.cell - p.icon) / 2;
                    (
                        &e.window,
                        Rectangle::new((x, p.top + 15).into(), (p.icon, p.icon).into()),
                    )
                })
                .collect();
        }
        Vec::new()
    }
    fn pointer_target(
        &self,
        size: (i32, i32),
        style: SwitcherStyle,
        point: (i32, i32),
    ) -> PointerTarget {
        if !self.popup_visible() {
            return PointerTarget::Outside;
        }
        let inside = |page: &Page| {
            let (x, y, w, h) = page.bounds();
            (x..x + w).contains(&point.0) && (y..y + h).contains(&point.1)
        };
        if let Some(page) = self.member_page(size, style)
            && inside(&page)
        {
            return page.hit(point, false).map_or(PointerTarget::Background, |i| {
                PointerTarget::Item(self.selected, Some(i))
            });
        }
        let page = self.layout(size, style);
        if !inside(&page) {
            return PointerTarget::Outside;
        }
        page.hit(point, self.window_mode)
            .map_or(PointerTarget::Background, |i| PointerTarget::Item(i, None))
    }

    fn pause_hover(&mut self) {
        self.hover_enabled_at = std::time::Instant::now() + std::time::Duration::from_millis(500);
        self.pending_hover = None;
    }

    pub fn pointer_motion(
        &mut self,
        size: (i32, i32),
        style: SwitcherStyle,
        point: (i32, i32),
    ) -> bool {
        let now = std::time::Instant::now();
        if now < self.hover_enabled_at || self.suggestion.is_some() || self.direct.is_some() {
            return false;
        }
        match self.pointer_target(size, style, point) {
            PointerTarget::Item(_, Some(member)) => {
                self.pending_hover = None;
                if self.member == Some(member) {
                    return false;
                }
                self.member = Some(member);
                true
            }
            PointerTarget::Item(app, None) if app != self.selected => {
                if self.previews_open || self.member.is_some() {
                    if self.pending_hover.is_none_or(|(index, _)| index != app) {
                        self.pending_hover =
                            Some((app, now + std::time::Duration::from_millis(200)));
                    }
                    false
                } else {
                    self.select_index(app);
                    true
                }
            }
            _ => {
                self.pending_hover = None;
                false
            }
        }
    }

    fn step_binding(&mut self, action: &str) -> bool {
        let backward = action.ends_with("-backward");
        let binding = action.strip_suffix("-backward").unwrap_or(action);
        let grouped = !self.entries[self.selected].members.is_empty();
        if let Some(cycle) = self.direct {
            if !DirectCycle::binding(action).is_some_and(|(kind, _)| kind == cycle) {
                return false;
            }
        } else if self.suggestion.is_some() {
            if !matches!(
                binding,
                "switch-applications"
                    | "switch-group"
                    | "switch-windows"
                    | "cycle-group"
                    | "cycle-windows"
            ) {
                return false;
            }
        } else if grouped && binding == "switch-group" {
            if self.member.is_some() {
                self.select_member(backward);
            } else {
                self.member = Some(0);
            }
            return true;
        } else if !(grouped && binding == "switch-applications"
            || self.window_mode && binding == "switch-windows")
        {
            return false;
        }
        self.select_app(backward);
        true
    }

    fn select_app(&mut self, back: bool) {
        self.select_index(advance(self.selected, self.entries.len(), back));
    }
    fn select_index(&mut self, index: usize) {
        self.pending_hover = None;
        self.member = None;
        self.previews_open = false;
        self.selected = index;
        self.preview_since = Some(std::time::Instant::now());
    }
    pub fn poll_previews(&mut self) -> bool {
        if let Some((index, deadline)) = self.pending_hover
            && std::time::Instant::now() >= deadline
        {
            self.select_index(index);
            return true;
        }
        if self.member.is_none()
            && !self.previews_open
            && self.entries[self.selected].members.len() > 1
            && self
                .preview_since
                .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(500))
        {
            self.previews_open = true;
            self.preview_since = None;
            return true;
        }
        false
    }
    pub fn scroll(&mut self, back: bool) {
        self.pause_hover();
        let count = self.entries[self.selected].members.len();
        match self.member {
            Some(i) if (back && i > 0) || (!back && i + 1 < count) => self.select_member(back),
            None if count > 1 => self.select_member(back),
            _ => self.select_app(back),
        }
    }
    fn select_member(&mut self, back: bool) {
        let n = self.entries[self.selected].members.len();
        if n > 0 {
            self.member = Some(
                self.member
                    .map_or(if back { n - 1 } else { 0 }, |i| advance(i, n, back)),
            );
        }
    }
    fn selected_window(&self) -> &Window {
        let entry = &self.entries[self.selected];
        self.member
            .and_then(|i| entry.members.get(i))
            .map_or(&entry.window, |(w, _)| w)
    }
    pub fn layout(&self, size: (i32, i32), style: SwitcherStyle) -> Page {
        let (preferred, width) = if self.window_mode {
            let icon = match self.display {
                WindowSwitcherMode::AppIconOnly => 96,
                _ => 128,
            };
            (icon, style.cell_width.clamp(64, 320).max(icon + 16))
        } else if !self.entries[self.selected].members.is_empty() {
            style.application_item(size.0 - 32, self.entries.len())
        } else {
            (style.icon_size, style.cell_width.clamp(64, 320))
        };
        let capacity = ((size.0 - 32) / width).max(1) as usize;
        let (first, count) = Page::range(self.selected, self.entries.len(), capacity);
        let cell = (size.0 - 16).clamp(1, width);
        let icon = preferred.clamp(16, width.min(128)).min(cell);
        let height = icon + 56;
        Page {
            height,
            rtl: crate::typography::right_to_left(),
            first,
            count,
            cell,
            icon,
            left: (size.0 - cell * count as i32 - 16) / 2,
            top: ((size.1 - height) / 2).min(if self.previews_open || self.member.is_some() {
                (size.1 - icon - 206).max(0)
            } else {
                size.1
            }),
        }
    }
}

fn advance(index: usize, count: usize, backward: bool) -> usize {
    if backward {
        (index + count - 1) % count
    } else {
        (index + 1) % count
    }
}

impl Smallvil {
    /// Bring the candidate forward in the render snapshot while the user cycles.
    pub fn direct_cycle_preview(
        &self,
        windows: &mut Vec<SavedWindow>,
    ) -> Option<crate::tiling_layout::Area> {
        let sw = self
            .shell
            .switcher
            .as_ref()
            .filter(|sw| sw.direct.is_some())?;
        let target = sw.selected_window();
        let mut saved = self
            .shell
            .parked
            .iter()
            .chain(&self.shell.minimized)
            .flat_map(|ws| ws.iter().rev());
        let loc = if self.modal_surfaces.is_empty() {
            let selected = windows
                .iter()
                .position(|(w, _)| w == target)
                .map(|i| windows.remove(i))
                .or_else(|| saved.find(|(w, _)| w == target).cloned())?;
            let loc = selected.1;
            windows.insert(0, selected);
            loc
        } else {
            let group: Vec<_> = windows
                .iter()
                .chain(saved)
                .filter(|(w, _)| self.preview_root(w) == target)
                .cloned()
                .collect();
            let loc = group.iter().find(|(w, _)| w == target)?.1;
            windows.retain(|(w, _)| !group.iter().any(|(member, _)| member == w));
            windows.splice(..0, group);
            loc
        };
        Some(crate::tiling_layout::Area::new(loc, target.geometry().size))
    }

    pub fn focus_front_window(&mut self) {
        let front = self.space.elements().last().cloned();
        self.focus_window(front);
    }
    pub fn focus_window(&mut self, front: Option<Window>) {
        if self.shell.config.tiling.raise_together
            && front.as_ref().is_some_and(|w| self.tiled.contains_key(w))
        {
            let group: Vec<_> = self
                .space
                .elements()
                .filter(|w| self.tiled.contains_key(*w) && Some(*w) != front.as_ref())
                .cloned()
                .collect();
            for w in group {
                self.space.raise_element(&w, false);
            }
            self.space.raise_element(front.as_ref().unwrap(), true);
        }
        let front = front.as_ref().map(|w| self.modal_target(w).clone());
        let surface = front
            .as_ref()
            .and_then(|w| w.toplevel())
            .map(|t| t.wl_surface().clone());
        for window in self.space.elements() {
            window.set_activated(Some(window) == front.as_ref());
            if let Some(top) = window.toplevel() {
                top.send_pending_configure();
            }
        }
        self.seat
            .get_keyboard()
            .unwrap()
            .set_focus(self, surface, SERIAL_COUNTER.next_serial());
    }

    pub(crate) fn take_visible_windows(
        &mut self,
        group: &std::collections::HashSet<Window>,
    ) -> Vec<SavedWindow> {
        let visible: Vec<_> = self
            .space
            .elements()
            .filter(|w| group.contains(w))
            .filter_map(|w| Some((w.clone(), self.space.element_location(w)?)))
            .collect();
        for (w, _) in &visible {
            w.set_activated(false);
            if let Some(top) = w.toplevel() {
                top.send_pending_configure();
            }
            self.space.unmap_elem(w);
        }
        visible
    }

    pub fn minimize_window(&mut self, window: Window) {
        let ws = self.shell.workspace;
        let family = self.modal_family(&window, ws);
        let front = self.active_window().is_some_and(|w| family.contains(w));
        if self
            .shell
            .window_menu
            .as_ref()
            .is_some_and(|m| family.contains(&m.window))
        {
            self.close_window_menu();
        }
        let visible = self.take_visible_windows(&family);
        self.shell.minimized[ws].extend(visible);
        if front {
            self.focus_front_window();
        }
    }

    pub fn move_window_to_workspace(&mut self, window: &Window, dest: usize) {
        self.relocate_window(window, self.shell.workspace, dest);
    }

    pub(crate) fn relocate_window(&mut self, window: &Window, from: usize, dest: usize) {
        if from == dest || dest >= self.shell.parked.len() {
            return;
        }
        let family = self.modal_family(window, from);
        let front = self.active_window().is_some_and(|w| family.contains(w));
        let visible = if from == self.shell.workspace {
            self.take_visible_windows(&family)
        } else {
            self.shell.parked[from].extract_if(.., |(w, _)| family.contains(w)).collect()
        };
        if dest == self.shell.workspace {
            for (w, point) in visible { self.space.map_element(w, point, false); }
        } else {
            self.shell.parked[dest].extend(visible);
        }
        let hidden = self.shell.minimized[from]
            .extract_if(.., |(w, _)| family.contains(w))
            .collect::<Vec<_>>();
        for (window, _) in &hidden {
            self.shell.desktop_hidden[from].forget(window);
        }
        self.shell.minimized[dest].extend(hidden);
        self.shell.sticky.retain(|w| !family.contains(w));
        if front {
            self.focus_front_window();
        }
        self.shell.picker_cache.dirty = true;
    }

    pub fn switcher_pointer_button(&mut self, button: u32, pressed: bool) -> bool {
        if !pressed && !self.switcher_pressed_buttons.remove(&button) {
            return false;
        }
        let Some(switcher) = &mut self.shell.switcher else {
            return !pressed;
        };
        let pos = self
            .seat
            .get_pointer()
            .unwrap()
            .current_location()
            .to_i32_floor::<i32>();
        let style = self.shell.theme.switcher;
        let popup = self
            .space
            .output_under(pos.to_f64())
            .next()
            .and_then(|out| self.space.output_geometry(out))
            .map_or(PointerTarget::Outside, |geo| {
                let point = (pos.x - geo.loc.x, pos.y - geo.loc.y);
                let size = (geo.size.w, geo.size.h);
                switcher.pointer_target(size, style, point)
            });
        if pressed {
            self.switcher_pressed_buttons.insert(button);
            if popup == PointerTarget::Outside {
                self.finish_switch(false);
            } else if button == 0x110 {
                switcher.pressed_item = match popup {
                    PointerTarget::Item(app, member) => Some((app, member)),
                    _ => None,
                };
            }
        } else if button == 0x110
            && let Some(item) = switcher.pressed_item.take()
            && PointerTarget::Item(item.0, item.1) == popup
        {
            let (app, member) = item;
            switcher.member = member.or(switcher.member.filter(|_| app == switcher.selected));
            switcher.selected = app;
            self.finish_switch(true);
        }
        true
    }

    pub fn finish_switch(&mut self, accept: bool) {
        let Some(switcher) = self.shell.switcher.take() else {
            return;
        };
        self.shell.invalidate_overlay();
        if !accept {
            return;
        }
        let entry = &switcher.entries[switcher.selected];
        for w in entry.group.iter().rev() {
            self.activate_selected_window(w);
        }
        self.activate_selected_window(switcher.selected_window());
        if let Some((layout, target)) = switcher.suggestion
            && let Some(loc) = self.space.element_location(&entry.window)
            && self.place_tile(&entry.window, target, loc)
        {
            self.suggest_tile(&entry.window, layout);
        }
    }

    pub fn activate_selected_window(&mut self, window: &Window) {
        if !window.alive() {
            return;
        }
        if self.space.element_location(window).is_none()
            && let Some(workspace) = self
                .shell
                .parked
                .iter()
                .zip(&self.shell.minimized)
                .position(|(parked, hidden)| parked.iter().chain(hidden).any(|(w, _)| w == window))
        {
            self.switch_workspace(workspace);
        }
        let ws = self.shell.workspace;
        let family = self.modal_family(window, ws);
        let hidden = self.shell.minimized[ws]
            .extract_if(.., |(w, _)| family.contains(w))
            .collect::<Vec<_>>();
        for (w, location) in hidden {
            self.shell.desktop_hidden[ws].forget(&w);
            self.space.map_element(w, location, false);
        }
        if self.space.element_location(window).is_none() {
            return;
        }
        self.space.raise_element(window, false);
        let target = self.modal_target(window).clone();
        if &target != window {
            self.space.raise_element(&target, false);
        }
        self.focus_window(Some(window.clone()));
    }

    pub fn request_application_quit(
        &mut self,
        id: &str,
        client: Option<smithay::reexports::wayland_server::backend::ClientId>,
    ) {
        use smithay::reexports::wayland_server::Resource;
        self.pending_quits.retain(|_, worker| !worker.is_finished());
        if self.pending_quits.contains_key(id) {
            return;
        }
        let mut windows = Vec::new();
        let mut pids = Vec::new();
        for window in self.space.elements().chain(
            self.shell
                .parked
                .iter()
                .chain(&self.shell.minimized)
                .flatten()
                .map(|(w, _)| w),
        ) {
            let Some(top) = window.toplevel() else {
                continue;
            };
            if crate::dash::app_id(window) == id
                && (!id.is_empty()
                    || client.as_ref().is_some_and(|expected| {
                        top.wl_surface()
                            .client()
                            .is_some_and(|c| c.id() == *expected)
                    }))
            {
                if let Some(credentials) = top
                    .wl_surface()
                    .client()
                    .and_then(|c| c.get_credentials(&self.display_handle).ok())
                {
                    pids.push(credentials.pid);
                }
                if !windows.contains(top) {
                    windows.push(top.clone());
                }
            }
        }
        if windows.is_empty() {
            return;
        }
        if pids.is_empty() || !gio::Application::id_is_valid(id) {
            for window in windows {
                window.send_close();
            }
            return;
        }
        let address = self
            .app_session
            .as_ref()
            .map(|session| session.address().to_owned());
        let app_id = id.to_owned();
        self.pending_quits.insert(
            id.to_owned(),
            std::thread::spawn(move || {
                if !crate::app_window_actions::request_quit(address.as_deref(), &app_id, &pids) {
                    for window in windows {
                        if window.alive() {
                            window.send_close();
                        }
                    }
                }
            }),
        );
    }
    fn reveal_switcher(&mut self) {
        if self
            .shell
            .switcher
            .as_mut()
            .is_some_and(|s| s.reveal_at.take().is_some())
        {
            self.shell.osd = None;
            self.shell.invalidate_overlay();
        }
    }

    pub fn poll_switcher(&mut self) {
        let Some(s) = &mut self.shell.switcher else {
            return;
        };
        let now = Instant::now();
        if s.accept_at.is_some_and(|deadline| now >= deadline) {
            self.finish_switch(true);
        } else if s.reveal_at.is_some_and(|deadline| now >= deadline) {
            self.reveal_switcher();
        } else if s.poll_previews() {
            self.shell.invalidate_overlay();
        }
    }

    pub fn switcher_key(&mut self, key: u32, action: Option<&str>) {
        use smithay::input::keyboard::keysyms;
        let Some(s) = &mut self.shell.switcher else {
            return;
        };
        s.pause_hover();
        if action.is_some_and(|binding| s.step_binding(binding)) {
            self.reveal_switcher();
            self.shell.invalidate_overlay();
            return;
        }
        let entry = &s.entries[s.selected];
        let apps = !entry.members.is_empty();
        match key {
            keysyms::KEY_Escape | keysyms::KEY_Tab => {
                self.finish_switch(false);
                return;
            }
            keysyms::KEY_Return
            | keysyms::KEY_KP_Enter
            | keysyms::KEY_ISO_Enter
            | keysyms::KEY_space => {
                self.finish_switch(true);
                return;
            }
            _ if s.direct.is_some() => return,
            keysyms::KEY_w | keysyms::KEY_W | keysyms::KEY_F4
                if s.member.is_some() || s.window_mode =>
            {
                if let Some(top) = s.selected_window().toplevel() {
                    top.send_close();
                }
            }
            keysyms::KEY_q | keysyms::KEY_Q if apps => {
                use smithay::reexports::wayland_server::Resource;
                let id = crate::dash::app_id(&entry.window);
                let client = entry
                    .window
                    .toplevel()
                    .and_then(|top| top.wl_surface().client())
                    .map(|client| client.id());
                self.request_application_quit(&id, client);
            }
            keysyms::KEY_Down if apps && s.member.is_none() => s.member = Some(0),
            keysyms::KEY_Up if apps && s.member.is_some() => {
                s.member = None;
                s.previews_open = false;
                s.preview_since = None;
            }
            keysyms::KEY_Left | keysyms::KEY_Right => {
                let back = (key == keysyms::KEY_Left) != crate::typography::right_to_left();
                if s.member.is_some() {
                    s.select_member(back)
                } else {
                    s.select_app(back);
                }
            }
            _ => return,
        }
        self.reveal_switcher();
        self.shell.invalidate_overlay();
    }

    pub(crate) fn update_switcher_title(&mut self, top: &smithay::wayland::shell::xdg::ToplevelSurface, title: &str) {
        let Some(sw) = &mut self.shell.switcher else { return };
        // Candidates are unique by root window. The synthetic tiled group keeps its own name.
        let Some((index, change)) = sw.entries.iter_mut().enumerate().find_map(|(i, entry)| {
            entry.update_window_title(top, title).map(|change| (i, change))
        }) else { return };
        if self.shell.overview || self.shell.app_menu.is_some() {
            self.shell.invalidate_overlay();
            return;
        }
        // Inspect every output carrying shell controls; their page capacities may differ.
        let exposure = self.space.outputs()
            .filter(|o| self.has_shell_controls(o))
            .filter_map(|o| self.space.output_geometry(o))
            .map(|area| self.shell.switcher_title_exposure(index, &change, area.size.into()))
            .max().unwrap_or(TitleExposure::Hidden);
        match exposure {
            TitleExposure::Painted => self.shell.invalidate_overlay(),
            TitleExposure::Accessible => self.shell.invalidate_semantics(),
            TitleExposure::Hidden => {}
        }
    }

    pub fn remove_switcher_window(&mut self, top: &smithay::wayland::shell::xdg::ToplevelSurface) {
        let Some(s) = &mut self.shell.switcher else {
            return;
        };
        s.pending_hover = None;
        s.pressed_item = None;
        let member = s.member.map(|i| s.entries[s.selected].members[i].0.clone());
        let mut selected_removed = false;
        for index in (0..s.entries.len()).rev() {
            if s.entries[index].retain_after_close(top) {
                continue;
            }
            s.entries.remove(index);
            if index == s.selected {
                selected_removed = true;
            } else if index < s.selected {
                s.selected -= 1;
            }
        }
        if s.entries.is_empty() {
            self.finish_switch(false);
            return;
        }
        if selected_removed {
            s.select_index(s.selected.min(s.entries.len() - 1));
        } else {
            let members = &s.entries[s.selected].members;
            if members.len() < 2 {
                s.previews_open = false;
            }
            if let (Some(old), Some(window)) = (s.member, member) {
                s.member = members
                    .iter()
                    .position(|(w, _)| w == &window)
                    .or_else(|| members.len().checked_sub(1).map(|last| old.min(last)));
            }
        }
        self.shell.invalidate_overlay();
    }
    pub fn step_switch(&mut self, action: &str, mask: u8) {
        let backward = action.ends_with("backward");
        if let Some(switcher) = &mut self.shell.switcher {
            switcher.select_app(backward);
            self.shell.invalidate_overlay();
            return;
        }
        let ws = self.shell.workspace;
        let group_shortcut = matches!(action, "switch-group" | "switch-group-backward");
        let group_by_app = group_shortcut || action.starts_with("switch-applications");
        let cycle_group = matches!(
            DirectCycle::binding(action),
            Some((DirectCycle::Application, _))
        );
        let applications = group_by_app || cycle_group;
        let schema = if applications {
            "org.gnome.shell.app-switcher"
        } else {
            "org.gnome.shell.window-switcher"
        };
        use gio::prelude::SettingsExt;
        let prefs = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(schema, true))
            .map(|schema| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None));
        let settings = |key: &str| {
            prefs
                .as_ref()
                .filter(|s| s.settings_schema().is_some_and(|sc| sc.has_key(key)))
        };
        let local_only = action == "tile-suggestions"
            || settings("current-workspace-only").map_or(
                if applications {
                    self.shell.config.switcher_local_apps
                } else {
                    self.shell.config.switcher_local_windows
                },
                |s| s.boolean("current-workspace-only"),
            );
        let display_settings = settings("app-icon-mode").cloned();
        let display = display_mode(
            display_settings.as_ref(),
            self.shell.config.window_switcher_mode,
        );
        let hidden = &self.shell.minimized[ws];
        let other = self
            .shell
            .parked
            .iter()
            .zip(&self.shell.minimized)
            .enumerate()
            .filter(|(i, _)| !local_only && *i != ws)
            .flat_map(|(_, (mapped, minimized))| {
                mapped
                    .iter()
                    .rev()
                    .chain(minimized.iter().rev())
                    .map(|(w, _)| w)
            });
        let mut entries = Vec::new();
        let mut apps = std::collections::HashMap::new();
        let mut active_group = None;
        let mut presented = std::collections::HashSet::new();
        let front = self.seat.get_keyboard().and_then(|kb| kb.current_focus());
        if cycle_group && front.is_none() {
            return;
        }
        let mut candidates: Vec<_> = self
            .space
            .elements()
            .rev()
            .chain(hidden.iter().rev().map(|(w, _)| w))
            .chain(other)
            .filter(|w| w.alive())
            .collect();
        if action != "tile-suggestions" {
            candidates.sort_by_cached_key(|w| {
                std::cmp::Reverse(
                    w.toplevel()
                        .and_then(|t| self.last_focused.get(t.wl_surface()))
                        .copied(),
                )
            });
        }
        for window in candidates {
            let window = self.preview_root(window);
            if !presented.insert(window.clone()) {
                continue;
            }
            if action == "tile-suggestions" && self.tiled.contains_key(window) {
                continue;
            }
            let Some(top) = window.toplevel() else {
                continue;
            };
            let (id, title) = with_states(top.wl_surface(), |s| {
                let data = s
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .unwrap()
                    .lock()
                    .unwrap();
                (
                    data.app_id.clone().unwrap_or_default(),
                    window_title(data.title.as_deref(), data.app_id.as_deref()).to_owned(),
                )
            });
            // Clients without app_id are grouped by their Wayland connection.
            use smithay::reexports::wayland_server::Resource;
            let group = (
                id.clone(),
                if id.is_empty() {
                    top.wl_surface().client().map(|c| c.id())
                } else {
                    None
                },
            );
            if cycle_group && active_group.get_or_insert_with(|| group.clone()) != &group {
                continue;
            }
            let mut members = Vec::new();
            if group_by_app {
                if let Some(&index) = apps.get(&group) {
                    let entry: &mut Entry = &mut entries[index];
                    entry.members.push((window.clone(), title));
                    continue;
                }
                apps.insert(group, entries.len());
                members.push((window.clone(), title.clone()));
            }
            let app = self
                .shell
                .applications
                .iter()
                .find(|a| a.id.strip_suffix(".desktop") == Some(&id));
            let title = if group_by_app {
                app.map(|a| a.name.clone()).filter(|name| !name.is_empty())
            } else {
                Some(title)
            };
            entries.push(Entry {
                members,
                group: Vec::new(),
                window: window.clone(),
                title,
                icon: app
                    .map(|a| a.icon.clone())
                    .unwrap_or_else(|| "application-x-executable-symbolic".into()),
            });
        }
        if self.shell.config.tiling.group_switcher && action.starts_with("switch-windows") {
            let group: Vec<_> = entries
                .iter()
                .filter(|e| self.tiled.contains_key(&e.window))
                .map(|e| e.window.clone())
                .collect();
            if group.len() > 1 {
                entries.push(Entry {
                    members: Vec::new(),
                    window: group[0].clone(),
                    title: Some("Tiled windows".into()),
                    icon: "view-grid-symbolic".into(),
                    group,
                });
            }
        }
        if entries.is_empty() {
            return;
        }
        let member = group_shortcut.then(|| advance(0, entries[0].members.len(), backward));
        let selected =
            if !group_shortcut && action != "tile-suggestions" && (group_by_app || front.is_some())
            {
                advance(0, entries.len(), backward)
            } else {
                0
            };
        let hold = if mask & 8 != 0 {
            8
        } else if mask & 2 != 0 {
            2
        } else if mask & 1 != 0 {
            1
        } else {
            mask & 4
        };
        let direct = DirectCycle::binding(action).map(|(kind, _)| kind);
        let timed_popup = direct.is_none() && action != "tile-suggestions";
        let now = Instant::now();
        self.shell.switcher = Some(Switcher {
            reveal_at: timed_popup.then_some(now + POPUP_DELAY),
            accept_at: (action != "tile-suggestions" && hold == 0)
                .then_some(now + NO_MODIFIER_TIMEOUT),
            last_modifiers: mask,
            previews_open: false,
            hover_enabled_at: std::time::Instant::now() + std::time::Duration::from_millis(500),
            pending_hover: None,
            pressed_item: None,
            preview_since: Some(std::time::Instant::now()),
            member,
            window_mode: action.starts_with("switch-windows"),
            direct,
            display,
            display_settings,
            suggestion: None,
            entries,
            selected,
            hold,
        });
        self.shell.quick_open = false;
        self.shell.calendar_open = false;
        self.shell.overview = false;
        self.shell.invalidate_overlay();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_icons_shrink_before_the_row_overflows() {
        let style = SwitcherStyle::default();
        for (count, expected) in [(2, 96), (6, 64), (8, 48), (10, 32), (13, 22), (20, 22)] {
            assert_eq!(
                style.application_item(568, count),
                (expected, expected + 16)
            );
        }
        let custom = SwitcherStyle {
            icon_size: 44,
            ..style
        };
        assert_eq!(custom.application_item(568, 2), (44, 112));
        assert_eq!(style.application_item(0, 1), (22, 38));
    }
    #[test]
    fn overflow_keeps_full_rows_and_exposes_the_last_item() {
        assert_eq!(Page::range(0, 5, 3), (0, 3));
        assert_eq!(Page::range(4, 5, 3), (2, 3));
        assert_eq!(Page::range(9, 12, 12), (0, 12));
        assert_eq!(Page::range(0, 1, 3), (0, 1));
    }
    #[test]
    fn paged_cells_hit_the_painted_window_in_both_directions() {
        for rtl in [false, true] {
            let p = Page {
                first: 4,
                count: 3,
                cell: 120,
                icon: 80,
                height: 136,
                left: 100,
                top: 200,
                rtl,
            };
            for i in 0..3 {
                let center = p.left + 8 + p.column(i) as i32 * p.cell + p.cell / 2;
                for window_mode in [false, true] {
                    let (x, y, w, h) = p.cell_bounds(i, window_mode);
                    assert_eq!(p.hit((x, y), window_mode), Some(4 + i));
                    assert_eq!(p.hit((x + w - 1, y + h - 1), window_mode), Some(4 + i));
                    assert_eq!(p.hit((center, y + h), window_mode), None);
                }
            }
            assert_eq!(p.hit((105, 240), false), None);
        }
    }
    #[test]
    fn caption_slots_follow_visual_columns_and_stay_clear_of_thumbnails_and_arrows() {
        for rtl in [false, true] {
            let p = Page {
                first: 3, count: 2, cell: 119, icon: 80, height: 136,
                left: 30, top: 25, rtl,
            };
            for i in 0..p.count {
                let x = 38 + p.column(i) as i32 * 119;
                let app = p.app_caption(i);
                assert_eq!(app.bounds, (x, 120, 119, 35));
                assert_eq!((app.text_y, app.text_width), (129, 111));
                let member = p.member_caption(i);
                assert_eq!(member.bounds, (x, 115, 119, 46));
                assert_eq!((member.text_y, member.text_width), (121, 107));
            }
            let title = p.window_caption();
            assert_eq!(title.bounds, (30, 120, 254, 41));
            assert_eq!((title.text_y, title.text_width), (129, 238));
        }
    }

    #[test]
    fn cycles_snapshot_in_both_directions() {
        assert_eq!(
            (0..4).map(|n| advance(n, 4, false)).collect::<Vec<_>>(),
            [1, 2, 3, 0]
        );
        assert_eq!(
            (0..4).map(|n| advance(n, 4, true)).collect::<Vec<_>>(),
            [3, 0, 1, 2]
        );
        assert_eq!(advance(0, 1, true), 0);
    }
}
