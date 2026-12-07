pub const DEFAULT_ICON_THEME: &str = "Yaru";

use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AvatarAction {
    #[default]
    Users,
    Switch,
    None,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompactMode {
    Auto,
    #[default]
    Always,
    Never,
    Demand,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationLayout {
    #[default]
    #[serde(alias = "calendar")]
    Island,
    Merged,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scrollbar {
    #[default]
    Auto,
    Always,
    Never,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelProximity {
    #[default]
    Off,
    Background,
    Blur,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelStyle {
    #[default]
    Theme,
    Automatic,
    Transparent,
    Light,
    Dark,
    Contrasted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderStyle {
    #[default]
    Theme,
    Transparent,
    Light,
    Dark,
    Automatic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradientEdge {
    #[default]
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelSurface {
    Theme,
    ThemeOverBlur,
    Gradient(GradientEdge),
    FillOnly,
    Pipeline,
    Transparent,
}
impl PanelSurface {
    pub fn uses_pipeline_fill(self) -> bool { matches!(self, Self::Pipeline | Self::FillOnly) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelCorners {
    #[default]
    All,
    Top,
    Bottom,
    None,
}

impl PanelCorners {
    pub const CHOICES: [Self; 4] = [Self::All, Self::Top, Self::Bottom, Self::None];
    pub fn top(self) -> bool { matches!(self, Self::All | Self::Top) }
    pub fn bottom(self) -> bool { matches!(self, Self::All | Self::Bottom) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlurTarget {
    Panel,
    Overview,
    AppFolder,
    QuickSettings,
    Calendar,
    Notification,
    RunDialog,
    WindowMenu,
    Switcher,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineSlot { Manual, Light, Dark }

#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlurMethod {
    #[default]
    Gaussian,
    DualKawase,
}
impl BlurMethod {
    pub fn radius_bounds(self) -> (f32, f32) {
        match self {
            Self::Gaussian => (1., 24.),
            Self::DualKawase => (0., 200.),
        }
    }
    fn clamp_radius(self, r: f32) -> f32 {
        let (min, max) = self.radius_bounds();
        r.clamp(min, max)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlurProfile {
    pub method: BlurMethod,
    pub radius: f32,
    pub effects: Vec<crate::pipeline::Stage>,
    /// Alpha of the component fill while blur is enabled.
    pub opacity: u8,
}
impl Default for BlurProfile {
    fn default() -> Self {
        Self {
            method: Default::default(),
            radius: 8.,
            effects: Vec::new(),
            opacity: 208,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPipeline {
    pub name: String,
    pub profile: BlurProfile,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WindowSwitcherMode {
    ThumbnailOnly,
    AppIconOnly,
    #[default]
    Both,
}
impl WindowSwitcherMode {
    pub const CHOICES: [(Self, &'static str, &'static str); 3] = [
        (Self::ThumbnailOnly, "thumbnail-only", "Window preview"),
        (Self::AppIconOnly, "app-icon-only", "Application icon"),
        (Self::Both, "both", "Preview and icon"),
    ];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub tiling: crate::tiling_layout::Options,
    pub night_light: crate::night_light::Preferences,
    pub text_scale: f32,
    pub high_contrast: bool,
    pub app_grid_order: Vec<String>,
    pub dash_favorites: Option<Vec<String>>,
    pub shortcuts: crate::shortcuts::Bindings,
    pub world_clocks: Vec<String>,
    pub toggle_order: Vec<usize>,
    pub notify_layout: NotificationLayout,
    pub scrollbar: Scrollbar,
    pub remember_expanded: bool,
    pub compact_expanded: bool,
    pub compact_double: bool,
    pub compact_enabled: bool,
    pub compact_mode: CompactMode,
    pub compact_volume: bool,
    pub compact_brightness: bool,
    pub calendar_columns: bool,
    pub import_clocks: bool,
    pub analog_clocks: bool,
    pub weather_location: String,
    pub weather_animated: bool,
    pub show_setup_hints: bool,
    pub animation_speed: f32,
    pub overlay_key: String,
    pub window_switcher_mode:WindowSwitcherMode,
    pub switcher_local_windows:bool,
    pub switcher_local_apps:bool,
    pub center_windows: bool,
    pub dynamic_workspaces: bool,
    pub fixed_workspaces: usize,
    pub attach_dialogs: bool,
    pub gnome_font: bool,
    pub show_avatar: bool,
    pub avatar_pill: bool,
    pub avatar_end: bool,
    pub avatar_login_name: bool,
    pub avatar_size: f32,
    pub avatar_action: AvatarAction,
    pub keep_pinned: bool,
    pub show_events: bool,
    pub show_date_header: bool,
    pub effects: Vec<crate::pipeline::Stage>,
    pub clock_24h: Option<bool>,
    pub clock_seconds: Option<bool>,
    pub clock_date: Option<bool>,
    pub clock_weekday: Option<bool>,
    pub do_not_disturb: bool,
    pub output_scale: Option<f64>,
    pub nested_resolution:Option<[u32;2]>,
    pub dynamic_triple_buffering: bool,
    pub native_scales: std::collections::BTreeMap<String, u32>,
    pub native_modes: std::collections::BTreeMap<String, crate::native_display::mode::Mode>,
    pub native_layouts: std::collections::BTreeMap<String, crate::native_display::placement::Profile>,
    pub native_adaptive_sync: std::collections::BTreeMap<String, bool>,
    pub blur_panel: bool,
    pub blur_quick_settings: bool,
    pub blur_calendar: bool,
    pub blur_notifications: bool,
    pub notification_corner_radius: u8,
    pub panel_corner_radius: u8,
    pub panel_corners: PanelCorners,
    pub override_panel_background: bool,
    pub panel_style: PanelStyle,
    pub panel_proximity: PanelProximity,
    pub panel_gradient: Option<GradientEdge>,
    pub panel_force_light_text: bool,
    pub panel_match_overview_theme: bool,
    pub unblur_panel_in_overview: bool,
    pub blur_overview: bool,
    pub blur_app_folders: bool,
    pub blur_behind_folders: bool,
    pub folder_style: FolderStyle,
    pub quick_settings_corner_radius: Option<u8>,
    pub calendar_corner_radius: Option<u8>,
    pub workspace_corner_radius: Option<u8>,
    pub blur_dialogs: bool,
    pub blur_switchers: bool,
    pub icon_revision: u64,
    pub icon_theme: String,
    pub accent: Option<[u8; 3]>,
    pub light: bool,
    pub blur: bool,
    pub pause_blur_in_power_saver: bool,
    pub blur_radius: f32,
    pub blur_method: BlurMethod,
    pub saved_pipelines: std::collections::BTreeMap<String, SavedPipeline>,
    pub pipeline_links: std::collections::BTreeMap<BlurTarget, String>,
    pub light_pipeline_links: std::collections::BTreeMap<BlurTarget, String>,
    pub dark_pipeline_links: std::collections::BTreeMap<BlurTarget, String>,
    pub automatic_pipelines: std::collections::BTreeMap<BlurTarget, bool>,
    pub blur_profiles: std::collections::BTreeMap<BlurTarget, BlurProfile>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            tiling: Default::default(),
            text_scale: 1.,
            high_contrast: false,
            app_grid_order: Vec::new(),
            dash_favorites: None,
            shortcuts: Default::default(),
            world_clocks: vec!["UTC".into()],
            toggle_order: Vec::new(),
            night_light: Default::default(),
            notify_layout: Default::default(),
            scrollbar: Default::default(),
            remember_expanded: false,
            compact_expanded: false,
            compact_double: false,
            compact_enabled: false,
            compact_mode: Default::default(),
            compact_volume: true,
            compact_brightness: true,
            calendar_columns: true,
            import_clocks: true,
            analog_clocks: true,
            weather_location: String::new(),
            weather_animated: true,
            show_setup_hints: true,
            animation_speed: 1.,
            overlay_key: "Super_L".into(),
            window_switcher_mode: Default::default(),
            switcher_local_windows:true,
            switcher_local_apps:false,
            center_windows: false,
            dynamic_workspaces: true,
            fixed_workspaces: 4,
            attach_dialogs: true,
            gnome_font: false,
            show_avatar: true,
            avatar_pill: false,
            avatar_end: false,
            avatar_login_name: false,
            avatar_size: 1.,
            avatar_action: Default::default(),
            keep_pinned: false,
            show_events: true,
            show_date_header: true,
            effects: Vec::new(),
            clock_24h: None,
            clock_seconds: None,
            clock_date: None,
            clock_weekday: None,
            do_not_disturb: false,
            output_scale: None,
            nested_resolution:None,
            dynamic_triple_buffering: true,
            native_scales: Default::default(),
            native_modes: Default::default(),
            native_layouts: Default::default(),
            native_adaptive_sync: Default::default(),
            blur_panel: true,
            blur_quick_settings: true,
            blur_calendar: true,
            blur_notifications: true,
            notification_corner_radius: 18,
            panel_corner_radius: 0,
            panel_corners: PanelCorners::All,
            override_panel_background: true,
            panel_style: PanelStyle::Theme,
            panel_proximity: PanelProximity::Off,
            panel_gradient: None,
            panel_force_light_text: false,
            panel_match_overview_theme: false,
            unblur_panel_in_overview: true,
            blur_overview: true,
            blur_app_folders: true,
            blur_behind_folders: true,
            folder_style: FolderStyle::Theme,
            quick_settings_corner_radius: None,
            calendar_corner_radius: None,
            workspace_corner_radius: None,
            blur_dialogs: true,
            blur_switchers: true,
            icon_revision: 0,
            icon_theme: DEFAULT_ICON_THEME.into(),
            accent: None,
            light: false,
            blur: true,
            pause_blur_in_power_saver: true,
            blur_radius: 8.,
            blur_method: Default::default(),
            blur_profiles: Default::default(),
            saved_pipelines: Default::default(),
            pipeline_links: Default::default(),
            light_pipeline_links: Default::default(),
            dark_pipeline_links: Default::default(),
            automatic_pipelines: Default::default(),
        }
    }
}
/// Move styles, settings and history together, without replacing a Strata profile.
pub fn state_directory(root: &Path) -> PathBuf {
    let destination = root.join("strata-shell");
    let previous = root.join("aurora-shell");
    if !destination.exists() && previous.is_dir() {
        match rustix::fs::renameat_with(
            rustix::fs::CWD,
            &previous,
            rustix::fs::CWD,
            &destination,
            rustix::fs::RenameFlags::NOREPLACE,
        ) {
            Ok(()) | Err(rustix::io::Errno::EXIST | rustix::io::Errno::NOENT) => {}
            Err(error) => eprintln!("Could not migrate {}: {error}", previous.display()),
        }
    }
    destination
}
impl Config {
    pub fn panel_surface(&self, overview: bool, blur_enabled: bool, near: bool) -> PanelSurface {
        if !blur_enabled || !self.blur_panel { return PanelSurface::Theme; }
        if !self.override_panel_background {
            return if self.overview_behind_panel(overview, blur_enabled) { PanelSurface::Theme }
                else { PanelSurface::ThemeOverBlur };
        }
        if self.overview_behind_panel(overview, blur_enabled) { return PanelSurface::Transparent; }
        match (self.panel_proximity, near) {
            (PanelProximity::Blur, false) => self.panel_gradient.map(PanelSurface::Gradient)
                .unwrap_or(if overview { PanelSurface::FillOnly } else { PanelSurface::Transparent }),
            (PanelProximity::Background, true) => PanelSurface::ThemeOverBlur,
            _ => PanelSurface::Pipeline,
        }
    }

    pub fn effective_panel_style(&self, surface: PanelSurface) -> PanelStyle {
        if !surface.uses_pipeline_fill() { return PanelStyle::Theme; }
        match self.panel_style {
            PanelStyle::Automatic if self.light => PanelStyle::Light,
            PanelStyle::Automatic => PanelStyle::Dark,
            style => style,
        }
    }

    pub fn panel_is_rounded(&self) -> bool {
        self.panel_corner_radius > 0 && self.panel_corners != PanelCorners::None
    }

    pub fn panel_radius_px(&self, width: i32, height: i32, scale: f64) -> f32 {
        if self.panel_corners == PanelCorners::None { return 0.; }
        (f32::from(self.panel_corner_radius) * scale as f32).min(width.min(height) as f32 * 0.5)
    }

    pub fn overview_behind_panel(&self, overview: bool, blur_enabled: bool) -> bool {
        overview && blur_enabled && self.blur_panel && self.unblur_panel_in_overview
    }

    pub fn blur_enabled(&self, power_saver: bool) -> bool {
        self.blur && !(power_saver && self.pause_blur_in_power_saver)
    }

    pub fn pipeline_slot(&self, target: BlurTarget) -> PipelineSlot {
        if self.automatic_pipelines.get(&target) != Some(&true) { PipelineSlot::Manual }
        else if self.light { PipelineSlot::Light } else { PipelineSlot::Dark }
    }
    pub fn links(&self, slot: PipelineSlot) -> &std::collections::BTreeMap<BlurTarget, String> {
        match slot {
            PipelineSlot::Manual => &self.pipeline_links,
            PipelineSlot::Light => &self.light_pipeline_links,
            PipelineSlot::Dark => &self.dark_pipeline_links,
        }
    }
    #[cfg(feature = "settings-app")]
    pub fn links_mut(&mut self, slot: PipelineSlot) -> &mut std::collections::BTreeMap<BlurTarget, String> {
        match slot {
            PipelineSlot::Manual => &mut self.pipeline_links,
            PipelineSlot::Light => &mut self.light_pipeline_links,
            PipelineSlot::Dark => &mut self.dark_pipeline_links,
        }
    }
    pub fn linked_pipeline(&self, target: BlurTarget) -> Option<&String> {
        self.links(self.pipeline_slot(target)).get(&target)
    }
    pub fn blur_profile(&self, target: BlurTarget) -> Option<&BlurProfile> {
        self.linked_pipeline(target)
            .and_then(|id| self.saved_pipelines.get(id))
            .map(|preset| &preset.profile)
            .or_else(|| self.blur_profiles.get(&target))
    }
    #[cfg(feature = "settings-app")]
    pub fn edit_blur_profile(&mut self, target: BlurTarget) -> Option<&mut BlurProfile> {
        let id = self.linked_pipeline(target).cloned();
        if let Some(preset) = id.and_then(|id| self.saved_pipelines.get_mut(&id))
        {
            Some(&mut preset.profile)
        } else {
            self.blur_profiles.get_mut(&target)
        }
    }
    pub fn active_compact_mode(&self) -> CompactMode {
        if self.compact_enabled {
            self.compact_mode
        } else {
            CompactMode::Never
        }
    }
    pub fn path() -> PathBuf {
        let root = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
            });
        state_directory(&root).join("settings.json")
    }
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_from(&Self::path())
    }
    fn load_from(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        match std::fs::read(path) {
            Ok(bytes) => Self::parse(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        let stored: serde_json::Value = serde_json::from_slice(bytes)?;
        let legacy_mode =
            stored.get("compact_enabled").is_none() && stored.get("compact_mode").is_some();
        // Older panel configurations displayed the weekday together with the date.
        let legacy_weekday = stored.get("clock_date").and_then(|value| value.as_bool())
            .filter(|_| stored.get("clock_weekday").is_none());
        let quick_uses_panel = stored.get("blur_quick_settings").is_none();
        let calendar_uses_panel = stored.get("blur_calendar").is_none();
        let mut config: Self = serde_json::from_value(stored)?;
        if quick_uses_panel { config.blur_quick_settings = config.blur_panel; }
        if calendar_uses_panel { config.blur_calendar = config.blur_panel; }
        if let Some(show) = legacy_weekday { config.clock_weekday = Some(show); }
        if config.icon_theme.trim().is_empty() {
            config.icon_theme = DEFAULT_ICON_THEME.into();
        }
        if config.nested_resolution.is_some_and(|[w,h]|!(320..=8192).contains(&w)||!(240..=8192).contains(&h)){return Err("Invalid nested output resolution".into());}
        config.notification_corner_radius = config.notification_corner_radius.min(150);
        config.panel_corner_radius = config.panel_corner_radius.min(150);
        config.quick_settings_corner_radius = config.quick_settings_corner_radius.map(|r| r.min(150));
        config.calendar_corner_radius = config.calendar_corner_radius.map(|r| r.min(150));
        config.workspace_corner_radius = config.workspace_corner_radius.map(|r| r.min(150));
        config.native_scales.retain(|_, units| crate::native_display::scale::RANGE.contains(units));
        config.night_light.normalize();
        config.tiling.validate()?;
        config.tiling.selected = config.tiling.selected.min(config.tiling.layouts.len() - 1);
        config.tiling.border_width = config.tiling.border_width.clamp(1, 12);
        config.tiling.preview_time = config.tiling.preview_time.clamp(0, 1000);
        config.tiling.snap_time = config.tiling.snap_time.clamp(0, 1000);
        config.tiling.inner = config.tiling.inner.clamp(0, 128);
        config.tiling.outer = config.tiling.outer.clamp(0, 128);
        config.tiling.threshold = config.tiling.threshold.clamp(0, 256);
        config.tiling.edge_offset = config.tiling.edge_offset.clamp(1, 128);
        config.tiling.quarter = config.tiling.quarter.clamp(1, 50);
        if legacy_mode {
            config.compact_enabled = config.compact_mode != CompactMode::Never;
        }
        if config.compact_mode == CompactMode::Never {
            config.compact_enabled = false;
            config.compact_mode = CompactMode::default();
        }
        if config.world_clocks.len() > 8
            || config
                .world_clocks
                .iter()
                .any(|zone| zone.parse::<chrono_tz::Tz>().is_err())
        {
            return Err("World clocks require at most eight valid IANA timezone names".into());
        }
        if config.effects.len() > 32 {
            return Err("A pipeline can contain at most 32 effects".into());
        }
        for links in [&mut config.pipeline_links, &mut config.light_pipeline_links, &mut config.dark_pipeline_links] {
            links.retain(|_, id| config.saved_pipelines.contains_key(id));
        }
        for profile in config
            .blur_profiles
            .values_mut()
            .chain(config.saved_pipelines.values_mut().map(|p| &mut p.profile))
        {
            if profile.effects.len() > 32 {
                return Err("A component pipeline can contain at most 32 effects".into());
            }
            profile.radius = profile.method.clamp_radius(profile.radius);
            for stage in &mut profile.effects {
                stage.normalize();
            }
        }
        for stage in &mut config.effects {
            stage.normalize();
        }
        config.avatar_size = config.avatar_size.clamp(0.5, 1.);
        config.animation_speed = config.animation_speed.clamp(0.25, 3.);
        config.blur_radius = config.blur_method.clamp_radius(config.blur_radius);
        Ok(config)
    }
    fn lock_file(path: &Path) -> Result<std::fs::File, Box<dyn std::error::Error>> {
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("settings.lock"))?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)?;
        Ok(lock)
    }

    fn persist(validated: &Self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let dir = path.parent().unwrap();
        let temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(temp.as_file(), validated)?;
        temp.persist(path)?;
        Ok(())
    }

    pub fn set_native_mode(key: String, mode: crate::native_display::mode::Mode) -> Result<(), Box<dyn std::error::Error>> {
        Self::set_native_mode_if(key, mode, || Ok(()))
    }

    pub fn set_native_mode_if(
        key: String,
        mode: crate::native_display::mode::Mode,
        validate: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let path = Self::path();
        let _lock = Self::lock_file(&path)?;
        let mut current = Self::load_from(&path)?;
        validate()?;
        current.native_modes.insert(key, mode);
        Self::persist(&current, &path)
    }

    pub fn set_native_layout(
        key: &str,
        expected: Option<&crate::native_display::placement::Profile>,
        profile: crate::native_display::placement::Profile,
    ) -> Result<(), Box<dyn std::error::Error>> {
        Self::set_native_layout_and_scales(key, expected, profile, None, &[], &[], || Ok(()))
    }

    pub(crate) fn set_native_layout_and_scales(
        key: &str,
        expected: Option<&crate::native_display::placement::Profile>,
        profile: crate::native_display::placement::Profile,
        default_scale: Option<Option<f64>>,
        original_scales: &[(String, Option<u32>)],
        requested: &[Option<u32>],
        validate: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let path = Self::path();
        let _lock = Self::lock_file(&path)?;
        let mut current = Self::load_from(&path)?;
        validate()?;
        if current.native_layouts.get(key) != expected
            || default_scale.is_some_and(|expected| current.output_scale != expected)
            || original_scales.iter().any(|(name, old)| current.native_scales.get(name) != old.as_ref())
        {
            return Err("The saved monitor settings changed. Reopen Displays.".into());
        }
        for ((group, _), &units) in original_scales.iter().zip(requested) {
            match units {
                Some(value) => { current.native_scales.insert(group.clone(), value); }
                None => { current.native_scales.remove(group); }
            }
        }
        current.native_layouts.insert(key.to_owned(), profile);
        Self::persist(&current, &path)
    }

    pub fn save_changes(&self, previous: &Self) -> Result<Self, Box<dyn std::error::Error>> {
        self.save_changes_to(previous, &Self::path())
    }
    fn save_changes_to(
        &self,
        previous: &Self,
        path: &Path,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let _lock = Self::lock_file(path)?;
        let before = serde_json::to_value(previous)?;
        let after = serde_json::to_value(self)?;
        let mut disk = serde_json::to_value(Self::load_from(path)?)?;
        for (key, value) in after.as_object().unwrap() {
            if before.get(key) == Some(value) {
                continue;
            }
            if matches!(
                key.as_str(),
                "blur_profiles" | "saved_pipelines" | "pipeline_links" | "light_pipeline_links" | "dark_pipeline_links" | "automatic_pipelines" | "tiling" | "night_light" | "native_adaptive_sync" | "native_layouts" | "native_modes" | "native_scales"
            ) {
                // Merge independent entries from different settings windows.
                let updated = disk[key].as_object_mut().unwrap();
                let previous = before[key].as_object().unwrap();
                let next = value.as_object().unwrap();
                for name in previous.keys().filter(|name| !next.contains_key(*name)) {
                    updated.remove(name);
                }
                for (name, profile) in next {
                    if key == "saved_pipelines"
                        && let Some(old) = previous.get(name)
                    {
                        // A rename and a profile edit can arrive from different windows.
                        // A late edit cannot recreate a pipeline that was explicitly deleted.
                        if let Some(preset) = updated.get_mut(name) {
                            for field in ["name", "profile"] {
                                if profile[field] != old[field] {
                                    preset[field] = profile[field].clone();
                                }
                            }
                        }
                    } else if previous.get(name) != Some(profile) {
                        updated.insert(name.clone(), profile.clone());
                    }
                }
            } else {
                disk[key] = value.clone();
            }
        }
        let validated = Self::parse(&serde_json::to_vec(&disk)?)?;
        Self::persist(&validated, path)?;
        Ok(validated)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_scales_merge_independently_and_invalid_overrides_fall_back() {
        let base = Config::parse(br#"{"output_scale":1.5,"native_scales":{"bad":0,"outside":481,"thirds":160}}"#).unwrap();
        assert_eq!(base.native_scales.len(), 1);
        let path = tempfile::tempdir().unwrap();
        let file = path.path().join("settings.json");
        base.save_changes_to(&Config::default(), &file).unwrap();
        let mut first = base.clone();
        first.native_scales.insert("left".into(), 150);
        first.save_changes_to(&base, &file).unwrap();
        let mut second = base.clone();
        second.native_scales.remove("thirds");
        let merged = second.save_changes_to(&base, &file).unwrap();
        assert_eq!(merged.native_scales.into_iter().collect::<Vec<_>>(), [("left".into(), 150)]);
        assert_eq!(merged.output_scale, Some(1.5));
    }

    #[test]
    fn concurrent_native_refresh_preferences_merge_by_connector_and_can_be_cleared() {
        let legacy = Config::parse(b"{}").unwrap();
        assert!(legacy.native_adaptive_sync.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut external = legacy.clone();
        external.native_adaptive_sync.insert("DP-1".into(), true);
        external.save_changes_to(&legacy, &path).unwrap();
        let mut edit = legacy.clone();
        edit.native_adaptive_sync.insert("eDP-1".into(), false);
        let merged = edit.save_changes_to(&legacy, &path).unwrap();
        assert_eq!(merged.native_adaptive_sync.len(), 2);
        let cleared = legacy.save_changes_to(&edit, &path).unwrap();
        assert_eq!(cleared.native_adaptive_sync, external.native_adaptive_sync);
        legacy.save_changes_to(&external, &path).unwrap();
        assert!(Config::load_from(&path).unwrap().native_adaptive_sync.is_empty());
    }
    #[test]
    fn legacy_panel_blur_preserves_menu_preferences() {
        let config = Config::parse(br#"{"blur_panel":false,"blur_calendar":true}"#).unwrap();
        assert!(!config.blur_quick_settings && config.blur_calendar);
        let config = Config::parse(br#"{"blur_quick_settings":false}"#).unwrap();
        assert!(config.blur_panel && config.blur_calendar && !config.blur_quick_settings);
    }

    #[test]
    fn saved_calendar_notifications_migrate_to_quick_settings() {
        let config = Config::parse(br#"{"notify_layout":"calendar","clock_24h":true}"#).unwrap();
        assert_eq!(config.notify_layout, NotificationLayout::Island);
        assert_eq!(serde_json::to_value(config).unwrap()["notify_layout"], "island");
    }

    #[test]
    fn panel_proximity_respects_blur_and_overview_preferences() {
        use PanelSurface::*;
        let mut config = Config::parse(b"{}").unwrap();
        assert_eq!(config.panel_surface(false, true, false), Pipeline);
        for (mode, far, near) in [(PanelProximity::Blur, Transparent, Pipeline),
            (PanelProximity::Background, Pipeline, ThemeOverBlur)] {
            config.panel_proximity = mode;
            assert_eq!(config.panel_surface(false, true, false), far);
            assert_eq!(config.panel_surface(false, true, true), near);
            assert_eq!(config.panel_surface(false, false, true), Theme);
            assert_eq!(config.panel_surface(true, true, true), Transparent);
            config.unblur_panel_in_overview = false;
            assert_eq!(config.panel_surface(true, true, true), near);
            assert_eq!(config.panel_surface(true, true, false), if mode == PanelProximity::Blur { FillOnly } else { Pipeline });
            config.unblur_panel_in_overview = true;
        }
    }

    #[test]
    fn panel_gradient_only_replaces_a_hidden_proximity_blur() {
        let mut cfg = Config::parse(br#"{"panel_proximity":"blur","panel_gradient":"bottom"}"#).unwrap();
        let gradient = PanelSurface::Gradient(GradientEdge::Bottom);
        assert_eq!(cfg.panel_surface(false, true, false), gradient);
        assert_eq!(cfg.panel_surface(false, true, true), PanelSurface::Pipeline);
        assert_eq!(cfg.panel_surface(true, true, false), PanelSurface::Transparent);
        cfg.unblur_panel_in_overview = false;
        assert_eq!(cfg.panel_surface(true, true, false), gradient);
        assert_eq!(cfg.panel_surface(false, false, false), PanelSurface::Theme);
        cfg.panel_proximity = PanelProximity::Background;
        assert_eq!(cfg.panel_surface(false, true, false), PanelSurface::Pipeline);
    }

    #[test]
    fn power_saver_blur_policy_preserves_the_master_switch() {
        let mut cfg: Config = serde_json::from_str("{}").unwrap();
        assert!(cfg.blur_enabled(false));
        assert!(!cfg.blur_enabled(true));
        cfg.pause_blur_in_power_saver = false;
        assert!(cfg.blur_enabled(true));
        cfg.blur = false;
        assert!(!cfg.blur_enabled(true));
        assert!(!cfg.blur_enabled(false));
    }

    #[test]
    fn legacy_configs_and_switcher_mode_names_match_gnome_defaults() {
        let legacy: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.window_switcher_mode, WindowSwitcherMode::Both);
        assert!(legacy.switcher_local_windows);
        assert!(!legacy.switcher_local_apps);
        for (mode, key, _) in WindowSwitcherMode::CHOICES {
            assert_eq!(serde_json::to_value(mode).unwrap(), key);
            assert_eq!(serde_json::from_value::<WindowSwitcherMode>(key.into()).unwrap(), mode);
        }
    }

    #[test]
    fn saves_shared_edits_and_assignments_across_settings_windows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut source = Config::default();
        source.saved_pipelines.insert(
            "a".into(),
            SavedPipeline {
                name: "First".into(),
                profile: BlurProfile::default(),
            },
        );
        source
            .pipeline_links
            .insert(BlurTarget::Calendar, "a".into());
        source.save_changes_to(&Config::default(), &path).unwrap();
        let mut rename = source.clone();
        rename.saved_pipelines.get_mut("a").unwrap().name = "Evening".into();
        rename.save_changes_to(&source, &path).unwrap();
        let mut edit = source.clone();
        edit.saved_pipelines.get_mut("a").unwrap().profile.radius = 17.;
        edit.pipeline_links.insert(BlurTarget::Panel, "a".into());
        let merged = edit.save_changes_to(&source, &path).unwrap();
        assert_eq!(merged.saved_pipelines["a"].name, "Evening");
        assert_eq!(
            merged.blur_profile(BlurTarget::Calendar).unwrap().radius,
            17.
        );
        assert_eq!(Config::load_from(&path).unwrap(), merged);
        let mut deleted = source.clone();
        deleted.saved_pipelines.clear();
        deleted.pipeline_links.clear();
        deleted.save_changes_to(&source, &path).unwrap();
        let stale = edit.save_changes_to(&source, &path).unwrap();
        assert!(stale.saved_pipelines.is_empty() && stale.pipeline_links.is_empty());
    }
    #[test]
    fn appearance_links_merge_separately_and_clean_up_deleted_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let target = BlurTarget::Calendar;
        let mut base = Config::default();
        for (name, radius) in [("day", 3.), ("night", 20.)] {
            base.saved_pipelines.insert(name.into(), SavedPipeline { name: name.into(), profile: BlurProfile { radius, ..Default::default() } });
        }
        base.automatic_pipelines.insert(target, true);
        base.save_changes_to(&Config::default(), &path).unwrap();
        let mut a = base.clone();
        let mut b = base.clone();
        a.light_pipeline_links.insert(target, "day".into());
        b.dark_pipeline_links.insert(target, "night".into());
        a.save_changes_to(&base, &path).unwrap();
        let mut merged = b.save_changes_to(&base, &path).unwrap();
        assert_eq!(merged.blur_profile(target).unwrap().radius, 20.);
        merged.light = true;
        assert_eq!(merged.blur_profile(target).unwrap().radius, 3.);
        merged.saved_pipelines.remove("day");
        let parsed = Config::parse(&serde_json::to_vec(&merged).unwrap()).unwrap();
        assert!(!parsed.light_pipeline_links.contains_key(&target));
        assert!(parsed.blur_profile(target).is_none());
        assert_eq!(parsed.dark_pipeline_links[&target], "night");
    }

    #[test]
    fn saved_pipelines_resolve_links_and_preserve_local_fallbacks() {
        let input = serde_json::json!({
            "saved_pipelines":{"p":{"name":"Frost","profile":{"radius":40,
                "effects":[{"type":"corner","params":{"radius":-30}}]}}},
            "pipeline_links":{"panel":"p","calendar":"p","overview":"removed"},
            "blur_profiles":{"calendar":{"radius":3}}
        });
        let mut cfg = Config::parse(&serde_json::to_vec(&input).unwrap()).unwrap();
        assert!(!cfg.pipeline_links.contains_key(&BlurTarget::Overview));
        let shared = cfg.blur_profile(BlurTarget::Panel).unwrap();
        assert_eq!(shared.radius, 24.);
        assert!(matches!(&shared.effects[..], [crate::pipeline::Stage::Corner(p)] if p.radius==0.));
        assert!(std::ptr::eq(
            shared,
            cfg.blur_profile(BlurTarget::Calendar).unwrap()
        ));
        assert_eq!(
            cfg,
            Config::parse(&serde_json::to_vec(&cfg).unwrap()).unwrap()
        );
        cfg.pipeline_links.remove(&BlurTarget::Calendar);
        assert_eq!(cfg.blur_profile(BlurTarget::Calendar).unwrap().radius, 3.);
        assert_eq!(cfg.blur_profile(BlurTarget::Panel).unwrap().radius, 24.);
    }
    #[test]
    fn compact_controls_are_opt_in_and_keep_the_saved_mode() {
        for (json, expected) in [
            ("{}", CompactMode::Never),
            (r#"{"compact_mode":"never"}"#, CompactMode::Never),
            (r#"{"compact_mode":"demand"}"#, CompactMode::Demand),
            (r#"{"compact_enabled":true}"#, CompactMode::Always),
        ] {
            assert_eq!(
                Config::parse(json.as_bytes())
                    .unwrap()
                    .active_compact_mode(),
                expected
            );
        }
        let mut c = Config::parse(br#"{"compact_enabled":false,"compact_mode":"auto"}"#).unwrap();
        assert_eq!(c.active_compact_mode(), CompactMode::Never);
        c.compact_enabled = true;
        assert_eq!(c.active_compact_mode(), CompactMode::Auto);
    }
    #[test]
    fn validates_config_and_preserves_defaults() {
        assert_eq!(Config::parse(b"{}").unwrap(), Config::default());
        assert_eq!(
            Config::parse(br#"{"blur_radius":900}"#)
                .unwrap()
                .blur_radius,
            24.
        );
        assert!(Config::parse(b"invalid").is_err());
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;
    #[test]
    fn moves_the_previous_profile_once_and_preserves_existing_strata_files() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("aurora-shell");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("style.json"), b"custom").unwrap();
        let new = state_directory(root.path());
        assert_eq!(std::fs::read(new.join("style.json")).unwrap(), b"custom");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("style.json"), b"older").unwrap();
        assert_eq!(state_directory(root.path()), new);
        assert_eq!(std::fs::read(new.join("style.json")).unwrap(), b"custom");
    }
}
