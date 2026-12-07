//! Native move-grab and keyboard integration for Tiling Shell layouts.
use crate::{
    Smallvil,
    tiling_layout::{Area, Modifier, Tile},
};
use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    utils::{IsAlive, Logical, Point},
};
type Position = Point<i32, Logical>;
#[derive(Clone, Default, PartialEq)]
pub struct Preview {
    pub zones: Vec<Area>,
    pub selected: Option<Area>,
    pub mini: Vec<(usize, Area)>,
    pub snap_layout: Option<usize>,
    pub maximize: bool,
    pub span_anchor: Option<Area>,
}
impl Smallvil {
    pub fn drag_tiling(&mut self, p: Position, secondary: bool) {
        let mut next = Preview::default();
        let Some(area) = self.output_for_rect(Area::new(p, (0, 0).into())).and_then(|o| self.space.output_geometry(o)).map(crate::window_outputs::work_area) else { return };
        let opts = &self.shell.config.tiling;
        let mods = self.seat.get_keyboard().unwrap().modifier_state();
        let mask = u8::from(mods.ctrl)
            | u8::from(mods.alt) * 2
            | u8::from(mods.logo) * 8
            | u8::from(secondary) * 16;
        let layout = &opts.layouts[opts.index(self.shell.workspace)];
        if opts.enabled
            && opts.activation.active(mask)
            && (opts.deactivation == Modifier::None || !opts.deactivation.active(mask))
        {
            for tile in &layout.tiles {
                let r = tile.area(area, opts.inner, opts.outer);
                next.zones.push(r);
                if tile.area(area, 0, 0).contains(p) {
                    next.selected = Some(r);
                }
            }
            if opts.span && opts.span_key.active(mask) {
                next.span_anchor = self
                    .shell
                    .tiling_preview
                    .span_anchor
                    .or(self.shell.tiling_preview.selected)
                    .or(next.selected);
                if let (Some(anchor), Some(r)) = (next.span_anchor, next.selected) {
                    next.selected = Some(anchor.merge(r));
                }
            }
        } else if opts.snap && p.y <= area.loc.y + opts.threshold {
            let count = opts.layouts.len() as i32;
            let width = ((area.size.w - 16) / count).clamp(1, 96);
            for (id, layout) in opts.layouts.iter().enumerate() {
                let mini = Area::new(
                    (
                        area.loc.x + (area.size.w - width * count) / 2 + id as i32 * width,
                        area.loc.y,
                    )
                        .into(),
                    (width, opts.threshold.max(16)).into(),
                );
                for tile in &layout.tiles {
                    let r = tile.area(mini, 3, 3);
                    next.mini.push((id, r));
                    if tile.area(mini, 0, 0).contains(p) {
                        next.selected = Some(tile.area(area, opts.inner, opts.outer));
                        next.snap_layout = Some(id);
                    }
                }
            }
        }
        if next.selected.is_none() && next.zones.is_empty() && opts.edges {
            let x = p.x - area.loc.x;
            let y = p.y - area.loc.y;
            let top = y < 8;
            let bottom = y >= area.size.h - opts.edge_offset;
            let left =
                x < opts.edge_offset || (top || bottom) && x < area.size.w * opts.quarter / 100;
            let right = x >= area.size.w - opts.edge_offset
                || (top || bottom) && x >= area.size.w * (100 - opts.quarter) / 100;
            if left || right || top {
                let corner_top = (left || right) && y < area.size.h * opts.quarter / 100;
                let corner_bottom =
                    (left || right) && y >= area.size.h * (100 - opts.quarter) / 100;
                let tile = Tile {
                    x: if right { 0.5 } else { 0. },
                    y: if corner_bottom { 0.5 } else { 0. },
                    width: if left || right { 0.5 } else { 1. },
                    height: if corner_top || corner_bottom { 0.5 } else { 1. },
                    groups: vec![],
                };
                next.maximize = top && !left && !right && opts.top_maximize;
                next.selected = Some(if next.maximize {
                    area
                } else {
                    let column = layout
                        .tiles
                        .iter()
                        .filter(|t| left && t.x < 0.001 || right && t.x + t.width > 0.999);
                    let zone = match opts.edge_mode {
                        crate::tiling_layout::EdgeMode::Default => None,
                        _ if !left && !right => None,
                        crate::tiling_layout::EdgeMode::Adaptive
                            if !corner_top && !corner_bottom =>
                        {
                            column
                                .map(|t| t.area(area, opts.inner, opts.outer))
                                .reduce(Area::merge)
                        }
                        _ => {
                            let y = if corner_top {
                                0.
                            } else if corner_bottom {
                                0.999999
                            } else {
                                (y as f64 / area.size.h as f64).clamp(0., 0.999999)
                            };
                            column
                                .filter(|t| t.y <= y && t.y + t.height > y)
                                .map(|t| t.area(area, opts.inner, opts.outer))
                                .next()
                        }
                    };
                    zone.unwrap_or_else(|| tile.area(area, opts.inner, opts.outer))
                });
            }
        }
        if self.shell.tiling_preview != next {
            self.shell.tiling_preview = next;
        }
    }
    pub fn finish_tiling(&mut self, w: &Window, original: Position) {
        let preview = std::mem::take(&mut self.shell.tiling_preview);
        self.shell.invalidate_overlay();
        if let Some(r) = preview.selected {
            if let Some(id) = preview
                .snap_layout
                .filter(|_| self.shell.config.tiling.snap_sync)
            {
                self.select_layout(id);
            }
            if preview.maximize {
                self.size_window(w.clone(), "maximize");
            } else {
                if !self.place_tile(w, r, original) { return; }
                let o = &self.shell.config.tiling;
                let suggest = if preview.snap_layout.is_some() {
                    o.suggest_snap
                } else if !preview.zones.is_empty() {
                    o.suggest_layout
                } else {
                    o.suggest_edges
                };
                if suggest {
                    self.suggest_tile(w,
                        preview
                            .snap_layout
                            .unwrap_or_else(|| o.index(self.shell.workspace)),
                    );
                }
            }
        }
    }
    pub fn suggest_tile(&mut self, window: &Window, layout: usize) {
        let Some(area) = self.window_work_area(window) else { return };
        let o = &self.shell.config.tiling;
        let Some(layout_data) = o.layouts.get(layout) else {
            return;
        };
        let vacancy = layout_data
            .tiles
            .iter()
            .map(|t| t.area(area, o.inner, o.outer))
            .find(|r| {
                !self
                    .space
                    .elements()
                    .any(|w| self.tiled.get(w).is_some_and(|other| r.overlaps(*other)))
            });
        if let Some(target) = vacancy {
            self.step_switch("tile-suggestions", 0);
            if let Some(s) = &mut self.shell.switcher {
                s.suggestion = Some((layout, target));
            }
        }
    }
    pub fn layout_chooser_key(&mut self, key: u32, shift: bool) {
        use smithay::input::keyboard::keysyms;
        let Some(index) = self.shell.layout_chooser else { return; };
        let count = self.shell.config.tiling.layouts.len();
        let last = count.saturating_sub(1);
        let i = index.min(last);
        let columns = crate::tiling_layout::CHOOSER_COLUMNS;
        let row = i / columns;
        self.shell.layout_chooser = match key {
            keysyms::KEY_Escape => None,
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => {
                if count > 0 { self.select_layout(i); }
                None
            }
            keysyms::KEY_Home => Some(0),
            keysyms::KEY_End => Some(last),
            keysyms::KEY_Left => Some(i.saturating_sub(1).max(row * columns)),
            keysyms::KEY_Right => Some((i + 1).min(last).min((row + 1) * columns - 1)),
            keysyms::KEY_Up => Some(i.checked_sub(columns).unwrap_or(i)),
            keysyms::KEY_Down => Some(if row < last / columns { (i + columns).min(last) } else { i }),
            keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab if count > 0 => {
                Some(if shift || key == keysyms::KEY_ISO_Left_Tab { (i + last) % count } else { (i + 1) % count })
            }
            _ => return,
        };
        self.shell.invalidate_overlay();
    }

