//! Logical allocations shared by panel painting, focus and pointer input.
pub(crate) mod retained;
use std::ops::Range;

pub const CLOCK_PADDING: i32 = 12;
const DOT_INSET: i32 = 16;
const ACTIVE_WIDTH: i32 = 26;
const DOT_STEP: i32 = 13;

pub struct Layout {
    pub activities: Range<i32>,
    pub clock: Range<i32>,
    pub tiling: Range<i32>,
    pub status: Range<i32>,
    visible_workspaces: usize,
}

impl Layout {
    pub fn new(
        width: i32,
        workspaces: usize,
        text_width: i32,
        status_width: i32,
        tiling: bool,
    ) -> Self {
        let status = (width - status_width).max(0)..width;
        let tiling_width = if tiling && width >= 520 { 32 } else { 0 };
        let tiling = (status.start - tiling_width).max(0)..status.start;
        let free = tiling.start;
        let first = DOT_INSET * 2 + ACTIVE_WIDTH;
        let clock_width = (text_width + 2 * CLOCK_PADDING).min((free - first).max(0));
        let clock_left = ((width - clock_width) / 2).clamp(first.min(free), free - clock_width);
        let visible_workspaces = if clock_left < first || workspaces == 0 {
            0
        } else {
            workspaces.min(1 + ((clock_left - first) / DOT_STEP) as usize)
        };
        let activities_width = if visible_workspaces == 0 {
            0
        } else {
            first + DOT_STEP * (visible_workspaces as i32 - 1)
        };
        Self {
            activities: 0..activities_width,
            clock: clock_left..clock_left + clock_width,
            tiling,
            status,
            visible_workspaces,
        }
    }

    pub fn hit(&self, x: i32) -> Option<crate::system_focus::PanelItem> {
        self.controls().find_map(|(item, bounds)| bounds.contains(&x).then_some(item))
    }

    pub fn step(&self, current: Option<crate::system_focus::PanelItem>, back: bool, overview: bool)
        -> Option<crate::system_focus::PanelItem>
    {
        use crate::system_focus::PanelItem::Dash;
        let mut order = self.controls().map(|(item, _)| item).chain(overview.then_some(Dash));
        match (current, back) {
            (None, true) => order.next_back(),
            (None, false) => order.next(),
            (Some(item), true) => order.rfind(|&i| i == item).and_then(|_| order.next_back()),
            (Some(item), false) => order.find(|&i| i == item).and_then(|_| order.next()),
        }
    }

    pub fn controls(&self) -> impl DoubleEndedIterator<Item = (crate::system_focus::PanelItem, &Range<i32>)> {
        use crate::system_focus::PanelItem::*;
        [(Activities, &self.activities), (Clock, &self.clock), (Tiling, &self.tiling), (Status, &self.status)]
            .into_iter().filter(|(_, range)| !range.is_empty())
    }

    pub fn dots(&self, count: usize, active: usize) -> impl Iterator<Item = (i32, i32, i32, bool)> {
        let visible = self.visible_workspaces;
        let start = active
            .saturating_sub(visible / 2)
            .min(count.saturating_sub(visible));
        (start..start + visible).scan(DOT_INSET, move |x, i| {
            let selected = i == active;
            let (width, height, step) = if selected {
                (ACTIVE_WIDTH, 8, ACTIVE_WIDTH + 5)
            } else {
                (6, 6, DOT_STEP)
            };
            let left = *x + i32::from(!selected);
            *x += step;
            Some((left, width, height, selected))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_hit_and_keyboard_order_skip_collapsed_targets_and_add_dash_only_in_overview() {
        use crate::system_focus::PanelItem::*;
        for width in [100, 200, 519, 520, 1279] {
            let panel = Layout::new(width, 5, 67, 124, true);
            let items: Vec<_> = panel.controls().map(|(item, _)| item).collect();
            for (i, (item, bounds)) in panel.controls().enumerate() {
                assert_eq!(panel.hit(bounds.start), Some(item));
                assert_eq!(panel.hit(bounds.end - 1), Some(item));
                assert_ne!(panel.hit(bounds.end), Some(item));
                assert_eq!(panel.step(Some(item), false, false), items.get(i + 1).copied());
                assert_eq!(panel.step(Some(item), true, false), i.checked_sub(1).map(|j| items[j]));
            }
            assert_eq!(panel.hit(-1), None);
            assert_eq!(panel.hit(width), None);
            assert_eq!(panel.step(None, true, false), Some(Status));
            assert_eq!(panel.step(None, true, true), Some(Dash));
            assert_eq!(panel.step(Some(Status), false, true), Some(Dash));
            assert_eq!(panel.step(Some(Dash), true, true), Some(Status));
            assert_eq!(panel.step(Some(Dash), true, false), None);
        }
    }

    #[test]
    fn clock_and_workspace_targets_track_content_and_stay_separate() {
        let short = Layout::new(1280, 4, 50, 100, true);
        assert_eq!(short.clock, 603..677);
        assert_eq!(short.activities, 0..97);
        assert_eq!(short.tiling.end, short.status.start);
        let long = Layout::new(520, 36, 400, 165, true);
        assert_eq!(long.clock.end, long.tiling.start);
        assert!(long.activities.end <= long.clock.start);
        let dots: Vec<_> = long.dots(36, 35).collect();
        assert!(dots.iter().any(|d| d.3));
        assert!(
            dots.iter()
                .all(|(left, width, _, _)| left + width <= long.activities.end)
        );
    }
}
