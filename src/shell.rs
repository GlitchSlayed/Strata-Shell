//! Compositor-owned UI. Cached rasterization; GLES composes shell and client surfaces.
mod semantics;
mod raster_key;
mod switcher;
pub(crate) use switcher::SwitcherRendering;
use raster_key::RasterKey;

use crate::typography::TextStyle::Tabular;
use crate::calendar::Section;
use crate::app_folders::{Folders, Item as GridItem};
use crate::config::BlurTarget;
use crate::system_focus::PanelItem;
use crate::quick_settings::Direction;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq)]
pub struct BlurRegion {
    pub target: BlurTarget,
    pub rect: (i32, i32, i32, i32),
    pub radius: f32,
}

#[derive(Default, PartialEq)]
pub struct BlurRegions {
    pub popup: Option<BlurRegion>,
    pub banner: Option<BlurRegion>,
}

impl BlurRegions {
    pub fn iter(&self) -> impl Iterator<Item = &BlurRegion> {
        self.popup.iter().chain(self.banner.iter())
    }
}

fn rects_intersect((left, top, width, height): (i32, i32, i32, i32), (x, y, w, h): (i32, i32, i32, i32)) -> bool {
    left < x + w && x < left + width && top < y + h && y < top + height
}

impl BlurRegion {
    pub fn physical(self, scale: f64) -> Self {
        Self { rect: crate::output_scale::rect(self.rect, scale), radius: self.radius * scale as f32, ..self }
    }
}

struct PaintedShell {
    key: RasterKey<'static>,
    buffer: MemoryRenderBuffer,
    panel: Option<PaintedPanel>,
}

struct PaintedPanel {
    rows: crate::output_scale::RasterPrefix,
    layout: std::sync::Arc<crate::panel::Layout>,
}

pub struct Shell {
    pub components: crate::shell_components::Components,
    sound_settings: Option<gio::Settings>,
    clock: crate::wall_clock::Clock,
    clock_text_width: i32,
    pub audio_limit: u8,
    pub osd: Option<crate::osd::Display>,
    pub layout_chooser: Option<usize>,
    pub tiling_preview:crate::tiling::Preview,
    pub preview_drag: Option<crate::window_picker::Drag>,
    pub uninstall:Option<crate::app_menu::Operation>,
    pub(crate) terminal_install: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    pub app_menu: Option<crate::app_menu::Menu>,
    pub screen_keyboard: crate::screen_keyboard::Keyboard,
    pub animations_enabled: bool,
    pub wallpaper:crate::wallpaper::Selection,
    background_settings:Option<gio::Settings>,
    pub(crate) desktop_settings: Option<gio::Settings>,
    pub avatar: crate::avatar::Avatar,
    pub island: crate::island::Island,
    calendar_columns_cache: std::cell::Cell<Option<((i32, i32), crate::calendar::Columns)>>,
    pub notifications: Option<crate::notifications::Service>,
    pub dash: Vec<crate::dash::Item>,
    pub dash_dirty: bool,
    pub running_app_ids: Vec<String>,
    pub focused_dash_app: Option<String>,
    pub last_super_tap: Option<u32>,
    pub focus: crate::system_focus::ShellFocus,
    pub capture_ui: Option<crate::capture::Selection>,
    pub recording: bool,
    pub super_tap: bool,
    pub run_dialog: Option<crate::run_dialog::Dialog>,
    pub command_history: crate::command_history::History,
    pub window_menu: Option<crate::window_menu::Menu>,
    pub picker_cache: crate::window_picker::Cache,
    pub tiles: Vec<crate::window_picker::Tile>,
    pub tile_selection: usize,
    pub picker_controls_visible: bool,
    pub switcher: Option<crate::window_switcher::Switcher>,
    pub minimized: Vec<Vec<crate::window_switcher::SavedWindow>>,
    pub panel_hidden: bool,
    pub window_near_panel: bool,
    pub night_temperature: Option<u16>,
    pub rfkill: crate::rfkill::Monitor,
    pub night_schedule: strata_shell::night_light::Schedule,
    pub sticky: Vec<smithay::desktop::Window>,
    pub desktop_hidden: Vec<crate::window_bindings::HiddenDesktop>,
    pub axis_restore: Vec<(smithay::desktop::Window, bool, i32, i32)>,
    pub(crate) fullscreen_restore: std::collections::HashMap<smithay::desktop::Window, crate::window_outputs::FullscreenPlacement>,
    pub restore_geometry: Vec<(
        smithay::desktop::Window,
        smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    )>,
    pub calendar_open: bool,
    pub calendar_preferences: crate::calendar::Preferences,
    pub calendar_date: chrono::NaiveDate,
    pub clocks: crate::clock_locations::Clocks,
    pub weather: crate::weather::Weather,
    pub agenda: Option<crate::agenda::Agenda>,
    expanded_session: bool,
    all_compact_tiles: bool,
    pub tile_drag: Option<(usize, i32, i32)>,
    pub clock_page: usize,
    clock_page_changed: Option<std::time::Instant>,
    pub calendar_focus: Section,
    index: crate::search_index::Index,
    indexer: crate::search_index::Worker,
    pub index_ready: bool,
    pub quick_open: bool,
    pub power_menu: Option<crate::power::Menu>,
    power_request: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    pub quick_focus: usize,
    pub slider_drag: Option<(crate::quick_settings::Slider, u8)>,
    pub quick_keyboard: bool,
    pub device_selection: Option<(Direction, String)>,
    pub system: crate::quick_settings::Service,
    last_system_check: std::time::Instant,
    pub applications: Vec<crate::applications::Application>,
    pub focused_result: Option<usize>,
    pub launch_error: Option<String>,
    pending_launches: Vec<(String, std::process::Child)>,
    pub revision: u64,
    semantic_changes: u64,
    pub overview: bool,
    pub grid_open: bool,
    pub grid_selection: usize,
    pub grid_header_focus: bool,
    pub grid_order: Vec<GridItem>,
    pub folders: Folders,
    parent_grid: Vec<GridItem>,
    pub folder_backdrop: Option<MemoryRenderBuffer>,
    pub open_folder: Option<String>,
    pub folder_edit: Option<String>,
    pub folder_select_all: bool,
    pub grid_key_press: Option<crate::app_grid::KeyPress>,
    pub grid_press: Option<crate::app_grid::Press>,
    last_overview: bool,
    pub query: String,
    pub workspace: usize,
    dynamic_workspace_settings: Option<gio::Settings>,
    fixed_workspace_settings: Option<gio::Settings>,
    fixed_count: Option<usize>,
    pub workspace_lifetimes: Vec<crate::workspace_lifetime::Lifetime>,
    pub parked: Vec<Vec<crate::window_switcher::SavedWindow>>,
    pub config: crate::config::Config,
    config_watch:crate::config_watch::Watch,
    last_config_check: std::time::Instant,
    pub theme: crate::theme::Theme,
    pub(crate) typography: RefCell<crate::typography::Typography>,
    font_preferences: crate::typography::FontPreferences,
    icons: RefCell<crate::icons::Icons>,
    cached: Option<PaintedShell>,
    pub switcher_icons: crate::shell_ui::sprites::SpriteBatch,
    pub switcher_caption: crate::shell_ui::sprites::CaptionBatch,
    switcher_rendering: SwitcherRendering,
    pub overview_chrome: Option<MemoryRenderBuffer>,
    pub banner_underlay: Option<MemoryRenderBuffer>,
}
fn workspace_preference(config: &crate::config::Config, dynamic: Option<&gio::Settings>, fixed: Option<&gio::Settings>) -> Option<usize> {
    use gio::prelude::SettingsExt;
    let dynamic = dynamic.map_or(config.dynamic_workspaces, |s| s.boolean("dynamic-workspaces"));
    (!dynamic).then(|| fixed.map_or(config.fixed_workspaces.clamp(1, 36), |s| s.int("num-workspaces").clamp(1, 36) as usize))
}

impl Default for Shell {
    fn default() -> Self {
        Self::new(false, None)
    }
}

