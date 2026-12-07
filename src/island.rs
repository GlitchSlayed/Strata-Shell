//! The Quick Settings notification island retains ordinary messages after their banner hides.
pub mod retained;
mod semantics;
use crate::{
    notifications::{Banner, Service},
    shell::Shell,
};
use std::collections::VecDeque;
use std::{cell::RefCell, sync::Arc};
struct WrappedBody {
    text: String,
    face: crate::typography::InterfaceFace,
    scale: f32,
    width: i32,
    lines: Arc<Vec<String>>,
}
struct DetailPage {
    id: u32,
    lines: Arc<Vec<String>>,
    start: usize,
    visible: usize,
}
type Rect = (i32, i32, i32, i32);
struct PinDrag {
    id: u32,
    origin: (i32, i32),
    threshold: u32,
    moved: bool,
    target: Option<u32>,
}

#[derive(Default)]
pub struct Island {
    pub focus: Option<Hit>,
    drag: Option<PinDrag>,
    expanded: bool,
    start: usize,
    detail: Option<u32>,
    detail_line: usize,
    wrapped: RefCell<Option<WrappedBody>>,
    group: Option<Arc<str>>,
    pub hover: Option<u32>,
    scrolled: Option<std::time::Instant>,
    refused: Option<std::time::Instant>,
}
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct CardStyle {
    pub panel_gap: i32,
    pub inset: i32,
    pub spacing: i32,
    pub stack_step: i32,
    pub stack_inset: i32,
    pub radius: f32,
    pub fill: Option<[u8; 4]>,
}
const CARD_HEIGHT: i32 = 76;
const DETAIL_HEIGHT: i32 = 96;
const FOOTER_HEIGHT: i32 = 42;

#[derive(Clone, Copy, PartialEq)]
struct CardMetrics {
    gap: i32,
    inset: i32,
    spacing: i32,
    stack_step: i32,
}

impl CardStyle {
    fn metrics(self, placement: crate::config::NotificationLayout) -> CardMetrics {
        CardMetrics {
            gap: if placement == crate::config::NotificationLayout::Island { self.panel_gap.clamp(0, 32) } else { 0 },
            inset: self.inset.clamp(4, 16),
            spacing: self.spacing.clamp(0, 16),
            stack_step: self.stack_step.clamp(0, 16),
        }
    }
}

impl Default for CardStyle {
    fn default() -> Self {
        Self {
            panel_gap: 12,
            inset: 12,
            spacing: 6,
            stack_step: 6,
            stack_inset: 10,
            radius: 12.0,
            fill: None,
        }
    }
}

pub struct Layout {
    control_strip: Option<i32>,
    stack_layers: usize,
    cards: Option<CardStyle>,
    pub rect: Rect,
    pub rows: Arc<[(u32, i32, i32)]>,
    detail: Option<DetailPage>,
    actions: Vec<(u32, Rect, String, String)>,
    expanded: bool,
    start: usize,
    total: usize,
    count: usize,
    groups: std::collections::HashMap<u32, usize>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Toggle,
    Clear,
    Previous,
    Next,
    Group(u32),
    Detail(u32),
    Action(u32, String),
    Pin(u32),
    Close(u32),
    Padding,
}
impl Hit {
    pub fn card(&self) -> Option<u32> {
        match self {
            Self::Group(id)
            | Self::Detail(id)
            | Self::Pin(id)
            | Self::Close(id)
            | Self::Action(id, _) => Some(*id),
            _ => None,
        }
    }
}

impl Island {
    pub fn begin_drag(
        &mut self,
        id: u32,
        origin: (i32, i32),
        threshold: u32,
        service: &Service,
    ) -> bool {
        if !service.history().iter().any(|b| b.id == id && b.pinned) {
            return false;
        }
        self.drag = Some(PinDrag {
            id,
            origin,
            threshold,
            moved: false,
            target: None,
        });
        true
    }

    pub fn drag_motion(&mut self, pos: (i32, i32), over: Option<u32>, service: &Service) -> bool {
        let Some(drag) = &mut self.drag else {
            return false;
        };
        drag.moved |= pos
            .0
            .abs_diff(drag.origin.0)
            .max(pos.1.abs_diff(drag.origin.1))
            > drag.threshold;
        let previous = drag.target;
        drag.target = over.filter(|&id| {
            drag.moved && id != drag.id && service.history().iter().any(|b| b.id == id && b.pinned)
        });
        previous != drag.target
    }

