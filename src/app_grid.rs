//! Shared layout for keyboard paging, rendering and pointer hit testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct GridStyle {
    pub cell_width: i32,
    pub cell_height: i32,
    pub icon_size: i32,
}
impl Default for GridStyle {
    fn default() -> Self {
        Self {
            cell_width: 120,
            cell_height: 88,
            icon_size: 48,
        }
    }
}
/// Keep catalog indices stable for search, the dash and desktop actions.
pub fn order<'a>(ids: impl Iterator<Item = &'a str>, saved: &[String]) -> Vec<usize> {
    if saved.is_empty() {
        return (0..ids.count()).collect();
    }
    let rank: std::collections::HashMap<_, _> = saved
        .iter()
        .enumerate()
        .rev()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut apps: Vec<_> = ids
        .enumerate()
        .map(|(i, id)| (rank.get(id).copied().unwrap_or(usize::MAX), i))
        .collect();
    apps.sort_unstable();
    apps.into_iter().map(|(_, i)| i).collect()
}

/// The search entry (or folder pencil) precedes the app tiles in tab order.
pub fn tab_target(current: Option<usize>, count: usize, backwards: bool, has_header: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    match current {
        None => Some(if backwards { last } else { 0 }),
        Some(i) if backwards => i.min(last).checked_sub(1).or_else(|| (!has_header).then_some(last)),
        Some(i) if i < last => Some(i + 1),
        Some(_) => (!has_header).then_some(0),
    }
}

pub struct KeyPress {
    pub rename: bool,
    pub code: u32,
    pub item: String,
    pub new_window: bool,
}

pub struct Press {
    pub app: String,
    pub origin: (i32, i32),
    pub dragged: bool,
    pub merge_target: Option<(String, std::time::Instant)>,
}

impl Press {
    pub fn ready_to_merge(&self) -> Option<&str> {
        let (target, since) = self.merge_target.as_ref()?;
        (since.elapsed() >= std::time::Duration::from_millis(600)).then_some(target)
    }
}

// Reversing a row is its own inverse, so painting and hit testing share this mapping.
fn visual_column(column: usize, count: usize, rtl: bool) -> usize {
    if rtl { count - 1 - column } else { column }
}

pub struct Grid {
    pub columns: usize,
    rows: usize,
    rtl: bool,
    pub style: GridStyle,
    left: i32,
    top: i32,
    pub dialog: Option<(i32, i32, i32, i32)>,
}
impl Grid {
    pub fn for_view(width: i32, height: i32, mut style: GridStyle, folder: bool) -> Self {
        style.cell_width = style.cell_width.clamp(64, 320);
        style.cell_height = style.cell_height.clamp(64, 240);
        style.icon_size = style.icon_size.clamp(16, style.cell_width.min(style.cell_height - 32));
        let (top, columns, rows, dialog) = if folder {
            let area_height = if height >= 400 { height - 144 } else { (height - 32).max(1) };
            style.cell_width = style.cell_width.min((width - 32).max(1));
            style.cell_height = style.cell_height.min((area_height - 96).max(1));
            let columns = ((width - 32) / style.cell_width).clamp(1, 3);
            let rows = ((area_height - 96) / style.cell_height).clamp(1, 3);
            let w = (columns * style.cell_width + 32).min(width);
            let h = (rows * style.cell_height + 96).min(area_height);
            let y = 32 + (area_height - h) / 2;
            (y + 64, columns, rows, Some(((width - w) / 2, y, w, h)))
        } else {
            let area = crate::shell_ui::overview::OverviewLayout::new(height).grid;
            let available = (area.end - area.start).max(1);
            style.cell_height = style.cell_height.min(available);
            let columns = ((width - 24) / style.cell_width).clamp(1, 8);
            let rows = (available / style.cell_height).clamp(1, 8);
            (area.start, columns, rows, None)
        };
        style.icon_size = style.icon_size.min((style.cell_height - 32).max(1)).min(style.cell_width);
        Self {
            rtl: crate::typography::right_to_left(),
            left: (width - columns * style.cell_width) / 2,
            top, columns: columns as usize, rows: rows as usize, style, dialog,
        }
    }

    pub fn indicators(&self, width: i32, height: i32, pages: usize, page: usize) -> PageIndicators {
        if let Some((x, y, w, h)) = self.dialog {
            let mut strip = PageIndicators::strip(w, y + h - 18, 34, if pages > 1 { pages } else { 0 }, page);
            strip.left += x;
            strip
        } else {
            PageIndicators::new(width, height, pages, page)
        }
    }