impl Shell {
    pub fn new(shared_appearance: bool, settings_ready: Option<smithay::reexports::calloop::ping::Ping>) -> Self {
        let (config_watch, config) = crate::config_watch::Watch::start(shared_appearance, settings_ready);
        let setting = |id, key| gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(id, true)).filter(|schema| schema.has_key(key))
            .map(|schema| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None));
        let dynamic_workspace_settings = setting("org.gnome.mutter", "dynamic-workspaces");
        let fixed_workspace_settings = setting("org.gnome.desktop.wm.preferences", "num-workspaces");
        let fixed_count = workspace_preference(&config, dynamic_workspace_settings.as_ref(), fixed_workspace_settings.as_ref());
        let workspace_count = fixed_count.unwrap_or(2);
        let theme = crate::theme::Theme::for_shell(&config);
        let desktop_settings = gio::SettingsSchemaSource::default()
            .and_then(|s| s.lookup("org.gnome.desktop.interface", true))
            .filter(|s| s.has_key("enable-animations"))
            .map(|s| gio::Settings::new_full(&s, gio::SettingsBackend::NONE, None));
        let background_settings=gio::SettingsSchemaSource::default().and_then(|s|s.lookup("org.gnome.desktop.background",true)).map(|s|gio::Settings::new_full(&s,gio::SettingsBackend::NONE,None));
        let mut typography = crate::typography::Typography::default();
        let mut font_preferences = crate::typography::FontPreferences::new(desktop_settings.as_ref());
        font_preferences.apply(&mut typography, &config);
        let wallpaper=crate::wallpaper::Selection::read(background_settings.as_ref(),config.light);
        let sound_settings = strata_shell::sound_preferences::settings();
        Self {
            components: Default::default(),
            clock_text_width: 0,
            clock: crate::wall_clock::Clock::new(&config, desktop_settings.as_ref()),
            audio_limit: strata_shell::sound_preferences::maximum(sound_settings.as_ref()),
            sound_settings,
            layout_chooser: None,
            tiling_preview:Default::default(),
            preview_drag: None,
            uninstall:None,app_menu: None,
            terminal_install: None,
            screen_keyboard: Default::default(),
            avatar: Default::default(),
            island: Default::default(),
            calendar_columns_cache: Default::default(),
            notifications: None,
            animations_enabled: true,
            desktop_settings,wallpaper,background_settings,
            dash: crate::dash::favorites(),
            dash_dirty: true,
            running_app_ids: Vec::new(),
            focused_dash_app: None,
            last_super_tap: None,
            focus: Default::default(),
            capture_ui: None,
            recording: false,
            super_tap: false,
            window_menu: None,
            run_dialog: None,
            command_history: crate::command_history::History::load(),
            picker_cache: Default::default(),
            tiles: Vec::new(),
            tile_selection: 0,
            picker_controls_visible: false,
            switcher: None,
            minimized: vec![Vec::new(); workspace_count],
            panel_hidden: false,
            window_near_panel: false,
            night_temperature: None,
            night_schedule: Default::default(),
            rfkill: Default::default(),
            sticky: Vec::new(),
            desktop_hidden: vec![Default::default(); workspace_count],
            axis_restore: Vec::new(),
            fullscreen_restore: Default::default(),
            restore_geometry: Vec::new(),
            calendar_open: false,
            calendar_preferences: Default::default(),
            osd: None,
            calendar_date: chrono::Local::now().date_naive(),
            clocks: Default::default(),
            weather: Default::default(),
            agenda: None,
            expanded_session: false,
            all_compact_tiles: false,
            tile_drag: None,
            clock_page: 0,
            clock_page_changed: None,
            calendar_focus: Section::Dates,
            index: Default::default(),
            indexer: Default::default(),
            index_ready: false,
            quick_open: false,
            power_menu: None,
            power_request: None,
            quick_focus: 0,
            slider_drag: None,
            quick_keyboard: false,
            device_selection: None,
            system: Default::default(),
            last_system_check: std::time::Instant::now() - std::time::Duration::from_secs(10),
            applications: Vec::new(),
            focused_result: None,
            launch_error: None,
            pending_launches: Vec::new(),
            revision: 0,
            semantic_changes: 0,
            overview: false,
            grid_open: false,
            grid_selection: 0,
            grid_header_focus: false,
            grid_order: Vec::new(),
            folders: Folders::default(),
            parent_grid: Vec::new(),
            folder_backdrop: None,
            open_folder: None,
            folder_edit: None,
            folder_select_all: false,
            grid_key_press: None,
            grid_press: None,
            last_overview: false,
            query: String::new(),
            workspace: 0,
            workspace_lifetimes: (0..workspace_count).map(|_| Default::default()).collect(),
            dynamic_workspace_settings, fixed_workspace_settings, fixed_count,
            parked: vec![Vec::new(); workspace_count],
            config,
            config_watch,
            last_config_check: std::time::Instant::now() - std::time::Duration::from_secs(2),
            theme,
            typography: RefCell::new(typography),
            font_preferences,
            icons: RefCell::new(Default::default()),
            cached: None,
            overview_chrome: None,banner_underlay: None,switcher_icons: Default::default(),switcher_caption: Default::default(),
            switcher_rendering: Default::default(),
        }
    }
}
impl Shell {
    fn banner(&self) -> Option<std::cell::Ref<'_, crate::notifications::Banner>> {
        if self.quick_open || self.calendar_open {
            return None;
        }
        self.notifications
            .as_ref()?
            .current(self.config.do_not_disturb)
    }
    pub fn banner_hit(&self, size: (i32, i32), px: i32, py: i32) -> bool {
        let Some(b) = self.banner() else { return false };
        b.contains(size, (px, py), &mut self.typography.borrow_mut())
    }
    pub fn blur_theme(&self, target: BlurTarget) -> crate::theme::Theme {
        self.theme.for_blur_target(&self.config, target)
    }

    fn quick_background_rect(&self, size: (i32, i32)) -> (i32, i32, i32, i32) {
        let bounds = self.quick_layout(size).bounds;
        if self.config.notify_layout == crate::config::NotificationLayout::Merged {
            if let Some(l) = self.island_layout(size) {
                return (bounds.0, bounds.1, bounds.2, l.rect.1 + l.rect.3 - bounds.1);
            }
        }
        bounds
    }
    pub(crate) fn has_banner(&self) -> bool {
        self.banner().is_some()
    }

    pub fn panel_only(&self) -> bool {
        !self.quick_open && !self.calendar_open && !self.has_banner()
            && self.osd.is_none() && self.switcher.is_none() && self.can_sample_panel_raster()
    }

    // Direct cycling reorders the captured desktop and adds an outline,
    // without a switcher popup. Never reuse the previous window snapshot.
    pub(crate) fn can_sample_panel_raster(&self) -> bool {
        !self.overview && self.banner_underlay.is_none()
            && self.switcher.as_ref().is_none_or(|sw| sw.direct.is_some())
            && self.no_active_manipulation()
    }

    /// Overview layout and panel popovers publish their changes with the shell raster.
    /// Active manipulations still take the full scene path while their targets settle.
    pub fn can_reuse_scene_snapshot(&self) -> bool {
        self.osd.is_none() && self.switcher.is_none() && self.no_active_manipulation()
    }

    fn no_active_manipulation(&self) -> bool {
        self.preview_drag.is_none() && self.grid_press.is_none() && self.folder_edit.is_none()
            && self.run_dialog.is_none() && self.window_menu.is_none()
            && self.app_menu.is_none() && self.layout_chooser.is_none() && self.capture_ui.is_none()
            && !self.screen_keyboard.visible && self.tiling_preview == Default::default()
    }

    pub fn unobstructed_picker(&self) -> bool {
        self.overview && !self.grid_open && self.query.is_empty()
            && !self.quick_open && !self.calendar_open && self.layout_chooser.is_none()
            && self.run_dialog.is_none() && self.window_menu.is_none() && self.app_menu.is_none()
            && self.switcher.is_none() && self.capture_ui.is_none() && self.preview_drag.is_none()
            && !self.screen_keyboard.visible && self.banner().is_none()
    }

    pub fn blur_enabled(&self) -> bool {
        let profile = self.system.state.modes.as_ref().and_then(|m| m.active);
        self.config.blur_enabled(profile == Some(crate::power_profiles::Profile::PowerSaver))
    }

    fn popup_region(&self, size: (i32, i32)) -> Option<(BlurRegion, bool)> {
        let (target, rect, radius, enabled) = if let Some(dialog) = &self.run_dialog {
            (BlurTarget::RunDialog, dialog.rect(size, self.theme.run_dialog), self.theme.run_dialog.radius, self.config.blur_dialogs)
        } else if let Some(menu) = &self.app_menu {
            let l = menu.layout(size.into(), self.theme.window_menu);
            (BlurTarget::WindowMenu, (l.x, l.y, l.width, l.height), self.theme.window_menu.radius, self.config.blur_dialogs)
        } else if let Some(menu) = &self.window_menu {
            let l = menu.layout(size.into(), self.theme.window_menu);
            (BlurTarget::WindowMenu, (l.x, l.y, l.width, l.height), self.theme.window_menu.radius, self.config.blur_dialogs)
        } else if let Some(sw) = self.switcher.as_ref().filter(|sw| sw.popup_visible()) {
            let p = sw.layout(size, self.theme.switcher);
            (BlurTarget::Switcher, p.bounds(), self.theme.dock_radius, self.config.blur_switchers)
        } else if self.quick_open {
            (BlurTarget::QuickSettings, self.quick_background_rect(size), self.theme.quick_settings.radius, self.config.blur_quick_settings)
        } else if self.calendar_open {
            (BlurTarget::Calendar, self.calendar_rect(size.0, size.1), self.theme.calendar_radius, self.config.blur_calendar)
        } else {
            return None;
        };
        Some((BlurRegion { target, rect, radius }, enabled))
    }

    pub fn blur_regions(&self, size: (i32, i32)) -> BlurRegions {
        if !self.blur_enabled() { return BlurRegions::default(); }
        let popup = self.popup_region(size);
        let banner = self.banner().filter(|_| self.config.blur_notifications).map(|banner| {
            let rect = banner.layout(size, &mut self.typography.borrow_mut()).rect;
            BlurRegion { target: BlurTarget::Notification, rect, radius: self.config.notification_corner_radius.into() }
        });
        BlurRegions { popup: popup.filter(|(_, enabled)| *enabled).map(|(p, _)| p), banner }
    }

    pub fn refresh_app_catalog(&mut self){self.indexer.refresh();self.dash_dirty=true;self.invalidate_overlay();}
    pub fn clear_search(&mut self) {
        self.query.clear();
        self.focused_result = None;
        self.launch_error = None;
        self.invalidate_overlay();
    }

    pub fn overview_escape(&mut self) {
        if !self.query.is_empty() {
            self.clear_search();
        } else if self.open_folder.is_some() {
            self.leave_folder();
        } else if self.grid_open {
            self.grid_open = false;
            self.launch_error = None;
        } else {
            self.overview = false;
        }
    }

    fn refresh_font(&mut self) {
        let typography = self.typography.get_mut();
        if self.font_preferences.apply(typography, &self.config) {
            if let Some(dialog) = &mut self.run_dialog { dialog.update_font(typography); }
            self.invalidate_overlay();
        }
    }
    pub fn grid_key(&self, item: GridItem) -> &str {
        match item {
            GridItem::App(i) => &self.applications[i].id,
            GridItem::Folder(i) => &self.folders.entries[i].key,
        }
    }
    pub fn grid_key_target(&self) -> Option<GridItem> {
        (self.overview && self.grid_open && self.query.is_empty() && self.folder_edit.is_none()
            && !self.quick_open && !self.calendar_open && self.layout_chooser.is_none()
            && self.run_dialog.is_none() && self.window_menu.is_none() && self.app_menu.is_none()
            && self.switcher.is_none() && self.capture_ui.is_none() && self.power_menu.is_none()
            && self.focus.panel.is_none() && self.focus.banner.is_none())
            .then(|| if self.grid_header_focus {
                self.folder_index().map(GridItem::Folder)
            } else {
                self.grid_order.get(self.grid_selection).copied()
            }).flatten()
    }

    pub fn cancel_grid_key(&mut self) {
        if self.grid_key_press.take().is_some() { self.invalidate_overlay(); }
    }

    fn selected_grid_key(&self) -> Option<String> {
        self.grid_order.get(self.grid_selection).map(|&item| self.grid_key(item).to_owned())
    }
    pub fn overview_blur_target(&self) -> Option<BlurTarget> {
        if !self.overview || !self.blur_enabled() {
            return None;
        }
        if self.grid_open && self.query.is_empty() && self.folder_index().is_some() {
            self.config.blur_app_folders.then_some(BlurTarget::AppFolder)
        } else {
            self.config.blur_overview.then_some(BlurTarget::Overview)
        }
    }
    pub fn folder_source_cell(&self, size: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
        let folder = self.folder_index()?;
        let index = self.parent_grid.iter().position(|item| matches!(item, GridItem::Folder(i) if *i == folder))?;
        let grid = self.components.grid(size.0, size.1, self.theme.app_grid, false);
        let (x, y) = grid.origin(index);
        Some((x, y, grid.style.cell_width, grid.style.cell_height))
    }

    pub fn folder_index(&self) -> Option<usize> {
        let key = self.open_folder.as_ref()?;
        self.folders.entries.iter().position(|f| f.key == *key && !f.members.is_empty())
    }
    pub fn edit_folder_name(&mut self) {
        if let Some(i) = self.folder_index() {
            self.grid_header_focus = true;
            self.folder_edit = Some(self.folders.entries[i].name.clone());
            self.folder_select_all = true;
            self.invalidate_overlay();
        }
    }

    pub fn finish_folder_name(&mut self) {
        let Some(draft) = self.folder_edit.take() else { return };
        let name = draft.trim();
        if let Some(i) = self.folder_index()
            && !name.is_empty() && name != self.folders.entries[i].name
            && let Err(error) = self.folders.rename(i, name)
        {
            self.launch_error = Some(error.to_string());
            self.folder_edit = Some(draft);
        }
        self.invalidate_overlay();
    }

    fn draw_grid_cells(&self, pixels: &mut crate::output_scale::Raster, size: (i32, i32),
        layout: &crate::app_grid::Grid, order: &[GridItem], first: usize, selected: Option<usize>,
        system_theme: crate::theme::Theme, merge_target: Option<&str>) {
        for (index, &item) in order
            .iter()
            .enumerate()
            .skip(first)
            .take(layout.capacity())
        {
            let (x, y) = layout.origin(index);
            let held = selected == Some(index) && self.grid_key_press.as_ref().is_some_and(|press| press.item == self.grid_key(item));
            if selected == Some(index) {
                crate::theme::rounded(
                    pixels,
                    size,
                    (
                        x + 2,
                        y + 1,
                        layout.style.cell_width - 4,
                        layout.style.cell_height - 4,
                    ),
                    12.,
                    if held { system_theme.accent } else { system_theme.raised },
                );
            }
            let ink = if held { system_theme.on_accent() } else { system_theme.foreground };
            let icon = layout.style.icon_size;
            let left = x + (layout.style.cell_width - icon) / 2;
            let name = match item {
                GridItem::App(i) => {
                    let app = &self.applications[i];
                    if merge_target == Some(app.id.as_str()) {
                        crate::theme::rounded(pixels, size, (left, y + 5, icon, icon), 9., system_theme.accent);
                        let mini = ((icon - 8) / 2).max(1);
                        self.icon(pixels, size, (left + 3, y + 8), &app.icon, mini as u16, ink);
                        if let Some(source) = self.grid_press.as_ref().and_then(|p| self.applications.iter().find(|a| a.id == p.app)) {
                            self.icon(pixels, size, (left + mini + 5, y + 8), &source.icon, mini as u16, ink);
                        }
                    } else {
                        self.icon(pixels, size, (left, y + 5), &app.icon, icon as u16, ink);
                    }
                    if self.app_running(app.id.trim_end_matches(".desktop")) {
                        crate::dash::draw_running_dot(pixels, size, x + layout.style.cell_width / 2,
                            y + layout.style.cell_height - 7, ink);
                    }
                    &app.name
                }
                GridItem::Folder(i) => {
                    let folder = &self.folders.entries[i];
                    crate::theme::rounded(pixels, size, (left, y + 5, icon, icon), 9., system_theme.raised);
                    let mini = ((icon - 8) / 2).max(1);
                    for (slot, &index) in folder.members.iter().take(4).enumerate() {
                        self.icon(pixels, size, (left + 3 + slot as i32 % 2 * (mini + 2),
                            y + 8 + slot as i32 / 2 * (mini + 2)), &self.applications[index].icon, mini as u16, ink);
                    }
                    &folder.name
                }
            };
            let mut typography = self.typography.borrow_mut();
            let label = typography.fit(name, 13., layout.style.cell_width - 10);
            typography.draw(
                pixels,
                size,
                (
                    x + layout.style.cell_width / 2,
                    y + layout.style.icon_size + 10,
                ),
                &label,
                13.,
                ink,
                true,
            );
        }
    }

    pub fn enter_folder(&mut self, index: usize) {
        self.grid_header_focus = false;
        self.open_folder = Some(self.folders.entries[index].key.clone());
        self.grid_selection = 0;
        self.refresh_grid_order(None);
        self.invalidate_overlay();
    }
    pub fn leave_folder(&mut self) {
        self.grid_header_focus = false;
        self.folder_edit = None;
        if let Some(key) = self.open_folder.take() {
            self.refresh_grid_order(Some(&key));
            self.invalidate_overlay();
        }
    }
    fn refresh_grid_order(&mut self, selected: Option<&str>) {
        let mut items = Vec::new();
        let mut grouped = vec![false; self.applications.len()];
        for (i, f) in self.folders.entries.iter().enumerate().filter(|(_, f)| !f.members.is_empty()) {
            items.push(GridItem::Folder(i));
            for &index in &f.members { grouped[index] = true; }
        }
        items.extend((0..grouped.len()).filter(|&i| !grouped[i]).map(GridItem::App));
        if items.iter().any(|item| matches!(item, GridItem::Folder(_))) {
            let name = |item| match item {
                GridItem::Folder(i) => &self.folders.entries[i].name,
                GridItem::App(i) => &self.applications[i].name,
            };
            items.sort_by_cached_key(|item| name(*item).to_lowercase());
        }
        let ordered: Vec<_> = crate::app_grid::order(items.iter().map(|&item| self.grid_key(item)), &self.config.app_grid_order)
            .into_iter().map(|i| items[i]).collect();
        if let Some(i) = self.folder_index() {
            self.parent_grid = ordered;
            self.grid_order = self.folders.entries[i].members.iter().copied().map(GridItem::App).collect();
        } else {
            if self.open_folder.take().is_some() { self.grid_header_focus = false; }
            self.folder_edit = None;
            self.parent_grid.clear();
            self.grid_order = ordered;
        }
        self.grid_selection = selected.and_then(|key| self.grid_order.iter().position(|&item| self.grid_key(item) == key))
            .unwrap_or(self.grid_selection.min(self.grid_order.len().saturating_sub(1)));
    }

    pub fn move_grid_app(&mut self, from: usize, to: usize) {
        if from == to || from >= self.grid_order.len() || to >= self.grid_order.len() { return; }
        let mut order: Vec<_> = self.grid_order.iter().map(|&item| self.grid_key(item).to_owned()).collect();
        let id = order.remove(from);
        order.insert(to, id.clone());
        if let Some(index) = self.folder_index() {
            let ids: Vec<_> = order.iter().map(String::as_str).collect();
            match self.folders.set_members(index, &ids) {
                Ok(()) => self.reload_folders(Some(&id)),
                Err(e) => self.launch_error = Some(e.to_string()),
            }
        } else {
            let previous = self.config.clone();
            let mut next = previous.clone();
            next.app_grid_order = order;
            match next.save_changes(&previous) {
                Ok(saved) => {
                    self.config = saved;
                    self.refresh_grid_order(Some(&id));
                }
                Err(error) => self.launch_error = Some(error.to_string()),
            }
        }
        self.invalidate_overlay();
    }
    pub fn reload_folders(&mut self, selected: Option<&str>) {
        self.folders.reload(&self.applications);
        self.refresh_grid_order(selected);
        self.invalidate_overlay();
    }

    pub(crate) fn accessibility_revision(&self) -> (u64, u64) {
        (self.revision, self.semantic_changes)
    }

    /// Publish a changed accessible name or state whose painted pixels are identical.
    pub(crate) fn invalidate_semantics(&mut self) {
        self.semantic_changes = self.semantic_changes.wrapping_add(1);
    }

    pub fn invalidate_overlay(&mut self) {
        self.calendar_columns_cache.take();
        self.cached = None;
    }

    pub(crate) fn settings_file_changed(&mut self) {
        self.config_watch.file_changed(&self.config);
    }

    pub(crate) fn apply_settings_reply(&mut self) -> bool {
        let Some(result) = self.config_watch.poll(&self.config) else { return false };
        let next = match result {
            Ok(next) => next,
            Err(error) => {
                eprintln!("Cannot reload settings: {error}");
                return false;
            }
        };
        // A KMS policy change wakes the output worker but leaves shell pixels intact.
        if next.native_adaptive_sync != self.config.native_adaptive_sync || next.native_layouts != self.config.native_layouts {
            self.config.native_layouts.clone_from(&next.native_layouts);
            self.config.native_adaptive_sync.clone_from(&next.native_adaptive_sync);
            if next.as_ref() == &self.config {
                return true;
            }
        }
        let changed = next.as_ref() != &self.config;
        if next.icon_theme != self.config.icon_theme || next.icon_revision != self.config.icon_revision {
            *self.icons.borrow_mut() = Default::default();
        }
        self.dash_dirty |= next.dash_favorites != self.config.dash_favorites;
        let order_changed = next.app_grid_order != self.config.app_grid_order;
        if changed {
            self.config.clone_from(&next);
        }
        if order_changed {
            let selected = self.selected_grid_key();
            self.refresh_grid_order(selected.as_deref());
        }
        self.theme = crate::theme::Theme::for_shell(&self.config);
        self.clock.configure(&self.config);
        self.refresh_font();
        if changed { self.invalidate_overlay(); }
        changed
    }

    pub(crate) fn dispatch_desktop_events() {
        // Bound GLib dispatch so a busy desktop service cannot starve Wayland.
        let context = gio::glib::MainContext::default();
        for _ in 0..16 {
            if !context.iteration(false) { break; }
        }
    }

    pub fn buffer(&mut self, output_name: &str, width: i32, height: i32, windows: usize,scale:f64, pointer: (i32, i32)) -> MemoryRenderBuffer {
        self.poll_uninstall();
        self.pending_launches.retain_mut(|(name, child)| match child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) if status.success() => false,
            _ => {
                for lifetime in &mut self.workspace_lifetimes {
                    if lifetime.finish_helper(child.id()) { break; }
                }
                self.launch_error = Some(format!("Could not launch {name}"));
                self.overview = true;
                false
            }
        });
        if !self.quick_open && !self.calendar_open {
            self.island.focus = None;
            self.island.hover = None;
            self.island.cancel_drag();
        }
        if self.avatar.poll(self.quick_open&&self.config.show_avatar)||self.island.tick() {
            self.invalidate_overlay();
        }
        if self.clocks.poll(
            self.calendar_open && self.config.import_clocks,
            self.weather.address.as_deref(),
        ) {
            self.invalidate_overlay();
        }
        if self
            .weather
            .poll(self.calendar_open, &self.config.weather_location)
        {
            self.invalidate_overlay();
        }
        if self
            .agenda
            .as_mut()
            .is_some_and(|a| a.poll((self.calendar_open && self.config.show_events).then(|| crate::calendar::Grid::first_visible(self.calendar_date, self.calendar_preferences.layout))))
        {
            self.invalidate_overlay();
        }
        if self.notifications.as_ref().is_some_and(|service| service.has_pending_events()) {
            Self::dispatch_desktop_events();
        }
        if let Some(service) = &self.notifications
            && service.poll(self.config.keep_pinned, self.config.do_not_disturb,
                self.focus.banner.as_ref().map(|b| b.id), !self.quick_open && !self.calendar_open,
                |banner| banner.contains((width, height), pointer, &mut self.typography.borrow_mut()))
        {
            self.island.history_changed(&service.history());
            // A closed history can change without affecting the active banner.
            // RasterKey tracks the banner independently, including replacements and expansion.
            if self.quick_open { self.invalidate_overlay(); }
        }
        if let Some(close) = self.run_dialog.as_mut().and_then(|dialog| dialog.poll_open_path()) {
            if close { self.run_dialog = None; }
            self.invalidate_overlay();
        }
        if self
            .run_dialog
            .as_mut()
            .is_some_and(|dialog| dialog.poll_completion())
        {
            self.cached = None;
        }
        if self.overview && !self.last_overview {
            self.indexer.refresh();
            self.focused_result = None;
            self.cached = None;
        }
        if self.open_folder.is_some() && (!self.overview || !self.grid_open) { self.leave_folder(); }
        if !self.grid_open || !self.overview { self.grid_header_focus = false; }
        if self.last_overview && !self.overview {
            self.grid_selection = 0;
        }
        if let Some(press) = &self.grid_key_press
            && (self.grid_header_focus != press.rename || self.grid_key_target().is_none_or(|item| self.grid_key(item) != press.item))
        {
            self.cancel_grid_key();
        }
        if self.folders.changed() {
            let selected = self.selected_grid_key();
            self.reload_folders(selected.as_deref());
        }
        if let Some(catalog) = self.indexer.poll() {
            self.dash_dirty = true;
            self.focused_result = self.focused_result.and_then(|row| {
                let old_index = *self.search_results().get(row)?;
                let id = &self.applications[old_index].id;
                catalog.index.query(&self.query).iter().position(|&i| &catalog.apps[i].id == id)
            });
            let selected = self.selected_grid_key();
            if !self.index_ready && let Err(error) = self.folders.initialize_defaults(catalog.apps.iter().map(|app| app.id.as_str())) {
                eprintln!("Could not initialize GNOME app folders: {error}");
            }
            self.applications = catalog.apps;
            self.reload_folders(selected.as_deref());
            self.index = catalog.index;
            self.index_ready = true;
            self.cached = None;
        }
        if let Some(result) = self
            .power_request
            .as_ref()
            .and_then(|r| match r.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err("Power service disconnected".into()))
                }
                _ => None,
            })
        {
            self.power_request = None;
            match result {
                Ok(()) => {
                    if self
                        .power_menu
                        .as_ref()
                        .is_some_and(|m| m.page == crate::power::Page::Waiting)
                    {
                        self.quick_open = false;
                        self.power_menu = None;
                    }
                }
                Err(e) => {
                    if let Some(menu) = self
                        .power_menu
                        .as_mut()
                        .filter(|m| m.page == crate::power::Page::Waiting)
                    {
                        menu.page = crate::power::Page::Error(e);
                        menu.selected = 0;
                    } else {
                        self.system.state.error = Some(e);
                    }
                }
            }
            self.invalidate_overlay();
        }
        if !self.quick_open {
            self.expanded_session = false;
            self.all_compact_tiles = false;
            self.tile_drag = None;
            self.power_menu = None;
            self.device_selection = None;
        }
        if self.system.poll() {
            if let Some(menu) = &mut self.power_menu {
                if let crate::power::Page::Profiles(choices) = &mut menu.page {
                    if let Some(modes) = self
                        .system
                        .state
                        .modes
                        .as_ref()
                        .filter(|m| m.supported.len() > 2)
                    {
                        let footer = menu.selected == choices.len();
                        let prior = choices.get(menu.selected).copied();
                        choices.clone_from(&modes.supported);
                        menu.selected = if footer {
                            choices.len()
                        } else {
                            choices.iter().position(|p| Some(*p) == prior).unwrap_or(0)
                        };
                    } else {
                        self.power_menu = None;
                        self.quick_focus = 4;
                    }
                } else {
                    menu.sync(&self.system.state.power);
                }
            }
            if self.device_selection.is_some()
                && (self.menu_direction().devices(&self.system.state).len() < 2 || self.device_index().is_none())
            {
                self.device_selection = None;
            }
            if self.system.state.microphone.is_none() && matches!(self.slider_drag, Some((crate::quick_settings::Slider::Microphone, _))) { self.slider_drag = None; }
            if (matches!(self.quick_focus, crate::quick_settings::MICROPHONE | crate::quick_settings::MICROPHONE_SLIDER) && self.system.state.microphone.is_none())
                || (matches!(self.quick_focus, 0 | crate::quick_settings::VOLUME_SLIDER) && self.system.state.playback.volume.is_none())
                || (self.quick_focus == crate::quick_settings::INPUT_MENU && Direction::Input.devices(&self.system.state).len() < 2)
                || (self.quick_focus == crate::quick_settings::OUTPUT_MENU
                && self.system.state.playback.devices.len() < 2)
                || (self.quick_focus == crate::quick_settings::BRIGHTNESS
                    && self.system.state.brightness.is_none())
            {
                self.quick_focus = 4;
            }
            self.cached = None;
        }
        if let Some(level) = self.system.feedback.take() {
            self.osd = Some(crate::osd::Display::new(self, level, width, scale));
        } else if self.osd.as_ref().is_some_and(|display|
            crate::osd::opacity(display.started.elapsed(), self.animations_enabled).is_none()) {
            self.osd = None;
        }
        if self.last_system_check.elapsed()
            >= std::time::Duration::from_secs(if self.quick_open { 3 } else { 15 })
        {
            self.system.request(crate::quick_settings::Action::Refresh);
            self.last_system_check = std::time::Instant::now();
        }
        self.grid_selection = self
            .grid_selection
            .min(self.grid_order.len().saturating_sub(1));
        self.last_overview = self.overview;
        if self.last_config_check.elapsed() >= std::time::Duration::from_secs(1) {
            self.last_config_check = std::time::Instant::now();
            self.fixed_count = workspace_preference(&self.config, self.dynamic_workspace_settings.as_ref(), self.fixed_workspace_settings.as_ref());
            if self.switcher.as_mut().is_some_and(|sw|sw.refresh_display(self.config.window_switcher_mode)){self.invalidate_overlay();}
            use gio::prelude::SettingsExt;
            let animations_enabled = self
                .desktop_settings
                .as_ref()
                .is_none_or(|s| s.boolean("enable-animations"));
            if self.animations_enabled != animations_enabled {
                self.animations_enabled = animations_enabled;
                self.invalidate_overlay();
            }
            if self.rfkill.refresh() {
                if self.quick_focus == crate::quick_settings::AIRPLANE && self.rfkill.state.is_none_or(|s| s.hardware) {
                    self.quick_focus = 4;
                }
                self.invalidate_overlay();
            }
            let limit = strata_shell::sound_preferences::maximum(self.sound_settings.as_ref());
            if limit != self.audio_limit {
                self.audio_limit = limit;
                self.slider_drag = None;
                self.invalidate_overlay();
            }
            if self.calendar_open && self.calendar_preferences.refresh() { self.invalidate_overlay(); }
            let selection=crate::wallpaper::Selection::read(self.background_settings.as_ref(),self.config.light);
            if selection!=self.wallpaper{self.wallpaper=selection;self.invalidate_overlay();}
            if self.clock.configure(&self.config) { self.invalidate_overlay(); }
            self.refresh_font();
            self.config_watch.refresh(&self.config);
            if self.icons.borrow_mut().refresh_if_changed() { self.cached = None; }
        }
        self.clock.update(chrono::Local::now());
        let blur_enabled = self.blur_enabled();
        let surface = self.config.panel_surface(self.overview, blur_enabled, self.window_near_panel);
        let contrasted = surface.uses_pipeline_fill() && self.config.panel_style == crate::config::PanelStyle::Contrasted;
        let hovered = self.panel_interaction(width, pointer, contrasted);
        let merge_target = self.grid_press.as_ref().and_then(|p| p.ready_to_merge());
        let size = (width, height);
        let key = RasterKey::current(self, size, scale, windows, hovered, merge_target);
        if let Some(previous) = &self.cached
            && previous.key == key
            && self.run_dialog.as_ref().is_none_or(|d| d.painted_output == output_name)
        {
            return previous.buffer.clone();
        }
        let key = key.into_owned();
        let banner = self.banner().map(|b| {
            let (_, y, _, h) = b.layout(size, &mut self.typography.borrow_mut()).rect;
            (b.id, y + h)
        });
        let banner_height = self.components.banner_height.resolve(
            banner.map(|(id, _)| (id, size, scale.to_bits())),
            banner.map_or(32, |(_, bottom)| height.min(bottom)),
        );
        let history = self.island_layout(size);
        let bottom = |(_, y, _, h): crate::quick_settings::Rect| y + h;
        let buffer_height = if self.layout_chooser.is_some() || self.screen_keyboard.visible
            || self.capture_ui.is_some() || self.overview || self.run_dialog.is_some()
            || self.window_menu.is_some() || self.app_menu.is_some()
            || self.switcher.as_ref().is_some_and(|sw| sw.popup_visible())
        {
            height
        } else {
            let mut bottom_edge = banner_height;
            if self.calendar_open {
                bottom_edge = bottom_edge.max(bottom(self.calendar_rect(width, height)));
            }
            if self.quick_open {
                bottom_edge = bottom_edge.max(bottom(self.quick_layout(size).bounds));
                if let Some(island) = &history { bottom_edge = bottom_edge.max(bottom(island.rect)); }
            }
            height.min(bottom_edge)
        };
        self.folder_backdrop = None;
        let mut pixels = self.components.rasters.acquire((width, buffer_height), scale);
        let system_theme = crate::theme::Theme::new(false, self.config.accent)
            .contrast(self.config.high_contrast, false);
        let panel_theme = if self.overview {
            system_theme
        } else {
            self.theme
        };
        let panel_fg = if contrasted { panel_theme.panel_styles.ink() }
            else { panel_theme.panel_ink(&self.config, self.overview, blur_enabled) };
        use crate::config::PanelSurface;
        let transparent = surface == PanelSurface::Transparent;
        let overview_behind_panel = self.overview && transparent;
        let paint_fill = !transparent && !matches!(surface, PanelSurface::Gradient(_));
        let banner_on_desktop = !self.overview && banner.is_some();
        // A notification that appears once and closes needs no extra storage.
        let retain_panel = banner_on_desktop && self.components.profile_retain_panel
            && self.cached.as_ref().is_some_and(|old| key.continues_banner(&old.key));
        let panel_start = (banner_on_desktop && self.components.trace.is_some()).then(std::time::Instant::now);
        let mut retained_panel = self.cached.as_mut()
            .filter(|_| retain_panel)
            .and_then(|old| old.panel.take())
            .filter(|panel| panel.rows.restore(&mut pixels));
        let backdrop = system_theme.overview_fill(&self.config, self.overview_blur_target());
        if retained_panel.is_none() {
            if paint_fill {
                let panel = panel_theme.panel_fill(&self.config, surface);
                crate::theme::rounded(&mut pixels, size, (0, 0, width, 32), 0., panel);
            }
            if self.config.light && !self.overview && paint_fill
                && (!surface.uses_pipeline_fill() || self.config.panel_style == crate::config::PanelStyle::Theme) {
                crate::theme::rounded(&mut pixels, size, (0, 31, width, 1), 0., [34, 34, 38, 26]);
            }
            if surface.uses_pipeline_fill() && self.config.panel_is_rounded() {
                let behind = if self.overview { backdrop } else { [0; 4] };
                crate::theme::clip_panel(&mut pixels, crate::output_scale::px(32, scale), &self.config, behind);
            }
        }
        if self.overview {
            let top = if overview_behind_panel { 0 } else { 32 };
            crate::theme::rounded(&mut pixels, size, (0, top, width, height - top), 0., backdrop);
            let rtl = crate::typography::right_to_left();
            let layout = crate::shell_ui::overview::OverviewLayout::new(height);
            let entry = crate::search_text::Entry::overview(width, rtl, &layout);
            crate::theme::rounded(
                &mut pixels,
                size,
                (entry.left - 2, layout.search.start - 2, entry.width + 4, layout.search.end - layout.search.start + 4),
                self.theme.search_radius + 2.,
                if (self.query.is_empty() && !(self.grid_open && self.open_folder.is_none() && self.grid_header_focus)) || self.focused_result.is_some() {
                    system_theme.border
                } else {
                    system_theme.accent
                },
            );
            crate::theme::rounded(
                &mut pixels,
                size,
                entry.bounds(),
                self.theme.search_radius,
                system_theme.raised,
            );
            let (px, py, pw, ph) = layout.preview(width, height);
            if pw > 0 && ph > 0 && !self.grid_open && self.query.trim().is_empty() {
                let radius = self.theme.window_picker.workspace_radius;
                crate::theme::cutout(&mut pixels, size, (px, py, pw, ph), radius);
                for page in self.workspace_peeks(size).into_iter().flatten() {
                    crate::theme::cutout(&mut pixels, size, page.bounds, radius);
                }
            }
            for (index, tile) in self.tiles.iter().enumerate() {
                let r = tile.rect;
                let controls = crate::window_picker::Controls::new(r, self.theme.window_picker);
                let badge = controls.badge;
                let app_icon = self
                    .applications
                    .iter()
                    .find(|a| a.id.strip_suffix(".desktop") == Some(tile.app_id.as_str()))
                    .map(|a| a.icon.as_str());
                let mut icons = self.icons.borrow_mut();
                let mut draw_icon = |name: &str| {
                    icons.draw(
                        &mut pixels,
                        size,
                        (badge.loc.x, badge.loc.y),
                        name,
                        &self.config.icon_theme,
                        badge.size.w as u16,
                        system_theme.foreground,
                    )
                };
                if !app_icon.is_some_and(&mut draw_icon)
                    && (tile.app_id.is_empty() || !draw_icon(&tile.app_id))
                {
                    draw_icon(if tile.app_id == "io.strata.Shell.Settings" {
                        "preferences-system-symbolic"
                    } else {
                        "application-x-executable"
                    });
                }
                drop(icons);
                if self.picker_controls_visible && index == self.tile_selection {
                    if tile.can_close() {
                        let c = controls.close;
                        crate::theme::rounded(
                            &mut pixels,
                            size,
                            (c.loc.x, c.loc.y, c.size.w, c.size.h),
                            c.size.w as f32 / 2.,
                            system_theme.surface,
                        );
                        let extent = (c.size.w * 3 / 5).max(1);
                        let pad = (c.size.w - extent) / 2;
                        self.icon(
                            &mut pixels,
                            size,
                            (c.loc.x + pad, c.loc.y + pad),
                            "window-close-symbolic",
                            extent as u16,
                            system_theme.foreground,
                        );
                    }
                    self.typography.borrow_mut().caption(
                        &mut pixels,
                        size,
                        (r.loc.x + r.size.w / 2, controls.caption_y),
                        &tile.title,
                        (r.size.w + 24).clamp(40, 320),
                        system_theme.foreground,
                        system_theme.surface,
                    );
                }
            }
            let (_, slot, count) = crate::dash::geometry(width, self.dash.len());
            let dock_w = count * slot + 24;
            system_theme.draw_popover(
                &mut pixels,
                size,
                ((width - dock_w) / 2, layout.dock.start, dock_w, layout.dock.end - layout.dock.start),
                self.theme.dock_radius,
                false,
            );
            if !self.grid_open {
                let strip = crate::app_grid::PageIndicators::workspaces(size, self.parked.len(), self.workspace);
                for index in strip.pages.clone() {
                    let active = index == self.workspace;
                    let w = if active { 20 } else { 8 };
                    crate::theme::rounded(&mut pixels, size,
                        (strip.center_x(index) - w / 2, strip.center_y - 4, w, 8), 4.,
                        if active { system_theme.accent } else { system_theme.raised });
                }
            }
            if let Some(folder) = self.folder_index().filter(|_| self.grid_open && self.query.is_empty()) {
                self.icon(&mut pixels, size, (entry.icon_x(false), entry.center_y() - 8), "system-search-symbolic", 16, system_theme.foreground);
                let (left, space) = entry.text_slot(false);
                self.typography.borrow_mut().draw_start(&mut pixels, size, (left, entry.center_y() - 11), space,
                    crate::search_text::MESSAGES.hint, 15., system_theme.foreground, rtl);
                let layout = self.components.grid(width, height, self.theme.app_grid, true);
                let (x, y, w, h) = layout.dialog.unwrap();
                let parent = self.components.grid(width, height, self.theme.app_grid, false);
                let selected = self.parent_grid.iter().position(|item| matches!(item, GridItem::Folder(i) if *i == folder)).unwrap_or(0);
                let first = selected / parent.capacity() * parent.capacity();
                if self.overview_blur_target() == Some(BlurTarget::AppFolder) {
                    if backdrop[3] < 255 {
                        let mut icons = crate::output_scale::Raster::new(size, scale);
                        self.draw_grid_cells(&mut icons, size, &parent, &self.parent_grid, first, None, system_theme, None);
                        self.folder_backdrop = Some(icons.into_buffer());
                    }
                } else {
                    self.draw_grid_cells(&mut pixels, size, &parent, &self.parent_grid, first, None, system_theme, None);
                }
                let system_theme = system_theme.folder_dialog(&self.config, self.overview_blur_target() == Some(BlurTarget::AppFolder));
                system_theme.draw_popover(&mut pixels, size, (x, y, w, h), self.theme.dock_radius, false);
                let entry = crate::search_text::Entry::new(w, rtl);
                let offset_y = y - 52;
                self.icon(&mut pixels, size, (x + entry.icon_x(false), 78 + offset_y),
                    if rtl { "go-next-symbolic" } else { "go-previous-symbolic" }, 16, system_theme.foreground);
                let show_edit = entry.width >= 84;
                let editing = self.folder_edit.is_some();
                if show_edit {
                    let x = x + entry.icon_x(true);
                    if self.grid_header_focus && !editing {
                        crate::theme::rounded(&mut pixels, size, (x - 10, 68 + offset_y, 36, 36), 18., system_theme.accent);
                    }
                    crate::theme::rounded(&mut pixels, size, (x - 8, 70 + offset_y, 32, 32), 16.,
                        if editing { system_theme.accent } else { system_theme.surface });
                    self.icon(&mut pixels, size, (x, 78 + offset_y), "document-edit-symbolic", 16,
                        if editing { system_theme.on_accent() } else { system_theme.foreground });
                }
                let (left, space) = entry.text_slot(show_edit);
                let mut typography = self.typography.borrow_mut();
                let title = typography.fit_weight(
                    self.folder_edit.as_deref().unwrap_or(&self.folders.entries[folder].name), 20., space, 700);
                let selected = editing && self.folder_select_all && !title.is_empty();
                let left = x + left;
                let center = left + space / 2;
                if selected {
                    let width = typography.measure_weight(&title, 20., 700);
                    crate::theme::rounded(&mut pixels, size, (center - width / 2 - 2, 71 + offset_y, width + 4, 30), 4., system_theme.accent);
                }
                typography.draw_weight(&mut pixels, size, (center, 71 + offset_y), &title, 20.,
                    if selected { system_theme.on_accent() } else { system_theme.foreground }, true, 700);
                if editing {
                    crate::theme::rounded(&mut pixels, size, (left, 102 + offset_y, space.max(1), 2), 1., system_theme.accent);
                }
            } else {
                self.icon(
                    &mut pixels,
                    size,
                    (entry.icon_x(false), entry.center_y() - 8),
                    "system-search-symbolic",
                    16,
                    system_theme.foreground,
                );
                let clear = entry.shows_clear(&self.query);
                if clear {
                    self.icon(&mut pixels, size, (entry.icon_x(true), entry.center_y() - 8),
                        if rtl { "edit-clear-symbolic-rtl" } else { "edit-clear-symbolic" },
                        16, system_theme.foreground);
                }
                let (text_x, text_width) = entry.text_slot(clear);
                self.typography.borrow_mut().draw_start(
                    &mut pixels, size,
                    (text_x, entry.center_y() - 11), text_width,
                    if self.query.trim().is_empty() { crate::search_text::MESSAGES.hint } else { &self.query },
                    15., system_theme.foreground, rtl,
                );
            }
            for i in 0..count {
                let item = self.dash.get(i as usize).filter(|_| i + 1 < count);
                let icon_size = slot.min(40).min(layout.dock.end - layout.dock.start - 12);
                let center_y = (layout.dock.start + layout.dock.end) / 2;
                let center_x = (width - dock_w) / 2 + 12 + slot / 2 + i * slot;
                self.icon(
                    &mut pixels, size, (center_x - icon_size / 2, center_y - icon_size / 2),
                    item.map_or("view-app-grid-symbolic", |app| app.icon.as_str()),
                    icon_size as u16, system_theme.foreground,
                );
                if let Some(app) = item.filter(|app| self.app_running(&app.id)) {
                    let marker_y = (center_y + icon_size / 2 + 8).min(layout.dock.end - 3);
                    crate::dash::indicator(
                        (center_x, marker_y),
                        slot,
                        self.focused_dash_app.as_ref() == Some(&app.id),
                    ).paint(&mut pixels);
                }
            }
        }
        if self.overview && self.grid_open && self.query.trim().is_empty() {
            let layout = self.components.grid(width, height, self.theme.app_grid, self.open_folder.is_some());
            let first = self.grid_selection / layout.capacity() * layout.capacity();
            let system_theme = if layout.dialog.is_some() {
                system_theme.folder_dialog(&self.config, self.overview_blur_target() == Some(BlurTarget::AppFolder))
            } else { system_theme };
            self.draw_grid_cells(&mut pixels, size, &layout, &self.grid_order, first, (!self.grid_header_focus).then_some(self.grid_selection), system_theme, merge_target);
            let pages = self.grid_order.len().div_ceil(layout.capacity());
            let status = self.launch_error.as_deref().or_else(|| {
                if !self.index_ready {
                    Some("Indexing applications…")
                } else {
                    (pages == 0).then_some("No applications found")
                }
            });
            if let Some(text) = status {
                self.typography.borrow_mut().draw(
                    &mut pixels, size, (width / 2, crate::shell_ui::overview::OverviewLayout::new(height).grid_indicator - 11), text,
                    14., system_theme.foreground, true,
                );
            } else {
                let current = first / layout.capacity();
                let strip = layout.indicators(width, height, pages, current);
                for page in strip.pages.clone() {
                    let mut color = system_theme.foreground;
                    let diameter = if page == current { 10 } else { 7 };
                    if page != current {
                        color[3] /= 2;
                    }
                    crate::theme::rounded(
                        &mut pixels, size,
                        (strip.center_x(page) - diameter / 2, strip.center_y - diameter / 2, diameter, diameter),
                        diameter as f32 / 2., color,
                    );
                }
            }
        }
        if self.overview && !self.query.trim().is_empty() {
            let results = self.search_results();
            let rows = crate::search_text::ResultRows::new(size, results.len(), self.focused_result);
            let rtl = crate::typography::right_to_left();
            for row in rows.indices.clone() {
                let app = &self.applications[results[row]];
                let rect = rows.rect(row);
                let (x, y, row_width) = (rect.loc.x, rect.loc.y, rect.size.w);
                if self.focused_result == Some(row) {
                    crate::theme::rounded(&mut pixels, size, (x - 2, y - 2, row_width + 4, 52), 14., system_theme.accent);
                }
                crate::theme::rounded(
                    &mut pixels,
                    size,
                    (x, y, row_width, 48),
                    12.,
                    if row == self.focused_result.unwrap_or(0) {
                        system_theme.raised
                    } else {
                        system_theme.surface
                    },
                );
                self.icon(
                    &mut pixels,
                    size,
                    (x + if rtl { row_width - 44 } else { 12 }, y + 8),
                    &app.icon,
                    32,
                    system_theme.foreground,
                );
                self.typography.borrow_mut().draw_start(
                    &mut pixels,
                    size,
                    (x + if rtl { 12 } else { 56 }, y + 12),
                    row_width - 68,
                    &app.name,
                    16.,
                    system_theme.foreground,
                    rtl,
                );
            }
            if results.is_empty() {
                self.typography.borrow_mut().draw(
                    &mut pixels,
                    size,
                    (width / 2, crate::shell_ui::overview::OverviewLayout::new(height).results.start + 20),
                    if self.index_ready {
                        crate::search_text::MESSAGES.empty
                    } else {
                        crate::search_text::MESSAGES.searching
                    },
                    16.,
                    system_theme.foreground,
                    true,
                );
            }
            if let Some(error) = &self.launch_error {
                self.typography.borrow_mut().draw(
                    &mut pixels,
                    size,
                    (width / 2, crate::shell_ui::overview::OverviewLayout::new(height).results.end - 4),
                    error,
                    13.,
                    system_theme.foreground,
                    true,
                );
            }
        }
        let reused_panel = retained_panel.is_some();
        let panel = if let Some(previous) = &retained_panel {
            previous.layout.clone()
        } else {
            let (panel, paint) = self.prepare_panel(width);
            self.paint_panel_controls(&mut pixels, size, &panel, &paint, panel_theme, panel_fg, contrasted, hovered);
            if retain_panel {
                retained_panel = crate::output_scale::RasterPrefix::capture(&pixels, 32)
                    .map(|rows| PaintedPanel { rows, layout: panel.clone() });
            }
            panel
        };
        if let (Some(start), Some(trace)) = (panel_start, &self.components.trace) {
            let bytes = retained_panel.as_ref().map(|panel| panel.rows.storage_bytes());
            let event = if reused_panel { "reuse" } else if bytes.is_some() { "capture" } else { "paint" };
            trace.record("panel-pixels", event, start, bytes);
        }
        // A translucent overview popover samples the scene and chrome below this layer.
        let blur_regions = self.blur_regions(size);
        self.overview_chrome = if self.overview
            && blur_regions.iter().any(|r| self.blur_theme(r.target).backdrop(true)[3] < 255)
        {
            let chrome = std::mem::replace(&mut pixels, self.components.rasters.acquire(size, scale));
            Some(self.components.rasters.publish(chrome))
        } else {
            None
        };
        if self.calendar_open {
            if self.calendar_focus != Section::Dates && self.calendar_focus_rect(size, self.calendar_focus).is_none() {
                self.calendar_focus = Section::Dates;
            }
            self.draw_calendar(&mut pixels, size);
        }
        if self.quick_open {
            if self.island.focus.is_some() {
                let controls = history.as_ref().map(|layout| layout.controls()).unwrap_or_default();
                self.reconcile_island_focus(history.as_deref(), &controls);
            }
            self.draw_quick_settings(&mut pixels, size);
            if let Some(layout) = history {
                layout.draw(self, &mut pixels, size);
            }
        }
        self.draw_switcher(&mut pixels, size);
        let style = self.theme.window_menu;
        let menu_view = self
            .window_menu
            .as_ref()
            .map(|m| {
                let layout = m.layout(size.into(), style);
                let labels = m.rows.iter().skip(layout.first).take(layout.visible).enumerate().map(|(i, (s, _))| (*s, m.enabled(layout.first + i))).collect::<Vec<_>>();
                (layout, m.selected, labels, m.rows.len())
            })
            .or_else(|| {
                self.app_menu.as_ref().map(|m| {
                    let layout = m.layout(size.into(), style);
                    let labels = m.rows.iter().skip(layout.first).take(layout.visible).map(|(s, _)| (s.as_str(), true)).collect();
                    (
                        layout,
                        m.selected,
                        labels,
                        m.rows.len(),
                    )
                })
            });
        let blur_dialogs = self.blur_enabled() && self.config.blur_dialogs;
        if let Some((layout, selected, labels, count)) = menu_view {
            self.blur_theme(BlurTarget::WindowMenu).draw_popover(
                &mut pixels,
                size,
                (layout.x, layout.y, layout.width, layout.height),
                style.radius,
                blur_dialogs,
            );
            if layout.visible < count {
                let track = layout.height - 12;
                let thumb = (track * layout.visible as i32 / count as i32).max(3).min(track);
                let y = (track - thumb) * layout.first as i32 / (count - layout.visible) as i32;
                let x = if crate::typography::right_to_left() { layout.x + 2 } else { layout.x + layout.width - 4 };
                crate::theme::rounded(&mut pixels, size, (x, layout.y + 6 + y, 2, thumb), 1., self.theme.foreground);
            }
            for ((index, (_, y, _, _)), &(label, enabled)) in layout.rows().zip(&labels) {
                if enabled && index == selected {
                    crate::theme::rounded(
                        &mut pixels,
                        size,
                        (layout.x + 5, y, layout.width - 10, layout.row),
                        style.radius * 0.55,
                        self.theme.raised,
                    );
                }
                let mut color = self.theme.foreground;
                if !enabled { color[3] /= 2; }
                self.typography.borrow_mut().draw_start(
                    &mut pixels, size, (layout.x + 14, y + (layout.row - 19) / 2),
                    layout.width - 28, label, 14., color, crate::typography::right_to_left(),
                );
            }
        }
        let dialog_theme = self.blur_theme(BlurTarget::RunDialog);
        if let Some(dialog) = &mut self.run_dialog {
            dialog.draw(
                output_name,
                &mut pixels,
                size,
                dialog_theme,
                blur_dialogs,
                &mut self.typography.borrow_mut(),
            );
        }
        // Split the raster layer only when a banner needs to sample another popup,
        // or to keep live switcher thumbnails underneath an opaque banner.
        let translucent_banner = blur_regions.banner.is_some()
            && self.blur_theme(BlurTarget::Notification).backdrop(true)[3] < 255;
        let overlaps = (translucent_banner || self.switcher.is_some()) && self.banner().is_some_and(|banner| {
            let rect = banner.layout(size, &mut self.typography.borrow_mut()).rect;
            self.popup_region(size).is_some_and(|(popup, _)| rects_intersect(popup.rect, rect))
                || self.switcher.as_ref().and_then(|sw| sw.member_page(size, self.theme.switcher)).is_some_and(|p| {
                    rects_intersect(p.bounds(), rect)
                })
        });
        self.banner_underlay = overlaps.then(|| {
            let underlay = std::mem::replace(&mut pixels, self.components.rasters.acquire(size, scale));
            self.components.rasters.publish(underlay)
        });
        let banner = self.banner();
        if let Some(b) = banner.as_ref() {
            let layout = b.layout(size, &mut self.typography.borrow_mut());
            let (x, y, w, h) = layout.rect;
            let blurred = blur_regions.banner.is_some();
            system_theme.for_blur_target(&self.config, BlurTarget::Notification).draw_popover(
                &mut pixels, size, layout.rect, self.config.notification_corner_radius.into(), blurred,
            );
            let focus = self.focus.banner.as_ref().filter(|f| f.id == b.id);
            if focus.is_some_and(|f| f.key.as_deref() == Some("default")) {
                system_theme.draw_focus_ring(&mut pixels, size, (x + 4, y + 4, w - 40, h.min(56)));
            } else if focus.is_some_and(|f| f.key.is_none()) {
                system_theme.draw_focus_ring(&mut pixels, size, (x + w - 34, y + 2, 30, 30));
            }
            let fg = system_theme.foreground;
            if w >= 100 && h >= 40 {
                if !self.icons.borrow_mut().draw(
                    &mut pixels,
                    size,
                    (x + 12, y + 18),
                    &b.icon,
                    &self.config.icon_theme,
                    24,
                    fg,
                ) {
                    self.icon(
                        &mut pixels,
                        size,
                        (x + 12, y + 18),
                        "preferences-system-notifications-symbolic",
                        24,
                        fg,
                    );
                }
                self.icon(
                    &mut pixels,
                    size,
                    (x + w - 26, y + 10),
                    "window-close-symbolic",
                    14,
                    fg,
                );
                let mut text = self.typography.borrow_mut();
                for (key, label, left, width) in b.button_labels(size) {
                    let top = layout.buttons_top.unwrap();
                    crate::theme::rounded(
                        &mut pixels,
                        size,
                        (left, top, width, 28),
                        8.,
                        system_theme.raised,
                    );
                    if focus.is_some_and(|f| f.key.as_deref() == Some(key)) {
                        system_theme.draw_focus_ring(&mut pixels, size, (left, top, width, 28));
                    }
                    let label = text.fitted_label(label, 13., width - 8, 500);
                    text.draw_weight(
                        &mut pixels,
                        size,
                        (left + width / 2, top + 5),
                        &label,
                        13.,
                        fg,
                        true,
                        500,
                    );
                }
                let title = text.fitted_label(&b.title, 15., w - 80, 600);
                text.draw_weight(
                    &mut pixels,
                    size,
                    (x + 46, y + if b.body.is_empty() { 20 } else { 9 }),
                    &title,
                    15.,
                    fg,
                    false,
                    600,
                );
                for (index, line) in layout.lines.iter().enumerate() {
                    text.draw(&mut pixels, size, (x + 46, y + layout.body_top + index as i32 * layout.line_height), line, 13., fg, false);
                }
            }
        }
        drop(banner);
        if let Some(i) = self.focus.panel {
            let target = match i {
                PanelItem::Activities => Some(&panel.activities),
                PanelItem::Clock => Some(&panel.clock),
                PanelItem::Tiling => Some(&panel.tiling),
                PanelItem::Status => Some(&panel.status),
                PanelItem::Dash => None,
            };
            let (x, y, w) = match target {
                Some(target) => (target.start, 28, target.end - target.start),
                None => {
                    let (left, slot, count) = crate::dash::geometry(width, self.dash.len());
                    (
                        left + 12 + (self.focus.dash as i32).min(count - 1) * slot,
                        crate::shell_ui::overview::OverviewLayout::new(height).dock.end - 8,
                        slot,
                    )
                }
            };
            crate::theme::rounded(&mut pixels, size, (x, y, w, 3), 1., system_theme.accent);
        }
        if let Some(d) = self
            .preview_drag
            .as_ref()
            .filter(|d| d.moved() && self.overview)
        {
            let x = d.bounds.loc.x + d.point.0 - d.start.0;
            let y = d.bounds.loc.y + d.point.1 - d.start.1;
            let (w, h) = (d.bounds.size.w, d.bounds.size.h);
            for rect in [
                (x, y, w, 2),
                (x, y + h - 2, w, 2),
                (x, y, 2, h),
                (x + w - 2, y, 2, h),
            ] {
                crate::theme::rounded(&mut pixels, size, rect, 1., system_theme.accent);
            }
        }
        if self.screen_keyboard.visible {
            self.screen_keyboard.draw(
                &mut pixels,
                size,
                system_theme,
                &mut self.typography.borrow_mut(),
            );
        }
        if self.recording {
            crate::theme::rounded(
                &mut pixels,
                size,
                (width / 2 + 99, 11, 10, 10),
                5.,
                [238, 40, 36, 255],
            );
        }
        if let Some(ui) = self.capture_ui {
            if let Some((x, y, w, h)) = ui.rect() {
                for rect in [
                    (x, y, w, 2),
                    (x, y + h - 2, w, 2),
                    (x, y, 2, h),
                    (x + w - 2, y, 2, h),
                ] {
                    crate::theme::rounded(&mut pixels, size, rect, 0., [255; 4]);
                }
            }
            let w = (width - 24).clamp(1, 650);
            let x = (width - w) / 2;
            system_theme.draw_popover(&mut pixels, size, (x, height - 76, w, 52), 18., false);
            self.typography.borrow_mut().draw(
                &mut pixels,
                size,
                (x + 15, height - 58),
                &ui.label(),
                14.,
                system_theme.foreground,
                false,
            );
        }
        if !panel.tiling.is_empty() && !self.panel_hidden {
            let x = panel.tiling.start;
            let layout=&self.config.tiling.layouts[self.config.tiling.index(self.workspace)];
            for t in &layout.tiles{let r=t.area(crate::tiling_layout::Area::new((x+5,9).into(),(22,14).into()),2,0);
                crate::theme::rounded(&mut pixels,size,(r.loc.x,r.loc.y,r.size.w,r.size.h),1.,panel_fg);}
            if let Some(focus) = self.layout_chooser {
                let cards=self.layout_cards(size);
                let area=cards.iter().copied().reduce(crate::tiling_layout::Area::merge);
                if let Some(r)=area{self.theme.draw_popover(&mut pixels,size,(r.loc.x-6,r.loc.y-6,r.size.w+12,r.size.h+12),10.,false);}
                for (i,card) in cards.into_iter().enumerate(){
                  if i == focus { self.theme.draw_card_focus(&mut pixels, (card.loc.x, card.loc.y, card.size.w, card.size.h)); }
                  for tile in &self.config.tiling.layouts[i].tiles{let r=tile.area(card,2,3);crate::theme::rounded(&mut pixels,size,(r.loc.x,r.loc.y,r.size.w,r.size.h),3.,if i==self.config.tiling.index(self.workspace){self.theme.accent}else{self.theme.foreground});}
                }
            }
        }
        let buffer = self.components.rasters.publish(pixels);
        self.revision = self.revision.wrapping_add(1);
        self.cached = Some(PaintedShell { key, buffer: buffer.clone(), panel: retained_panel });
        buffer
    }
    // Resolve input against the same measured clock used by prepaint, before
    // hover becomes part of the shell raster cache key.
    fn panel_interaction(&mut self, width: i32, pointer: (i32, i32), contrasted: bool) -> Option<PanelItem> {
        self.clock_text_width = self.components.panel_tree.measure(
            &mut self.typography.borrow_mut(), self.clock.label());
        let hover = contrasted && !self.panel_hidden && (0..32).contains(&pointer.1);
        if !hover && self.focus.panel.is_none() && self.layout_chooser.is_none() {
            return None;
        }
        let panel = self.panel_controls(width);
        self.reconcile_panel_focus(&panel);
        if let Some(index) = &mut self.layout_chooser {
            if self.panel_hidden || panel.tiling.is_empty() {
                self.layout_chooser = None;
                self.invalidate_overlay();
            } else {
                *index = (*index).min(self.config.tiling.layouts.len().saturating_sub(1));
            }
        }
        hover.then(|| panel.hit(pointer.0)).flatten()
    }

    pub(crate) fn reconcile_panel_focus(&mut self, panel: &crate::panel::Layout) {
        let Some(item) = self.focus.panel else { return };
        let visible = if item == PanelItem::Dash {
            self.overview
        } else {
            !self.panel_hidden && panel.controls().any(|(id, _)| id == item)
        };
        if !visible {
            self.focus.panel = None;
            self.cached = None;
        }
    }

    fn prepare_panel(&mut self, width: i32) -> (std::sync::Arc<crate::panel::Layout>, crate::panel::retained::Paint) {
        let icons = self.panel_icons();
        let mut text = self.typography.borrow_mut();
        let panel = self.panel_layout(width, icons.len());
        let paint = self.components.panel_tree.prepaint(&mut text, &panel,
            self.parked.len(), self.workspace, icons, self.components.trace.as_deref());
        (panel, paint)
    }

    fn paint_panel_controls(
        &self, pixels: &mut crate::output_scale::Raster, size: (i32, i32),
        panel: &crate::panel::Layout, paint: &crate::panel::retained::Paint,
        panel_theme: crate::theme::Theme, panel_fg: [u8; 4], contrasted: bool, hovered: Option<PanelItem>,
    ) {
        let (width, height) = size;
        if contrasted {
            for (item, bounds) in panel.controls() {
                let checked = self.focus.panel == Some(item) || self.panel_expanded(item);
                panel_theme.panel_styles.control(pixels, bounds, hovered == Some(item), checked);
            }
        }
        for &(left, dw, dh, active) in &*paint.dots {
            crate::theme::rounded(
                pixels, size, (left, (32 - dh) / 2, dw, dh), 4.,
                if active { panel_fg } else { [panel_fg[0], panel_fg[1], panel_fg[2], panel_fg[3].div_ceil(2)] },
            );
        }
        if let Some(label) = &paint.clock {
            self.typography.borrow_mut().draw_weight(pixels, size,
                ((panel.clock.start + panel.clock.end) / 2, label.top),
                &label.text, label.font, panel_fg, true, Tabular(700));
        }
        for (i, (name, _)) in paint.icons.iter().rev().enumerate() {
            self.icon(pixels, size, (Self::panel_icon_x(width, i), 8), name, 16, panel_fg);
        }
        if self.panel_hidden {
            let end = pixels.size.0 * crate::output_scale::px(height.min(32), pixels.scale) * 4;
            pixels[..end as usize].fill(0);
        }
    }

    fn panel_expanded(&self, item: PanelItem) -> bool {
        match item {
            PanelItem::Activities => self.overview,
            PanelItem::Clock => self.calendar_open,
            PanelItem::Tiling => self.layout_chooser.is_some(),
            PanelItem::Status => self.quick_open,
            PanelItem::Dash => false,
        }
    }
    fn wide_calendar(&self, width: i32) -> bool {
        self.config.calendar_columns && width >= 760
    }
    pub fn month_offset(&self, width: i32) -> i32 {
        if self.wide_calendar(width) { 328 } else { 0 }
    }
    fn wide_cards(&self, size: (i32, i32)) -> Option<crate::calendar::Columns> {
        if !self.wide_calendar(size.0) { return None; }
        if let Some((key, layout)) = self.calendar_columns_cache.get()
            && key == size { return Some(layout); }
        let panel = self.base_calendar_rect(size.0, size.1);
        let weather = self.weather.card_height(self.config.show_setup_hints, self.typography.borrow().scale);
        let (limit, step) = if self.config.analog_clocks { (4, 40) } else { (6, 26) };
        let events = self.agenda.as_ref().filter(|_| self.config.show_events).map_or(0, |agenda| {
            let count = agenda.events_on(self.calendar_date).len();
            if agenda.has_calendars().unwrap_or(count > 0) { crate::agenda::CardLayout::new(self.typography.borrow().scale).height(count, i32::MAX).unwrap_or(0) } else { 0 }
        });
        let heights = [weather, 32 + self.clock_count().min(limit) as i32 * step, events];
        let layout = crate::calendar::Columns::arrange(panel, heights, (size.1 - 52).max(1));
        self.calendar_columns_cache.set(Some((size, layout)));
        Some(layout)
    }
    pub fn calendar_rect(&self, width: i32, height: i32) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.base_calendar_rect(width, height);
        if let Some(layout) = self.wide_cards((width, height)) { return (x, y, w, layout.height); }
        (x, y, w, h)
    }
    fn base_calendar_rect(&self, width: i32, height: i32) -> (i32, i32, i32, i32) {
        let columns = self.config.calendar_columns && width >= 760;
        let w = if columns { 720 } else { 392 }.min((width - 16).max(1));
        (
            (width - w) / 2,
            44,
            w,
            if columns { 420 } else { 640 }.min((height - 52).max(1)),
        )
    }
    fn draw_calendar(&self, pixels: &mut crate::output_scale::Raster, size: (i32, i32)) {
        use chrono::Datelike;
        let (x, y, w, h) = self.calendar_rect(size.0, size.1);
        self.blur_theme(BlurTarget::Calendar).draw_popover(
            pixels,
            size,
            (x, y, w, h),
            self.theme.calendar_radius,
            self.blur_enabled() && self.config.blur_calendar,
        );
        if let Some((left, top, width, height)) = self.calendar_focus_rect(size, self.calendar_focus) {
            self.theme.draw_card_focus(pixels, (left - 6, top - 3, width + 12, height + 6));
        }
        let x = x + self.month_offset(size.0);
        let w = w.min(392);
        let today = chrono::Local::now().date_naive();
        let selected = self.calendar_date;
        let header = crate::calendar::MonthHeader::new(w);
        let rtl = self.calendar_preferences.layout.rtl;
        let mut text = self.typography.borrow_mut();
        if self.config.show_date_header {
            let weekday_font = 13_f32.min(16. / text.scale);
            let date_font = 20_f32.min(22. / text.scale);
            let second_line = y + 5 + (weekday_font * text.scale * 1.35).ceil() as i32;
            text.draw_start_weight(pixels, size, (x + 24, y + 5), w - 48,
                &crate::calendar::date_label(today, "%A"), weekday_font, self.theme.foreground, rtl, 700);
            text.draw_start_weight(pixels, size, (x + 24, second_line), w - 48,
                &crate::calendar::full_date_label(today), date_font, self.theme.foreground, rtl, 700);
        }
        let month = text.fit(&crate::calendar::month_label(selected, today), 17., w - 2 * header.button_width);
        text.draw(pixels, size, (x + w / 2, y + 58), &month, 17., self.theme.foreground, true);
        for (center, icon) in [
            (header.button_width / 2, "pan-start-symbolic"),
            (w - header.button_width / 2, "pan-end-symbolic"),
        ] {
            self.icon(pixels, size, (x + center - 8, y + 62), icon, 16, self.theme.foreground);
        }
        let grid = self.components.calendar(selected, w, self.calendar_preferences.layout);
        for col in 0..7 {
            text.grid_label(pixels, size, (x + grid.center(col).0, y + 111), grid.heading(col), 13., self.theme.foreground);
        }
        for row in 0..6 {
            if let Some((week_x, week)) = grid.week_number(row) {
                let week_y = grid.center(row*7).1;
                text.grid_label(pixels,size,(x+week_x,y+week_y),&format!("{week:02}"),12., self.theme.foreground);
            }
        }
        let markers = if self.config.show_events {
            self.agenda.as_ref().map_or(0, |agenda| agenda.markers(grid.date(0)))
        } else { 0 };
        for index in 0..crate::calendar::GRID_DAYS {
            let date = grid.date(index);
            let (dx,dy) = grid.center(index);
            let (cx,cy) = (x + dx, y + dy);
            if date == selected || date == today {
                let fill = if date == today { self.theme.accent } else { self.theme.raised };
                crate::theme::rounded(pixels,size,(cx-16,cy-16,32,32),16.,fill);
            }
            let mut fg = self.theme.foreground;
            if date.month() != selected.month() { fg[3] = 128; }
            if date == today { fg = self.theme.on_accent(); }
            if markers & (1 << index) != 0 {
                crate::theme::rounded(pixels,size,(cx-2,cy+10,4,4),2.,fg);
            }
            text.grid_label(pixels,size,(cx,cy),crate::calendar::day_label(date),14.,fg);
        }
        drop(text);
        let (cx, cy, rows, step) = self.clock_layout(size);
        let count = self.clock_count();
        let pages = count.div_ceil(rows);
        let page = self.clock_page.min(pages.saturating_sub(1));
        let header = crate::calendar::ClockHeader::new(cx, self.clock_width(size), pages, page, rtl);
        let add_clocks = count == 0 && self.config.show_setup_hints;
        self.typography.borrow_mut().draw_start(pixels, size, (header.title_x, cy), header.title_width,
            crate::calendar::CARD_LABELS[usize::from(add_clocks)], 17., self.theme.foreground, rtl);
        let imported = self.config.import_clocks && !self.clocks.entries.is_empty();
        let zones: Vec<_> = if imported {
            self.clocks
                .entries
                .iter()
                .map(|(name, zone)| (Some(name), zone))
                .collect()
        } else {
            self.config
                .world_clocks
                .iter()
                .map(|zone| (None, zone))
                .collect()
        };
        let now = chrono::Local::now().fixed_offset();
        let clocks: Vec<_> = zones.iter().skip(page * rows).take(rows).filter_map(|(name, zone)| {
            crate::calendar::world_time(zone, self.clock.hour24(), &now).map(|clock| (*name, clock))
        }).collect();
        let right = cx + self.clock_width(size);
        let mut typography = self.typography.borrow_mut();
        let offset_style = Tabular(400);
        let offset_width = clocks.iter().map(|(_, clock)| typography.measure_weight(&clock.offset, 12., offset_style))
            .max().unwrap_or(0);
        let mut subdued = self.theme.foreground;
        subdued[3] = 170;
        for (i, (name, clock)) in clocks.iter().enumerate() {
            let top = cy + 32 + step * i as i32;
            if top + step > y + h { break; }
            let big = self.config.analog_clocks;
            let r = if big { 16 } else { 10 };
            crate::calendar::face(pixels, size, (if rtl { right - r } else { cx + r }, top + step / 2),
                r as f32, clock.hour, clock.minute, self.theme.foreground);
            let left = cx + 2 * r + 10;
            let available = (right - left).max(0);
            let time_style = Tabular(700);
            let time_width = typography.measure_weight(&clock.time, 13., time_style);
            let show_offset = time_width + offset_width + 12 <= available;
            let time_end = right - if show_offset { offset_width + 12 } else { 0 };
            let fitted;
            let (time, time_width) = if time_width <= time_end - left {
                (clock.time.as_str(), time_width)
            } else {
                fitted = typography.fit_weight(&clock.time, 13., time_end - left, time_style);
                (fitted.as_str(), typography.measure_weight(&fitted, 13., time_style))
            };
            let time_x = if big { left } else { time_end - time_width };
            let name_width = if big { available } else { time_x - left - 12 };
            let city = typography.fit(name.map_or(clock.city.as_str(), String::as_str), 14., name_width);
            let position = |x, width| if rtl { cx + right - x - width } else { x };
            let city_x = if rtl { position(left, typography.measure_weight(&city, 14., 400)) } else { left };
            typography.draw(pixels, size, (city_x, top + if big { 0 } else { 3 }),
                &city, 14., self.theme.foreground, false);
            let baseline_top = top + if big { 18 } else { 3 };
            typography.draw_weight(pixels, size, (position(time_x, time_width), baseline_top),
                time, 13., self.theme.foreground, false, time_style);
            if show_offset {
                let width = typography.measure_weight(&clock.offset, 12., offset_style);
                typography.draw_weight(pixels, size, (position(right - width, width), baseline_top + 1),
                    &clock.offset, 12., subdued, false, offset_style);
            }
        }
        drop(typography);
        if let Some((wx, wy, ww, _)) = self.weather_rect(size) {
            if let Some(f) = &self.weather.report {
                let mut t = self.typography.borrow_mut();
                let height = f.height(t.scale);
                let middle = wy + height / 2;
                let mut left = wx + 12 + crate::weather::SCENE_WIDTH + 12;
                if let Some(value) = &f.temperature {
                    let available = (ww / 3).max(0);
                    let label = t.fit_weight(value, 28., available, Tabular(300));
                    let measured = t.measure_weight(&label, 28., Tabular(300));
                    let top = middle - (19. * t.scale).round() as i32;
                    let value_x = if rtl { wx + ww - (left - wx) - measured } else { left };
                    t.draw_weight(pixels, size, (value_x, top), &label, 28., self.theme.foreground, false, Tabular(300));
                    left += measured + 12;
                }
                let width = wx + ww - 12 - left;
                let step = (20. * t.scale).ceil() as i32;
                let mut top = middle - (if f.range.is_some() { 3 } else { 2 } * step) / 2;
                let left = if rtl { wx + 12 } else { left };
                t.draw_start_weight(pixels, size, (left, top), width, &f.summary, 14., self.theme.foreground, rtl, 600);
                let mut subdued = self.theme.foreground;
                subdued[3] = 170;
                if let Some((low, high)) = f.range {
                    top += step;
                    t.draw_start(pixels, size, (left, top), width, &format!("↑ {high}°   ↓ {low}°"), 12., subdued, rtl);
                }
                t.draw_start(pixels, size, (left, top + step), width, &f.city, 12., subdued, rtl);
            } else {
                self.icon(
                    pixels,
                    size,
                    (if rtl { wx + ww - 29 } else { wx + 9 }, wy + 12),
                    "find-location-symbolic",
                    20,
                    self.theme.foreground,
                );
                let start = if rtl { wx + 8 } else { wx + 42 };
                self.typography.borrow_mut().draw_start(pixels, size, (start, wy + 10), ww - 50,
                    crate::calendar::CARD_LABELS[2], 14., self.theme.foreground, rtl);
            }
        }
        if self.config.show_events
            && let Some(agenda) = &self.agenda
        {
            let events = agenda.events_on(selected);
            if let Some((cx, top, width, height)) = self.agenda_rect(size, events.len()) {
                let mut text = self.typography.borrow_mut();
                let layout = crate::agenda::CardLayout::new(text.scale);
                let mut subdued = self.theme.foreground;
                subdued[3] = 180;
                text.draw_start_weight(pixels, size, (cx, top), width, &crate::agenda::heading(selected, today),
                    15., subdued, rtl, 700);
                let body = top + layout.heading_height;
                if events.is_empty() {
                    text.draw_start_weight(pixels, size, (cx, body), width, crate::agenda::empty_label(),
                        14., subdued, rtl, crate::typography::TextStyle::Italic(400));
                }
                let rows = (height - layout.heading_height) / layout.row_height();
                for (i, event) in events.iter().take(rows as usize).enumerate() {
                    let row = body + i as i32 * layout.row_height();
                    text.draw_start_weight(pixels, size, (cx, row), width, &event.summary,
                        14., self.theme.foreground, rtl, 700);
                    text.draw_start_weight(pixels, size, (cx, row + layout.summary_height), width,
                        &event.time_label(self.clock.hour24(), today.year(), rtl), 12., subdued, rtl, Tabular(400));
                }
            }
        }
        for (dot_page, left) in header.dots() {
            crate::theme::rounded(pixels, size, (left, cy + 8, 8, 8), 4.,
                if dot_page == page { self.theme.accent } else { self.theme.border });
        }
    }
    pub fn calendar_focus_rect(&self, size: (i32, i32), section: Section) -> Option<crate::calendar::Rect> {
        match section {
            Section::Dates => None,
            Section::Today => {
                let (x, y, w, h) = self.calendar_rect(size.0, size.1);
                let width = w.min(392) - 48;
                (self.config.show_date_header && self.calendar_date != chrono::Local::now().date_naive()
                    && width > 0 && h >= 54).then_some((x + self.month_offset(size.0) + 24, y + 5, width, 47))
            }
            Section::Month { forward } => {
                let (x, y, w, h) = self.calendar_rect(size.0, size.1);
                let header = crate::calendar::MonthHeader::new(w);
                let left = if forward == self.calendar_preferences.layout.rtl { 0 } else { header.width - header.button_width };
                let center = x + self.month_offset(size.0) + left + header.button_width / 2;
                (h >= 88 && header.button_width >= 24).then_some((center - 11, y + 58, 22, 24))
            }
            Section::Clocks => {
                let (left, top, _, _) = self.clock_layout(size);
                let (_, y, _, height) = self.calendar_rect(size.0, size.1);
                (top + 24 <= y + height).then(|| (left, top, self.clock_width(size), 24))
            }
            Section::Weather => self.weather_rect(size),
            Section::Events => self.agenda_rect(size, self.agenda.as_ref()?.events_on(self.calendar_date).len()),
        }
    }

    pub fn cycle_calendar_focus(&mut self, size: (i32, i32), backwards: bool) {
        let mut cards = [Section::Clocks, Section::Weather, Section::Events]
            .map(|section| self.calendar_focus_rect(size, section).map(|rect| (section, rect.1)));
        cards.sort_by_key(|card| card.map(|(_, top)| top));
        let mut sections = [Section::Dates; 7];
        let mut count = 1;
        for (section, _) in cards.into_iter().flatten() {
            sections[count] = section;
            count += 1;
        }
        for button in [Section::Today, Section::Month { forward: false }, Section::Month { forward: true }] {
            if self.calendar_focus_rect(size, button).is_some() {
                sections[count] = button;
                count += 1;
            }
        }
        let current = sections[..count].iter().position(|section| *section == self.calendar_focus).unwrap_or(0);
        self.calendar_focus = sections[(current + if backwards { count - 1 } else { 1 }) % count];
        self.invalidate_overlay();
    }

    pub fn weather_rect(&self, size: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
        if !self.calendar_open
            || self.weather.report.is_none()
                && !(self.config.show_setup_hints && self.weather.available)
        {
            return None;
        }
        let (x, y, w, h) = self.calendar_rect(size.0, size.1);
        let (cx, cy, rows, step) = self.clock_layout(size);
        if let Some(layout) = self.wide_cards(size) { return layout.weather.filter(|r| r.1 + r.3 <= y + h); }
        let top = cy + 36 + rows.min(self.clock_count()) as i32 * step;
        let height = self.weather.card_height(self.config.show_setup_hints, self.typography.borrow().scale);
        (top + height <= y + h).then_some((cx, top, x + w - cx - 12, height))
    }
    pub fn clock_count(&self) -> usize {
        if self.config.import_clocks && !self.clocks.entries.is_empty() {
            self.clocks.entries.len()
        } else {
            self.config.world_clocks.len()
        }
    }
    pub fn agenda_rect(&self, size: (i32, i32), count: usize) -> Option<(i32, i32, i32, i32)> {
        if !self.config.show_events || !self.agenda.as_ref()?.has_calendars().unwrap_or(count > 0) {
            return None;
        }
        let (x, y, w, h) = self.calendar_rect(size.0, size.1);
        let (cx, top, width) = if let Some(layout) = self.wide_cards(size) {
            let (cx, top, width, _) = layout.events?;
            (cx, top, width)
        } else {
            let (cx, cy, rows, step) = self.clock_layout(size);
            let top = cy + 38 + rows.min(self.clock_count()) as i32 * step
                + self.weather_rect(size).map_or(0, |rect| rect.3 + 8);
            (cx, top, x + w - cx - 18)
        };
        let height = crate::agenda::CardLayout::new(self.typography.borrow().scale).height(count, y + h - top)?;
        (width > 0).then_some((cx, top, width, height))
    }
    pub fn clock_width(&self, size: (i32, i32)) -> i32 {
        self.wide_cards(size).map_or_else(|| self.base_calendar_rect(size.0, size.1).2 - 40, |l| l.clocks.2)
    }
    pub fn select_clock_page(&mut self, page: usize) {
        if page != self.clock_page {
            self.clock_page = page;
            self.clock_page_changed = Some(std::time::Instant::now());
            self.invalidate_overlay();
        }
    }

    pub fn step_clock_page(&mut self, rows: usize, forward: bool) {
        let last = self.clock_count().div_ceil(rows).saturating_sub(1);
        let current = self.clock_page.min(last);
        self.select_clock_page(if forward { current.saturating_add(1).min(last) } else { current.saturating_sub(1) });
    }

    pub fn scroll_clocks(&mut self, size: (i32, i32), point: (i32, i32), dx: f64, dy: f64) -> bool {
        let count = self.clock_count();
        let (x, y, rows, step) = self.clock_layout(size);
        let (_, top, _, height) = self.calendar_rect(size.0, size.1);
        let bottom = (y + 32 + rows as i32 * step).min(top + height);
        if count <= rows || !(x..x + self.clock_width(size)).contains(&point.0)
            || !(y..bottom).contains(&point.1) {
            return false;
        }
        let delta = if dx.abs() > dy.abs() { dx } else { dy };
        if delta != 0. && !(self.animations_enabled && self.clock_page_changed.is_some_and(|at|
            at.elapsed().as_secs_f32() * self.config.animation_speed < crate::transitions::CLOCK_PAGE_SECONDS)) {
            self.step_clock_page(rows, delta > 0.);
        }
        true
    }

    pub fn clock_layout(&self, size: (i32, i32)) -> (i32, i32, usize, i32) {
        let (x, y, _, h) = self.calendar_rect(size.0, size.1);
        let (cx, cy) = if let Some(layout) = self.wide_cards(size) {
            (layout.clocks.0, layout.clocks.1)
        } else {
            (x + 24, y + 342)
        };
        let (limit, step) = if self.config.analog_clocks {
            (4, 40)
        } else {
            (6, 26)
        };
        let rows = ((y + h - cy - 32) / step).clamp(1, limit) as usize;
        (cx, cy, rows, step)
    }
    fn panel_icons(&self) -> crate::panel::retained::Icons {
        let state = &self.system.state;
        let mut icons = Vec::with_capacity(3);
        if self.config.do_not_disturb { icons.push(("notifications-disabled-symbolic".into(), None)); }
        if self.rfkill.state.is_some_and(|s| s.active) {
            icons.push(("airplane-mode-symbolic".into(), None));
        }
        if self.night_temperature.is_some() { icons.push(("night-light-symbolic".into(), None)); }
        if state.wifi == Some(true) {
            icons.push((state.network_icon().into(), None));
        }
        if state
            .bluetooth
            .as_ref()
            .is_some_and(|a| a.powered && a.devices.iter().any(|d| d.connected))
        {
            icons.push(("bluetooth-active-symbolic".into(), None));
        }
        if let Some(mode) = state
            .modes
            .as_ref()
            .and_then(|m| m.active)
            .filter(|p| *p != crate::power_profiles::Profile::Balanced)
        {
            icons.push((mode.icon().into(), None));
        }
        if state.microphone.is_some() { icons.push((state.microphone_icon().into(), Some(Direction::Input))); }
        if state.playback.volume.is_some() {
            icons.push((state.volume_icon().into(), Some(Direction::Output)));
        }
        if let Some(icon) = state.battery_icon() {
            icons.push((icon.into(), None));
        }
        if icons.is_empty() {
            icons.push(("preferences-system-symbolic".into(), None));
        }
        icons
    }

    fn panel_layout(&self, width: i32, icon_count: usize) -> std::sync::Arc<crate::panel::Layout> {
        self.components.panel(width, self.parked.len(), self.clock_text_width,
            Self::icon_group_width(icon_count), self.config.tiling.indicator)
    }
    pub fn panel_controls(&self, width: i32) -> std::sync::Arc<crate::panel::Layout> {
        self.panel_layout(width, self.panel_icons().len())
    }
    fn icon_group_width(count: usize) -> i32 { 24 + count as i32 * 22 }
    fn panel_icon_x(width: i32, slot: usize) -> i32 {
        width - 30 - slot as i32 * 22
    }

    pub fn panel_audio_at(&self, width: i32, x: i32, y: i32) -> Option<Direction> {
        if self.panel_hidden || !(0..32).contains(&y) || !(0..width).contains(&x)
            || self.capture_ui.is_some() || self.run_dialog.is_some() || self.switcher.is_some()
            || self.uninstall.is_some() || self.window_menu.is_some() || self.app_menu.is_some()
            || self.layout_chooser.is_some() || self.calendar_open || self.power_menu.is_some()
        {
            return None;
        }
        self.panel_icons().into_iter().rev().enumerate().find_map(|(slot, (_, direction))| {
            let left = Self::panel_icon_x(width, slot) - 3;
            direction.filter(|_| (left..left + 22).contains(&x))
        })
    }
    pub fn toggle_layout_chooser(&mut self) {
        self.layout_chooser = self.layout_chooser.is_none().then(|| self.config.tiling.index(self.workspace));
        self.quick_open = false;
        self.calendar_open = false;
        self.invalidate_overlay();
    }

    pub fn layout_cards(&self,size:(i32,i32))->Vec<crate::tiling_layout::Area>{
        let total=self.config.tiling.layouts.len();let columns=crate::tiling_layout::CHOOSER_COLUMNS.min(total).max(1);
        let w=72.min((size.0-24).max(4)/columns as i32);let h=48.min((size.1-52).max(16)/(total.div_ceil(columns) as i32)).max(1);
        let x=(size.0-self.status_width()-w*columns as i32).max(6);
        (0..total).map(|i|crate::tiling_layout::Area::new((x+(i%columns) as i32*w,42+(i/columns) as i32*h).into(),(w,h).into())).collect()
    }
    pub fn status_width(&self) -> i32 {
        Self::icon_group_width(self.panel_icons().len())
    }
    pub fn device_index(&self) -> Option<usize> {
        let (direction, name) = self.device_selection.as_ref()?;
        direction.devices(&self.system.state).iter().position(|d| &d.name == name)
    }
    pub fn menu_direction(&self) -> Direction {
        self.device_selection.as_ref().map_or(Direction::Output, |(direction, _)| *direction)
    }
    pub fn move_device(&mut self, forward: bool, steps: usize) {
        let direction = self.menu_direction();
        let devices = direction.devices(&self.system.state);
        if devices.is_empty() { return; }
        let current = self.device_index().unwrap_or(0);
        let next = if forward { (current + steps).min(devices.len() - 1) } else { current.saturating_sub(steps) };
        self.device_selection = Some((direction, devices[next].name.clone()));
        self.invalidate_overlay();
    }
    pub fn reconcile_island_focus(&mut self, layout: Option<&crate::island::Layout>, controls: &[crate::island::Hit]) {
        let Some(current) = self.island.focus.as_ref() else { return };
        self.island.focus = layout.zip(self.notifications.as_ref()).and_then(|(layout, service)|
            layout.resolve_focus(current, controls, &service.history()));
        if self.island.focus.is_none() && self.quick_open {
            self.quick_keyboard = true;
            self.quick_focus = 4;
        }
    }
    pub fn island_layout(&self, size: (i32, i32)) -> Option<std::sync::Arc<crate::island::Layout>> {
        let placement = self.config.notify_layout;
        if !self.quick_open || self.power_menu.is_some() || self.device_selection.is_some() { return None; }
        let bounds = self.quick_layout(size).bounds;
        self.components.notifications.layout(
            &self.island, self.notifications.as_ref()?.history_snapshot(), bounds, size.1,
            self.theme.notification_cards, placement, &mut self.typography.borrow_mut(),
        )
    }
    pub fn select_calendar_date(&mut self, date: chrono::NaiveDate) {
        use chrono::Datelike;
        if (1900..=9999).contains(&date.year()) && date != self.calendar_date {
            self.calendar_date = date;
            self.invalidate_overlay();
        }
    }
    pub fn activate_month_button(&mut self, forward: bool) {
        self.calendar_focus = Section::Month { forward };
        self.step_calendar_month(forward);
        self.invalidate_overlay();
    }
    pub fn step_calendar_month(&mut self, forward: bool) {
        let month = chrono::Months::new(1);
        let next = if forward { self.calendar_date.checked_add_months(month) }
            else { self.calendar_date.checked_sub_months(month) };
        if let Some(date) = next { self.select_calendar_date(date); }
    }
    pub fn take_popup_focus(&mut self) {
        self.focus.panel = None;
        self.focus.banner = None;
        self.island.focus = None;
    }

    pub fn toggle_quick_settings(&mut self, keyboard: bool) {
        self.take_popup_focus();
        self.quick_open = !self.quick_open;
        self.quick_keyboard = keyboard && self.quick_open;
        self.quick_focus = 4;
        self.calendar_open = false;
        self.overview = false;
        if self.quick_open {
            self.system.request(crate::quick_settings::Action::Refresh);
        }
        self.invalidate_overlay();
    }

    pub fn toggle_calendar(&mut self) {
        self.take_popup_focus();
        self.calendar_open = !self.calendar_open;
        self.calendar_focus = Section::Dates;
        if self.calendar_open { self.calendar_date = chrono::Local::now().date_naive(); self.calendar_preferences.refresh(); }
        self.quick_open = false;
        self.invalidate_overlay();
    }
    pub fn quick_layout(&self, size: (i32, i32)) -> std::sync::Arc<crate::quick_settings::Layout> {
        use crate::config::CompactMode;
        use crate::quick_settings::{Avatar, Density, LayoutProps};
        let state = &self.system.state;
        let config = &self.config;
        let mode = config.active_compact_mode();
        let density = match mode {
            CompactMode::Never => Density::Full,
            CompactMode::Always => Density::Compact,
            CompactMode::Demand => {
                let expanded = if config.remember_expanded {
                    config.compact_expanded
                } else {
                    self.expanded_session
                };
                if expanded {
                    Density::Full
                } else {
                    Density::Compact
                }
            }
            CompactMode::Auto => self
                .notifications
                .as_ref()
                .and_then(|service| {
                    self.components.notifications.required_space(
                        &self.island, service.history_snapshot(),
                        self.theme.notification_cards,
                        config.notify_layout,
                    )
                })
                .map_or(Density::Full, |reserved| Density::Adaptive { reserved }),
        };
        self.components.quick_settings(LayoutProps {
            size,
            style: self.theme.quick_settings.into(),
            error: state.error.is_some(),
            bluetooth: state.bluetooth.is_some(),
            modes: state.modes.as_ref().map_or(0, |p| p.supported.len().min(3)),
            airplane: self.rfkill.state.is_some(),
            battery: state.battery.is_some(),
            microphone: state.microphone.is_some(),
            brightness: state.brightness.is_some(),
            audio_limit: self.audio_limit,
            device_counts: [
                Direction::Output.devices(state).len(),
                Direction::Input.devices(state).len(),
            ],
            selection: self
                .device_index()
                .map(|index| (self.menu_direction(), index)),
            density,
            compact_volume: config.compact_volume,
            compact_brightness: config.compact_brightness,
            compact_double: config.compact_double || self.all_compact_tiles,
            expand_button: mode == CompactMode::Demand,
            tile_order: LayoutProps::saved_order(&config.toggle_order),
            avatar: config.show_avatar.then_some(Avatar {
                pill: config.avatar_pill,
                end: config.avatar_end,
            }),
            power_rows: self.power_menu.as_ref().map(|menu| menu.count()),
            rtl: crate::typography::right_to_left(),
        })
    }
    fn quick_text(
        &self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        x: i32,
        y: i32,
        text: &str,
        font: f32,
    ) {
        self.typography.borrow_mut().draw(
            pixels,
            size,
            (x, y),
            text,
            font,
            self.theme.foreground,
            false,
        );
    }
    fn draw_slider(
        &self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        rect: crate::quick_settings::Rect,
        value: u8,
        maximum: u8,
        focused: bool,
    ) {
        let t = &self.theme;
        let (track, radius) = t.quick_settings.slider.geometry(rect);
        let start = track.0;
        let center = rect.1 + rect.3 / 2;
        if focused {
            t.draw_focus_ring(pixels, size, (rect.0 + 34, rect.1 + 1, rect.2 - 34, rect.3 - 2));
        }
        let fill = t.level_bar(pixels, size, track, value, maximum, t.accent);
        crate::theme::rounded(
            pixels,
            size,
            (start + fill - radius, center - radius, 2 * radius, 2 * radius),
            radius as f32,
            t.foreground,
        );
    }
    pub fn reconcile_quick_focus(&mut self, layout: &crate::quick_settings::Layout) {
        if self.quick_keyboard && self.power_menu.is_none() && self.device_selection.is_none() {
            self.quick_focus = layout.reconcile_focus(self.quick_focus, &self.system.state,
                self.config.avatar_action != crate::config::AvatarAction::None,
                self.rfkill.state.is_some_and(|s| s.hardware));
        }
    }

    fn quick_tile(&self, id: usize) -> Option<(&'static str, &'static str, bool, Option<String>)> {
        let status = &self.system.state;
        Some(match id {
            crate::quick_settings::MORE_TILES => ("", "", false, None),
            1 => (
                status.network_icon(),
                "Wi-Fi",
                status.wifi == Some(true),
                status.wifi.is_none().then(|| "Unavailable".to_string()).or_else(|| status.wifi_name.clone()),
            ),
            crate::quick_settings::BLUETOOTH => {
                let adapter = status.bluetooth.as_ref()?;
                (
                    if adapter.powered {
                        "bluetooth-active-symbolic"
                    } else {
                        "bluetooth-disabled-symbolic"
                    },
                    "Bluetooth",
                    adapter.powered,
                    adapter.subtitle(),
                )
            }
            crate::quick_settings::MODE => {
                let active = status.modes.as_ref().and_then(|m| m.active);
                (
                    active.map_or("gnome-power-manager-symbolic", |p| p.icon()),
                    "Power Mode",
                    active != Some(crate::power_profiles::Profile::Balanced),
                    Some(active.map_or("Custom", |p| p.label()).into()),
                )
            }
            crate::quick_settings::AIRPLANE => {
                let radio = self.rfkill.state?;
                ("airplane-mode-symbolic", "Airplane Mode", radio.active, radio.hardware.then(|| "Hardware switch".into()))
            }
            crate::quick_settings::DO_NOT_DISTURB => ("notifications-disabled-symbolic", "Do Not Disturb", self.config.do_not_disturb, None),
            crate::quick_settings::NIGHT_LIGHT => ("night-light-symbolic", "Night Light", self.config.night_light.enabled, None),
            2 => (
                "dark-mode-symbolic",
                "Dark Style",
                !self.config.light,
                None,
            ),
            3 => (
                "preferences-desktop-wallpaper-symbolic",
                "Background Blur",
                self.config.blur,
                (self.config.blur && !self.blur_enabled()).then(|| "Paused in Power Saver".into()),
            ),
            _ => return None,
        })
    }

    fn draw_quick_settings(&mut self, pixels: &mut crate::output_scale::Raster, size: (i32, i32)) {
        let layout = self.quick_layout(size);
        self.reconcile_quick_focus(&layout);
        let (_, y, _, h) = layout.bounds;
        let t = &self.theme;
        let bounds = self.quick_background_rect(size);
        self.blur_theme(BlurTarget::QuickSettings).draw_popover(
            pixels,
            size,
            bounds,
            t.quick_settings.radius,
            self.blur_enabled() && self.config.blur_quick_settings,
        );
        use crate::quick_settings::{Rect, start_x};
        let rtl = crate::typography::right_to_left();
        let (back_icon, forward_icon) = if rtl {
            ("go-next-symbolic", "go-previous-symbolic")
        } else {
            ("go-previous-symbolic", "go-next-symbolic")
        };
        let label_in_row = |pixels: &mut crate::output_scale::Raster, row: Rect, start, end, y, label: &str, font| {
            let width = row.2 - start - end;
            self.typography.borrow_mut().draw_start(
                pixels, size, (start_x(row, start, width, rtl), y), width, label, font, t.foreground, rtl,
            );
        };
        if let Some(menu) = &self.power_menu {
            use crate::power::Page;
            let (gx, gy, _, _) = layout.gear;
            crate::theme::rounded(pixels, size, layout.gear, 20., t.raised);
            self.icon(
                pixels,
                size,
                (gx + 11, gy + 11),
                back_icon,
                18,
                t.foreground,
            );
            let title = match &menu.page {
                Page::Users(_) => "Switch User",
                Page::Profiles(_) => "Power Mode",
                Page::Actions => "Power Off",
                Page::Confirm(op) => op.question(),
                Page::Waiting => "Waiting for the system…",
                Page::Error(e) => e.as_str(),
            };
            let padding = layout.audio.0 - layout.bounds.0;
            label_in_row(pixels, layout.bounds, padding + 54, padding, gy + 9, title, 16.);
            for (i, &rect) in layout.power_rows.iter().flatten().enumerate() {
                let Some(label) = menu.row_label(i) else { continue };
                if menu.items.len() > 1
                    && menu.page == Page::Actions
                    && menu.items[i] == crate::power::Operation::Logout
                {
                    crate::theme::rounded(
                        pixels,
                        size,
                        (rect.0 + 8, rect.1 - 1, rect.2 - 16, 1),
                        0.,
                        t.border,
                    );
                }
                if i == menu.selected && self.quick_keyboard {
                    crate::theme::rounded(pixels, size, rect, 8., t.raised);
                }
                if let Page::Profiles(profiles) = &menu.page {
                    let Some(profile) = profiles.get(i).copied() else {
                        crate::theme::rounded(
                            pixels,
                            size,
                            (rect.0 + 8, rect.1 - 1, rect.2 - 16, 1),
                            0.,
                            t.border,
                        );
                        label_in_row(pixels, rect, 12, 12, rect.1 + 9, label, 15.);
                        continue;
                    };
                    self.icon(
                        pixels,
                        size,
                        (start_x(rect, 12, 18, rtl), rect.1 + 11),
                        profile.icon(),
                        18,
                        t.foreground,
                    );
                    label_in_row(pixels, rect, 40, 36, rect.1 + 9, label, 15.);
                    if self.system.state.modes.as_ref().and_then(|m| m.active) == Some(profile) {
                        self.icon(
                            pixels,
                            size,
                            (start_x(rect, 12, 16, !rtl), rect.1 + 12),
                            "object-select-symbolic",
                            16,
                            t.foreground,
                        );
                    }
                } else {
                    label_in_row(pixels, rect, 12, 12, rect.1 + 9, label, 15.);
                }
            }
            return;
        }
        if let Some((x, y, w, h)) = layout.expand {
            if self.quick_keyboard && self.quick_focus == crate::quick_settings::EXPAND {
                crate::theme::rounded(pixels, size, (x, y, w, h), 10., t.raised);
            }
            self.icon(
                pixels,
                size,
                (x + w / 2 - 8, y + 5),
                if layout.compact {
                    "pan-down-symbolic"
                } else {
                    "pan-up-symbolic"
                },
                16,
                t.foreground,
            );
        }
        let (_, gy, _, _) = layout.gear;
        let focus = |i| self.quick_keyboard && self.quick_focus == i;
        for (id, rect, icon) in layout.header_controls() {
            let (gx, gy, gw, gh) = rect;
            if focus(id) {
                crate::theme::rounded(
                    pixels,
                    size,
                    (gx - 2, gy - 2, gw + 4, gh + 4),
                    24.,
                    t.accent,
                );
            }
            crate::theme::rounded(pixels, size, rect, 20., t.raised);
            self.icon(pixels, size, (gx + 11, gy + 11), icon, 18, t.foreground);
        }
        let (ax, ay, _, ah) = layout.audio;
        let mut battery_x = ax;
        if let Some((x, y, w, h)) = layout.avatar {
            let d = ((h - 4) as f32 * self.config.avatar_size).round() as i32;
            let label = self.config.avatar_pill && w > 48;
            let left = if label { x + 2 } else { x + (w - d) / 2 };
            crate::theme::rounded(
                pixels,
                size,
                (x, y, w, h),
                h as f32 / 2.,
                if focus(crate::quick_settings::AVATAR) {
                    t.accent
                } else {
                    t.raised
                },
            );
            let fg = if focus(crate::quick_settings::AVATAR) {
                t.on_accent()
            } else {
                t.foreground
            };
            if !self.avatar.draw(pixels, size, left, y + (h - d) / 2, d) {
                let extent = (d - 6).max(12);
                self.icon(
                    pixels,
                    size,
                    (left + (d - extent) / 2, y + (h - extent) / 2),
                    "avatar-default-symbolic",
                    extent as u16,
                    fg,
                );
            }
            if label {
                let mut text = self.typography.borrow_mut();
                let name = text.fit(
                    self.avatar.label(self.config.avatar_login_name),
                    14.,
                    w - d - 12,
                );
                text.draw(pixels, size, (left + d + 4, y + 10), &name, 14., fg, false);
            }
            if !self.config.avatar_end {
                battery_x = x + w + 6;
            }
        }
        if let Some(level) = self.system.state.battery {
            crate::theme::rounded(pixels, size, (battery_x, gy, 70, 40), 20., t.raised);
            self.icon(
                pixels,
                size,
                (battery_x + 4, gy + 11),
                &self.system.state.battery_icon().unwrap_or_default(),
                18,
                t.foreground,
            );
            self.quick_text(
                pixels,
                size,
                battery_x + 30,
                gy + 10,
                &format!("{level}%"),
                14.,
            );
        }
        if focus(0) {
            crate::theme::rounded(pixels, size, (ax, ay, 36, ah), 18., t.raised);
        }
        let status = &self.system.state;

        if ah > 0 {
            self.icon(
                pixels,
                size,
                (ax + 7, ay + 8),
                status.output_slider_icon(),
                20,
                t.foreground,
            );
            if let Some((value, maximum)) = crate::quick_settings::Slider::Volume.display_value(status, self.slider_drag, self.audio_limit) {
                self.draw_slider(pixels, size, layout.audio, value, maximum, focus(crate::quick_settings::VOLUME_SLIDER));
            } else {
                self.quick_text(pixels, size, ax + 44, ay + 8, "Audio unavailable", 14.);
            }
        }
        for (rect, control, slider, icon) in [
            (layout.microphone,
                crate::quick_settings::MICROPHONE, crate::quick_settings::Slider::Microphone, status.microphone_icon()),
            (layout.brightness, crate::quick_settings::BRIGHTNESS,
                crate::quick_settings::Slider::Brightness, "display-brightness-symbolic"),
        ] {
            if let (Some(rect), Some((value, maximum))) = (rect, slider.display_value(status, self.slider_drag, self.audio_limit)) {
                if slider == crate::quick_settings::Slider::Microphone && focus(control) {
                    crate::theme::rounded(pixels, size, (rect.0, rect.1, 36, rect.3), 18., t.raised);
                }
                self.icon(pixels, size, (rect.0 + 7, rect.1 + 8), icon, 20, t.foreground);
                let brightness = slider == crate::quick_settings::Slider::Brightness;
                self.draw_slider(pixels, size, rect, value, maximum,
                    focus(if brightness { control } else { crate::quick_settings::MICROPHONE_SLIDER }));
            }
        }
        for (direction, rect) in [(Direction::Output, layout.output_menu), (Direction::Input, layout.input_menu)] {
            let Some((x,y,w,h)) = rect else { continue };
            crate::theme::rounded(
                pixels,
                size,
                (x, y, w, h),
                18.,
                if focus(direction.control()) {
                    t.accent
                } else {
                    t.raised
                },
            );
            self.icon(
                pixels,
                size,
                (x + 10, y + 10),
                if layout.device_header.is_some() && direction == self.menu_direction() {
                    "pan-up-symbolic"
                } else {
                    "pan-down-symbolic"
                },
                16,
                if focus(direction.control()) {
                    t.on_accent()
                } else {
                    t.foreground
                },
            );
        }
        if let Some(header) = layout.device_header {
            let direction = self.menu_direction();
            self.icon(
                pixels,
                size,
                (start_x(header, 10, 18, rtl), header.1 + 9),
                if direction == Direction::Input { "audio-input-microphone-symbolic" } else { "audio-headphones-symbolic" },
                18,
                t.foreground,
            );
            label_in_row(pixels, header, 38, 10, header.1 + 7, if direction == Direction::Input { "Sound Input" } else { "Sound Output" }, 16.);
            for &(i, (x, y, w, h)) in &layout.devices {
                let device = &direction.devices(status)[i];
                if self.device_index() == Some(i) {
                    crate::theme::rounded(pixels, size, (x, y, w, h), 8., t.raised);
                }
                if direction.default_name(status) == Some(device.name.as_str()) {
                    self.icon(
                        pixels,
                        size,
                        (start_x((x, y, w, h), 10, 16, rtl), y + 10),
                        "object-select-symbolic",
                        16,
                        t.foreground,
                    );
                }
                label_in_row(pixels, (x, y, w, h), 36, 12, y + 7, &device.description, 14.);
            }
            if let Some(buttons) = layout.page_buttons {
                for (rect, icon) in buttons
                    .into_iter()
                    .zip([back_icon, forward_icon])
                {
                    self.icon(
                        pixels,
                        size,
                        (rect.0 + rect.2 / 2 - 8, rect.1 + 10),
                        icon,
                        16,
                        t.foreground,
                    );
                }
            }
        }
        for (&id, &(tx, ty, tw, th)) in layout.tile_ids.iter().zip(&layout.tiles) {
            let Some((icon, title, active, subtitle)) = self.quick_tile(id) else { continue };
            if focus(id) {
                crate::theme::rounded(
                    pixels,
                    size,
                    (tx - 2, ty - 2, tw + 4, th + 4),
                    t.quick_settings.toggle_radius + 2.,
                    t.foreground,
                );
            }
            crate::theme::rounded(
                pixels,
                size,
                (tx, ty, tw, th),
                t.quick_settings.toggle_radius,
                if active { t.accent } else { t.quick_settings.tile_fill.unwrap_or(t.raised) },
            );
            let fg = if active { t.on_accent() } else { t.foreground };
            if id == crate::quick_settings::MORE_TILES {
                self.typography.borrow_mut().grid_label(pixels, size, (tx + tw / 2, ty + th / 2), &format!("+{}", layout.hidden_tiles.len()), 16., fg);
                continue;
            }
            if layout.compact {
                self.icon(
                    pixels,
                    size,
                    (tx + (tw - 18) / 2, ty + (th - 18) / 2),
                    icon,
                    18,
                    fg,
                );
                if id == crate::quick_settings::MODE && focus(crate::quick_settings::MODE_MENU) {
                    crate::theme::rounded(
                        pixels,
                        size,
                        (tx + tw / 2 - 5, ty + th - 6, 10, 2),
                        1.,
                        fg,
                    );
                }
                continue;
            }
            if let Some(menu) = layout.tile_menu(id) {
                let sx = tx + tw - 34;
                crate::theme::rounded(pixels, size, (sx, ty + 6, 1, th - 12), 0., [fg[0], fg[1], fg[2], 65]);
                if focus(menu) {
                    crate::theme::rounded(
                        pixels,
                        size,
                        (sx + 4, ty + 9, 26, th - 18),
                        8.,
                        t.surface,
                    );
                }
                self.icon(
                    pixels,
                    size,
                    (sx + 10, ty + (th - 14) / 2),
                    "pan-end-symbolic",
                    14,
                    if focus(menu) {
                        t.foreground
                    } else {
                        fg
                    },
                );
            }
            self.icon(pixels, size, (tx + 15, ty + (th - 16) / 2), icon, 16, fg);
            let width = tw - 48 - if layout.tile_menu(id).is_some() { 34 } else { 0 };
            let mut labels = self.typography.borrow_mut();
            let title = labels.fit_weight(title, 14., width, 600);
            labels.draw_weight(
                pixels,
                size,
                (
                    tx + 40,
                    ty + if subtitle.is_none() { (th - 20) / 2 } else { 4 },
                ),
                &title,
                14.,
                fg,
                false,
                600,
            );
            if let Some(text) = subtitle {
                let label = labels.fit(&text, 12., width);
                labels.draw(pixels, size, (tx + 40, ty + 24), &label, 12., fg, false);
            }
        }
        if let Some(error) = &status.error {
            self.quick_text(pixels, size, ax, y + h - 32, error, 12.);
        }
    }
    fn app_running(&self, id: &str) -> bool {
        self.running_app_ids.binary_search_by(|candidate| candidate.as_str().cmp(id)).is_ok()
    }

    pub fn search_results(&self) -> Vec<usize> {
        self.index.query(&self.query)
    }
    pub(crate) fn icon(
        &self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        origin: (i32, i32),
        name: &str,
        extent: u16,
        color: [u8; 4],
    ) {
        self.icons.borrow_mut().draw(
            pixels,
            size,
            origin,
            name,
            &self.config.icon_theme,
            extent,
            color,
        );
    }
    pub fn workspace_peeks(
        &self,
        size: (i32, i32),
    ) -> [Option<crate::shell_ui::overview::WorkspacePeek>; 2] {
        if !self.overview || self.grid_open || !self.query.is_empty() {
            return [None; 2];
        }
        crate::shell_ui::overview::OverviewLayout::new(size.1).peeks(
            size,
            self.workspace,
            self.parked.len(),
            crate::typography::right_to_left(),
        )
    }

    pub fn workspace_peek_at(&self, size: (i32, i32), point: (i32, i32)) -> Option<usize> {
        if !(0..size.0).contains(&point.0) || !(0..size.1).contains(&point.1) {
            return None;
        }
        self.workspace_peeks(size)
            .into_iter()
            .flatten()
            .find(|page| page.contains(point, self.theme.window_picker.workspace_radius))
            .map(|page| page.index)
    }

    pub fn preview(width: i32, height: i32) -> (i32, i32, i32, i32) {
        crate::shell_ui::overview::OverviewLayout::new(height).preview(width, height)
    }
}
impl crate::Smallvil {
    pub fn power_back(&mut self) {
        use crate::power::Page;
        if let Some(menu) = &mut self.shell.power_menu {
            if let Page::Confirm(op) = menu.page {
                menu.selected = menu.items.iter().position(|item| *item == op).unwrap_or(0);
                menu.page = Page::Actions;
            } else {
                self.shell.power_menu = None;
            }
        }
        self.shell.invalidate_overlay();
    }
    pub fn power_activate(&mut self, index: usize) {
        use crate::power::{Operation, Page};
        let Some(menu) = &mut self.shell.power_menu else {
            return;
        };
        if index >= menu.count() {
            return;
        }
        let op = match &menu.page {
            Page::Users(users) => {
                self.shell.power_request = Some(crate::avatar::switch(
                    users.get(index).map(|(login, _)| login.clone()),
                ));
                menu.page = Page::Waiting;
                self.shell.invalidate_overlay();
                return;
            }
            Page::Profiles(profiles) => {
                if let Some(profile) = profiles.get(index) {
                    self.shell
                        .system
                        .request(crate::quick_settings::Action::Mode(*profile));
                } else {
                    match self.spawn_program("strata-settings", &["--power".into()], None) {
                        Ok(()) => self.shell.quick_open = false,
                        Err(e) => self.shell.system.state.error = Some(e.to_string()),
                    }
                }
                self.shell.power_menu = None;
                self.shell.invalidate_overlay();
                return;
            }
            Page::Actions => {
                let op = menu.items[index];
                if op != Operation::Suspend {
                    menu.page = Page::Confirm(op);
                    menu.selected = 0;
                    self.shell.quick_keyboard = true;
                    self.shell.invalidate_overlay();
                    return;
                }
                op
            }
            Page::Confirm(op) if index == 1 => *op,
            _ => {
                self.power_back();
                return;
            }
        };
        if op == Operation::Logout {
            self.loop_signal.stop();
            return;
        }
        if self.shell.power_request.is_none() {
            self.shell.power_request = Some(crate::power::request(op));
            menu.page = Page::Waiting;
            self.shell.invalidate_overlay();
        }
    }
    pub fn select_sound_device(&mut self, index: usize) {
        let direction = self.shell.menu_direction();
        if let Some(device) = direction.devices(&self.shell.system.state).get(index) {
            self.shell.system.request(crate::quick_settings::Action::SelectDevice(direction, device.name.clone()));
        }
        self.shell.device_selection = None;
        self.shell.quick_focus = direction.control();
        self.shell.invalidate_overlay();
    }
    pub fn open_quick_preferences(&mut self, control: usize) -> bool {
        use crate::quick_settings::*;
        let panel = match control {
            1 | WIFI_MENU => "wifi",
            BLUETOOTH | BLUETOOTH_MENU => "Bluetooth",
            MODE | MODE_MENU | POWER => "Power",
            NIGHT_LIGHT | BRIGHTNESS => "Displays",
            DO_NOT_DISTURB => "Notifications",
            2 => "Appearance",
            3 => "Effects",
            VOLUME_SLIDER | MICROPHONE_SLIDER | MICROPHONE | OUTPUT_MENU | INPUT_MENU => "Sound",
            AVATAR => "Users",
            _ => return false,
        };
        let result = if panel == "wifi" {
            self.spawn_program("gnome-control-center", &["wifi".into()], None)
        } else {
            self.spawn_program("strata-settings", &["--panel".into(), panel.into()], None)
        };
        match result {
            Ok(()) => self.shell.quick_open = false,
            Err(e) => self.shell.system.state.error = Some(e.to_string()),
        }
        self.shell.invalidate_overlay();
        true
    }

