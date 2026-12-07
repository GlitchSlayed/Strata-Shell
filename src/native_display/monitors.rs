//! Monitor arrangement for the current native session. Geometry comes from the same
//! Wayland globals applications bind. The session status supplies DRM mirror groups.
use super::mode::{Mode, Preview};
use super::scale;
use super::{
    RefreshStatus, group_path,
    placement::{self, MonitorRect, Profile},
    status_path,
};
use crate::config::Config;
use std::{
    env, io,
    path::PathBuf,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1 as manager, zxdg_output_v1 as logical,
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Head {
    pub connectors: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disconnected: Vec<String>,
    pub origin: [i32; 2],
    pub size: [i32; 2],
    pub pixels: [i32; 2],
    pub refresh_mhz: i32,
    pub modes: Vec<Mode>,
    pub automatic_scale_120: u32,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub heads: Vec<Head>,
    path: PathBuf,
    key: String,
    saved: Option<Profile>,
    default_scale: Option<f64>,
    scales: Vec<(String, Option<u32>)>,
}

pub struct ModePreview {
    pub deadline: Instant,
    trial: Preview,
    source: Session,
    index: usize,
    previous: Mode,
    requested: Mode,
}
impl ModePreview {
    pub fn finish(self, keep: bool) -> Result<(), String> {
        self.trial.finish(keep)?;
        self.source.wait_for_mode(
            self.index,
            if keep { self.requested } else { self.previous },
        )
    }
}

#[derive(Default)]
struct OutputEvents {
    name: String,
    origin: Option<[i32; 2]>,
    size: Option<[i32; 2]>,
    mode: Option<([i32; 2], i32)>,
    modes: Vec<Mode>,
}
#[derive(Default)]
struct Wire(Vec<OutputEvents>);
delegate_noop!(Wire: ignore manager::ZxdgOutputManagerV1);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wire {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_output::WlOutput, usize> for Wire {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Name { name } => state.0[*i].name = name,
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                refresh,
            } => {
                let output = &mut state.0[*i];
                output.modes.push(Mode {
                    width,
                    height,
                    refresh_mhz: refresh,
                });
                if flags.contains(wl_output::Mode::Current) {
                    output.mode = Some(([width, height], refresh));
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<logical::ZxdgOutputV1, usize> for Wire {
    fn event(
        state: &mut Self,
        _: &logical::ZxdgOutputV1,
        event: logical::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            logical::Event::LogicalPosition { x, y } => state.0[*i].origin = Some([x, y]),
            logical::Event::LogicalSize { width, height } => {
                state.0[*i].size = Some([width, height])
            }
            _ => {}
        }
    }
}
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn read_heads(path: &std::path::Path, primary: RefreshStatus) -> Result<Vec<Head>, String> {
    let conn = Connection::connect_to_env().map_err(message)?;
    let (globals, mut queue) = registry_queue_init::<Wire>(&conn).map_err(message)?;
    let qh = queue.handle();
    let manager: manager::ZxdgOutputManagerV1 = globals.bind(&qh, 1..=3, ()).map_err(message)?;
    let mut state = Wire::default();
    for g in globals
        .contents()
        .clone_list()
        .into_iter()
        .filter(|g| g.interface == "wl_output" && g.version >= 4)
    {
        let i = state.0.len();
        state.0.push(OutputEvents::default());
        let output = globals
            .registry()
            .bind::<wl_output::WlOutput, _, _>(g.name, 4, &qh, i);
        manager.get_xdg_output(&output, &qh, i);
    }
    queue.roundtrip(&mut state).map_err(message)?;
    if primary.extended_groups.checked_add(1) != Some(state.0.len()) {
        return Err("The active monitor groups changed. Reopen Displays.".into());
    }
    let count = primary.extended_groups;
    let mut groups = vec![primary];
    for i in 1..=count {
        groups.push(RefreshStatus::read(&group_path(path, i)).map_err(message)?);
    }
    groups
        .into_iter()
        .map(|group| {
            let name = group.connectors.first().ok_or("Empty monitor group")?;
            let index = state
                .0
                .iter()
                .position(|o| &o.name == name)
                .ok_or_else(|| format!("{name} disconnected"))?;
            let output = state.0.swap_remove(index);
            let (pixels, refresh_mhz) = output.mode.ok_or("Missing current display mode")?;
            let size = output
                .size
                .filter(|s| s.iter().all(|&n| n > 0))
                .ok_or("Missing logical display size")?;
            Ok(Head {
                connectors: group.connectors,
                disconnected: group.disconnected,
                origin: output.origin.ok_or("Missing display position")?,
                size,
                pixels,
                refresh_mhz,
                modes: output.modes,
                automatic_scale_120: group.automatic_scale_120.unwrap_or(scale::UNITS),
            })
        })
        .collect()
}
pub fn current_path() -> Option<PathBuf> {
    status_path(&env::var_os("WAYLAND_DISPLAY")?)
}

impl Session {
    pub fn load() -> Result<Option<Self>, String> {
        let Some(path) = current_path() else {
            return Ok(None);
        };
        let primary = match RefreshStatus::read(&path) {
            Ok(status) => status,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(message(e)),
        };
        let heads = read_heads(&path, primary)?;
        let key = placement::profile_key(heads.iter().map(|h| h.connectors[0].as_str()));
        let mut config = Config::load().map_err(message)?;
        let saved = config.native_layouts.remove(&key);
        let scales = heads
            .iter()
            .map(|head| {
                let group = placement::profile_key(head.connectors.iter().map(String::as_str));
                let units = config.native_scales.remove(&group);
                (group, units)
            })
            .collect();
        Ok(Some(Self {
            heads,
            path,
            key,
            saved,
            default_scale: config.output_scale,
            scales,
        }))
    }
    pub fn group_status_path(&self, index: usize) -> PathBuf {
        group_path(&self.path, index)
    }

    fn validate_connections(&self) -> Result<(), String> {
        for (i, head) in self.heads.iter().enumerate() {
            let status = RefreshStatus::read(&self.group_status_path(i)).map_err(message)?;
            if status.connectors != head.connectors {
                return Err("The monitor group changed. Reopen Displays.".into());
            }
            if let Some(name) = status.disconnected.first() {
                return Err(format!("{name} is disconnected"));
            }
        }
        Ok(())
    }

    pub fn preview(&self, index: usize, requested: Mode) -> Result<ModePreview, String> {
        let head = self.heads.get(index).ok_or("Unknown monitor")?;
        if !head.modes.contains(&requested) {
            return Err("Unsupported monitor mode".into());
        }
        let current = Self::load()?.ok_or("The Strata session ended")?;
        if let Some(name) = current.heads.get(index).and_then(|h| h.disconnected.first()) {
            return Err(format!("{name} is disconnected"));
        }
        if current.heads != self.heads || current.path != self.path {
            return Err("The display configuration changed. Reopen Displays.".into());
        }
        let old = Mode {
            width: head.pixels[0],
            height: head.pixels[1],
            refresh_mhz: head.refresh_mhz,
        };
        let trial = Preview::begin(&self.group_status_path(index), old, requested)?;
        let deadline = Instant::now() + Duration::from_secs(super::mode::PREVIEW_SECONDS);
        if let Err(e) = self.wait_for_mode(index, requested) {
            let _ = trial.finish(false);
            return Err(e);
        }
        Ok(ModePreview {
            deadline,
            trial,
            source: self.clone(),
            index,
            previous: old,
            requested,
        })
    }
    fn wait_for_mode(&self, index: usize, expected: Mode) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let heads = read_heads(
                &self.path,
                RefreshStatus::read(&self.path).map_err(message)?,
            )?;
            let head = heads
                .get(index)
                .filter(|h| h.connectors == self.heads[index].connectors)
                .ok_or("Monitor disconnected")?;
            if head.pixels == [expected.width, expected.height]
                && head.refresh_mhz == expected.refresh_mhz
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("Timed out waiting for the Wayland display mode".into());
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    /// Stage from one coherent snapshot, persist under the configuration lock and
    /// return success once the compositor advertises the requested logical positions.
    pub fn apply(&self, origins: &[[i32; 2]]) -> Result<(), String> {
        let scales: Vec<_> = self.scales.iter().map(|(_, units)| *units).collect();
        self.apply_scaled(origins, &scales)
    }

    pub fn scale_override(&self, index: usize) -> Option<u32> {
        self.scales[index].1
    }

    pub fn inherited_scale(&self, index: usize) -> u32 {
        scale::resolve(
            self.default_scale,
            scale::factor(self.heads[index].automatic_scale_120),
        )
    }

    pub fn apply_scaled(&self, origins: &[[i32; 2]], scales: &[Option<u32>]) -> Result<(), String> {
        let current = Self::load()?.ok_or("The Strata session ended")?;
        current.validate_connections()?;
        if self.path != current.path
            || self.heads != current.heads
            || self.saved != current.saved
            || self.default_scale != current.default_scale
            || self.scales != current.scales
        {
            return Err("The monitors changed. Reopen the arrangement before applying.".into());
        }
        if origins.len() != self.heads.len() || scales.len() != self.heads.len() {
            return Err("Monitor count changed".into());
        }
        if scales.iter().flatten().any(|n| !scale::RANGE.contains(n)) {
            return Err("Display scale must be between 50% and 400%".into());
        }
        let rects: Vec<_> = self
            .heads
            .iter()
            .zip(origins)
            .enumerate()
            .map(|(i, (h, &origin))| MonitorRect {
                name: &h.connectors[0],
                size: scale::logical_size(
                    h.pixels,
                    scales[i].unwrap_or_else(|| self.inherited_scale(i)),
                ),
                origin,
            })
            .collect();
        let profile = placement::capture(&rects)
            .ok_or("Arrange monitors so their edges touch without overlap")?;
        let expected = placement::resolve(&profile, &rects).ok_or("Invalid monitor arrangement")?;
        Config::set_native_layout_and_scales(
            &self.key,
            self.saved.as_ref(),
            profile,
            Some(self.default_scale),
            &self.scales,
            scales,
            || self.validate_connections(),
        )
        .map_err(message)?;
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let heads = read_heads(
                &self.path,
                RefreshStatus::read(&self.path).map_err(message)?,
            )?;
            if heads
                .iter()
                .map(|h| (&h.connectors, h.origin, h.size))
                .eq(self
                    .heads
                    .iter()
                    .zip(&expected)
                    .zip(&rects)
                    .map(|((h, &origin), rect)| (&h.connectors, origin, rect.size)))
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("The compositor has not confirmed the saved monitor configuration. Reopen Displays to check the applied settings.".into());
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}