    pub fn capacity(&self) -> usize {
        self.columns * self.rows
    }
    pub fn selection_on_page(&self, selected: usize, page: usize, count: usize) -> usize {
        let last = count.saturating_sub(1);
        let capacity = self.capacity();
        let page = page.min(last / capacity);
        (page * capacity)
            .saturating_add(selected % capacity)
            .min(last)
    }
    pub fn step_page(&self, selected: usize, forward: bool, count: usize) -> usize {
        let current = selected / self.capacity();
        let next = if forward {
            current.saturating_add(1)
        } else {
            current.saturating_sub(1)
        };
        self.selection_on_page(selected, next, count)
    }
    pub fn horizontal_step(&self, right: bool) -> isize {
        if right != self.rtl { 1 } else { -1 }
    }
    pub fn origin(&self, index: usize) -> (i32, i32) {
        let cell = index % self.capacity();
        (
            self.left
                + visual_column(cell % self.columns, self.columns, self.rtl) as i32
                    * self.style.cell_width,
            self.top + (cell / self.columns) as i32 * self.style.cell_height,
        )
    }
    pub fn over_icon(&self, cell: usize, x: i32, y: i32) -> bool {
        let (left, top) = self.origin(cell);
        let icon_left = left + (self.style.cell_width - self.style.icon_size) / 2;
        (icon_left..icon_left + self.style.icon_size).contains(&x)
            && (top + 5..top + 5 + self.style.icon_size).contains(&y)
    }

    pub fn hit(&self, x: i32, y: i32, selected: usize, count: usize) -> Option<usize> {
        let dx = x - self.left;
        let dy = y - self.top;
        if dx < 0
            || dy < 0
            || dx >= self.columns as i32 * self.style.cell_width
            || dy >= self.rows as i32 * self.style.cell_height
        {
            return None;
        }
        let index = selected / self.capacity() * self.capacity()
            + (dy / self.style.cell_height) as usize * self.columns
            + visual_column(
                (dx / self.style.cell_width) as usize,
                self.columns,
                self.rtl,
            );
        (index < count).then_some(index)
    }
}
/// The indicator strip shows a centered window of pages when space is limited.
pub struct PageIndicators {
    pub pages: std::ops::Range<usize>,
    left: i32,
    pub center_y: i32,
    slot: i32,
    rtl: bool,
}
impl PageIndicators {
    pub fn new(width: i32, height: i32, count: usize, current: usize) -> Self {
        Self::strip(width, crate::shell_ui::overview::OverviewLayout::new(height).grid_indicator, 34, if count > 1 { count } else { 0 }, current)
    }

    pub fn workspaces(size: (i32, i32), count: usize, current: usize) -> Self {
        Self::strip(size.0, crate::shell_ui::overview::OverviewLayout::new(size.1).workspace_indicator, 22, count, current)
    }

