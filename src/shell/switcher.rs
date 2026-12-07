//! Paint the primary switcher and its window group above live Wayland previews.
use super::{BlurTarget, Shell};
use crate::{config::WindowSwitcherMode, output_scale::Raster, shell_ui::caption::CaptionSlot};

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct SwitcherRendering {
    icons: bool,
    captions: bool,
}

impl SwitcherRendering {
    pub(crate) fn for_device(software: bool) -> Self {
        let use_atlas = |key| match std::env::var_os(key)
            .as_deref()
            .and_then(std::ffi::OsStr::to_str)
        {
            Some("0") => true,
            Some("1") => false,
            _ => !software,
        };
        Self {
            icons: use_atlas("STRATA_PROFILE_RASTER_SWITCHER_ICONS"),
            captions: use_atlas("STRATA_PROFILE_RASTER_CAPTIONS"),
        }
    }
}

impl Shell {
    pub(crate) fn set_switcher_rendering(&mut self, rendering: SwitcherRendering) {
        if self.switcher_rendering != rendering {
            self.switcher_rendering = rendering;
            if self.switcher.is_some() {
                self.invalidate_overlay();
            }
        }
    }

    pub(super) fn draw_switcher(&mut self, pixels: &mut Raster, size: (i32, i32)) {
        let mut icons = Vec::new();
        let mut captions = Vec::new();
        let scale = pixels.scale;
        if let Some(switcher) = self.switcher.as_ref().filter(|sw| sw.popup_visible()) {
            let page = switcher.layout(size, self.theme.switcher);
            let (left, y, cell, icon) = (page.left, page.top, page.cell, page.icon);
            let bounds = page.bounds();
            self.blur_theme(BlurTarget::Switcher).draw_popover(
                pixels,
                size,
                bounds,
                self.theme.dock_radius,
                self.blur_enabled() && self.config.blur_switchers,
            );
            let member_page = switcher.member_page(size, self.theme.switcher);
            let unobscured = self.run_dialog.is_none()
                && self.window_menu.is_none()
                && self.app_menu.is_none()
                && self.capture_ui.is_none()
                && !self.screen_keyboard.visible
                && self.layout_chooser.is_none()
                && self.preview_drag.is_none()
                && self.focus.panel.is_none();
            // A member popover paints over the primary raster. Elevate only its captions.
            let foreground = self.switcher_rendering.captions && unobscured;
            let primary_foreground = foreground && member_page.is_none() && y + icon + 15 > 32;
            let entries = &switcher.entries[page.first..page.first + page.count];
            let full_icons =
                !switcher.window_mode || switcher.display == WindowSwitcherMode::AppIconOnly;
            let row = if full_icons
                && self.switcher_rendering.icons
                && unobscured
                && member_page.is_none()
                && y + 15 > 32
            {
                let mut text = self.typography.borrow_mut();
                let titles = if switcher.window_mode {
                    std::slice::from_ref(&switcher.entries[switcher.selected])
                } else {
                    entries
                };
                let slots = titles.iter().enumerate().map(|(i, entry)| {
                    let slot = if switcher.window_mode {
                        page.window_caption()
                    } else {
                        page.app_caption(i)
                    };
                    (slot, entry.title())
                });
                CaptionSlot::collect_row(slots, &mut text, pixels, 13., self.theme.foreground)
            } else {
                None
            };
            let layer_icons = row.is_some();
            let captions_ready = layer_icons && primary_foreground;
            if captions_ready {
                captions = row.unwrap_or_default();
            }
            page.draw_overflow(pixels, size, switcher.entries.len(), self.theme.foreground);
            for (i, entry) in entries.iter().enumerate() {
                let x = left + 8 + page.column(i) as i32 * cell;
                let selected = i + page.first == switcher.selected;
                if selected {
                    self.theme.draw_switcher_selection(
                        pixels,
                        (
                            x,
                            y + 6,
                            cell,
                            icon + if switcher.window_mode { 16 } else { 44 },
                        ),
                        switcher.member.is_none(),
                        self.config.high_contrast,
                    );
                }
                let center = x + cell / 2;
                if entry.members.len() > 1 || (selected && switcher.member.is_some()) {
                    let mut color = self.theme.foreground;
                    if !selected {
                        color[3] = (u16::from(color[3]) * 4 / 5) as u8;
                    }
                    for row in 0..4 {
                        let half = 3 - row;
                        crate::theme::rounded(
                            pixels,
                            size,
                            (center - half, y + icon + 50 + row, 2 * half + 1, 1),
                            0.,
                            color,
                        );
                    }
                }
                let placement = match (switcher.window_mode, switcher.display) {
                    (true, WindowSwitcherMode::ThumbnailOnly) => None,
                    (true, WindowSwitcherMode::Both) => Some((page.badge_slot(i), true)),
                    _ => {
                        let slot = page.icon_slot(i);
                        let layered = layer_icons && slot.fits((x, y + 15, cell, icon), scale);
                        Some((slot, layered))
                    }
                };
                if let Some((slot, layered)) = placement {
                    slot.paint(
                        &mut self.icons.borrow_mut(),
                        pixels,
                        &entry.icon,
                        &self.config.icon_theme,
                        self.theme.foreground,
                        layered.then_some(&mut icons),
                    );
                }
                if !switcher.window_mode && !captions_ready {
                    page.app_caption(i).paint(
                        &mut self.typography.borrow_mut(),
                        pixels,
                        size,
                        entry.title(),
                        13.,
                        self.theme.foreground,
                        primary_foreground.then_some(&mut captions),
                    );
                }
            }
            if switcher.window_mode && !captions_ready {
                page.window_caption().paint(
                    &mut self.typography.borrow_mut(),
                    pixels,
                    size,
                    switcher.entries[switcher.selected].title(),
                    13.,
                    self.theme.foreground,
                    primary_foreground.then_some(&mut captions),
                );
            }
            if let Some(page) = member_page {
                self.theme
                    .draw_popover(pixels, size, page.bounds(), self.theme.dock_radius, false);
                let members = &switcher.entries[switcher.selected].members;
                page.draw_overflow(pixels, size, members.len(), self.theme.foreground);
                for (i, (_, title)) in members.iter().enumerate().skip(page.first).take(page.count)
                {
                    let x = page.left + 8 + page.column(i - page.first) as i32 * page.cell;
                    if switcher.member == Some(i) {
                        self.theme.draw_switcher_selection(
                            pixels,
                            (x, page.top + 5, page.cell, page.icon + 38),
                            true,
                            self.config.high_contrast,
                        );
                    }
                    let slot = page.member_caption(i - page.first);
                    slot.paint(
                        &mut self.typography.borrow_mut(),
                        pixels,
                        size,
                        title,
                        13.,
                        self.theme.foreground,
                        (foreground && slot.bounds.1 > 32).then_some(&mut captions),
                    );
                }
            }
        }
        self.switcher_icons.replace(icons);
        self.switcher_caption.replace(captions);
    }
}
