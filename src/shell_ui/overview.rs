//! Vertical allocations shared by overview paint, input, accessibility and animations.
use std::ops::Range;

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