    pub fn quick_activate(&mut self, index: usize) {
        if !matches!(index, crate::quick_settings::OUTPUT_MENU | crate::quick_settings::INPUT_MENU) {
            self.shell.device_selection = None;
            self.shell.invalidate_overlay();
        }
        use crate::quick_settings::Action;
        match index {
            crate::quick_settings::SCREENSHOT => {
                self.shell.quick_open = false;
                self.open_capture(false);
            }
            crate::quick_settings::LOCK => {
                self.shell.quick_open = false;
                self.start_locker();
            }
            crate::quick_settings::MODE => {
                if let Some(profile) = self.shell.system.state.modes.as_ref().and_then(|m| {
                    m.toggle(
                        self.shell
                            .system
                            .state
                            .last_mode
                            .unwrap_or(crate::power_profiles::Profile::PowerSaver),
                    )
                }) {
                    self.shell.system.request(Action::Mode(profile));
                }
            }
            crate::quick_settings::MORE_TILES => {
                if let Some(bounds) = self.shell_geometry() {
                    let layout = self.shell.quick_layout((bounds.size.w, bounds.size.h));
                    self.shell.quick_focus = layout.first_overflow_focus(&self.shell.system.state,
                        self.shell.rfkill.state.is_some_and(|s| s.hardware));
                }
                self.shell.all_compact_tiles = true;
                self.shell.invalidate_overlay();
            }
            crate::quick_settings::WIFI_MENU | crate::quick_settings::BLUETOOTH_MENU => {
                self.open_quick_preferences(index);
            }
            crate::quick_settings::EXPAND => {
                if self.shell.config.remember_expanded {
                    if let Ok(mut c) = crate::config::Config::load() {
                        let previous = c.clone();
                        c.compact_expanded = !c.compact_expanded;
                        if let Ok(saved) = c.save_changes(&previous) {
                            self.shell.config = saved;
                        }
                    }
                } else {
                    self.shell.expanded_session = !self.shell.expanded_session;
                }
                self.shell.invalidate_overlay();
            }
            crate::quick_settings::AVATAR => {
                let result = match self.shell.config.avatar_action {
                    crate::config::AvatarAction::Users => {
                        self.spawn_program("strata-settings", &["--panel".into(),"Users".into()], None)
                    }
                    crate::config::AvatarAction::Switch => {
                        let mut menu = crate::power::Menu::new(Vec::new());
                        self.shell.quick_focus = crate::quick_settings::AVATAR;
                        menu.page =
                            crate::power::Page::Users(self.shell.system.state.users.clone());
                        self.shell.power_menu = Some(menu);
                        self.shell.invalidate_overlay();
                        return;
                    }
                    crate::config::AvatarAction::None => return,
                };
                match result {
                    Ok(()) => self.shell.quick_open = false,
                    Err(e) => self.shell.system.state.error = Some(e.to_string()),
                }
                self.shell.invalidate_overlay();
            }
            crate::quick_settings::MODE_MENU => {
                if let Some(modes) = self
                    .shell
                    .system
                    .state
                    .modes
                    .as_ref()
                    .filter(|m| m.supported.len() > 2)
                {
                    self.shell.power_menu = Some(crate::power::Menu::profiles(modes));
                    self.shell.quick_focus = crate::quick_settings::MODE_MENU;
                }
            }
            crate::quick_settings::POWER => {
                let mut menu = crate::power::Menu::new(self.shell.system.state.power.clone());
                if self.shell.power_request.is_some() {
                    menu.page = crate::power::Page::Waiting;
                }
                self.shell.power_menu = Some(menu);
                self.shell.quick_focus = crate::quick_settings::POWER;
            }
            crate::quick_settings::MICROPHONE if self.shell.system.state.microphone.is_some() => self.shell.system.request(Action::MicMute),
            crate::quick_settings::OUTPUT_MENU | crate::quick_settings::INPUT_MENU => {
                let direction = if index == crate::quick_settings::INPUT_MENU { Direction::Input } else { Direction::Output };
                let state = &self.shell.system.state;
                let devices = direction.devices(state);
                let already_open = self.shell.device_selection.is_some() && self.shell.menu_direction() == direction;
                self.shell.device_selection = if already_open || devices.len() < 2 { None } else {
                    devices.iter().find(|d| Some(d.name.as_str()) == direction.default_name(state))
                        .or_else(|| devices.first()).map(|d| (direction, d.name.clone()))
                };
                self.shell.quick_focus = index;
                self.shell.invalidate_overlay();
            }
            0 => {
                if self.shell.system.state.playback.volume.is_some() {
                    self.shell.system.request(Action::Mute);
                }
            }
            1 => {
                if let Some(enabled) = self.shell.system.state.wifi {
                    self.shell.system.request(Action::Wifi(!enabled));
                }
            }
            crate::quick_settings::BLUETOOTH => {
                if let Some(adapter) = &self.shell.system.state.bluetooth {
                    self.shell
                        .system
                        .request(Action::Bluetooth(adapter.path.clone(), !adapter.powered));
                }
            }
            crate::quick_settings::AIRPLANE => {
                if self.shell.rfkill.state.is_some_and(|s| !s.hardware) {
                    self.shell.system.request(Action::Device(crate::device_keys::DeviceKey::Airplane(false)));
                }
            }
            2 | 3 | crate::quick_settings::NIGHT_LIGHT | crate::quick_settings::DO_NOT_DISTURB => {
                let mut config =
                    crate::config::Config::load().unwrap_or_else(|_| self.shell.config.clone());
                let previous = config.clone();
                if index == 2 {
                    config.light = !config.light;
                } else if index == crate::quick_settings::DO_NOT_DISTURB {
                    config.do_not_disturb = !config.do_not_disturb;
                } else if index == crate::quick_settings::NIGHT_LIGHT {
                    config.night_light.enabled = !config.night_light.enabled;
                } else {
                    config.blur = !config.blur;
                }
                match config.save_changes(&previous) {
                    Err(error) => self.shell.system.state.error = Some(error.to_string()),
                    Ok(config) => {
                        self.shell.config = config;
                        self.shell.theme = crate::theme::Theme::for_shell(&self.shell.config);
                    }
                }
                self.shell.cached = None;
            }
            4 => {
                self.launch("strata-settings");
                self.shell.quick_open = false;
            }
            _ => {}
        }
    }
    pub fn activate_result(&mut self, new_window: bool) {
        if self.shell.query.trim().is_empty() {
            return;
        }
        let Some(index) = self
            .shell
            .search_results()
            .get(self.shell.focused_result.unwrap_or(0))
            .copied()
        else {
            return;
        };
        self.activate_catalog_app(index, new_window);
    }
    pub(crate) fn launch_entry(&mut self, id: &str, name: &str, action: Option<&str>) -> std::io::Result<()> {
        let mut command = self.session_command(&std::env::current_exe()?)?;
        match action {
            Some(action) => command.args(["--desktop-action", id, action]),
            None => command.args(["--launch-desktop", id]),
        };
        let (child, token) = self.spawn_activated(&mut command)?;
        let launch = crate::workspace_lifetime::Launch::Desktop {
            app_id: id.strip_suffix(".desktop").unwrap_or(id).into(),
            helper: child.id(),
        };
        self.shell.workspace_lifetimes[self.shell.workspace].launching(launch, token, std::time::Instant::now());
        self.shell.pending_launches.push((name.into(), child));
        Ok(())
    }

