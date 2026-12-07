//! Native calendar/world-clock model for Strata's Sanket integration.
use chrono::{Datelike, NaiveDate, Timelike};
use gio::prelude::SettingsExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section { Dates, Today, Month { forward: bool }, Clocks, Weather, Events }

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WeekLayout {
    first: u32, // Sunday is zero in LC_TIME.
    numbers: bool,
    pub rtl: bool,
}

use strata_shell::calendar_preferences::{self, DAYS, FIRST_DAY, WEEK_NUMBERS};
fn locale_week_start(data: &str) -> Option<u32> {
    let value = |key| data.lines().find_map(|line| line.strip_prefix(key));
    let origin = match value("week-1stday=")? {
        "19971130" => 0,
        "19971201" => 1,
        _ => return None,
    };
    let ordinal: u32 = value("first_weekday=")?.parse().ok()?;
    (1..=7)
        .contains(&ordinal)
        .then(|| (origin + ordinal - 1) % 7)
}

/// Read LC_TIME once, then follow desktop settings even on hosts with older schemas.
pub struct Preferences {
    settings: Option<gio::Settings>,
    has_first: bool,
    has_numbers: bool,
    locale_first: u32,
    pub layout: WeekLayout,
}
impl Default for Preferences {
    fn default() -> Self {
        static FIRST: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let locale_first = *FIRST.get_or_init(|| {
            std::process::Command::new("locale")
                .args(["-k", "first_weekday", "week-1stday"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| locale_week_start(&String::from_utf8_lossy(&out.stdout)))
                .unwrap_or(0)
        });
        let (schema, settings) = calendar_preferences::desktop().unzip();
        let mut prefs = Self {
            has_first: schema.as_ref().is_some_and(|s| s.has_key(FIRST_DAY)),
            has_numbers: schema.as_ref().is_some_and(|s| s.has_key(WEEK_NUMBERS)),
            settings,
            locale_first,
            layout: WeekLayout {
                first: locale_first,
                numbers: false,
                rtl: crate::typography::right_to_left(),
            },
        };
        prefs.refresh();
        prefs
    }
}
impl Preferences {
    pub fn refresh(&mut self) -> bool {
        let Some(settings) = &self.settings else {
            return false;
        };
        let first = self
            .has_first
            .then(|| settings.string(FIRST_DAY))
            .and_then(|nick| DAYS.iter().position(|&day| day == nick.as_str()))
            .map_or(self.locale_first, |i| i as u32);
        let next = WeekLayout {
            first,
            rtl: self.layout.rtl,
            numbers: self.has_numbers && settings.boolean(WEEK_NUMBERS),
        };
        std::mem::replace(&mut self.layout, next) != next
    }
}
/// GNOME displays six complete weeks, including the previous week when the
/// month starts on the first weekday. All cells represent selectable dates.
pub const GRID_DAYS: usize = 42;
pub struct Grid {
    start: NaiveDate,
    width: i32,
    layout: WeekLayout,
    accessible_dates: std::sync::OnceLock<Box<[DateName]>>,
}

pub struct DateName {
    pub date: NaiveDate,
    pub id: String,
    pub label: String,
}

impl Grid {
    pub fn new(selected: NaiveDate, popover_width: i32, layout: WeekLayout) -> Self {
        Self {
            start: Self::first_visible(selected, layout),
            accessible_dates: Default::default(),
            layout,
            width: (popover_width.min(392) - 48).max(7),
        }
    }
    pub fn first_visible(selected: NaiveDate, layout: WeekLayout) -> NaiveDate {
        let first = selected.with_day(1).unwrap();
        let offset = (7 + first.weekday().num_days_from_sunday() - layout.first) % 7;
        let padding = if offset == 0 { 7 } else { offset };
        first - chrono::Days::new(padding.into())
    }
    pub fn date(&self, index: usize) -> NaiveDate {
        self.start + chrono::Days::new(index as u64)
    }
    /// Localize the month once when an accessibility consumer first requests it.
    pub fn accessible_dates(&self) -> &[DateName] {
        self.accessible_dates.get_or_init(|| (0..GRID_DAYS).map(|index| {
            let date = self.date(index);
            DateName { date, id: date.to_string(), label: full_date_label(date) }
        }).collect())
    }
    fn columns(&self) -> i32 {
        7 + i32::from(self.layout.numbers)
    }
    fn visual_column(&self, col: i32) -> i32 {
        if self.layout.rtl { self.columns() - 1 - col } else { col }
    }
    fn column_center(&self, col: i32) -> i32 {
        let col = self.visual_column(col);
        24 + (2 * col + 1) * self.width / (2 * self.columns())
    }
    pub fn center(&self, index: usize) -> (i32, i32) {
        (
            self.column_center((index % 7) as i32 + i32::from(self.layout.numbers)),
            143 + (index / 7) as i32 * 34,
        )
    }
    pub fn heading(&self, col: usize) -> &'static str {
        CALENDAR_TEXT[(self.layout.first as usize + col) % 7]
    }
    pub fn week_number(&self, row: usize) -> Option<(i32, u32)> {
        self.layout.numbers.then(|| {
            // GNOME labels each displayed row with the ISO week of its Thursday.
            let thursday = ((11 - self.layout.first) % 7) as usize;
            (
                self.column_center(0),
                self.date(row * 7 + thursday).iso_week().week(),
            )
        })
    }
    /// Half-open logical bounds, using the same integer partition as pointer hit testing.
    pub fn cell_rect(&self, index: usize) -> Rect {
        let columns = self.columns();
        let col = self.visual_column((index % 7) as i32 + i32::from(self.layout.numbers));
        let edge = |c| 24 + (c * self.width + columns - 1) / columns;
        (edge(col), 126 + index as i32 / 7 * 34, edge(col + 1) - edge(col), 34)
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<NaiveDate> {
        if !(24..24 + self.width).contains(&x) || !(126..330).contains(&y) {
            return None;
        }
        let col = self.visual_column((x - 24) * self.columns() / self.width) - i32::from(self.layout.numbers);
        if col < 0 {
            return None;
        }
        let index = (y - 126) / 34 * 7 + col;
        Some(self.date(index as usize))
    }
}
// Seven narrow weekday headings in Sunday order, then standalone month and day-number formats.
static CALENDAR_TEXT: std::sync::LazyLock<[&str; 11]> = std::sync::LazyLock::new(|| {
    let languages = gio::glib::language_names_with_category("LC_MESSAGES");
    crate::translations::resolve(languages.iter().map(|s| s.as_str()), include_str!("../data/calendar.tsv"),
        ["S", "M", "T", "W", "T", "F", "S", "%OB", "%OB %Y", "%d", "%B %-d %Y"])
});

pub fn date_label(date: NaiveDate, format: &str) -> String {
    gio::glib::DateTime::from_utc(date.year(), date.month() as i32, date.day() as i32, 12, 0, 0.)
        .and_then(|day| day.format(format))
        .map_or_else(|_| date.to_string(), |label| label.to_string())
}

pub fn day_label(date: NaiveDate) -> &'static str {
    static DAYS: std::sync::LazyLock<[String; 31]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|i| {
            let day = NaiveDate::from_ymd_opt(2000, 1, i as u32 + 1).unwrap();
            date_label(day, CALENDAR_TEXT[9])
        })
    });
    &DAYS[date.day0() as usize]
}

