//! Inputs that can change between explicit invalidations of the shell raster.
use super::Shell;
use chrono::NaiveDate;
use std::borrow::Cow;

#[derive(PartialEq)]
struct State {
    size: (i32, i32),
    scale: f64,
    windows: usize,
    workspace: usize,
    overview: bool,
    focused_result: Option<usize>,
    quick_open: bool,
    quick_focus: usize,
    quick_keyboard: bool,
    calendar_open: bool,
    calendar_date: NaiveDate,
    grid_open: bool,
    grid_selection: usize,
    grid_header_focus: bool,
    hovered_panel_item: Option<crate::system_focus::PanelItem>,
}

#[derive(PartialEq)]
pub(super) struct RasterKey<'a> {
    banner: Option<crate::notifications::BannerPaintKey>,
    base: Base<'a>,
}

#[derive(PartialEq)]
struct Base<'a> {
    state: State,
    clock: Cow<'a, str>,
    query: Cow<'a, str>,
    launch_error: Option<Cow<'a, str>>,
    merge_target: Option<Cow<'a, str>>,
}

impl<'a> RasterKey<'a> {
    pub fn current(
        shell: &'a Shell,
        size: (i32, i32),
        scale: f64,
        windows: usize,
        hovered_panel_item: Option<crate::system_focus::PanelItem>,
        merge_target: Option<&'a str>,
    ) -> Self {
        Self {
            banner: shell.banner().map(|b| b.paint_key()),
            base: Base {
                state: State {
                    size,
                    scale,
                    windows,
                    workspace: shell.workspace,
                    overview: shell.overview,
                    focused_result: shell.focused_result,
                    quick_open: shell.quick_open,
                    quick_focus: shell.quick_focus,
                    quick_keyboard: shell.quick_keyboard,
                    calendar_open: shell.calendar_open,
                    calendar_date: shell.calendar_date,
                    grid_open: shell.grid_open,
                    grid_selection: shell.grid_selection,
                    grid_header_focus: shell.grid_header_focus,
                    hovered_panel_item,
                },
                clock: Cow::Borrowed(shell.clock.label()),
                query: Cow::Borrowed(&shell.query),
                launch_error: shell.launch_error.as_deref().map(Cow::Borrowed),
                merge_target: merge_target.map(Cow::Borrowed),
            },
        }
    }

    pub fn continues_banner(&self, other: &RasterKey<'_>) -> bool {
        self.banner.is_some() && other.banner.is_some() && self.base == other.base
    }

    /// Only a repaint needs to keep its inputs beyond the lookup.
    pub fn into_owned(self) -> RasterKey<'static> {
        let base = self.base;
        RasterKey {
            banner: self.banner,
            base: Base {
                state: base.state,
                clock: Cow::Owned(base.clock.into_owned()),
                query: Cow::Owned(base.query.into_owned()),
                launch_error: base.launch_error.map(|s| Cow::Owned(s.into_owned())),
                merge_target: base.merge_target.map(|s| Cow::Owned(s.into_owned())),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_content_can_change_independently_of_the_panel_base() {
        let shell = Shell::default();
        let size = (900, 600);
        let desktop = RasterKey::current(&shell, size, 1.25, 2, None, None);
        let mut banner = RasterKey::current(&shell, size, 1.25, 2, None, None).into_owned();
        banner.banner = Some(crate::notifications::Banner::default().paint_key());
        assert!(banner != desktop && !banner.continues_banner(&desktop));
        assert!(banner.continues_banner(&banner));
        let mut previous = RasterKey::current(&shell, size, 1.25, 2, None, None).into_owned();
        previous.banner = banner.banner;
        banner.base.state.scale = 1.75;
        assert!(!banner.continues_banner(&previous));
        banner.base.state.scale = 1.25;
        banner.base.state.hovered_panel_item = Some(crate::system_focus::PanelItem::Activities);
        assert!(!banner.continues_banner(&previous));
        banner.base.state.hovered_panel_item = None;
        banner.base.clock = Cow::Owned("changed".into());
        assert!(!banner.continues_banner(&previous));
    }

    #[test]
    fn retained_key_tracks_text_geometry_focus_and_drag_target_independently() {
        let mut shell = Shell::default();
        shell.query = "Café:🖥".into();
        shell.launch_error = Some("name:\npath".into());
        let size = (900, 600);
        let key = RasterKey::current(&shell, size, 1.25, 2, None, Some("a:b")).into_owned();
        assert!(key == RasterKey::current(&shell, size, 1.25, 2, None, Some("a:b")));
        assert!(key != RasterKey::current(&shell, size, 1., 2, None, Some("a:b")));
        assert!(key != RasterKey::current(&shell, size, 1.25, 2, Some(crate::system_focus::PanelItem::Activities), Some("a:b")));
        assert!(key != RasterKey::current(&shell, size, 1.25, 2, None, None));
        shell.query.push('!');
        assert!(key != RasterKey::current(&shell, size, 1.25, 2, None, Some("a:b")));
        shell.query.pop();
        shell.grid_header_focus = true;
        assert!(key != RasterKey::current(&shell, size, 1.25, 2, None, Some("a:b")));
        shell.grid_header_focus = false;
        shell.launch_error = None;
        assert!(key != RasterKey::current(&shell, size, 1.25, 2, None, Some("a:b")));
    }
}