    pub fn open_agenda(&mut self) {
        use gio::prelude::AppInfoExt;
        let Some(app) = crate::agenda::application() else { return };
        let Some(id) = app.id() else { return };
        let evolution_calendar = id == "org.gnome.Evolution.desktop"
            && app.list_actions().iter().any(|action| action == "calendar");
        match self.launch_entry(&id, &app.name(), evolution_calendar.then_some("calendar")) {
            Ok(()) => {
                self.shell.calendar_open = false;
                self.shell.overview = false;
                self.shell.invalidate_overlay();
            }
            Err(error) => self.shell.launch_error = Some(format!("Could not open calendar: {error}")),
        }
    }

    pub fn launch_application(&mut self, index: usize) {
        let Some(app) = self.shell.applications.get(index).cloned() else {
            return;
        };
        let result = match &app.launch {
            crate::applications::Launch::Command(argv) => {
                self.launch_command(&argv[0], &argv[1..], app.directory.as_deref())
            }
            crate::applications::Launch::DesktopEntry => {
                self.launch_entry(&app.id, &app.name, None)
            }
        };
        match result {
            Ok(()) => {
                self.shell.overview = false;
                self.shell.query.clear();
                self.shell.focused_result = None;
                self.shell.launch_error = None;
            }
            Err(error) => {
                self.shell.launch_error = Some(format!("Could not launch {}: {error}", app.name))
            }
        }
    }