    pub fn finish_drag(&mut self, over: Option<u32>, service: &Service) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if let Some(target) = drag.target.filter(|id| Some(*id) == over) {
            service.move_pin(drag.id, target);
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn cancel_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }

    pub fn history_changed(&mut self, items: &VecDeque<Banner>) {
        let count = items.iter().filter(|b| b.allowed()).take(2).count();
        if count == 0 {
            // Resolve keyboard focus against the next layout, even when history disappears.
            *self = Self { focus: self.focus.take(), ..Default::default() };
        } else if count == 1 {
            self.expanded = false;
            self.start = 0;
            self.group = None;
        }
    }

    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if self
            .refused
            .is_some_and(|t| t.elapsed().as_millis() >= 2400)
        {
            self.refused = None;
            changed = true;
        }
        if self.scrolled.is_some_and(|t| t.elapsed().as_millis() > 900) {
            self.scrolled = None;
            return true;
        }
        changed
    }
    pub fn scroll(&mut self, forward: bool, layout: &Layout, target: Option<&Hit>) {
        if let (Some(page), Some(Hit::Detail(id))) = (&layout.detail, target) {
            if page.id == *id {
                let last = page.lines.len().saturating_sub(page.visible);
                let next = if forward {
                    (page.start + 1).min(last)
                } else {
                    page.start.saturating_sub(1)
                };
                if next != page.start {
                    self.detail_line = next;
                    self.scrolled = Some(std::time::Instant::now());
                    return;
                }
            }
        }
        self.expanded = true;
        if forward && layout.start + layout.rows.len() < layout.total {
            self.start = layout.start + 1;
        }
        if !forward {
            self.start = layout.start.saturating_sub(1);
        }
        self.scrolled = Some(std::time::Instant::now());
    }
    fn ordered_rows<'a>(&self, items: &'a VecDeque<Banner>) -> (Vec<&'a Banner>, std::collections::HashMap<u32, usize>, usize) {
        let mut ordered: Vec<_> = items.iter().rev().filter(|b| b.allowed()).collect();
        let count = ordered.len();
        ordered.sort_by_key(|b| (!b.pinned, std::cmp::Reverse(b.pin_order)));
        let mut groups = std::collections::HashMap::new();
        if self.expanded {
            let mut seen = std::collections::HashMap::new();
            let mut grouped = Vec::new();
            for b in ordered {
                if b.pinned || b.source.is_empty() {
                    grouped.push(b);
                    continue;
                }
                let id = *seen.entry(&b.source).or_insert(b.id);
                *groups.entry(id).or_insert(0) += 1;
                if id == b.id || self.group.as_deref() == Some(b.source.as_str()) {
                    grouped.push(b);
                }
            }
            ordered = grouped;
        }
        (ordered, groups, count)
    }

    fn visible_rows(&self, ordered: &[&Banner]) -> usize {
        if self.expanded {
            ordered.len()
        } else {
            ordered
                .iter()
                .take(2)
                .take_while(|b| b.pinned)
                .count()
                .max(1)
        }
    }

    /// Measure the unclipped history, including controls and the expanded message body.
    fn required_space(&self, items: &VecDeque<Banner>, metrics: CardMetrics) -> Option<i32> {
        let (ordered, _, count) = self.ordered_rows(items);
        if count == 0 { return None; }
        let visible = self.visible_rows(&ordered);
        let detail = ordered[..visible].iter().any(|item| Some(item.id) == self.detail);
        let hidden = count - visible;
        let footer = self.expanded || hidden > 0;
        let layers = if self.expanded { 0 } else { hidden.min(2) as i32 };
        let rows = visible as i32;
        let panel = 2 * metrics.inset + rows * CARD_HEIGHT
            + (rows - 1) * metrics.spacing + i32::from(detail) * DETAIL_HEIGHT
            + i32::from(footer) * FOOTER_HEIGHT + layers * metrics.stack_step;
        Some(metrics.gap + panel + 8)
    }

    pub fn layout(
        &self,
        qs: Rect,
        height: i32,
        items: &VecDeque<Banner>,
        style: CardStyle,
        placement: crate::config::NotificationLayout,
        typography: &mut crate::typography::Typography,
    ) -> Option<Layout> {
        let metrics = style.metrics(placement);
        let (x, top, w, h) = qs;
        let y = top + h + metrics.gap;
        let room = height - y - 8;
        if room < 86 {
            return None;
        }
        let (ordered, groups, count) = self.ordered_rows(items);
        if count == 0 { return None; }
        // On short outputs retain one accessible row even when the source line cannot fit.
        let cards = Some(style).filter(|_| {
            room >= (if self.expanded || count > 1 { FOOTER_HEIGHT } else { 0 }) + CARD_HEIGHT + 2 * metrics.inset
                && w >= 240
        });
        let inset = cards.map_or(0, |_| metrics.inset);
        let spacing = cards.map_or(0, |_| metrics.spacing);
        let row_height = if cards.is_some() { CARD_HEIGHT } else { 48 };
        let body_offset = if cards.is_some() { 49 } else { 21 };
        let x_inner = x + inset;
        let w_inner = w - 2 * inset;
        let total = ordered.len();
        let start = if self.expanded {
            self.start.min(total - 1)
        } else {
            0
        };
        let two_pins_fit = count == 2
            && ordered.iter().all(|b| b.pinned)
            && room
                >= 2 * inset
                    + 2 * row_height
                    + spacing
                    + if self.detail.is_some() { DETAIL_HEIGHT } else { 0 };
        let reserve_footer = cards.is_some() && (self.expanded || count > 1 && !two_pins_fit);
        let footer_height = if reserve_footer { FOOTER_HEIGHT } else { 0 };
        let mut bottom = y + if cards.is_some() { inset } else { 34 };
        let mut rows = Vec::new();
        let mut actions = Vec::new();
        let mut detail = None;
        let visible = self.visible_rows(&ordered);
        for b in ordered.into_iter().skip(start).take(visible) {
            let gap = if rows.is_empty() { 0 } else { spacing };
            let available = y + room - bottom - gap - footer_height - inset.max(4);
            if available < row_height {
                break;
            }
            bottom += gap;
            let h = if self.detail == Some(b.id) {
                (row_height + DETAIL_HEIGHT).min(available)
            } else {
                row_height
            };
            if self.detail == Some(b.id) && h >= body_offset + 65 {
                let count = b.actions().count();
                for (i, (key, label)) in b.actions().enumerate() {
                    let (left, width) = crate::notifications::action_cell(x_inner + 10, w_inner - 20, count, i, crate::typography::right_to_left());
                    actions.push((
                        b.id,
                        (
                            left,
                            bottom + h - 30,
                            width,
                            26,
                        ),
                        key.to_owned(),
                        label.to_owned(),
                    ));
                }
            }
            if self.detail == Some(b.id) {
                let width = w_inner - if cards.is_some() { 28 } else { 116 };
                let mut wrapped = self.wrapped.borrow_mut();
                if wrapped.as_ref().is_none_or(|v| {
                    v.width != width || v.face != typography.face || v.scale != typography.scale || v.text != b.body
                }) {
                    *wrapped = Some(WrappedBody {
                        text: b.body.clone(),
                        width,
                        face: typography.face.clone(),
                        scale: typography.scale,
                        lines: Arc::new(typography.wrap(&b.body, 13., width)),
                    });
                }
                let lines = wrapped.as_ref().unwrap().lines.clone();
                let end = if actions.iter().any(|a| a.0 == b.id) {
                    h - 43
                } else {
                    h - 12
                };
                let visible = (body_offset..end).step_by(18).count();
                detail = Some(DetailPage {
                    id: b.id,
                    start: self.detail_line.min(lines.len().saturating_sub(visible)),
                    lines,
                    visible,
                });
            }
            rows.push((b.id, bottom, h));
            bottom += h;
        }
        let footer = cards.is_some() && (self.expanded || rows.len() < count);
        let stack_step = cards.map_or(0, |_| metrics.stack_step);
        let base_height = bottom - y + inset.max(4) + if footer { FOOTER_HEIGHT } else { 0 };
        let stack_layers = if !self.expanded && !rows.is_empty() && stack_step > 0 {
            let fit = (room - base_height).max(0) / stack_step;
            count.saturating_sub(rows.len()).min(2).min(fit as usize)
        } else {
            0
        };
        let height = base_height + stack_layers as i32 * stack_step;
        let control_strip = footer.then(|| {
            if placement == crate::config::NotificationLayout::Merged {
                for (_, top, _) in &mut rows {
                    *top += 42;
                }
                for (_, rect, _, _) in &mut actions {
                    rect.1 += 42;
                }
                y
            } else {
                y + height - 42
            }
        });
        Some(Layout {
            stack_layers,
            control_strip,
            cards,
            rect: (x, y, w, height),
            rows: rows.into(),
            detail,
            actions,
            expanded: self.expanded,
            start,
            total,
            count,
            groups,
        })
    }
    pub fn activate(&mut self, hit: Hit, service: &Service) {
        match hit {
            Hit::Toggle => {
                self.expanded = !self.expanded;
                self.start = 0;
            }
            Hit::Clear => {
                if !service.clear_unpinned() {
                    self.refused = Some(std::time::Instant::now());
                }
                self.start = 0;
                self.detail = None;
                self.group = None;
            }
            Hit::Previous => self.start = self.start.saturating_sub(1),
            Hit::Next => {
                self.start = (self.start + 1).min(service.history().iter().filter(|b| b.allowed()).count().saturating_sub(1))
            }
            Hit::Group(id) => {
                if let Some(b) = service.history().iter().find(|b| b.id == id) {
                    self.group = if self.group.as_deref() == Some(b.source.as_str()) {
                        None
                    } else {
                        Some(Arc::from(b.source.as_str()))
                    };
                }
            }
            Hit::Detail(id) => {
                self.detail_line = 0;
                self.detail = if self.detail == Some(id) {
                    None
                } else {
                    Some(id)
                }
            }
            Hit::Pin(id) => {
                self.refused = None;
                service.pin(id);
                self.start = 0;
            }
            Hit::Action(id, key) => service.invoke(id, &key),
            Hit::Close(id) => {
                if service.history().iter().any(|b| b.id == id && b.pinned) {
                    self.refused = Some(std::time::Instant::now());
                } else {
                    service.dismiss_banner(id);
                }
            }
            Hit::Padding => {}
        }
    }
}
impl Layout {
    fn has_pages(&self) -> bool {
        self.expanded && self.rows.len() < self.total
    }
    fn toggle_left(&self) -> i32 {
        let (x, _, width, _) = self.rect;
        x + (width - 208).max(84).min(width / 2)
    }
    fn row_bounds(&self) -> (i32, i32) {
        let inset = self.cards.map_or(0, |c| c.inset.clamp(4, 16));
        (self.rect.0 + inset, self.rect.2 - 2 * inset)
    }
    pub fn controls(&self) -> Vec<Hit> {
        let mut controls = Vec::new();
        if self.control_strip.is_some() {
            controls.push(Hit::Clear);
        }
        if self.cards.is_none() || self.expanded || self.rows.len() < self.count {
            controls.push(Hit::Toggle);
        }
        if self.expanded && self.start > 0 {
            controls.push(Hit::Previous);
        }
        if self.expanded && self.start + self.rows.len() < self.total {
            controls.push(Hit::Next);
        }
        let strip_len = controls.len();
        for &(id, _, _) in self.rows.iter() {
            if self.groups.get(&id).is_some_and(|n| *n > 1) {
                controls.push(Hit::Group(id));
            }
            controls.extend([Hit::Detail(id), Hit::Pin(id), Hit::Close(id)]);
            controls.extend(
                self.actions
                    .iter()
                    .filter(|a| a.0 == id)
                    .map(|(_, _, key, _)| Hit::Action(id, key.clone())),
            );
        }
        if self.control_strip.is_some_and(|y| y > self.rect.1) {
            controls.rotate_left(strip_len);
        }
        controls
    }
    pub fn resolve_focus(&self, current: &Hit, controls: &[Hit], items: &VecDeque<Banner>) -> Option<Hit> {
        if controls.contains(current) {
            return Some(current.clone());
        }
        if let Some(id) = current.card() {
            if self.rows.iter().any(|row| row.0 == id) {
                return Some(Hit::Detail(id));
            }
            if let Some(item) = items.iter().find(|item| item.allowed() && item.id == id && !item.pinned)
                && let Some(group) = controls.iter().find(|hit| match hit {
                    Hit::Group(head) => items.iter().any(|b| b.id == *head && b.source == item.source),
                    _ => false,
                })
            {
                return Some(group.clone());
            }
        }
        self.rows.first().map(|row| Hit::Detail(row.0))
    }

