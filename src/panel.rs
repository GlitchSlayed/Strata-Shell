//! Logical allocations shared by panel painting, focus and pointer input.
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