    pub fn launch(&mut self, executable: &str) {
        if executable.is_empty() {
            return;
        }
        if let Err(error) = self.launch_command(executable, &[], None) {
            eprintln!("Cannot launch {executable}: {error}");
        }
    }

    fn launch_command(&mut self, executable: &str, args: &[String], directory: Option<&std::path::Path>) -> std::io::Result<()> {
        let mut command = self.program_command(executable, args, directory)?;
        let (child, token) = self.spawn_activated(&mut command)?;
        self.shell.workspace_lifetimes[self.shell.workspace].launching(
            crate::workspace_lifetime::Launch::process(child), token, std::time::Instant::now());
        Ok(())
    }

    pub(crate) fn spawn_program(
        &self,
        executable: &str,
        args: &[String],
        directory: Option<&std::path::Path>,
    ) -> std::io::Result<()> {
        let mut child = self.program_command(executable, args, directory)?.spawn()?;
        std::thread::spawn(move || { let _ = child.wait(); });
        Ok(())
    }

    fn program_command(&self, executable: &str, args: &[String], directory: Option<&std::path::Path>)
        -> std::io::Result<std::process::Command> {
        let sibling = (executable == "strata-settings")
            .then(|| {
                std::env::current_exe()
                    .ok()
                    .map(|p| p.with_file_name("strata-settings"))
            })
            .flatten()
            .filter(|p| p.is_file());
        let program = sibling.unwrap_or_else(|| executable.into());
        let mut command = self.session_command(&program)?;
        command.args(args);
        if let Some(dir) = directory {
            command.current_dir(dir);
        }
        Ok(command)
    }
    pub(crate) fn session_command(&self, program: &std::path::Path) -> std::io::Result<std::process::Command> {
        let mut command = match &self.app_session {
            Some(session) => session.command(program)?,
            None => { let mut cmd=std::process::Command::new(program); if let Ok(dirs)=std::env::join_paths(crate::session_data::dirs()){cmd.env("XDG_DATA_DIRS",dirs);} cmd },
        };
        if program.file_name().is_some_and(|n| n == "strata-settings")
            && let Ok(address) = gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            command.env("STRATA_HOST_SESSION_BUS_ADDRESS", address.as_str());
        }
        command.env("WAYLAND_DISPLAY", &self.socket_name)
            .env("XDG_CURRENT_DESKTOP", "Strata:GNOME")
            .env_remove("DISPLAY");
        Ok(command)
    }
    pub fn reconcile_workspaces(&mut self) {
        self.activation.retain_tokens(|_, data| data.timestamp.elapsed() < crate::workspace_lifetime::STARTUP_TIMEOUT);
        let shell = &mut self.shell;
        if shell.preview_drag.is_some() { return; }
        let now = std::time::Instant::now();
        for lifetime in &mut shell.workspace_lifetimes { lifetime.refresh(now); }
        let count = shell.parked.len();
        if shell.fixed_count == Some(count) { return; }
        let occupied = |i: usize| {
            let local = |w: &smithay::desktop::Window| !shell.sticky.contains(w);
            (shell.fixed_count.is_none() && shell.workspace_lifetimes[i].held(now))
                || (i == shell.workspace && self.space.elements().any(local))
                || shell.parked[i].iter().chain(&shell.minimized[i]).any(|(w, _)| local(w))
        };
        let last_used = (0..count).rfind(|&i| occupied(i));
        // Keep an occupied or focused fixed workspace alive when the preference shrinks.
        let desired = shell.fixed_count.map_or_else(
            || (last_used.map_or(0, |i| i + 2)).max(2),
            |fixed| fixed.max(last_used.map_or(0, |i| i + 1)).max(shell.workspace + 1),
        );
        let spare = last_used.map_or(0, |i| i + 1);
        let mut changed = false;
        let layouts = &shell.config.tiling.per_workspace;
        let mut next_layouts = None;
        if desired > count {
            if let Some(&layout) = layouts.get(&(count - 1)) {
                let next = next_layouts.insert(layouts.clone());
                for i in count..desired { next.entry(i).or_insert(layout); }
            }
            shell.workspace_lifetimes.resize_with(desired, Default::default);
            shell.parked.resize_with(desired, Vec::new);
            shell.minimized.resize_with(desired, Vec::new);
            shell.desktop_hidden.resize_with(desired, Default::default);
            changed = true;
        }
        for i in (0..count).rev() {
            if shell.fixed_count.is_some() {
                if i < desired { break; }
            } else {
                if shell.parked.len() <= 2 { break; }
                if i == shell.workspace || i == spare || shell.workspace_lifetimes[i].held(now) { continue; }
            }
            if !shell.minimized[i].is_empty() || !shell.parked[i].is_empty() { continue; }
            if !layouts.is_empty() {
                let next = next_layouts.get_or_insert_with(|| layouts.clone());
                let tail = next.split_off(&i);
                next.extend(tail.into_iter().filter(|&(index, _)| index > i)
                    .map(|(index, layout)| (index - 1, layout)));
            }
            shell.workspace_lifetimes.remove(i);
            shell.parked.remove(i);
            shell.minimized.remove(i);
            shell.desktop_hidden.remove(i);
            if i < shell.workspace { shell.workspace -= 1; }
            changed = true;
        }
        if let Some(next) = next_layouts.filter(|next| next != layouts) {
            let mut config = shell.config.clone();
            config.tiling.per_workspace = next;
            shell.config = config.save_changes(&shell.config).unwrap_or_else(|error| {
                eprintln!("Saving workspace tiling layouts: {error}");
                config
            });
        }
        if changed { shell.invalidate_overlay(); }
    }

    pub fn switch_workspace(&mut self, target: usize) {
        if target >= self.shell.parked.len() || target == self.shell.workspace {
            return;
        }
        let windows: Vec<_> = self
            .space
            .elements()
            .filter(|w| !self.shell.sticky.contains(w))
            .map(|w| (w.clone(), self.space.element_location(w).unwrap()))
            .collect();
        for (window, _) in &windows {
            self.space.unmap_elem(window);
        }
        self.close_window_menu();
        self.shell.parked[self.shell.workspace] = windows;
        self.shell.workspace = target;
        // Empty-to-empty switches still change the side cards and indicators.
        self.shell.invalidate_overlay();
        for (window, point) in std::mem::take(&mut self.shell.parked[target]) {
            self.space.map_element(window, point, false);
        }
        self.finish_switch(false);
        self.focus_front_window();
        // A second key can arrive before the next frame (for example, Home then Enter).
        if self.shell.overview && !self.shell.grid_open && self.shell.query.is_empty() {
            let size = self.shell_geometry().map(|g| g.size);
            if let Some(size) = size { self.refresh_picker((size.w, size.h)); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_hover_and_semantics_use_current_clock_measurement_before_paint() {
        let mut shell = Shell::default();
        shell.clock.update(chrono::Local::now());
        let width = 1280;
        let stale = shell.panel_controls(width);
        let point = (stale.clock.start - 1, 12);
        assert_eq!(stale.hit(point.0), None);
        assert_eq!(shell.panel_interaction(width, point, true), Some(PanelItem::Clock));
        let current = shell.panel_controls(width);
        assert_eq!(current.hit(point.0), Some(PanelItem::Clock));
        shell.focus.panel = Some(PanelItem::Clock);
        let (painted, _) = shell.prepare_panel(width);
        assert!(std::sync::Arc::ptr_eq(&current, &painted));
        let surfaces = shell.semantic_surfaces((width, 800));
        let bar = surfaces.iter().find(|n| n.id == "panel").unwrap();
        let clock = bar.children.iter().find(|n| n.id == "clock").unwrap();
        assert!(clock.focused);
        assert_eq!(clock.bounds, (current.clock.start, 0, current.clock.end - current.clock.start, 32));
        assert_eq!(clock.description.as_deref(), Some(shell.clock.label()));
        assert_eq!(shell.panel_interaction(width, (point.0, 32), true), None);
        assert!(std::sync::Arc::ptr_eq(&current, &shell.panel_controls(width)));
    }

    #[test]
    fn panel_focus_survives_only_while_the_target_is_available() {
        use PanelItem::*;
        let mut shell = Shell::default();
        shell.parked.resize_with(3, Vec::new);
        shell.config.tiling.indicator = true;
        for item in [Activities, Clock, Tiling, Status] {
            shell.focus.panel = Some(item);
            shell.panel_interaction(1280, (0, 0), false);
            assert_eq!(shell.focus.panel, Some(item));
            shell.panel_interaction(40, (0, 0), false);
            assert_eq!(shell.focus.panel, (item == Status).then_some(Status));
        }
        shell.layout_chooser = Some(0);
        shell.focus.panel = Some(Tiling);
        shell.panel_interaction(519, (0, 0), false);
        assert!(shell.layout_chooser.is_none() && shell.focus.panel.is_none());
        shell.overview = true;
        shell.focus.panel = Some(Dash);
        shell.panel_interaction(1280, (0, 0), false);
        assert_eq!(shell.focus.panel, Some(Dash));
        shell.overview = false;
        shell.panel_interaction(1280, (0, 0), false);
        assert_eq!(shell.focus.panel, None);
        shell.panel_hidden = true;
        shell.focus.panel = Some(Status);
        assert_eq!(shell.panel_interaction(1280, (1279, 12), true), None);
        assert_eq!(shell.focus.panel, None);
    }

    #[test]
    fn overview_reuses_settled_scenes_without_hiding_the_shell_layer() {
        let mut shell = Shell::default();
        assert!(shell.panel_only());
        shell.overview = true;
        assert!(!shell.panel_only());
        assert!(shell.can_reuse_scene_snapshot());
        shell.grid_open = true;
        assert!(shell.can_reuse_scene_snapshot());
        shell.folder_edit = Some("New name".into());
        assert!(!shell.can_reuse_scene_snapshot());
        shell.folder_edit = None;
        shell.grid_press = Some(crate::app_grid::Press {
            app: "org.example.App.desktop".into(), origin: (20, 40),
            dragged: true, merge_target: None,
        });
        assert!(!shell.can_reuse_scene_snapshot());
        shell.grid_press = None;
        shell.grid_open = false;
        shell.query = "clock".into();
        assert!(shell.can_reuse_scene_snapshot());
        shell.layout_chooser = Some(0);
        assert!(!shell.can_reuse_scene_snapshot());
    }

    #[test]
    fn escape_returns_from_search_through_the_grid_and_overview() {
        let mut shell = Shell::default();
        shell.overview = true;
        shell.grid_open = true;
        shell.grid_selection = 4;
        shell.query = "Files".into();
        shell.focused_result = Some(2);
        shell.launch_error = Some("unavailable".into());
        shell.overview_escape();
        assert!(shell.overview && shell.grid_open && shell.query.is_empty());
        assert_eq!((shell.grid_selection, shell.focused_result), (4, None));
        assert!(shell.launch_error.is_none());
        shell.overview_escape();
        assert!(shell.overview && !shell.grid_open);
        shell.overview_escape();
        assert!(!shell.overview);
    }

    #[test]
    fn today_heading_is_an_action_only_while_browsing_another_day() {
        let mut shell = Shell::default();
        shell.config.show_date_header = true;
        let today = chrono::Local::now().date_naive();
        shell.select_calendar_date(today);
        let size = (1280, 720);
        assert!(shell.calendar_focus_rect(size, Section::Today).is_none());
        shell.select_calendar_date(today.pred_opt().unwrap());
        assert!(shell.calendar_focus_rect(size, Section::Today).is_some());
        shell.config.show_date_header = false;
        assert!(shell.calendar_focus_rect(size, Section::Today).is_none());
    }

    #[test]
    fn scrolling_clocks_uses_dominant_axis_and_waits_for_page_motion() {
        let mut shell = Shell::default();
        shell.calendar_open = true;
        shell.config.import_clocks = false;
        shell.config.world_clocks = vec!["UTC".into(); 20];
        let size = (1280, 720);
        let (x, y, _, _) = shell.clock_layout(size);
        shell.animations_enabled = true;
        assert!(!shell.scroll_clocks(size, (x - 1, y), 0., 1.));
        assert!(shell.scroll_clocks(size, (x, y), 2., -1.));
        assert_eq!(shell.clock_page, 1);
        shell.scroll_clocks(size, (x, y), 2., 0.);
        assert_eq!(shell.clock_page, 1);
        shell.animations_enabled = false;
        shell.scroll_clocks(size, (x, y), 1., -2.);
        assert_eq!(shell.clock_page, 0);
        shell.scroll_clocks(size, (x, y), -1., 0.);
        assert_eq!(shell.clock_page, 0);
    }

    #[test]
    fn month_buttons_clamp_dates_and_keep_focus_across_years() {
        let mut shell = Shell::default();
        let date = |year, month, day| chrono::NaiveDate::from_ymd_opt(year, month, day).unwrap();
        for (start, forward, end) in [
            (date(2026, 12, 31), true, date(2027, 1, 31)),
            (date(2027, 1, 31), true, date(2027, 2, 28)),
            (date(2028, 3, 31), false, date(2028, 2, 29)),
            (date(2027, 1, 1), false, date(2026, 12, 1)),
        ] {
            shell.select_calendar_date(start);
            shell.activate_month_button(forward);
            assert_eq!(shell.calendar_date, end);
            assert!(shell.calendar_focus == Section::Month { forward });
        }
    }

    #[test]
    fn shell_handles_small_outputs_and_resize() {
        let mut shell = Shell::default();
        for (w, h) in [(1, 1), (320, 200), (1280, 720)] {
            for overview in [false, true] {
                shell.overview = overview;
                shell.query = "long application name with Unicode: café".into();
                let _ = shell.buffer("test", w, h, 3,1., (0, 0));
                let _ = shell.buffer("test", w, h, 3,1., (0, 0));
            }
        }
    }
}