    pub fn hit(&self, px: i32, py: i32) -> Option<Hit> {
        let (x, y, w, h) = self.rect;
        if !(x..x + w).contains(&px) || !(y..y + h).contains(&py) {
            return None;
        }
        let on_strip = self
            .control_strip
            .is_some_and(|top| (top..top + 42).contains(&py));
        if on_strip {
            if px < x + 84 {
                return Some(Hit::Clear);
            }
            if px < self.toggle_left() {
                return Some(Hit::Padding);
            }
        }
        if (self.cards.is_none() && py < y + 34) || on_strip {
            if self.has_pages() && px >= x + w - 36 {
                return Some(if self.start + self.rows.len() < self.total {
                    Hit::Next
                } else {
                    Hit::Padding
                });
            }
            if self.has_pages() && px >= x + w - 70 {
                return Some(if self.start > 0 {
                    Hit::Previous
                } else {
                    Hit::Padding
                });
            }
            return Some(
                if self.cards.is_none() || self.expanded || self.rows.len() < self.count {
                    Hit::Toggle
                } else {
                    Hit::Padding
                },
            );
        }
        for (id, (ax, ay, aw, ah), key, _) in &self.actions {
            if (*ax..ax + aw).contains(&px) && (*ay..ay + ah).contains(&py) {
                return Some(Hit::Action(*id, key.clone()));
            }
        }
        let (x, w) = self.row_bounds();
        if !(x..x + w).contains(&px) {
            return Some(Hit::Padding);
        }
        for &(id, top, height) in self.rows.iter() {
            if (top..top + height).contains(&py) {
                let on_controls = self.cards.is_none() || py < top + 32;
                return Some(if on_controls && px >= x + w - 36 {
                    Hit::Close(id)
                } else if on_controls && px >= x + w - 68 {
                    Hit::Pin(id)
                } else if on_controls && px >= x + w - 96 {
                    Hit::Detail(id)
                } else if self.groups.get(&id).copied().unwrap_or(0) > 1
                    && py < top + if self.cards.is_some() { 49 } else { 21 }
                {
                    Hit::Group(id)
                } else {
                    Hit::Detail(id)
                });
            }
        }
        Some(Hit::Padding)
    }
    fn focus_bounds(&self, control: &Hit) -> Option<Rect> {
        let (x, y, w, _) = self.rect;
        let (row_x, row_width) = self.row_bounds();
        let control_y = self.control_strip.map_or(y, |top| top + 2);
        match control {
            Hit::Clear if self.control_strip.is_some() => {
                Some((x + 12, control_y + 2, 68, 28))
            }
            Hit::Toggle if self.control_strip.is_some() => Some((
                self.toggle_left(),
                control_y + 2,
                x + w - self.toggle_left() - if self.has_pages() { 72 } else { 8 },
                28,
            )),
            Hit::Toggle if self.cards.is_none() => Some((x + 8, control_y + 2, w - 80, 28)),
            Hit::Previous => Some((x + w - 66, control_y + 2, 28, 28)),
            Hit::Next => Some((x + w - 34, control_y + 2, 28, 28)),
            Hit::Pin(id) | Hit::Close(id) | Hit::Detail(id) | Hit::Group(id) => self
                .rows
                .iter()
                .find(|r| r.0 == *id)
                .map(|(_, top, _)| match control {
                    Hit::Detail(_) => (row_x + row_width - 96, *top + 5, 30, 30),
                    Hit::Pin(_) => (row_x + row_width - 68, *top + 5, 30, 30),
                    Hit::Close(_) => (row_x + row_width - 36, *top + 5, 30, 30),
                    _ => (row_x + 8, *top, row_width - 80, 24),
                }),
            Hit::Action(id, key) => self.actions.iter()
                .find(|(owner, _, action, _)| owner == id && action == key).map(|a| a.1),
            _ => None,
        }
    }

