//! Vertical allocations shared by overview paint, input, accessibility and animations.
use std::ops::Range;

pub type Bounds = (i32, i32, i32, i32);

/// An actual adjacent workspace. Keep its complete logical rectangle so cropping
/// at the output edge cannot rescale either the wallpaper or its client stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspacePeek {
    pub index: usize,
    pub bounds: Bounds,
}

impl WorkspacePeek {
    pub fn contains(self, point: (i32, i32), radius: f32) -> bool {
        let (x, y, w, h) = self.bounds;
        if !(x..x + w).contains(&point.0) || !(y..y + h).contains(&point.1) {
            return false;
        }
        let r = radius.clamp(0., w.min(h) as f32 / 2.);
        let dx = (point.0 as f32 + 0.5 - (x as f32 + w as f32 / 2.)).abs();
        let dy = (point.1 as f32 + 0.5 - (y as f32 + h as f32 / 2.)).abs();
        (dx - w as f32 / 2. + r)
            .max(0.)
            .hypot((dy - h as f32 / 2. + r).max(0.))
            <= r
    }
}

pub struct OverviewLayout {
    pub search: Range<i32>,
    pub dock: Range<i32>,
    pub workspace: Range<i32>,
    pub grid: Range<i32>,
    pub workspace_indicator: i32,
    pub grid_indicator: i32,
    pub results: Range<i32>,
}

impl OverviewLayout {
    pub fn new(height: i32) -> Self {
        // Preserve the regular layout from 480 logical pixels up. On shorter outputs
        // compress the chrome around the fixed panel and keep the entry legible.
        let unit = (height.saturating_sub(32) as f64 / 448.).clamp(0., 1.);
        let gap = |normal: i32| (normal as f64 * unit).round() as i32;
        let search_top = 32 + gap(32);
        let search = search_top..search_top + gap(44).max(24);
        let dock_bottom = height - gap(16);
        let dock = dock_bottom - gap(80).max(28)..dock_bottom;
        let workspace_indicator = dock.start - gap(24).max(14);
        let grid_indicator = dock.start - gap(29).max(16);
        let workspace_top = (32 + gap(108)).max(search.end + 4);
        let workspace_bottom = workspace_indicator - gap(34).max(14);
        let grid_top = (32 + gap(96)).max(search.end + 3);
        let grid_bottom = grid_indicator - gap(27).max(13);
        let results = workspace_top..dock.start - gap(64);
        Self {
            search, dock, workspace: workspace_top..workspace_bottom, grid: grid_top..grid_bottom,
            workspace_indicator, grid_indicator, results,
        }
    }

    /// Return only the immediate neighbors, in physical left-to-right order.
    /// The spare dynamic workspace is a real page; do not wrap at either end.
    pub fn peeks(
        &self,
        size: (i32, i32),
        current: usize,
        count: usize,
        rtl: bool,
    ) -> [Option<WorkspacePeek>; 2] {
        let (width, height) = size;
        let (x, y, w, h) = self.preview(width, height);
        let margin = x.min(width - x - w);
        if count < 2 || current >= count || w < 16 || h < 16 || margin < 12 {
            return [None; 2];
        }
        let inset = (h / 34).max(1);
        let ph = h - 2 * inset;
        let pw = (w as f64 * ph as f64 / h as f64).round() as i32;
        let visible = (width / 12).max(24).min(margin - 8).min(pw / 3);
        let previous = current.checked_sub(1);
        let next = (current + 1 < count).then_some(current + 1);
        let (left, right) = if rtl {
            (next, previous)
        } else {
            (previous, next)
        };
        [
            left.map(|index| WorkspacePeek {
                index,
                bounds: (visible - pw, y + inset, pw, ph),
            }),
            right.map(|index| WorkspacePeek {
                index,
                bounds: (width - visible, y + inset, pw, ph),
            }),
        ]
    }

    pub fn preview(&self, width: i32, height: i32) -> (i32, i32, i32, i32) {
        let scale = ((width - 96).max(0) as f64 / width.max(1) as f64)
            .min((self.workspace.end - self.workspace.start).max(0) as f64 / height.max(1) as f64)
            .min(0.82);
        let w = (width as f64 * scale).round() as i32;
        let h = (height as f64 * scale).round() as i32;
        ((width - w) / 2, self.workspace.start, w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbors_follow_workspace_membership_and_direction_without_wrapping() {
        let layout = OverviewLayout::new(800);
        let pages = |i, n, rtl| {
            layout
                .peeks((1280, 800), i, n, rtl)
                .map(|p| p.map(|p| p.index))
        };
        assert_eq!(pages(0, 1, false), [None, None]);
        assert_eq!(pages(0, 2, false), [None, Some(1)]);
        assert_eq!(pages(1, 3, false), [Some(0), Some(2)]);
        assert_eq!(pages(1, 3, true), [Some(2), Some(0)]);
        assert_eq!(pages(2, 3, false), [Some(1), None]);
        assert_eq!(pages(2, 2, false), [None, None]);
    }

    #[test]
    fn clipped_pages_have_real_rounded_hit_areas_and_clear_the_controls() {
        for (w, h) in [
            (320, 180),
            (427, 240),
            (720, 360),
            (1280, 720),
            (1154, 867),
            (2560, 1440),
        ] {
            let layout = OverviewLayout::new(h);
            let (x, y, width, height) = layout.preview(w, h);
            let [Some(left), Some(right)] = layout.peeks((w, h), 1, 3, false) else {
                panic!()
            };
            let (a, b, cw, ch) = left.bounds;
            let (r, t, rw, rh) = right.bounds;
            assert_eq!((b, cw, ch), (t, rw, rh));
            assert!(b > y && b + ch < y + height);
            assert!(a < 0 && r + rw > w && a + cw < x && x + width < r);
            assert!(left.contains((0, b + ch / 2), 30.));
            assert!(right.contains((w - 1, t + rh / 2), 30.));
            assert!(!left.contains((a + cw - 1, b), 30.));
            assert!(!right.contains((r, t), 30.));
            assert!(!right.contains((w - 1, layout.dock.start), 30.));
        }
    }

    #[test]
    fn compact_workspace_fits_between_controls_at_high_output_scales() {
        for (w, h) in [(512, 288), (427, 240), (320, 180), (720, 360)] {
            let layout = OverviewLayout::new(h);
            let (x, y, width, height) = layout.preview(w, h);
            assert!(x >= 0 && x + width <= w && width > 20 && height > 20);
            assert!(layout.search.start >= 32 && layout.search.end <= y);
            assert!(y + height <= layout.workspace_indicator - 12);
            assert!(layout.workspace_indicator + 12 <= layout.dock.start);
            assert!(layout.grid.end <= layout.grid_indicator - 12 && layout.dock.end <= h);
        }
    }

    #[test]
    fn regular_allocations_match_the_full_overview() {
        let layout = OverviewLayout::new(720);
        assert_eq!(layout.search, 64..108);
        assert_eq!(layout.dock, 624..704);
        assert_eq!(layout.preview(1280, 720), (261, 140, 757, 426));
        assert_eq!(layout.grid, 128..568);
        assert_eq!(layout.results, 140..560);
    }
}
