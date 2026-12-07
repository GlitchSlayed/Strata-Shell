//! Geometry inputs for the compositor-owned Quick Settings surface.
use super::{Direction, Layout, SliderStyle, Style, TILE_ORDER};
use arrayvec::ArrayVec;

#[derive(Clone, Copy, PartialEq)]
pub struct LayoutStyle {
    pub(super) width: i32,
    pub(super) padding: i32,
    pub(super) gap: i32,
    pub(super) tile_height: i32,
    pub(super) slider: SliderStyle,
}

impl From<Style> for LayoutStyle {
    fn from(style: Style) -> Self {
        Self {
            width: style.width,
            padding: style.padding,
            gap: style.gap,
            tile_height: style.tile_height,
            slider: style.slider,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Density {
    Full,
    Compact,
    /// Space below the main panel needed by the notification island and its margin.
    Adaptive {
        reserved: i32,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub struct Avatar {
    pub pill: bool,
    pub end: bool,
}

#[derive(Clone, PartialEq)]
pub struct LayoutProps {
    pub size: (i32, i32),
    pub style: LayoutStyle,
    pub error: bool,
    pub bluetooth: bool,
    pub modes: usize,
    pub airplane: bool,
    pub battery: bool,
    pub microphone: bool,
    pub brightness: bool,
    pub audio_limit: u8,
    pub device_counts: [usize; 2],
    pub selection: Option<(Direction, usize)>,
    pub density: Density,
    pub compact_volume: bool,
    pub compact_brightness: bool,
    pub compact_double: bool,
    pub expand_button: bool,
    pub tile_order: ArrayVec<usize, { TILE_ORDER.len() }>,
    pub avatar: Option<Avatar>,
    pub power_rows: Option<usize>,
    pub rtl: bool,
}

impl LayoutProps {
    pub fn saved_order(saved: &[usize]) -> ArrayVec<usize, { TILE_ORDER.len() }> {
        let mut order = ArrayVec::new();
        for &id in saved {
            if TILE_ORDER.contains(&id) && !order.contains(&id) {
                order.push(id);
            }
        }
        order
    }

    pub fn layout(&self) -> Layout {
        let mut layout = Layout::new(
            self.size,
            self.style,
            self.error,
            self.bluetooth,
            self.modes,
            self.airplane,
        );
        let compact = match self.density {
            Density::Full => false,
            Density::Compact => true,
            Density::Adaptive { reserved } => {
                let (_, y, _, h) = layout.bounds_with_sliders(self.microphone, self.brightness);
                y + h + reserved > self.size.1
            }
        };
        layout.audio_limit = self.audio_limit;
        if !self.tile_order.is_empty() {
            layout.tile_ids.sort_by_key(|id| {
                self.tile_order
                    .iter()
                    .position(|saved| saved == id)
                    .unwrap_or(usize::MAX)
            });
        }
        layout = layout.with_sliders(
            self.microphone,
            self.brightness && (!compact || self.compact_brightness),
        );
        if compact {
            layout = layout.compact(self.compact_volume, self.compact_double);
        }
        for (direction, count) in [Direction::Output, Direction::Input]
            .into_iter()
            .zip(self.device_counts)
        {
            let selected = self
                .selection
                .filter(|(d, _)| *d == direction)
                .map(|(_, i)| i);
            layout = layout.device_menu(direction, self.size, count, selected);
        }
        if self.expand_button && self.power_rows.is_none() {
            let (x, y, w, h) = layout.bounds;
            layout.expand = Some((x + 8, y + h - 3, w - 16, 26));
            layout.bounds.3 += 28;
        }
        if self.rtl
            && let Some(buttons) = &mut layout.page_buttons
        {
            buttons.swap(0, 1);
        }
        let battery_space = if self.battery { 72 } else { 0 };
        layout.arrange_header(battery_space + if self.avatar.is_some() { 48 } else { 0 });
        if let Some(avatar) = self.avatar {
            let (x, y, _, h) = layout.header_controls().next().unwrap().1;
            let left = layout.audio.0;
            let width =
                (if avatar.pill { 128 } else { 40 }).min((x - left - 8 - battery_space).max(0));
            if width >= 32 {
                layout.avatar = Some((if avatar.end { x - 8 - width } else { left }, y, width, h));
            }
        }
        match self.power_rows {
            Some(rows) => layout.power_page(rows, self.rtl),
            None => layout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        quick_settings::{EXPAND, Hit},
        shell_components::Components,
    };
    use std::sync::Arc;

    fn full() -> LayoutProps {
        LayoutProps {
            size: (1280, 720),
            style: Style::default().into(),
            error: false,
            bluetooth: true,
            modes: 3,
            airplane: true,
            battery: true,
            microphone: true,
            brightness: true,
            audio_limit: 100,
            device_counts: [12, 4],
            selection: None,
            density: Density::Full,
            compact_volume: true,
            compact_brightness: false,
            compact_double: false,
            expand_button: false,
            tile_order: ArrayVec::new(),
            avatar: None,
            power_rows: None,
            rtl: false,
        }
    }

    #[test]
    fn paint_and_redundant_saved_tiles_preserve_the_snapshot() {
        let nodes = Components::default();
        let mut props = full();
        props.tile_order = LayoutProps::saved_order(&[2, 1]);
        let original = nodes.quick_settings(props.clone());
        props.style = Style {
            radius: 0.,
            toggle_radius: 6.,
            tile_fill: Some([0; 4]),
            ..Style::default()
        }
        .into();
        props.tile_order = LayoutProps::saved_order(&[usize::MAX, 2, 2, 1, 1]);
        assert!(Arc::ptr_eq(&original, &nodes.quick_settings(props.clone())));
        props.brightness = false;
        let updated = nodes.quick_settings(props);
        assert!(original.brightness.is_some());
        assert!(updated.brightness.is_none());
        assert!(!Arc::ptr_eq(&original, &updated));
    }

    #[test]
    fn adaptive_density_switches_only_when_history_no_longer_fits() {
        let mut props = full();
        let (_, top, _, height) = props.layout().bounds;
        let remaining = props.size.1 - (top + height);
        props.density = Density::Adaptive {
            reserved: remaining,
        };
        assert!(!props.layout().compact);
        props.density = Density::Adaptive {
            reserved: remaining + 1,
        };
        let reduced = props.layout();
        assert!(reduced.compact);
        assert!(reduced.brightness.is_none());
        props.density = Density::Full;
        props.size.1 = height - 1;
        assert!(!props.layout().compact);
    }

    #[test]
    fn demand_footer_audio_pages_and_power_rows_publish_current_hit_targets() {
        let nodes = Components::default();
        let mut props = full();
        props.density = Density::Compact;
        props.expand_button = true;
        props.selection = Some((Direction::Output, 11));
        let compact = nodes.quick_settings(props.clone());
        let (x, y, _, _) = compact.expand.unwrap();
        assert!(matches!(compact.hit(x + 1, y + 1), Hit::Control(EXPAND)));
        assert!(compact.devices.iter().any(|(id, _)| *id == 11));
        props.rtl = true;
        let rtl = nodes.quick_settings(props.clone());
        let [prev, next] = compact.page_buttons.unwrap();
        assert_eq!(rtl.page_buttons, Some([next, prev]));
        props.power_rows = Some(4);
        let power = nodes.quick_settings(props);
        assert!(power.expand.is_none());
        let (x, y, _, _) = power.power_rows.as_ref().unwrap()[2];
        assert!(matches!(power.hit(x + 2, y + 2), Hit::PowerRow(2)));
        assert!(matches!(
            power.hit(power.gear.0 + 1, power.gear.1 + 1),
            Hit::PowerBack
        ));
    }
}
