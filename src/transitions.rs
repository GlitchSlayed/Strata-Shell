//! Reuse the previous GLES overlay texture during Sanket calendar and island transitions.
mod texture;
use crate::shell::Shell;
use chrono::Datelike;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::{Logical, Physical, Rectangle};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
pub use texture::PreparedSources;
type Rect = (i32, i32, i32, i32);
#[derive(Clone, PartialEq)]
enum View {
    Calendar(chrono::NaiveDate, usize, Rows),
    Quick(bool, Tiles, Rows),
}
type Rows = Arc<[(u32, i32, i32)]>;
type DeviceRect = Rectangle<i32, Physical>;

#[derive(Clone)]
struct Tiles(Arc<crate::quick_settings::Layout>);

impl Tiles {
    fn iter(&self) -> impl Iterator<Item = Tile> + '_ {
        self.0
            .tile_ids
            .iter()
            .zip(&self.0.tiles)
            .map(|(&id, &rect)| Tile {
                id,
                rect,
                menu: self.0.tile_menu(id).is_some(),
            })
    }
}

impl PartialEq for Tiles {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.iter().eq(other.iter())
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Tile {
    id: usize,
    rect: Rect,
    menu: bool,
}

fn rectangle((x, y, w, h): Rect) -> Rectangle<i32, Logical> {
    Rectangle::new((x, y).into(), (w, h).into())
}

fn coords(r: Rectangle<i32, Logical>) -> Rect {
    (r.loc.x, r.loc.y, r.size.w, r.size.h)
}

#[derive(Clone)]
enum Motion {
    Month(i32, i32),
    Clocks(Rect, i32),
    Dismiss(Rect),
    Compact(Arc<[DeviceRect]>),
    Fade,
}
pub const CLOCK_PAGE_SECONDS: f32 = 0.280;

impl Motion {
    fn duration(&self) -> f32 {
        match self {
            Self::Clocks(..) => CLOCK_PAGE_SECONDS,
            Self::Month(..) => 0.410,
            Self::Dismiss(_) => 0.240,
            Self::Compact(_) => 0.480,
            _ => 0.280,
        }
    }
}
fn chrome_damage(bounds: Rect, tiles: &Tiles, scale: f64) -> Arc<[DeviceRect]> {
    let (left, top, _, _) = crate::output_scale::rect(bounds, scale);
    rectangle(bounds)
        .subtract_rects(tiles.iter().map(|tile| rectangle(tile.rect)))
        .into_iter()
        .filter_map(|part| {
            // Quantize absolute edges before converting to destination-relative damage.
            let (x, y, w, h) = crate::output_scale::rect(coords(part), scale);
            (w > 0 && h > 0).then(|| DeviceRect::new((x - left, y - top).into(), (w, h).into()))
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Outgoing(&'a MemoryRenderBuffer),
    Incoming(&'a MemoryRenderBuffer),
}

impl<'a> Source<'a> {
    fn buffer(self) -> &'a MemoryRenderBuffer {
        match self {
            Self::Outgoing(buffer) | Self::Incoming(buffer) => buffer,
        }
    }

    fn index(self) -> usize {
        usize::from(matches!(self, Self::Incoming(_)))
    }
}

pub struct Layer<'a> {
    source: Source<'a>,
    pub src: Rect,
    pub dest: Rect,
    pub clip: Option<Rect>,
    pub alpha: f32,
    pub damage: Option<Arc<[DeviceRect]>>,
}

/// Solid and texture draw submissions and destination rectangles issued for shell transitions.
#[derive(Default)]
pub struct DrawCounts {
    pub calls: usize,
    pub regions: usize,
    pub sources: usize,
    pub textured_layers: usize,
}

#[derive(Default)]
pub struct Frame<'a> {
    pub layers: Vec<Layer<'a>>,
    pub clear: Vec<Rect>,
    pub quick: bool,
}
#[derive(Clone)]
struct Snapshot {
    view: View,
    buffer: MemoryRenderBuffer,
    rect: Rect,
    size: (i32, i32),
    scale: f64,
}
#[derive(Default, Clone)]
pub struct Transitions {
    previous: Option<Snapshot>,
    outgoing: Option<(Snapshot, Instant, Motion)>,
}
impl Transitions {
    pub fn update(
        &mut self,
        shell: &Shell,
        size: (i32, i32),
        scale: f64,
        buffer: &MemoryRenderBuffer,
    ) {
        if !shell.animations_enabled
            || shell.run_dialog.is_some()
            || shell.switcher.is_some()
            || shell.window_menu.is_some()
            || shell.power_menu.is_some()
        {
            *self = Self::default();
            return;
        }
        self.expire(shell.config.animation_speed);
        let island = shell.island_layout(size);
        let rows = island.as_ref().map(|l| l.rows.clone()).unwrap_or_default();
        let (view, mut rect) = if shell.calendar_open {
            (
                View::Calendar(
                    shell.calendar_date.with_day(1).unwrap(),
                    shell.clock_page,
                    rows,
                ),
                shell.calendar_rect(size.0, size.1),
            )
        } else if shell.quick_open {
            let l = shell.quick_layout(size);
            let bounds = l.bounds;
            (View::Quick(l.compact, Tiles(l), rows), bounds)
        } else {
            *self = Self::default();
            return;
        };
        if let Some(l) = island {
            rect.3 = rect.3.max(l.rect.1 + l.rect.3 - rect.1);
        }
        rect.2 = rect.2.min(size.0 - rect.0);
        rect.3 = rect.3.min(size.1 - rect.1);
        let before = self.previous.replace(Snapshot {
            view,
            rect,
            size,
            scale,
            buffer: buffer.clone(),
        });
        if let Some(prev) = before {
            let now = &self.previous.as_ref().unwrap().view;
            if std::mem::discriminant(now) != std::mem::discriminant(&prev.view)
                || size != prev.size
                || scale != prev.scale
            {
                self.outgoing = None;
            } else if *now != prev.view && prev.rect.2 > 0 && prev.rect.3 > 0 {
                let motion = match (&prev.view, now) {
                    (View::Calendar(m, _, _), View::Calendar(n, _, _)) if m != n => Motion::Month(
                        if (n > m) != shell.calendar_preferences.layout.rtl {
                            1
                        } else {
                            -1
                        },
                        shell.month_offset(size.0),
                    ),
                    (View::Calendar(_, a, _), View::Calendar(_, b, _)) if a != b => {
                        let (cx, cy, rows, step) = shell.clock_layout(size);
                        Motion::Clocks(
                            (
                                cx,
                                cy + 32,
                                shell.clock_width(size).max(1),
                                rows as i32 * step,
                            ),
                            if (b > a) != shell.calendar_preferences.layout.rtl {
                                1
                            } else {
                                -1
                            },
                        )
                    }
                    (View::Quick(a, tiles, _), View::Quick(b, _, _)) if a != b => {
                        Motion::Compact(chrome_damage(prev.rect, tiles, scale))
                    }
                    (View::Quick(_, _, old), View::Quick(_, _, _)) => {
                        let history = shell.notifications.as_ref().map(|s| s.history());
                        old.iter()
                            .find(|(id, _, _)| {
                                history
                                    .as_ref()
                                    .is_some_and(|h| !h.iter().any(|b| b.id == *id && b.allowed()))
                            })
                            .map_or(Motion::Fade, |(_, y, h)| {
                                Motion::Dismiss((prev.rect.0, *y, prev.rect.2, *h))
                            })
                    }
                    _ => Motion::Fade,
                };
                let mut start = Instant::now();
                if matches!(motion, Motion::Compact(_))
                    && let Some((_, last, Motion::Compact(_))) = self.outgoing.as_ref()
                {
                    let speed = shell.config.animation_speed;
                    if speed > 0. {
                        let fraction = last.elapsed().as_secs_f32() * speed / motion.duration();
                        let offset = reverse_compact_fraction(fraction) * motion.duration() / speed;
                        start = start
                            .checked_sub(Duration::from_secs_f32(offset))
                            .unwrap_or(start);
                    }
                }
                self.outgoing = Some((prev, start, motion));
            }
        }
    }
    pub fn active(&self) -> bool {
        self.outgoing.is_some()
    }
    fn expire(&mut self, speed: f32) {
        if self
            .outgoing
            .as_ref()
            .is_some_and(|(_, t, m)| t.elapsed().as_secs_f32() * speed >= m.duration())
        {
            self.outgoing = None;
        }
    }
    pub fn frame(&mut self, speed: f32) -> Frame<'_> {
        let mut frame = Frame::default();
        self.expire(speed);
        let Some((old, t, motion)) = self.outgoing.as_ref() else {
            return frame;
        };
        let Some(new) = &self.previous else {
            return frame;
        };
        let time = t.elapsed().as_secs_f32() * speed;
        let fraction = (time / motion.duration()).clamp(0., 1.);
        // Crop a translated slice back to its own viewport before sampling.
        let mut layer = |source, rect: Rect, shift: i32, alpha: f32| {
            let (x, y, w, h) = rect;
            let left = x.max(x + shift);
            let right = (x + w).min(x + w + shift);
            if right > left && h > 0 && alpha > 0. {
                frame.layers.push(Layer {
                    source,
                    src: (left - shift, y, right - left, h),
                    dest: (left, y, right - left, h),
                    clip: None,
                    damage: None,
                    alpha,
                });
            }
        };
        let (x, y, w, h) = new.rect;
        match *motion {
            Motion::Month(direction, offset) => {
                let x = x + offset;
                let w = w.min(392);
                let inset = crate::calendar::MonthHeader::new(w).button_width;
                let header = (x + inset, y + 53, w - 2 * inset, 34);
                if header.2 > 0 && header.1 + 34 <= y + h {
                    frame.clear.push(header);
                    layer(
                        Source::Incoming(&new.buffer),
                        header,
                        0,
                        1. - (1. - (time / 0.320).min(1.)).powi(4),
                    );
                }
                for row in 0..6 {
                    let top = y + 126 + 34 * row;
                    let area = (x + 12, top, 362.min(w - 24), 34.min(y + h - top));
                    if area.2 <= 0 || area.3 <= 0 {
                        continue;
                    }
                    let fade = (1. - ((time - row as f32 * 0.018) / 0.320).clamp(0., 1.)).powi(4);
                    frame.clear.push(area);
                    layer(
                        Source::Incoming(&new.buffer),
                        area,
                        (28. * direction as f32 * fade).round() as i32,
                        1. - fade,
                    );
                }
            }
            Motion::Clocks(area, direction) => {
                let remaining = 2f32.powf(-10. * fraction);
                let dx = area.2 as f32 * 0.35 * direction as f32;
                frame.clear.push(area);
                layer(
                    Source::Outgoing(&old.buffer),
                    area,
                    (-dx * (1. - remaining)).round() as i32,
                    remaining,
                );
                layer(
                    Source::Incoming(&new.buffer),
                    area,
                    (dx * remaining).round() as i32,
                    1. - remaining,
                );
            }
            Motion::Dismiss(area) => {
                let remaining = (1. - fraction).powi(3);
                layer(
                    Source::Outgoing(&old.buffer),
                    area,
                    (area.2 as f32 * 0.65 * (1. - remaining)).round() as i32,
                    remaining,
                );
            }
            Motion::Compact(ref chrome) => frame.compact(old, new, chrome, time, fraction),
            Motion::Fade => layer(
                Source::Outgoing(&old.buffer),
                old.rect,
                0,
                2f32.powf(-10. * fraction),
            ),
        }
        frame
    }
}

impl<'a> Frame<'a> {
    /// Conservative output-pixel bounds of clear fills and texture draws at this pose.
    pub fn footprint(&self, scale: f64, output: DeviceRect) -> Option<DeviceRect> {
        let bounds = self
            .clear
            .iter()
            .copied()
            .chain(self.layers.iter().map(|layer| layer.dest))
            .map(rectangle)
            .filter(|r| !r.is_empty())
            .reduce(Rectangle::merge)?;
        let (x, y, w, h) = crate::output_scale::rect(coords(bounds), scale);
        DeviceRect::new((x, y).into(), (w, h).into())
            .intersection(output)
            .filter(|area| !area.is_empty())
    }