    pub fn select_layout(&mut self, id: usize) {
        let mut config = self.shell.config.clone();
        if config.tiling.sync_workspaces {
            config.tiling.selected = id
        } else {
            config.tiling.per_workspace.insert(self.shell.workspace, id);
        }
        match config.save_changes(&self.shell.config) {
            Ok(merged) => {
                self.shell.config = merged;
                self.shell.invalidate_overlay();
            }
            Err(e) => eprintln!("Tiling layout: {e}"),
        };
    }
    pub(crate) fn place_tile(&mut self, w: &Window, r: Area, original: Position) -> bool {
        let Some(top) = w.toplevel() else { return false };
        let limits = crate::window_constraints::SizeLimits::current(top);
        if !limits.can_resize_to(r.size) { return false; }
        if !self.shell.restore_geometry.iter().any(|(o, _)| o == w) {
            self.shell
                .restore_geometry
                .push((w.clone(), Area::new(original, w.geometry().size)));
        }
        self.tiled.retain(|window, _| window.alive());
        self.tiled.insert(w.clone(), r);
        top.with_pending_state(|s| {
            s.states.unset(State::Maximized);
            s.size = Some(r.size);
        });
        if top.is_initial_configure_sent() {
            top.send_pending_configure();
        }
        self.space.relocate_element(w, r.loc);
        true
    }
    pub fn detach_tile(&mut self, w: &Window, start: Position) -> Option<Position> {
        let previous = self.tiled.remove(w)?;
        let i = self
            .shell
            .restore_geometry
            .iter()
            .position(|(window, _)| window == w)?;
        let saved = self.shell.restore_geometry.swap_remove(i).1;
        if !self.shell.config.tiling.restore {
            return None;
        }
        let top = w.toplevel()?;
        let size = crate::window_constraints::SizeLimits::current(top).restore(saved.size);
        top.with_pending_state(|s| s.size = size);
        top.send_pending_configure();
        let size = size?;
        let anchor = |value: i32, origin: i32, len: i32, restored: i32| {
            ((value - origin) as f64 / len.max(1) as f64).clamp(0., 1.) * restored as f64
        };
        let loc = (
            start.x - anchor(start.x, previous.loc.x, previous.size.w, size.w).round() as i32,
            start.y - anchor(start.y, previous.loc.y, previous.size.h, size.h).round() as i32,
        )
            .into();
        Some(loc)
    }
    pub fn resize_tiles(&mut self, w: &Window, next: Area) {
        let Some(entry) = self.tiled.get_mut(w) else {
            return;
        };
        let prev = std::mem::replace(entry, next);
        if !self.shell.config.tiling.resize_together {
            return;
        }
        let gap = self.shell.config.tiling.inner;
        let neighbors: Vec<_> = self
            .space
            .elements()
            .filter(|win| *win != w)
            .filter_map(|win| Some((win.clone(), *self.tiled.get(win)?)))
            .collect();
        for (win, mut rect) in neighbors {
            let old = rect;
            let right = |r: Area| r.loc.x + r.size.w;
            let bottom = |r: Area| r.loc.y + r.size.h;
            if rect.loc.y < bottom(prev) && prev.loc.y < bottom(rect) {
                if (rect.loc.x - right(prev) - gap).abs() <= 1 {
                    let d = right(next) - right(prev);
                    rect.loc.x += d;
                    rect.size.w -= d;
                } else if (prev.loc.x - right(rect) - gap).abs() <= 1 {
                    rect.size.w += next.loc.x - prev.loc.x;
                }
            }
            if rect.loc.x < right(prev) && prev.loc.x < right(rect) {
                if (rect.loc.y - bottom(prev) - gap).abs() <= 1 {
                    let d = bottom(next) - bottom(prev);
                    rect.loc.y += d;
                    rect.size.h -= d;
                } else if (prev.loc.y - bottom(rect) - gap).abs() <= 1 {
                    rect.size.h += next.loc.y - prev.loc.y;
                }
            }
            if rect != old && rect.size.w > 0 && rect.size.h > 0 {
                self.place_tile(&win, rect, old.loc);
            }
        }
    }
    pub fn autotile(&mut self, w: &Window) {
        if !self.shell.config.tiling.auto_tile || w.toplevel().is_some_and(|t| t.parent().is_some())
        {
            return;
        }
        let Some(area) = self.window_work_area(w) else { return };
        let opts = &self.shell.config.tiling;
        let target = opts.layouts[opts.index(self.shell.workspace)]
            .tiles
            .iter()
            .map(|t| t.area(area, opts.inner, opts.outer))
            .find(|r| {
                !self
                    .space
                    .elements()
                    .any(|other| other != w && self.tiled.get(other) == Some(r))
            });
        if let Some(r) = target
            && let Some(origin) = self.space.element_location(w)
        {
            self.place_tile(w, r, origin);
        }
    }
    pub fn tiling_action(&mut self, id: &str) {
        if id == "highlight-current-window" {
            self.highlight_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(700));
            return;
        }
        let opts = &self.shell.config.tiling;