    pub fn draw(&self, shell: &Shell, pixels: &mut crate::output_scale::Raster, size: (i32, i32)) {
        let (x, y, w, _) = self.rect;
        let theme = shell.theme;
        if shell.config.notify_layout == crate::config::NotificationLayout::Island {
            theme.draw_popover(pixels, size, self.rect, 16., false);
        }
        let bar = match shell.config.scrollbar {
            crate::config::Scrollbar::Auto => shell.island.scrolled.is_some(),
            crate::config::Scrollbar::Always => true,
            crate::config::Scrollbar::Never => false,
        };
        if self.expanded && bar && self.rows.len() < self.total {
            let scroll_top = self.rows.first().map_or(y, |row| row.1);
            let h = self.rows.last().map_or(0, |row| row.1 + row.2 - scroll_top);
            let thumb = (h * self.rows.len() as i32 / self.total as i32).max(8);
            let offset =
                (h - thumb) * self.start as i32 / (self.total - self.rows.len()).max(1) as i32;
            crate::theme::rounded(
                pixels,
                size,
                (x + w - 5, scroll_top + offset, 3, thumb),
                1.5,
                theme.border,
            );
        }
        let (row_x, row_width) = self.row_bounds();
        if let Some(style) = self.cards {
            if let Some(&(_, top, height)) = self.rows.last() {
                let step = style.stack_step.clamp(0, 16);
                for (layer, opacity) in [70, 40].into_iter().take(self.stack_layers).enumerate() {
                    let inset = (layer as i32 + 1) * style.stack_inset.clamp(0, 32);
                    let mut fill = style.fill.unwrap_or(theme.surface);
                    fill[3] = ((u32::from(fill[3]) * opacity + 50) / 100) as u8;
                    crate::theme::rounded_bottom_edge(
                        pixels,
                        (
                            row_x + inset,
                            top + height + layer as i32 * step,
                            row_width - 2 * inset,
                            step,
                        ),
                        style.radius.clamp(0., 24.),
                        fill,
                    );
                }
            }
            for &(_, top, height) in self.rows.iter() {
                crate::theme::rounded(
                    pixels,
                    size,
                    (row_x, top, row_width, height),
                    style.radius.clamp(0., 24.),
                    theme.border,
                );
                crate::theme::rounded(
                    pixels,
                    size,
                    (row_x + 1, top + 1, row_width - 2, height - 2),
                    (style.radius - 1.).clamp(0., 24.),
                    style.fill.unwrap_or(theme.surface),
                );
            }
        }
        let control_y = self.control_strip.map_or(y, |top| top + 2);
        let focus = shell.island.focus.as_ref();
        if let Some(control) = focus && !matches!(control, Hit::Action(_, _))
            && let Some(rect) = self.focus_bounds(control) {
            theme.draw_focus_ring(pixels, size, rect);
        }
        let mut text = shell.typography.borrow_mut();
        if self.control_strip.is_some() {
            let clear = if shell.island.refused.is_some() {
                "Unpin to dismiss"
            } else {
                "Clear"
            };
            text.draw_weight(
                pixels,
                size,
                (row_x + 12, control_y + 6),
                clear,
                14.,
                theme.foreground,
                false,
                600,
            );
            let hidden = self.count.saturating_sub(self.rows.len());
            if self.expanded || hidden > 0 {
                let label = if self.expanded {
                    "Show Less".to_owned()
                } else if hidden == 1 {
                    "1 More Notification".to_owned()
                } else {
                    format!("{hidden} More Notifications")
                };
                let right = x + w - if self.has_pages() { 74 } else { 20 };
                text.draw_start(
                    pixels,
                    size,
                    (self.toggle_left(), control_y + 6),
                    right - 22 - self.toggle_left(),
                    &label,
                    14.,
                    theme.foreground,
                    true,
                );
                shell.icon(
                    pixels,
                    size,
                    (right - 16, control_y + 9),
                    if self.expanded {
                        "pan-up-symbolic"
                    } else {
                        "go-next-symbolic"
                    },
                    14,
                    theme.foreground,
                );
            }
        } else if self.cards.is_none() {
            let heading = if shell.island.refused.is_some() {
                "Unpin to dismiss".to_owned()
            } else {
                format!("Notifications · {}", self.count)
            };
            text.draw_weight(
                pixels,
                size,
                (x + 14, y + 6),
                &heading,
                15.,
                theme.foreground,
                false,
                600,
            );
            shell.icon(
                pixels,
                size,
                (x + w - 90, y + 10),
                if self.expanded {
                    "pan-up-symbolic"
                } else {
                    "pan-down-symbolic"
                },
                14,
                theme.foreground,
            );
        }
        if self.expanded {
            if self.start > 0 {
                shell.icon(
                    pixels,
                    size,
                    (x + w - 58, control_y + 9),
                    "go-previous-symbolic",
                    16,
                    theme.foreground,
                );
            }
            if self.start + self.rows.len() < self.total {
                shell.icon(
                    pixels,
                    size,
                    (x + w - 26, control_y + 9),
                    "go-next-symbolic",
                    16,
                    theme.foreground,
                );
            }
        }
        let (x, w) = (row_x, row_width);
        let history = shell.notifications.as_ref().unwrap().history();
        if let Some(drag) = &shell.island.drag
            && let Some(target) = drag.target
            && let Some((_, src, _)) = self.rows.iter().find(|row| row.0 == drag.id)
            && let Some((_, dest, h)) = self.rows.iter().find(|row| row.0 == target)
        {
            let line = if dest > src { dest + h - 2 } else { *dest };
            crate::theme::rounded(pixels, size, (x + 10, line, w - 20, 2), 1., theme.accent);
        }
        for &(id, top, _) in self.rows.iter() {
            let Some(b) = history.iter().find(|b| b.id == id) else {
                continue;
            };
            let (title_y, body_y, avail) = if self.cards.is_some() {
                shell.icon(
                    pixels,
                    size,
                    (x + 14, top + 8),
                    &b.icon,
                    16,
                    theme.foreground,
                );
                let source =
                    if self.control_strip.is_none() && b.pinned && shell.island.refused.is_some() {
                        "Unpin to dismiss".to_owned()
                    } else {
                        text.fit(&b.source_line(), 12., w - 132)
                    };
                text.draw(
                    pixels,
                    size,
                    (x + 36, top + 7),
                    &source,
                    12.,
                    theme.foreground,
                    false,
                );
                (top + 28, top + 49, w - 28)
            } else {
                (top + 1, top + 21, w - 116)
            };
            let grouped = self
                .groups
                .get(&id)
                .filter(|n| **n > 1)
                .map(|n| format!("{} · {n}", b.title));
            let title = text.fit(grouped.as_deref().unwrap_or(&b.title), 14., avail);
            text.draw_weight(
                pixels,
                size,
                (x + 14, title_y),
                &title,
                14.,
                theme.foreground,
                false,
                600,
            );
            for (_, rect, key, label) in self.actions.iter().filter(|(owner, _, _, _)| *owner == id)
            {
                crate::theme::rounded(
                    pixels,
                    size,
                    *rect,
                    8.,
                    if matches!(focus,Some(Hit::Action(i,k)) if *i==id && k==key) {
                        theme.accent
                    } else {
                        theme.raised
                    },
                );
                let label = text.fit(label, 13., rect.2 - 8);
                text.draw(
                    pixels,
                    size,
                    (rect.0 + rect.2 / 2, rect.1 + 4),
                    &label,
                    13.,
                    theme.foreground,
                    true,
                );
            }
            if let Some(page) = self.detail.as_ref().filter(|page| page.id == id) {
                for (i, line) in page
                    .lines
                    .iter()
                    .skip(page.start)
                    .take(page.visible)
                    .enumerate()
                {
                    text.draw(
                        pixels,
                        size,
                        (x + 14, body_y + 18 * i as i32),
                        line,
                        13.,
                        theme.foreground,
                        false,
                    );
                }
                if bar && page.lines.len() > page.visible {
                    let track = (page.visible * 18) as i32;
                    let thumb = (track * page.visible as i32 / page.lines.len() as i32).max(4);
                    let offset = (track - thumb) * page.start as i32
                        / (page.lines.len() - page.visible) as i32;
                    crate::theme::rounded(
                        pixels,
                        size,
                        (
                            x + w - if self.cards.is_some() { 8 } else { 74 },
                            body_y + offset,
                            3,
                            thumb,
                        ),
                        1.5,
                        theme.border,
                    );
                }
            } else {
                let label = text.fit(&b.body, 13., avail);
                text.draw(
                    pixels,
                    size,
                    (x + 14, body_y),
                    &label,
                    13.,
                    theme.foreground,
                    false,
                );
            }
            if shell.island.hover != Some(id)
                && !b.pinned
                && !matches!(focus,Some(Hit::Detail(i)|Hit::Pin(i)|Hit::Close(i)) if *i==id)
            {
                continue;
            }
            shell.icon(
                pixels,
                size,
                (x + w - 88, top + 12),
                if self.detail.as_ref().is_some_and(|page| page.id == id) {
                    "pan-up-symbolic"
                } else {
                    "pan-down-symbolic"
                },
                16,
                theme.foreground,
            );
            shell.icon(
                pixels,
                size,
                (x + w - 60, top + 12),
                "view-pin-symbolic",
                16,
                if b.pinned {
                    theme.accent
                } else {
                    theme.foreground
                },
            );
            shell.icon(
                pixels,
                size,
                (x + w - 28, top + 12),
                "window-close-symbolic",
                16,
                theme.foreground,
            );
        }
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;
    use crate::config::NotificationLayout::{Island as Separate, Merged};

    #[test]
    fn focus_follows_the_visible_card_group_and_control_strip() {
        let mut state = Island::default();
        let mut font = crate::typography::Typography::default();
        let mut items = VecDeque::new();
        for (id, source) in [(1, "Mail"), (2, "Files"), (3, "Mail")] {
            let mut item = Banner::default();
            item.id = id;
            item.source = source.into();
            items.push_back(item);
        }
        for placement in [Separate, Merged] {
            state.expanded = true;
            let layout = state.layout((0, 40, 360, 200), 900, &items, CardStyle::default(), placement, &mut font).unwrap();
            let controls = layout.controls();
            assert_eq!(controls.first(), Some(if placement == Separate { &Hit::Group(3) } else { &Hit::Clear }));
            let focus = |hit| layout.resolve_focus(&hit, &controls, &items);
            assert_eq!(focus(Hit::Close(1)), Some(Hit::Group(3)));
            assert_eq!(focus(Hit::Action(2, "removed".into())), Some(Hit::Detail(2)));
            assert_eq!(focus(Hit::Pin(2)), Some(Hit::Pin(2)));
            assert_eq!(focus(Hit::Close(99)), Some(Hit::Detail(3)));
        }
    }

    #[test]
    fn automatic_compaction_matches_unclipped_notification_geometry() {
        let mut state = Island::default();
        let style = CardStyle::default();
        let mut font = crate::typography::Typography::default();
        let qs = (20, 40, 360, 270);
        let mut items = VecDeque::new();
        assert!(!state.required_space(&items, style.metrics(Separate)).is_some_and(|space| qs.1 + qs.3 + space > 320));
        for (id, source) in [(1, "Mail"), (2, "Mail"), (3, "Files"), (4, "Weather")] {
            let mut item = Banner::default();
            item.id = id;
            item.source = source.into();
            items.push_back(item);
        }
        for placement in [Separate, Merged] {
            for expanded in [false, true] {
                for pins in [false, true] {
                    state.expanded = expanded;
                    items[0].pinned = pins;
                    items[2].pinned = pins;
                    for detail in [None, Some(3), Some(4)] {
                        state.detail = detail;
                        let layout = state.layout(qs, 2000, &items, style, placement, &mut font).unwrap();
                        let exact = layout.rect.1 + layout.rect.3 + 8;
                        assert!(!state.required_space(&items, style.metrics(placement)).is_some_and(|space| qs.1 + qs.3 + space > exact));
                        assert!(state.required_space(&items, style.metrics(placement)).is_some_and(|space| qs.1 + qs.3 + space > exact - 1));
                    }
                }
            }
        }
    }
}
