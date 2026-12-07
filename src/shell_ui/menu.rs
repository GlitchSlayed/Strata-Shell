//! Shared popup menu viewport, hit testing and semantic allocations.
use super::semantics::{Bounds, Node, Role};
use smithay::utils::{Logical, Point, Size};

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(default)]
pub struct Style {
    pub width: i32,
    pub row_height: i32,
    pub radius: f32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            width: 232,
            row_height: 34,
            radius: 14.,
        }
    }
}

pub struct Layout {
    pub first: usize,
    pub visible: usize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub row: i32,
    pub height: i32,
}
#[derive(Default)]
pub struct Viewport {
    first: std::cell::Cell<usize>,
}

impl Viewport {
    pub fn layout(
        &self,
        anchor: Point<i32, Logical>,
        size: Size<i32, Logical>,
        rows: usize,
        selected: usize,
        style: Style,
    ) -> Layout {
        let layout = self.project(anchor, size, rows, selected, style);
        self.first.set(layout.first);
        layout
    }

    /// Resolve this output without changing the scroll position on another output.
    pub fn project(
        &self,
        anchor: Point<i32, Logical>,
        size: Size<i32, Logical>,
        rows: usize,
        selected: usize,
        style: Style,
    ) -> Layout {
        let capacity = ((size.h - 12) / style.row_height.clamp(24, 72)).max(1) as usize;
        let selected = selected.min(rows.saturating_sub(1));
        let first = self
            .first
            .get()
            .clamp(selected.saturating_sub(capacity - 1), selected)
            .min(rows.saturating_sub(capacity));
        Layout::section(anchor, size, rows.min(capacity), first, style)
    }

    pub fn scroll(&self, layout: &Layout, rows: usize, down: bool, hovered: usize) -> usize {
        let first = if down {
            layout
                .first
                .saturating_add(1)
                .min(rows.saturating_sub(layout.visible))
        } else {
            layout.first.saturating_sub(1)
        };
        self.first.set(first);
        first + (hovered - layout.first)
    }
}

impl Layout {
    fn section(
        anchor: Point<i32, Logical>,
        size: Size<i32, Logical>,
        rows: usize,
        first: usize,
        style: Style,
    ) -> Self {
        let width = style.width.clamp(128, 512).min(size.w.max(1));
        let row = style
            .row_height
            .clamp(24, 72)
            .min(((size.h - 12) / rows.max(1) as i32).max(1));
        let height = row * rows as i32 + 12;
        let x = anchor.x.clamp(0, (size.w - width).max(0));
        let y = anchor.y.clamp(0, (size.h - height).max(0));
        Self {
            first,
            visible: rows,
            x,
            y,
            width,
            row,
            height,
        }
    }
    pub fn rows(&self) -> impl Iterator<Item = (usize, Bounds)> + '_ {
        (0..self.visible).map(|offset| {
            let top = self.y + 6 + offset as i32 * self.row;
            (self.first + offset, (self.x, top, self.width, self.row))
        })
    }

    pub fn semantics(
        &self,
        id: &str,
        name: &str,
        selected: usize,
        mut row: impl FnMut(usize, Bounds) -> Node,
    ) -> Node {
        let mut menu = Node::new(
            id,
            Role::Menu,
            name,
            (self.x, self.y, self.width, self.height),
        );
        for (index, bounds) in self.rows() {
            let mut node = row(index, bounds);
            node.focused = index == selected && node.enabled && matches!(node.role, Role::MenuItem);
            menu.children.push(node);
        }
        menu
    }

    pub fn hit(&self, pos: Point<i32, Logical>) -> Option<usize> {
        if !(self.x..self.x + self.width).contains(&pos.x)
            || !(self.y + 6..self.y + self.height - 6).contains(&pos.y)
        {
            return None;
        }
        Some(self.first + ((pos.y - self.y - 6) / self.row) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inspection_preserves_scroll_and_uses_the_same_visible_hit_targets() {
        let view = Viewport::default();
        let style = Style::default();
        let anchor = (200, 180).into();
        let size = (320, 200).into();
        let first = view.layout(anchor, size, 22, 18, style).first;
        let short = view.project(anchor, (320, 90).into(), 22, 18, style);
        assert!(short.first > first);
        let layout = view.layout(anchor, size, 22, 18, style);
        assert_eq!(layout.first, first);
        let tree = layout.semantics("test", "Test", 18, |i, bounds| {
            Node::new(i.to_string(), Role::MenuItem, "Item", bounds)
        });
        assert_eq!(tree.children.len(), layout.visible);
        for node in tree.children {
            let (x, y, w, h) = node.bounds;
            let index = node.id.parse::<usize>().unwrap();
            assert_eq!(layout.hit((x, y).into()), Some(index));
            assert_eq!(layout.hit((x + w - 1, y + h - 1).into()), Some(index));
            assert_eq!(node.focused, index == 18);
        }
    }
    #[test]
    fn paged_menu_keeps_row_height_and_hits_the_last_window() {
        let layout = Viewport::default().layout(
            (300, 180).into(),
            (320, 200).into(),
            22,
            21,
            Style::default(),
        );
        assert_eq!((layout.row, layout.visible, layout.first), (34, 5, 17));
        assert_eq!(
            layout.hit((layout.x + 1, layout.y + 6 + 4 * layout.row).into()),
            Some(21)
        );
    }
    #[test]
    fn menu_fits_at_output_edge_and_maps_rows() {
        let view = Viewport::default();
        let layout = view.layout(
            (2000, 2000).into(),
            (320, 200).into(),
            7,
            6,
            Style::default(),
        );
        assert_eq!(layout.x + layout.width, 320);
        assert_eq!(layout.y + layout.height, 200);
        assert_eq!(layout.hit((319, 193).into()), Some(6));
        assert_eq!(layout.hit((319, 194).into()), None);
        assert_eq!(layout.hit((layout.x - 1, layout.y + 6).into()), None);
        let hovered = layout.hit((layout.x + 1, layout.y + 6).into()).unwrap();
        assert_eq!(hovered, 2);
        let same = view.layout(
            (2000, 2000).into(),
            (320, 200).into(),
            7,
            hovered,
            Style::default(),
        );
        assert_eq!(same.first, 2);
        let selected = view.scroll(&same, 7, false, hovered);
        assert_eq!(selected, 1);
        assert_eq!(
            view.layout(
                (0, 0).into(),
                (320, 200).into(),
                7,
                selected,
                Style::default()
            )
            .first,
            1
        );
    }
}