pub fn full_date_label(date: NaiveDate) -> String {
    date_label(date, CALENDAR_TEXT[10])
}

pub fn month_label(date: NaiveDate, today: NaiveDate) -> String {
    date_label(date, CALENDAR_TEXT[if date.year() == today.year() { 7 } else { 8 }])
}

pub static CARD_LABELS: std::sync::LazyLock<[&str; 3]> = std::sync::LazyLock::new(|| {
    let languages = gio::glib::language_names_with_category("LC_MESSAGES");
    crate::translations::resolve(languages.iter().map(|s| s.as_str()), include_str!("../data/calendar-cards.tsv"),
        ["World Clocks", "Add World Clocks…", "Select Weather Location…"])
});

pub struct ClockHeader {
    pub title_x: i32,
    pub title_width: i32,
    start: i32,
    first: usize,
    visible: usize,
    rtl: bool,
}

impl ClockHeader {
    const SLOT: i32 = 18;

    pub fn new(x: i32, width: i32, pages: usize, page: usize, rtl: bool) -> Self {
        let slots = (width.max(0) / Self::SLOT) as usize;
        let visible = if pages <= 1 || slots < pages.min(3) {
            0
        } else {
            pages.min((slots / 2).max(3))
        };
        let first = page.saturating_sub(visible / 2).min(pages - visible);
        let occupied = visible as i32 * Self::SLOT;
        let gap = if visible > 0 { 6 } else { 0 };
        Self {
            title_x: if rtl { x + occupied + gap } else { x },
            title_width: (width - occupied - gap).max(0),
            start: if rtl { x } else { x + width - occupied },
            first, visible, rtl,
        }
    }