    pub fn clear_regions(
        &self,
        scale: f64,
        output: DeviceRect,
    ) -> smithay::backend::renderer::utils::DamageSet<i32, Physical> {
        self.clear
            .iter()
            .filter_map(|&area| {
                let (x, y, w, h) = crate::output_scale::rect(area, scale);
                DeviceRect::new((x, y).into(), (w, h).into()).intersection(output)
            })
            .collect()
    }

    fn patch(&mut self, source: Source<'a>, src: Rect, dest: Rect, alpha: f32, clip: Option<Rect>) {
        if src.2 > 0 && src.3 > 0 && dest.2 > 0 && dest.3 > 0 && alpha > 0. {
            self.layers.push(Layer {
                source,
                src,
                dest,
                alpha,
                clip,
                damage: None,
            });
        }
    }

    fn compact(
        &mut self,
        old: &'a Snapshot,
        new: &'a Snapshot,
        chrome: &Arc<[DeviceRect]>,
        time: f32,
        fraction: f32,
    ) {
        let (View::Quick(_, before, _), View::Quick(compact, after, _)) = (&old.view, &new.view)
        else {
            return;
        };
        let remain = (1. - fraction).powi(4);
        let bounds = rectangle((0, 0, new.size.0, new.size.1));
        // On short outputs some tile textures are cropped by the screen edge.
        if before
            .iter()
            .chain(after.iter())
            .any(|t| !bounds.contains_rect(rectangle(t.rect)) || t.rect.2 < 40)
        {
            self.patch(
                Source::Outgoing(&old.buffer),
                old.rect,
                old.rect,
                remain,
                None,
            );
            return;
        }
        self.quick = true;
        self.clear.extend(after.iter().map(|t| t.rect));
        // Fade the old popup chrome independently of its moving tiles.
        if !chrome.is_empty() && remain > 0. {
            self.layers.push(Layer {
                source: Source::Outgoing(&old.buffer),
                src: old.rect,
                dest: old.rect,
                clip: None,
                alpha: remain,
                damage: Some(Arc::clone(chrome)),
            });
        }
        let x = old.rect.0;
        for tile in before.iter() {
            self.patch(
                Source::Outgoing(&old.buffer),
                (x + 3, tile.rect.1 + tile.rect.3 / 2, 1, 1),
                tile.rect,
                remain,
                None,
            );
            if !after.iter().any(|t| t.id == tile.id) {
                self.patch(
                    Source::Outgoing(&old.buffer),
                    tile.rect,
                    tile.rect,
                    (1. - time / 0.200).max(0.),
                    None,
                );
            }
        }
        for tile in after.iter() {
            let Some(previous) = before.iter().find(|t| t.id == tile.id) else {
                self.patch(
                    Source::Incoming(&new.buffer),
                    tile.rect,
                    tile.rect,
                    1. - remain,
                    None,
                );
                continue;
            };
            let interpolate = |a, b| (a as f32 * remain + b as f32 * (1. - remain)).round() as i32;
            let (a, b, c, d) = previous.rect;
            let (e, f, g, h) = tile.rect;
            let rect = (
                interpolate(a, e),
                interpolate(b, f),
                interpolate(c, g),
                interpolate(d, h),
            );
            let (full, texture) = if *compact {
                (previous, Source::Outgoing(&old.buffer))
            } else {
                (tile, Source::Incoming(&new.buffer))
            };
            let (fx, fy, fw, fh) = full.rect;
            let (tx, ty, tw, th) = rect;
            let clip = Some(rect);
            self.patch(texture, (fx + fw / 2, fy + 3, 1, 1), rect, 1., clip);
            let circle = if *compact { 1. - remain } else { remain };
            let icon_w = (16. + 2. * circle).round() as i32;
            let icon_left =
                (15. * (1. - circle) + ((tw - icon_w) / 2) as f32 * circle).round() as i32;
            self.patch(
                texture,
                (fx + 15, fy + (fh - 16) / 2, 16, 16),
                (tx + icon_left, ty + (th - icon_w) / 2, icon_w, icon_w),
                1.,
                clip,
            );
            let labels = if *compact {
                (1. - time / 0.150).max(0.).powi(4)
            } else {
                let t = ((time - 0.070) / 0.260).clamp(0., 1.);
                if t < 0.5 {
                    2. * t * t
                } else {
                    1. - 2. * (1. - t).powi(2)
                }
            };
            let menu = if full.menu { 34 } else { 0 };
            let text_w = (fw - 40 - menu).min(tw - icon_left - 25 - menu).max(0);
            self.patch(
                texture,
                (fx + 40, fy + 3, text_w, fh - 6),
                (tx + icon_left + 25, ty + (th - fh) / 2 + 3, text_w, fh - 6),
                labels,
                clip,
            );
            if full.menu {
                self.patch(
                    texture,
                    (fx + fw - 34, fy + 6, 32, fh - 12),
                    (tx + tw - 34, ty + (th - fh) / 2 + 6, 32, fh - 12),
                    labels,
                    clip,
                );
            }
        }
    }
}

// Reversing an ease-out quart starts at the same on-screen position.
fn reverse_compact_fraction(fraction: f32) -> f32 {
    1. - (1. - (1. - fraction.clamp(0., 1.)).powi(4)).sqrt().sqrt()
}

#[cfg(test)]
mod tests;
