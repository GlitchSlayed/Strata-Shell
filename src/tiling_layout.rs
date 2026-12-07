//! Tiling Shell's normalized layout format. Geometry is shared by the compositor and editor.
use serde::{Deserialize, Serialize};
use smithay::utils::{Logical, Rectangle};
pub const CHOOSER_COLUMNS: usize = 4;
pub type Area = Rectangle<i32, Logical>;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tile {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub groups: Vec<u32>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub id: String,
    pub tiles: Vec<Tile>,
}
impl Tile {
    pub fn area(&self, area: Area, inner: i32, outer: i32) -> Area {
        let edge = |v: f64, length: i32| (v * length as f64).round() as i32;
        let left = edge(self.x, area.size.w);
        let top = edge(self.y, area.size.h);
        let right = edge(self.x + self.width, area.size.w);
        let bottom = edge(self.y + self.height, area.size.h);
        let inset = |at_edge: bool, start: bool| {
            if at_edge {
                outer
            } else if start {
                (inner + 1) / 2
            } else {
                inner / 2
            }
        };
        let x = left + inset(left == 0, true);
        let y = top + inset(top == 0, true);
        let w = right - inset(right == area.size.w, false) - x;
        let h = bottom - inset(bottom == area.size.h, false) - y;
        Area::new(
            (
                area.loc.x + x.min(right.saturating_sub(1)).max(0),
                area.loc.y + y.min(bottom.saturating_sub(1)).max(0),
            )
                .into(),
            (w.max(1), h.max(1)).into(),
        )
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Modifier {
    None,
    #[default]
    Control,
    Alt,
    Super,
    Secondary,
}
impl Modifier {
    pub fn active(self, mask: u8) -> bool {
        match self {
            Self::None => true,
            Self::Control => mask & 1 != 0,
            Self::Alt => mask & 2 != 0,
            Self::Super => mask & 8 != 0,
            Self::Secondary => mask & 16 != 0,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeMode {
    #[default]
    Default,
    Adaptive,
    Granular,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub edge_mode: EdgeMode,
    pub suggest_layout: bool,
    pub suggest_snap: bool,
    pub suggest_edges: bool,
    pub group_switcher: bool,
    pub raise_current_monitor: bool,
    pub enabled: bool,
    pub layouts: Vec<Layout>,
    pub selected: usize,
    pub per_workspace: std::collections::BTreeMap<usize, usize>,
    pub sync_workspaces: bool,
    pub inner: i32,
    pub outer: i32,
    pub activation: Modifier,
    pub deactivation: Modifier,
    pub span: bool,
    pub span_key: Modifier,
    pub snap: bool,
    pub snap_sync: bool,
    pub threshold: i32,
    pub edges: bool,
    pub edge_offset: i32,
    pub quarter: i32,
    pub top_maximize: bool,
    pub preview_time: i32,
    pub snap_time: i32,
    pub preview_blur: bool,
    pub snap_blur: bool,
    pub border: bool,
    pub custom_border: bool,
    pub border_width: i32,
    pub round_border: bool,
    pub border_color: [u8; 3],
    pub menu: bool,
    pub indicator: bool,
    pub resize_together: bool,
    pub restore: bool,
    pub auto_tile: bool,
    pub wrap_focus: bool,
    pub focus_tiled: bool,
    pub keys: bool,
    pub raise_together: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            edge_mode: Default::default(),
            suggest_layout: false,
            suggest_snap: false,
            suggest_edges: false,
            group_switcher: true,
            raise_current_monitor: false,
            enabled: true,
            layouts: serde_json::from_str(include_str!("../assets/tiling-layouts.json")).unwrap(),
            selected: 0,
            per_workspace: Default::default(),
            sync_workspaces: false,
            inner: 16,
            outer: 8,
            activation: Modifier::Control,
            deactivation: Modifier::None,
            span: true,
            span_key: Modifier::Alt,
            snap: true,
            snap_sync: false,
            threshold: 54,
            edges: true,
            edge_offset: 16,
            quarter: 40,
            top_maximize: false,
            preview_time: 100,
            snap_time: 180,
            preview_blur: false,
            snap_blur: false,
            border: false,
            custom_border: false,
            border_width: 3,
            round_border: true,
            border_color: [236, 94, 94],
            menu: true,
            indicator: true,
            resize_together: true,
            restore: true,
            auto_tile: false,
            wrap_focus: true,
            focus_tiled: false,
            keys: true,
            raise_together: false,
        }
    }
}
impl Options {
    pub fn index(&self, workspace: usize) -> usize {
        let selected = if self.sync_workspaces {
            self.selected
        } else {
            *self.per_workspace.get(&workspace).unwrap_or(&self.selected)
        };
        selected.min(self.layouts.len().saturating_sub(1))
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.layouts.is_empty() || self.layouts.len() > 64 {
            return Err("Provide between 1 and 64 layouts".into());
        }
        let mut names = std::collections::HashSet::new();
        for layout in &self.layouts {
            if layout.id.trim().is_empty()
                || !names.insert(&layout.id)
                || layout.tiles.is_empty()
                || layout.tiles.len() > 128
            {
                return Err("Each layout needs a unique name and 1–128 tiles".into());
            }
            for (i, t) in layout.tiles.iter().enumerate() {
                if !(t.x >= 0.
                    && t.y >= 0.
                    && t.width > 0.
                    && t.height > 0.
                    && t.x + t.width <= 1.000001
                    && t.y + t.height <= 1.000001)
                {
                    return Err(format!("Tile {} lies outside {}", i + 1, layout.id));
                }
                if layout.tiles[..i].iter().any(|b| {
                    t.x + 0.000001 < b.x + b.width
                        && b.x + 0.000001 < t.x + t.width
                        && t.y + 0.000001 < b.y + b.height
                        && b.y + 0.000001 < t.y + t.height
                }) {
                    return Err(format!("Tiles overlap in {}", layout.id));
                }
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_share_odd_gaps_and_boundaries() {
        let opts = Options::default();
        opts.validate().unwrap();
        let work = Area::new((0, 32).into(), (1001, 699).into());
        let t = &opts.layouts[2].tiles;
        let l = t[0].area(work, 15, 8);
        let r = t[1].area(work, 15, 8);
        assert_eq!(l.loc.x, 8);
        assert_eq!(r.loc.x - l.loc.x - l.size.w, 15);
        assert_eq!(r.loc.x + r.size.w, 993);
        assert_eq!(l.loc.y, 40);
    }
}