    fn page_at(&self, slot: usize) -> usize {
        self.first + if self.rtl { self.visible - 1 - slot } else { slot }
    }

    pub fn dots(&self) -> impl Iterator<Item = (usize, i32)> + '_ {
        (0..self.visible).map(|slot| (self.page_at(slot), self.start + slot as i32 * Self::SLOT + 5))
    }

    pub fn hit(&self, x: i32) -> Option<usize> {
        let dx = x - self.start;
        (0..self.visible as i32 * Self::SLOT).contains(&dx).then(|| self.page_at((dx / Self::SLOT) as usize))
    }
}

pub struct MonthHeader {
    pub width: i32,
    pub button_width: i32,
}

impl MonthHeader {
    pub fn new(width: i32) -> Self {
        let width = width.min(392);
        Self { width, button_width: 64.min(width / 3) }
    }
    pub fn month_step(&self, x: i32, rtl: bool) -> Option<bool> {
        if x < self.button_width { Some(rtl) }
        else if x >= self.width - self.button_width { Some(!rtl) }
        else { None }
    }
}

pub struct WorldTime {
    pub city: String,
    pub time: String,
    pub offset: String,
    pub hour: u32,
    pub minute: u32,
}

pub fn world_time(zone: &str, hour24: bool, now: &chrono::DateTime<chrono::FixedOffset>) -> Option<WorldTime> {
    use chrono::Offset;
    let timezone: chrono_tz::Tz = zone.parse().ok()?;
    let time = now.with_timezone(&timezone);
    let minutes = (time.offset().fix().local_minus_utc() - now.offset().local_minus_utc()) / 60;
    let sign = if minutes >= 0 { '+' } else { '-' };
    let (hours, rest) = (minutes.abs() / 60, minutes.abs() % 60);
    let offset = if rest == 0 { format!("{sign}{hours}") } else { format!("{sign}{hours}:{rest:02}") };
    Some(WorldTime {
        city: zone.rsplit('/').next()?.replace('_', " "),
        time: crate::wall_clock::time_label(time.naive_local(), hour24),
        offset,
        hour: time.hour(),
        minute: time.minute(),
    })
}
/// Adapted from Sanket AnalogClock.js, GPL-3.0-only.
pub fn face(
    pixels: &mut crate::output_scale::Raster,
    _size: (i32, i32),
    center: (i32, i32),
    radius: f32,
    hour: u32,
    minute: u32,
    fg: [u8; 4],
) {
    use resvg::tiny_skia::{FillRule, LineCap, Paint, PathBuilder, PixmapMut, Stroke, Transform};
    let size = pixels.size;
    let scale = pixels.scale as f32;
    let Some(mut surface) = PixmapMut::from_bytes(pixels, size.0 as u32, size.1 as u32) else {
        return;
    };
    let at = Transform::from_row(
        scale,
        0.,
        0.,
        scale,
        center.0 as f32 * scale,
        center.1 as f32 * scale,
    );
    let paint = |alpha: f32| {
        let mut p = Paint::default();
        p.set_color_rgba8(fg[0], fg[1], fg[2], (fg[3] as f32 * alpha) as u8);
        p
    };
    let ring = (radius * 0.06).max(1.);
    let circle = PathBuilder::from_circle(0., 0., radius - ring).unwrap();
    surface.stroke_path(
        &circle,
        &paint(0.3),
        &Stroke {
            width: ring,
            ..Default::default()
        },
        at,
        None,
    );
    let point = |turn: f32, len: f32| {
        let angle = turn * std::f32::consts::TAU;
        (angle.sin() * len, -angle.cos() * len)
    };
    for tick in 0..12 {
        let (x, y) = point(tick as f32 / 12., radius * 0.72);
        let dot = PathBuilder::from_circle(x, y, radius * 0.05).unwrap();
        surface.fill_path(&dot, &paint(0.6), FillRule::Winding, at, None);
    }
    for (turn, len, width) in [
        (((hour % 12) as f32 + minute as f32 / 60.) / 12., 0.42, 0.11),
        (minute as f32 / 60., 0.62, 0.08),
    ] {
        let mut line = PathBuilder::new();
        line.move_to(0., 0.);
        let (x, y) = point(turn, len * radius);
        line.line_to(x, y);
        surface.stroke_path(
            &line.finish().unwrap(),
            &paint(1.),
            &Stroke {
                width: radius * width,
                line_cap: LineCap::Round,
                ..Default::default()
            },
            at,
            None,
        );
    }
    surface.fill_path(
        &PathBuilder::from_circle(0., 0., radius * 0.1).unwrap(),
        &paint(1.),
        FillRule::Winding,
        at,
        None,
    );
}
#[cfg(test)]
mod tests {
    #[test]
    fn clock_pages_remain_reachable_without_covering_the_title() {
        for rtl in [true, false] {
            for width in [72, 144, 280] {
                let header = super::ClockHeader::new(32, width, 64, 15, rtl);
                let dots: Vec<_> = header.dots().collect();
                for page in 14..=16 {
                    let (_, x) = dots.iter().find(|(p, _)| *p == page).unwrap();
                    assert_eq!(header.hit(*x), Some(page));
                    assert!(!(header.title_x..header.title_x + header.title_width).contains(x));
                }
            }
        }
    }

