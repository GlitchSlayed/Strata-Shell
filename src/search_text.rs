//! Overview search entry layout and localized messages.
use std::{ops::Range, sync::LazyLock};
use smithay::utils::{Logical, Point, Rectangle};

pub struct Entry {
    pub left: i32,
    pub width: i32,
    rtl: bool,
    vertical: Range<i32>,
}

impl Entry {
    pub fn new(output_width: i32, rtl: bool) -> Self {
        let width = (output_width - 32).clamp(1, 352);
        Self { left: (output_width - width) / 2, width, rtl, vertical: 64..108 }
    }

    pub fn overview(width: i32, rtl: bool, layout: &crate::shell_ui::overview::OverviewLayout) -> Self {
        Self { vertical: layout.search.clone(), ..Self::new(width, rtl) }
    }

    pub fn center_y(&self) -> i32 {
        (self.vertical.start + self.vertical.end) / 2
    }

    pub fn icon_x(&self, clear: bool) -> i32 {
        self.left + if self.rtl != clear { self.width - 32 } else { 16 }
    }

    pub fn shows_clear(&self, query: &str) -> bool {
        self.width >= 84 && !query.trim().is_empty()
    }

    pub fn bounds(&self) -> (i32, i32, i32, i32) {
        (self.left, self.vertical.start, self.width, self.vertical.end - self.vertical.start)
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let (left, top, w, h) = self.bounds();
        (left..left + w).contains(&x) && (top..top + h).contains(&y)
    }

    pub fn clear_hit(&self, x: i32, y: i32, query: &str) -> bool {
        let icon = self.icon_x(true);
        self.shows_clear(query) && self.vertical.contains(&y) && (icon - 8..icon + 24).contains(&x)
    }

    pub fn text_slot(&self, clear: bool) -> (i32, i32) {
        let trailing = if clear { 42 } else { 16 };
        (self.left + if self.rtl { trailing } else { 42 }, self.width - 42 - trailing)
    }
}

/// Geometry for the current page of search results in logical output coordinates.
pub struct ResultRows {
    pub indices: Range<usize>,
    top: i32,
    left: i32,
    width: i32,
}

impl ResultRows {
    pub fn new(size: (i32, i32), count: usize, focus: Option<usize>) -> Self {
        let area = crate::shell_ui::overview::OverviewLayout::new(size.1).results;
        // The final 48-pixel row needs no trailing eight-pixel inter-row gap.
        let capacity = ((area.end - area.start + 8).max(0) / 56).min(6) as usize;
        let start = focus.unwrap_or(0).min(count.saturating_sub(1)) / capacity.max(1) * capacity;
        let width = (size.0 - 32).clamp(0, 560);
        Self { top: area.start, indices: start..(start + capacity).min(count), left: (size.0 - width) / 2, width }
    }

    pub fn rect(&self, index: usize) -> Rectangle<i32, Logical> {
        let y = self.top + (index - self.indices.start) as i32 * 56;
        Rectangle::new((self.left, y).into(), (self.width, 48).into())
    }

    pub fn hit(&self, point: Point<i32, Logical>) -> Option<usize> {
        self.indices.clone().find(|&i| self.rect(i).contains(point))
    }
}

/// The entry activates result zero by default. Tab starts from that result
/// and traverses through the entry again at the ends of the result list.
pub fn next_result(focused: Option<usize>, count: usize, backwards: bool, tab: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let row = focused.unwrap_or(0).min(last);
    if backwards {
        if focused.is_none() { Some(last) }
        else { row.checked_sub(1).or_else(|| (!tab).then_some(last)) }
    } else if row < last {
        Some(row + 1)
    } else if tab {
        None
    } else {
        Some(0)
    }
}

pub struct Messages {
    pub hint: &'static str,
    pub searching: &'static str,
    pub empty: &'static str,
}

pub static MESSAGES: LazyLock<Messages> = LazyLock::new(|| {
    let languages = gio::glib::language_names_with_category("LC_MESSAGES");
    resolve(languages.iter().map(|s| s.as_str()))
});

fn resolve<'a>(languages: impl Iterator<Item = &'a str>) -> Messages {
    let [hint, searching, empty] = crate::translations::resolve(languages,
        include_str!("../data/overview-search.tsv"), ["Type to search", "Searching", "No results"]);
    Messages { hint, searching, empty }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hit_testing_matches_only_the_painted_rows_on_partial_pages() {
        let rows = ResultRows::new((800, 480), 5, Some(4));
        assert_eq!(rows.indices, 3..5);
        assert_eq!(rows.hit((120, 140).into()), Some(3));
        assert_eq!(rows.hit((679, 243).into()), Some(4));
        for point in [(119, 140), (680, 140), (400, 190), (400, 252)] {
            assert_eq!(rows.hit(point.into()), None);
        }
        assert_eq!(ResultRows::new((800, 250), 2, None).indices, 0..1);
        assert_eq!(ResultRows::new((320, 180), 2, Some(1)).indices, 1..2);
    }
    #[test]
    fn tab_crosses_the_entry_and_reverse_tab_starts_at_the_last_result() {
        assert_eq!(next_result(None, 0, true, true), None);
        assert_eq!(next_result(None, 3, false, true), Some(1));
        assert_eq!(next_result(Some(2), 3, false, true), None);
        assert_eq!(next_result(None, 3, true, true), Some(2));
        assert_eq!(next_result(Some(1), 3, true, true), Some(0));
        assert_eq!(next_result(Some(0), 3, true, true), None);
        assert_eq!(next_result(None, 1, true, true), Some(0));
    }
    #[test]
    fn clear_target_tracks_glyph_and_direction() {
        for rtl in [true, false] {
            let entry = Entry::new(800, rtl);
            let (x, w) = entry.text_slot(true);
            let clear = entry.icon_x(true);
            assert!(clear + 16 <= x || clear >= x + w);
            assert!(entry.clear_hit(clear + 8, 86, "app"));
            assert!(!entry.clear_hit(entry.icon_x(false) + 8, 86, "app"));
            assert!(!entry.clear_hit(clear + 8, 86, " "));
            assert!(!entry.clear_hit(clear + 8, 108, "app"));
        }
        assert!(!Entry::new(100, true).shows_clear("app"));
    }

    #[test]
    fn language_fallback_respects_preference_order() {
        assert_eq!(resolve(["ar_EG", "ar", "C"].into_iter()).empty, "لا نتائج.");
        assert_eq!(resolve(["en_US", "en", "ar"].into_iter()).hint, "Type to search");
        assert_eq!(resolve(["zz", "C"].into_iter()).searching, "Searching");
    }
}