    fn strip(width: i32, center_y: i32, slot: i32, count: usize, current: usize) -> Self {
        let visible = count.min((width / slot).max(1) as usize);
        let start = current.saturating_sub(visible / 2).min(count - visible);
        Self {
            pages: start..start + visible,
            rtl: crate::typography::right_to_left(),
            left: (width - visible as i32 * slot) / 2,
            center_y,
            slot,
        }
    }
    pub fn center_x(&self, page: usize) -> i32 {
        self.left
            + visual_column(page - self.pages.start, self.pages.len(), self.rtl) as i32 * self.slot
            + self.slot / 2
    }
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        (self.center_y - 12..self.center_y + 12).contains(&y).then(|| self.column_at(x)).flatten()
    }
    pub fn drop_target(&self, x: i32, y: i32) -> Option<usize> {
        (self.center_y - 20..self.center_y + 18).contains(&y).then(|| self.column_at(x)).flatten()
    }
    fn column_at(&self, x: i32) -> Option<usize> {
        if x < self.left { return None; }
        let column = ((x - self.left) / self.slot) as usize;
        (column < self.pages.len())
            .then(|| self.pages.start + visual_column(column, self.pages.len(), self.rtl))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tab_order_wraps_through_the_header_and_skips_hidden_controls() {
        assert_eq!(tab_target(Some(0), 12, true, true), None);
        assert_eq!(tab_target(None, 12, true, true), Some(11));
        assert_eq!(tab_target(Some(8), 12, false, true), Some(9));
        assert_eq!(tab_target(Some(11), 12, false, true), None);
        assert_eq!(tab_target(None, 12, false, true), Some(0));
        assert_eq!(tab_target(Some(11), 12, false, false), Some(0));
        assert_eq!(tab_target(None, 0, false, true), None);
    }
    #[test]
    fn saved_order_skips_absent_entries_and_appends_new_apps_in_catalog_order() {
        let saved = ["gone", "c", "a", "c"].map(String::from);
        assert_eq!(
            order(["a", "b", "c", "d"].into_iter(), &saved),
            [2, 0, 1, 3]
        );
    }

    #[test]
    fn folder_pages_keep_cells_and_indicators_inside_the_dialog() {
        for (width, height) in [(1280, 720), (360, 500), (200, 250)] {
            let mut grid = Grid::for_view(width, height, GridStyle::default(), true);
            let (left, top, w, h) = grid.dialog.unwrap();
            if width == 1280 { assert_eq!(grid.capacity(), 9); }
            for rtl in [false, true] {
                grid.rtl = rtl;
                for i in 0..2 * grid.capacity() {
                    let (x, y) = grid.origin(i);
                    assert!(x >= left && y >= top + 64);
                    assert!(x + grid.style.cell_width <= left + w && y + grid.style.cell_height <= top + h);
                    assert_eq!(grid.hit(x, y, i, 20), Some(i));
                }
                let strip = grid.indicators(width, height, 3, 1);
                assert!(strip.center_y < top + h && strip.center_y > grid.origin(grid.capacity()-1).1);
                assert_eq!(strip.hit(strip.center_x(1), strip.center_y), Some(1));
            }
        }
    }

    #[test]
    fn indicators_target_visible_pages_only() {
        for count in [0, 1, 4, 100] {
            let strip = PageIndicators::new(160, 600, count, count.saturating_sub(1));
            assert_eq!(strip.pages.len(), if count < 2 { 0 } else { 4 });
            for page in strip.pages.clone() {
                assert_eq!(strip.hit(strip.center_x(page), 475), Some(page));
                assert_eq!(strip.hit(strip.center_x(page), 490), None);
            }
            assert_eq!(strip.hit(0, 475), None);
            assert_eq!(strip.hit(159, 475), None);
        }
    }
    #[test]
    fn mirrored_rows_and_page_dots_share_their_pointer_targets() {
        let mut grid = Grid::for_view(800, 600, GridStyle::default(), false);
        grid.rtl = true;
        let count = grid.capacity() + 2;
        assert!(grid.origin(0).0 > grid.origin(1).0);
        assert_eq!(grid.horizontal_step(false), 1);
        for index in 0..count {
            let (x, y) = grid.origin(index);
            assert_eq!(grid.hit(x, y, index, count), Some(index));
        }
        let (x, y) = grid.origin(count);
        assert_eq!(grid.hit(x, y, count - 1, count), None);
        let mut strip = PageIndicators::new(160, 600, 10, 7);
        strip.rtl = true;
        assert!(strip.center_x(6) > strip.center_x(7));
        for page in strip.pages.clone() {
            assert_eq!(strip.hit(strip.center_x(page), strip.center_y), Some(page));
        }
    }
    #[test]
    fn workspace_strip_centers_each_click_and_drop_in_display_order() {
        let mut strip = PageIndicators::workspaces((1280, 720), 4, 0);
        for rtl in [false, true] {
            strip.rtl = rtl;
            for i in 0..4 {
                let x = 607 + 22 * if rtl { 3 - i as i32 } else { i as i32 };
                assert_eq!(strip.center_x(i), x);
                assert_eq!(strip.hit(x, 600), Some(i));
                assert_eq!(strip.hit(x, 585), None);
                assert_eq!(strip.drop_target(x, 585), Some(i));
            }
        }
    }

    #[test]
    fn paging_at_either_edge_preserves_focus() {
        let grid = Grid::for_view(800, 600, GridStyle::default(), false);
        let capacity = grid.capacity();
        let count = capacity + 3;
        assert_eq!(grid.step_page(1, false, count), 1);
        assert_eq!(grid.step_page(capacity + 1, true, count), capacity + 1);
        assert_eq!(grid.step_page(5, true, count), count - 1);
        assert_eq!(grid.step_page(count - 1, false, count), 2);
        assert_eq!(grid.step_page(0, true, 0), 0);
    }
    #[test]
    fn custom_metrics_agree_across_pages() {
        let style = GridStyle {
            cell_width: 150,
            cell_height: 68,
            icon_size: 200,
        };
        let grid = Grid::for_view(640, 550, style, false);
        assert_eq!(grid.capacity(), 12);
        assert_eq!(grid.style.icon_size, 36);
        for index in 0..28 {
            let (x, y) = grid.origin(index);
            assert_eq!(grid.hit(x + 149, y + 67, index, 28), Some(index));
        }
    }
    #[test]
    fn partial_last_page_uses_same_cells_for_hit_testing() {
        let grid = Grid::for_view(800, 600, GridStyle::default(), false);
        let n = grid.capacity() + 2;
        let (x, y) = grid.origin(n - 1);
        assert_eq!(grid.hit(x + 5, y + 5, n - 1, n), Some(n - 1));
        assert_eq!(grid.hit(grid.origin(n).0 + 5, y + 5, n - 1, n), None);
    }
}