    use super::*;
    #[test]
    fn six_weeks_include_adjacent_months_and_share_pointer_geometry() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let layout = WeekLayout {
            first: 1,
            numbers: false,
            rtl: false,
        };
        let grid = Grid::new(date(2024, 4, 30), 392, layout);
        assert_eq!(grid.date(0), date(2024, 3, 25));
        assert_eq!(grid.date(41), date(2024, 5, 5));
        for width in [196, 392, 720] {
            let grid = Grid::new(date(2024, 2, 29), width, layout);
            for i in 0..42 {
                let (x, y) = grid.center(i);
                assert_eq!(grid.hit(x, y), Some(grid.date(i)));
            }
            assert_eq!(grid.hit(23, 150), None);
            assert_eq!(grid.hit(60, 330), None);
        }
    }
    #[test]
    fn week_start_and_iso_week_year_follow_the_displayed_thursday() {
        assert_eq!(
            locale_week_start("first_weekday=2\nweek-1stday=19971130"),
            Some(1)
        );
        assert_eq!(
            locale_week_start("week-1stday=19971201\nfirst_weekday=7"),
            Some(0)
        );
        let jan = NaiveDate::from_ymd_opt(2021, 1, 1).unwrap();
        for first in 0..7 {
            let grid = Grid::new(
                jan,
                392,
                WeekLayout {
                    first,
                    numbers: true,
                    rtl: false,
                },
            );
            assert_eq!(grid.date(0).weekday().num_days_from_sunday(), first);
            for row in 0..6 {
                let thu = (row * 7..row * 7 + 7)
                    .map(|i| grid.date(i))
                    .find(|d| d.weekday() == chrono::Weekday::Thu)
                    .unwrap();
                let (x, week) = grid.week_number(row).unwrap();
                assert_eq!(week, thu.iso_week().week());
                assert_eq!(grid.hit(x, grid.center(row * 7).1), None);
            }
            for i in 0..42 {
                let (x, y) = grid.center(i);
                assert_eq!(grid.hit(x, y), Some(grid.date(i)));
            }
        }
    }
    #[test]
    fn rtl_days_week_numbers_and_month_buttons_match_hit_testing() {
        let date = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        for width in [196, 391, 392, 720] {
            let header = MonthHeader::new(width);
            for rtl in [false, true] {
                assert_eq!(header.month_step(header.button_width / 2, rtl), Some(rtl));
                assert_eq!(header.month_step(header.width / 2, rtl), None);
                assert_eq!(header.month_step(header.width - header.button_width / 2, rtl), Some(!rtl));
                for numbers in [false, true] {
                    let grid = Grid::new(date, width, WeekLayout { first: 6, numbers, rtl });
                    for index in 0..GRID_DAYS {
                        let (x, y) = grid.center(index);
                        assert_eq!(grid.hit(x, y), Some(grid.date(index)));
                        let (left, top, w, h) = grid.cell_rect(index);
                        for px in left..left + w {
                            assert_eq!(grid.hit(px, top), Some(grid.date(index)));
                            assert_eq!(grid.hit(px, top + h - 1), Some(grid.date(index)));
                        }
                        assert_ne!(grid.hit(left + w, top), Some(grid.date(index)));
                    }
                    assert_eq!(grid.center(0).0 > grid.center(6).0, rtl);
                    if let Some((x, _)) = grid.week_number(0) {
                        assert_eq!(x > grid.center(0).0, rtl);
                        assert_eq!(grid.hit(x, grid.center(0).1), None);
                    }
                }
            }
        }
    }

    #[test]
    fn accessibility_dates_follow_the_retained_month_and_allocate_on_first_read() {
        let layout = WeekLayout { first: 0, numbers: true, rtl: true };
        let grid = Grid::new(NaiveDate::from_ymd_opt(2024, 2, 29).unwrap(), 391, layout);
        assert!(grid.accessible_dates.get().is_none());
        let dates = grid.accessible_dates();
        assert_eq!(dates.len(), GRID_DAYS);
        assert!(std::ptr::eq(dates, grid.accessible_dates()));
        for (i, name) in dates.iter().enumerate() {
            assert_eq!(name.date, grid.date(i));
            assert_eq!(name.label, full_date_label(name.date));
            assert_eq!(name.id, name.date.to_string());
        }
    }

    #[test]
    fn validates_iana_zones() {
        let local = chrono::DateTime::parse_from_rfc3339("2026-03-10T22:00:00+05:30").unwrap();
        for (zone, expected) in [("Asia/Kolkata", "+0"), ("Asia/Kathmandu", "+0:15"),
            ("Europe/Paris", "-4:30"), ("America/New_York", "-9:30")] {
            assert_eq!(world_time(zone, true, &local).unwrap().offset, expected);
        }
        let summer = chrono::DateTime::parse_from_rfc3339("2026-06-10T22:00:00+05:30").unwrap();
        assert_eq!(world_time("Europe/Paris", true, &summer).unwrap().offset, "-3:30");
        assert!(world_time("not/a/zone", true, &local).is_none());
    }
}

pub(crate) type Rect = (i32, i32, i32, i32);

#[derive(Clone, Copy)]
pub struct Columns {
    pub weather: Option<Rect>,
    pub clocks: Rect,
    pub events: Option<Rect>,
    pub height: i32,
}

impl Columns {
    pub fn arrange(panel: Rect, heights: [i32; 3], limit: i32) -> Self {
        let (x, y, width, base_height) = panel;
        let mut top = 22;
        let [weather, clocks, events] = heights.map(|h| {
            if h == 0 { return None; }
            let rect = (x + 18, y + top, width - 392 - 30, h);
            top += h + 12;
            Some(rect)
        });
        Self { weather, clocks: clocks.expect("clocks have a heading"), events, height: base_height.max(top).min(limit) }
    }
}
