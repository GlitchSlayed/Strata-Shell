//! Visible allocations for a shaped single-line shell entry, in output-local logical pixels.
use super::semantics::Bounds;
use cosmic_text::LayoutRun;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
pub struct TextViewport {
    /// Physical origin of the scrolled text and visible clip rectangle.
    pub origin: (i32, i32),
    pub clip: Bounds,
    pub scale: f64,
}

struct Cell {
    offsets: Range<i32>,
    bounds: Bounds,
}

#[derive(Default)]
pub struct TextGeometry {
    // Sorted by text offset, including on bidirectional lines.
    cells: Vec<Cell>,
}

impl TextViewport {
    fn cell(self, left: i32, right: i32, top: i32, height: i32) -> Option<Bounds> {
        let (x, y, w, h) = self.clip;
        let (ox, oy) = self.origin;
        let logical = |v: i32| (f64::from(v) / self.scale).round() as i32;
        let left = logical((ox + left).max(x));
        let right = logical((ox + right).min(x + w));
        let bottom = logical((oy + top + height).min(y + h));
        let top = logical((oy + top).max(y));
        (right > left && bottom > top).then_some((left, top, right - left, bottom - top))
    }
}

fn union(a: Bounds, b: Bounds) -> Bounds {
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    (
        x,
        y,
        (a.0 + a.2).max(b.0 + b.2) - x,
        (a.1 + a.3).max(b.1 + b.3) - y,
    )
}

impl TextGeometry {
    #[cfg(test)]
    pub fn retained_storage(&self) -> (usize, usize) {
        (self.cells.len(), self.cells.capacity() * std::mem::size_of::<Cell>())
    }

    pub fn from_run(run: LayoutRun<'_>, viewport: TextViewport) -> Self {
        // A glyph can cover several graphemes (ligatures), and one grapheme can
        // have several glyphs (marks, emoji). Keep only visible glyph advances.
        let mut spans = Vec::new();
        for glyph in run.glyphs {
            let top = run.line_top as i32;
            let height = run.line_height as i32;
            let cell = |l: f32, r: f32| viewport.cell(l as i32, r as i32, top, height);
            if cell(glyph.x, glyph.x + glyph.w).is_none() {
                continue;
            }
            let cluster = &run.text[glyph.start..glyph.end];
            let count = cluster.graphemes(true).count();
            for (i, (byte, _)) in cluster.grapheme_indices(true).enumerate() {
                let visual = if glyph.level.is_rtl() {
                    count - 1 - i
                } else {
                    i
                };
                let edge = |n| glyph.x + glyph.w * n as f32 / count as f32;
                if let Some(bounds) = cell(edge(visual), edge(visual + 1)) {
                    let start = glyph.start + byte;
                    spans.push((start, bounds));
                }
            }
        }
        spans.sort_unstable_by_key(|&(byte, _)| byte);
        let mut spans = spans.into_iter().peekable();
        let mut offset = 0;
        let mut cells = Vec::new();
        for (byte, grapheme) in run.text.grapheme_indices(true) {
            if spans.peek().is_none() {
                break;
            }
            let end = offset + grapheme.chars().count() as i32;
            let mut bounds = None;
            while spans
                .peek()
                .is_some_and(|&(start, _)| start < byte + grapheme.len())
            {
                let (_, rect) = spans.next().unwrap();
                bounds = Some(bounds.map_or(rect, |previous| union(previous, rect)));
            }
            if let Some(bounds) = bounds {
                cells.push(Cell {
                    offsets: offset..end,
                    bounds,
                });
            }
            offset = end;
        }
        Self { cells }
    }

    pub fn extents(&self, range: Range<i32>) -> Option<Bounds> {
        let start = self
            .cells
            .partition_point(|cell| cell.offsets.end <= range.start);
        self.cells[start..]
            .iter()
            .take_while(|cell| cell.offsets.start < range.end && !range.is_empty())
            .map(|cell| cell.bounds)
            .reduce(union)
    }

    pub fn offset_at(&self, x: i64, y: i64) -> Option<i32> {
        self.cells.iter().find_map(|cell| {
            let (l, t, w, h) = cell.bounds;
            ((i64::from(l)..i64::from(l + w)).contains(&x)
                && (i64::from(t)..i64::from(t + h)).contains(&y))
            .then_some(cell.offsets.start)
        })
    }

    /// Contiguous logical text ranges intersecting the query. Clip bits omit
    /// partially covered cells at the minimum (1) or maximum (2) edge.
    pub fn bounded(&self, area: (i64, i64, i32, i32), x_clip: u32, y_clip: u32) -> Vec<Range<i32>> {
        let (x, y, w, h) = area;
        let fits = |a: i32, len: i32, b: i64, extent: i32, clip: u32| {
            let l = i64::from(a);
            let r = l + i64::from(len);
            let end = b + i64::from(extent);
            extent > 0
                && l < end
                && b < r
                && (clip & 1 == 0 || b <= l)
                && (clip & 2 == 0 || r <= end)
        };
        let mut result: Vec<Range<i32>> = Vec::new();
        for cell in &self.cells {
            let (l, t, cw, ch) = cell.bounds;
            if fits(l, cw, x, w, x_clip) && fits(t, ch, y, h, y_clip) {
                if let Some(last) = result.last_mut().filter(|r| r.end == cell.offsets.start) {
                    last.end = cell.offsets.end;
                } else {
                    result.push(cell.offsets.clone());
                }
            }
        }
        result
    }
}