        let index = opts.index(self.shell.workspace);
        if id.starts_with("cycle-layouts") {
            let n = opts.layouts.len();
            self.select_layout((index + if id.ends_with("backward") { n - 1 } else { 1 }) % n);
            return;
        }
        if id == "untile-all-windows" {
            let windows: Vec<_> = self
                .space
                .elements()
                .filter(|w| self.tiled.contains_key(w))
                .cloned()
                .collect();
            for w in windows {
                self.size_window(w, "unmaximize");
            }
            return;
        }
        let Some(w) = self.active_window().cloned() else {
            return;
        };
        let Some(loc) = self.space.element_location(&w) else {
            return;
        };
        let Some(area) = self.window_work_area(&w) else { return };
        if id == "untile-window" {
            self.size_window(w, "unmaximize");
            return;
        }
        let current = self
            .tiled
            .get(&w)
            .copied()
            .unwrap_or(Area::new(loc, w.geometry().size));
        let center = |r: Area| (r.loc.x + r.size.w / 2, r.loc.y + r.size.h / 2);
        let (cx, cy) = center(current);
        let direction = |r: Area| {
            let (x, y) = center(r);
            let (dx, dy) = (i64::from(x - cx), i64::from(y - cy));
            let (a, b) = if id.ends_with("left") {
                (-dx, dy)
            } else if id.ends_with("right") {
                (dx, dy)
            } else if id.ends_with("up") {
                (-dy, dx)
            } else {
                (dy, dx)
            };
            (a, b.abs())
        };
        if id.starts_with("focus-window-") {
            let windows: Vec<_> = self
                .space
                .elements()
                .filter(|win| *win != &w && (!opts.focus_tiled || self.tiled.contains_key(*win)))
                .collect();
            let dest = if id.ends_with("next") || id.ends_with("prev") {
                if id.ends_with("next") {
                    windows.first()
                } else {
                    windows.last()
                }
                .copied()
            } else {
                let scored: Vec<_> = windows
                    .iter()
                    .filter_map(|&win| {
                        Some((
                            direction(Area::new(
                                self.space.element_location(win)?,
                                win.geometry().size,
                            )),
                            win,
                        ))
                    })
                    .collect();
                scored
                    .iter()
                    .filter(|((a, _), _)| *a > 0)
                    .min_by_key(|((a, b), _)| a * a + b * b * 2)
                    .or_else(|| {
                        opts.wrap_focus
                            .then(|| scored.iter().min_by_key(|((a, b), _)| (*a, *b)))
                            .flatten()
                    })
                    .map(|(_, win)| *win)
            }
            .cloned();
            if let Some(win) = dest {
                self.space.raise_element(&win, true);
                self.focus_window(Some(win));
            }
            return;
        }
        let tiles: Vec<_> = opts.layouts[index]
            .tiles
            .iter()
            .map(|t| t.area(area, opts.inner, opts.outer))
            .collect();
        let target = if id == "span-window-all-tiles" {
            tiles.into_iter().reduce(Area::merge)
        } else if id == "move-window-center" {
            Some(Area::new(
                (
                    area.loc.x + (area.size.w - current.size.w) / 2,
                    area.loc.y + (area.size.h - current.size.h) / 2,
                )
                    .into(),
                current.size,
            ))
        } else {
            tiles
                .into_iter()
                .filter_map(|r| {
                    let (a, b) = direction(r);
                    (a > 0).then_some((a * a + b * b * 2, r))
                })
                .min_by_key(|(score, _)| *score)
                .map(|(_, r)| {
                    if id.starts_with("span-") {
                        current.merge(r)
                    } else {
                        r
                    }
                })
        };
        if let Some(r) = target {
            self.place_tile(&w, r, loc);
        }
    }
}
