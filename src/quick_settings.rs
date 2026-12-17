//! System integration runs on a bounded worker queue, never in the render loop.
mod layout_component;
pub use layout_component::{Avatar, Density, LayoutProps, LayoutStyle};

use crate::{
    audio_level::{self, display_level as volume},
    system_command::run,
};
use std::sync::mpsc::{self, Receiver, SyncSender};
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct AudioDevice {
    pub name: String,
    pub description: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playback {
    pub devices: Vec<AudioDevice>,
    pub default: Option<String>,
    pub volume: Option<u8>,
    pub muted: bool,
    headphones: Option<bool>,
}
#[derive(serde::Deserialize)]
struct Sink {
    #[serde(flatten)]
    device: AudioDevice,
    #[serde(default)]
    properties: serde_json::Value,
    #[serde(default)]
    active_port: serde_json::Value,
}
impl Sink {
    fn headphones(&self) -> bool {
        if matches!(
            self.properties["device.form_factor"].as_str(),
            Some("headphone" | "headset")
        ) {
            return true;
        }
        self.active_port
            .as_str()
            .or_else(|| self.active_port["name"].as_str())
            .is_some_and(|port| port.to_ascii_lowercase().contains("headphone"))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}
impl Direction {
    pub fn control(self) -> usize {
        match self {
            Self::Input => INPUT_MENU,
            Self::Output => OUTPUT_MENU,
        }
    }
    pub fn devices(self, state: &Snapshot) -> &[AudioDevice] {
        match self {
            Self::Input => state
                .microphone
                .as_ref()
                .map_or(&[], |c| c.devices.as_slice()),
            Self::Output => &state.playback.devices,
        }
    }
    pub fn default_name(self, state: &Snapshot) -> Option<&str> {
        match self {
            Self::Input => state.microphone.as_ref()?.default.as_deref(),
            Self::Output => state.playback.default.as_deref(),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub users: Vec<(String, String)>,
    pub playback: Playback,
    pub brightness: Option<u8>,
    pub microphone: Option<Capture>,
    pub wifi: Option<bool>,
    pub last_mode: Option<crate::power_profiles::Profile>,
    pub modes: Option<crate::power_profiles::Modes>,
    pub bluetooth: Option<crate::bluetooth::Adapter>,
    pub battery: Option<u8>,
    pub power: Vec<crate::power::Operation>,
    pub charging: bool,
    pub wifi_signal: Option<u8>,
    pub wifi_name: Option<String>,
    pub error: Option<String>,
}
impl Snapshot {
    pub fn volume_icon(&self) -> &'static str {
        crate::osd::Control::Speakers.icon(if self.playback.muted {
            0
        } else {
            self.playback.volume.unwrap_or(0)
        })
    }
    pub fn output_slider_icon(&self) -> &'static str {
        if self.playback.headphones == Some(true) {
            "audio-headphones-symbolic"
        } else {
            self.volume_icon()
        }
    }
    pub fn microphone_icon(&self) -> &'static str {
        crate::osd::Control::Microphone.icon(self.microphone.as_ref().map_or(0, Capture::gain))
    }
    pub fn network_icon(&self) -> &'static str {
        match (self.wifi, self.wifi_signal) {
            (Some(true), Some(0..=24)) => "network-wireless-signal-weak-symbolic",
            (Some(true), Some(25..=49)) => "network-wireless-signal-ok-symbolic",
            (Some(true), Some(50..=74)) => "network-wireless-signal-good-symbolic",
            (Some(true), Some(_)) => "network-wireless-signal-excellent-symbolic",
            (Some(true), None) => "network-wireless-offline-symbolic",
            _ => "network-wireless-disabled-symbolic",
        }
    }
    pub fn battery_icon(&self) -> Option<String> {
        let level = self.battery?;
        let suffix = if level == 100 && self.charging {
            "-charged"
        } else if self.charging {
            "-charging"
        } else {
            ""
        };
        Some(format!(
            "battery-level-{}{suffix}-symbolic",
            level / 10 * 10
        ))
    }
    #[cfg(test)]
    pub fn next_focus(&self, current: Option<usize>, reverse: bool) -> usize {
        // Follow the visual order: settings, audio, then the toggle grid.
        let order = [
            4,
            POWER,
            0,
            VOLUME_SLIDER,
            OUTPUT_MENU,
            MICROPHONE,
            MICROPHONE_SLIDER,
            INPUT_MENU,
            BRIGHTNESS,
            1,
            BLUETOOTH,
            MODE,
            MODE_MENU,
            2,
            3,
        ];
        self.focus_order(current, reverse, &order)
    }
    pub fn focus_enabled(&self, id: usize) -> bool {
        match id {
            0 | VOLUME_SLIDER => self.playback.volume.is_some(),
            1 | WIFI_MENU => self.wifi.is_some(),
            MODE => self.modes.as_ref().is_some_and(|m| m.supported.len() > 1),
            MODE_MENU => self.modes.as_ref().is_some_and(|m| m.supported.len() > 2),
            BLUETOOTH | BLUETOOTH_MENU => self.bluetooth.is_some(),
            MICROPHONE | MICROPHONE_SLIDER => self.microphone.is_some(),
            BRIGHTNESS => self.brightness.is_some(),
            INPUT_MENU => Direction::Input.devices(self).len() > 1,
            OUTPUT_MENU => self.playback.devices.len() > 1,
            _ => true,
        }
    }
    pub fn focus_order(&self, current: Option<usize>, reverse: bool, order: &[usize]) -> usize {
        let mut index = current
            .and_then(|id| order.iter().position(|&item| item == id))
            .unwrap_or(if reverse { 0 } else { order.len() - 1 });
        loop {
            index = (index + if reverse { order.len() - 1 } else { 1 }) % order.len();
            if self.focus_enabled(order[index]) {
                return order[index];
            }
        }
    }
}
/// GNOME St chooses the closest control whose allocation lies in the requested direction.
pub fn arrow_focus(controls: &[(usize, Rect)], state: &Snapshot, current: usize, key: u32) -> usize {
    use smithay::input::keyboard::keysyms;
    let Some(&(_, (x, y, w, h))) = controls.iter().find(|(id, _)| *id == current) else { return 4 };
    controls.iter().filter(|&&(id, (cx, cy, cw, ch))| {
        state.focus_enabled(id) && match key {
            keysyms::KEY_Left => cx + cw <= x,
            keysyms::KEY_Right => cx >= x + w,
            keysyms::KEY_Up => cy + ch <= y,
            keysyms::KEY_Down => cy >= y + h,
            _ => false,
        }
    }).min_by_key(|&&(_, (cx, cy, cw, ch))| {
        let dx = i64::from(cx + cw / 2 - x - w / 2);
        let dy = i64::from(cy + ch / 2 - y - h / 2);
        dx * dx + dy * dy
    }).map_or(current, |(id, _)| *id)
}

pub const WIFI_MENU: usize = 22;
pub const BLUETOOTH_MENU: usize = 23;
pub const MORE_TILES: usize = 24;
pub const SCREENSHOT: usize = 20;
pub const LOCK: usize = 21;
pub const DO_NOT_DISTURB: usize = 19;
pub const AIRPLANE: usize = 18;
pub const NIGHT_LIGHT: usize = 17;
pub const MICROPHONE_SLIDER: usize = 16;
pub const VOLUME_SLIDER: usize = 15;
pub const INPUT_MENU: usize = 14;
pub const MICROPHONE: usize = 13;
pub const EXPAND: usize = 12;
pub const AVATAR: usize = 11;
pub const POWER: usize = 8;
pub const MODE: usize = 9;
pub const MODE_MENU: usize = 10;
pub const BLUETOOTH: usize = 7;
pub const BRIGHTNESS: usize = 6;
pub const OUTPUT_MENU: usize = 5;
const TILE_ORDER: [usize; 8] = [1, BLUETOOTH, MODE, NIGHT_LIGHT, 2, DO_NOT_DISTURB, AIRPLANE, 3];

fn primary_tile(control: usize) -> usize {
    match control {
        WIFI_MENU => 1,
        BLUETOOTH_MENU => BLUETOOTH,
        MODE_MENU => MODE,
        id => id,
    }
}

pub fn is_draggable_tile(control: usize) -> bool {
    TILE_ORDER.contains(&primary_tile(control))
}

/// Reorder the visible slots, retaining positions reserved for overflow and disconnected devices.
pub fn reorder_tiles(saved: &[usize], visible: &[usize], source: usize, target: usize) -> Option<Vec<usize>> {
    let mut tiles: Vec<_> = visible.iter().copied().filter(|id| TILE_ORDER.contains(id)).collect();
    let from = tiles.iter().position(|&id| id == primary_tile(source))?;
    let to = tiles.iter().position(|&id| id == primary_tile(target))?;
    if from == to { return None; }
    let mut order = Vec::new();
    for &id in saved.iter().chain(&TILE_ORDER) {
        if !order.contains(&id) { order.push(id); }
    }
    let tile = tiles.remove(from);
    tiles.insert(to, tile);
    let mut replacements = tiles.into_iter();
    for slot in &mut order {
        if visible.contains(slot) && TILE_ORDER.contains(slot) {
            *slot = replacements.next()?;
        }
    }
    Some(order)
}

#[derive(Clone)]
pub enum Action {
    Device(crate::device_keys::DeviceKey),
    Step { up: bool, precise: bool },
    Refresh,
    AudioChanged(u8),
    ProfilesChanged,
    Volume(u8),
    MicVolume(u8),
    Scroll(Slider, i16),
    MicMute,
    Backlight(crate::backlight::Change),
    SelectDevice(Direction, String),
    Mute,
    Wifi(bool),
    Bluetooth(String, bool),
    Mode(crate::power_profiles::Profile),
}
type Completion = Box<dyn FnOnce(Result<(), String>) + Send>;
enum Request {
    Command(Action, Option<crate::osd::Control>),
    SetSlider(Slider, u8, Completion),
}

const INPUT_CHANGED: u8 = 1;
const OUTPUT_CHANGED: u8 = 2;
struct AudioWatch {
    child: std::process::Child,
    dirty: std::sync::Arc<std::sync::atomic::AtomicU8>,
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    last: std::time::Instant,
}
impl AudioWatch {
    fn start() -> Option<Self> {
        use std::io::{BufRead, BufReader};
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let mut cmd = Command::new("pactl");
        cmd.arg("subscribe")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let parent = std::process::id();
        // SAFETY: these Linux syscalls are async-signal-safe between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().ok()?;
        let output = child.stdout.take().expect("piped audio notifications");
        let dirty = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let changed = dirty.clone();
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ended = closed.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let flags = if line.contains(" on server #") {
                    INPUT_CHANGED | OUTPUT_CHANGED
                } else if line.contains(" on sink #") {
                    OUTPUT_CHANGED
                } else if line.contains(" on source #") || line.contains(" on source-output #") {
                    INPUT_CHANGED
                } else {
                    continue;
                };
                changed.fetch_or(flags, std::sync::atomic::Ordering::Release);
            }
            ended.store(true, std::sync::atomic::Ordering::Release);
        });
        Some(Self {
            child,
            dirty,
            closed,
            last: std::time::Instant::now(),
        })
    }
    fn refresh(&mut self, tx: &SyncSender<Request>) {
        use std::sync::atomic::Ordering;
        if self.last.elapsed().as_millis() < 250 {
            return;
        }
        let flags = self.dirty.swap(0, Ordering::AcqRel);
        if flags != 0 {
            self.last = std::time::Instant::now();
            if tx.try_send(Request::Command(Action::AudioChanged(flags), None)).is_err() {
                self.dirty.fetch_or(flags, Ordering::Release);
            }
        }
    }
}
impl Drop for AudioWatch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
enum Update {
    ProfileBus(gio::DBusConnection),
    Level(crate::osd::Level, bool),
    Completed(Completion, Result<(), String>),
    Snapshot(Snapshot),
    Profiles(Option<crate::power_profiles::Modes>, Option<crate::power_profiles::Profile>),
    Microphone(Option<Capture>),
    Playback(Playback),
}
pub struct Service {
    scroll_remainder: Option<(Slider, u32, f64)>,
    pending_scroll: [Option<(i16, bool)>; 3],
    pub feedback: Option<crate::osd::Level>,
    audio_watch: Option<AudioWatch>,
    profile_watch: Option<std::rc::Rc<crate::power_profiles::Watch>>,
    tx: SyncSender<Request>,
    rx: Receiver<Update>,
    pub state: Snapshot,
}
fn recording_sources(streams: &str) -> Vec<u64> {
    let streams: Vec<serde_json::Value> = serde_json::from_str(streams).unwrap_or_default();
    streams
        .iter()
        .filter_map(|stream| {
            let app = stream["properties"]["application.id"].as_str();
            if matches!(
                app,
                Some("org.gnome.VolumeControl" | "org.PulseAudio.pavucontrol")
            ) || stream["corked"] == true
                || stream["corked"] == "yes"
            {
                return None;
            }
            stream["source"].as_u64()
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    level: (u8, bool),
    devices: Vec<AudioDevice>,
    default: Option<String>,
}
fn microphone() -> Option<Capture> {
    let streams = run("pactl", &["--format=json", "list", "source-outputs"]).ok()?;
    let active = recording_sources(&streams);
    if active.is_empty() {
        return None;
    }
    let sources = run("pactl", &["--format=json", "list", "sources"]).ok()?;
    let sources: Vec<serde_json::Value> = serde_json::from_str(&sources).ok()?;
    let mut recording = false;
    let mut devices = Vec::new();
    for source in &sources {
        let Some(name) = source["name"].as_str().filter(|name| !name.is_empty()) else {
            continue;
        };
        if source["properties"]["device.class"] == "monitor"
            || source["monitor_source"]
                .as_str()
                .is_some_and(|sink| !sink.is_empty())
            || name.ends_with(".monitor")
        {
            continue;
        }
        recording |= source["state"] == "RUNNING"
            && source["index"]
                .as_u64()
                .is_some_and(|id| active.contains(&id));
        let description = source["description"]
            .as_str()
            .filter(|label| !label.is_empty())
            .unwrap_or(name);
        devices.push(AudioDevice {
            name: name.into(),
            description: description.into(),
        });
    }
    if !recording {
        return None;
    }
    let level = volume(&run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]).ok()?)?;
    devices.sort_by(|a, b| a.description.cmp(&b.description).then(a.name.cmp(&b.name)));
    let default = if devices.len() > 1 {
        run("pactl", &["get-default-source"]).ok()
    } else {
        None
    };
    Some(Capture {
        level,
        devices,
        default,
    })
}
impl Capture {
    pub fn muted(&self) -> bool { self.level.1 }
    pub fn gain(&self) -> u8 {
        if self.level.1 { 0 } else { self.level.0 }
    }
}
fn playback() -> Playback {
    let audio = run("wpctl", &["get-volume", audio_level::SPEAKERS])
        .ok()
        .and_then(|text| volume(&text));
    let mut sinks: Vec<Sink> = run("pactl", &["--format=json", "list", "sinks"])
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    sinks.retain(|s| !s.device.name.is_empty());
    sinks.sort_by(|a, b| {
        a.device
            .description
            .cmp(&b.device.description)
            .then(a.device.name.cmp(&b.device.name))
    });
    let default = match sinks.as_slice() {
        [] => None,
        [sink] => Some(sink.device.name.clone()),
        _ => run("pactl", &["get-default-sink"]).ok(),
    };
    let headphones = sinks
        .iter()
        .find(|s| default.as_ref() == Some(&s.device.name))
        .map(Sink::headphones);
    Playback {
        devices: sinks.into_iter().map(|s| s.device).collect(),
        default,
        headphones,
        volume: audio.map(|a| a.0),
        muted: audio.is_some_and(|a| a.1),
    }
}
fn snapshot(error: Option<String>) -> Snapshot {
    let wifi = run("nmcli", &["radio", "wifi"])
        .ok()
        .and_then(|text| match text.as_str() {
            "enabled" => Some(true),
            "disabled" => Some(false),
            _ => None,
        });
    let network = wifi.filter(|enabled| *enabled).and_then(|_| {
        let entries = run("nmcli", &["-t", "-e", "no", "-f", "IN-USE,SIGNAL,SSID", "device", "wifi", "list", "--rescan", "no"]).ok()?;
        entries.lines().find_map(|line| {
            let active = line.strip_prefix("*:")?;
            let (signal, name) = active.split_once(':').unwrap_or((active, ""));
            Some((signal.parse::<u8>().ok().filter(|v| *v <= 100), (!name.is_empty()).then(|| name.to_owned())))
        })
    });
    let (wifi_signal, wifi_name) = network.unwrap_or_default();
    let battery = std::fs::read_dir("/sys/class/power_supply")
        .ok()
        .and_then(|entries| {
            entries.flatten().find_map(|entry| {
                if std::fs::read_to_string(entry.path().join("type"))
                    .ok()?
                    .trim()
                    != "Battery"
                {
                    return None;
                }
                let level = std::fs::read_to_string(entry.path().join("capacity"))
                    .ok()?
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|v| *v <= 100)?;
                let status =
                    std::fs::read_to_string(entry.path().join("status")).unwrap_or_default();
                Some((level, matches!(status.trim(), "Charging" | "Full")))
            })
        });
    Snapshot {
        playback: playback(),
        users: crate::avatar::other_users(),
        power: crate::power::available(),
        brightness: crate::backlight::read().ok(),
        microphone: microphone(),
        wifi,
        bluetooth: crate::bluetooth::read(),
        modes: crate::power_profiles::read(),
        last_mode: None,
        wifi_signal,
        wifi_name,
        battery: battery.map(|b| b.0),
        charging: battery.is_some_and(|b| b.1),
        error,
    }
}
impl Default for Service {
    fn default() -> Self {
        let (tx, requests) = mpsc::sync_channel::<Request>(4);
        let (updates, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(bus) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
                && updates.send(Update::ProfileBus(bus)).is_err()
            {
                return;
            }
            let path = crate::config::Config::path().with_file_name("last-power-profile.json");
            let mut remembered = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            let mut remember = |modes: Option<&crate::power_profiles::Modes>| {
                if let Some(mode) = modes.and_then(|m| m.active).filter(|p| {
                    *p != crate::power_profiles::Profile::Balanced && Some(*p) != remembered
                }) {
                    remembered = Some(mode);
                    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
                    if let Err(e) = std::fs::create_dir_all(path.parent().unwrap())
                        .and_then(|_| std::fs::write(&tmp, serde_json::to_vec(&mode)?))
                        .and_then(|_| std::fs::rename(&tmp, &path))
                    {
                        eprintln!("Could not remember power profile: {e}");
                    }
                }
                remembered
            };
            let mut saved_keyboard_light = None;
            let mut speaker_scroll = audio_level::ScrollGain::default();
            let mut microphone_scroll = audio_level::ScrollGain::default();
            while let Ok(request) = requests.recv() {
                let (action, feedback, confirmed_slider, completion) = match request {
                    Request::Command(action, feedback) => (action, feedback, None, None),
                    Request::SetSlider(slider, percent, done) => (slider.action(percent), None, Some(slider.control()), Some(done)),
                };
                match &action {
                    Action::Volume(_) | Action::Step { .. } | Action::Mute | Action::SelectDevice(Direction::Output, _) =>
                        speaker_scroll = audio_level::ScrollGain::default(),
                    Action::MicVolume(_) | Action::MicMute | Action::SelectDevice(Direction::Input, _) =>
                        microphone_scroll = audio_level::ScrollGain::default(),
                    _ => {}
                }
                let control = match &action {
                    Action::Scroll(slider, _) => Some(slider.control()),
                    _ => confirmed_slider.or(feedback),
                };
                let result = match action {
                    Action::Scroll(slider, delta) => match slider {
                        Slider::Volume => speaker_scroll.apply(audio_level::SPEAKERS, delta),
                        Slider::Microphone => microphone_scroll.apply(audio_level::MICROPHONE, delta),
                        Slider::Brightness => crate::backlight::scroll(delta),
                    },
                    Action::Step { up, precise } => audio_level::step(up, precise),
                    Action::SelectDevice(direction, name) => run(
                        "pactl",
                        &[
                            match direction {
                                Direction::Input => "set-default-source",
                                Direction::Output => "set-default-sink",
                            },
                            &name,
                        ],
                    ),
                    Action::Device(key) => key.apply(&mut saved_keyboard_light),
                    Action::Backlight(change) => crate::backlight::set(change),
                    Action::Refresh => Ok(String::new()),
                    Action::ProfilesChanged => {
                        let modes = crate::power_profiles::read();
                        let last = remember(modes.as_ref());
                        if updates.send(Update::Profiles(modes, last)).is_err() { break; }
                        continue;
                    }
                    Action::AudioChanged(flags) => {
                        if flags & OUTPUT_CHANGED != 0
                            && updates.send(Update::Playback(playback())).is_err()
                        {
                            break;
                        }
                        if flags & INPUT_CHANGED != 0
                            && updates.send(Update::Microphone(microphone())).is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    Action::MicMute => {
                        audio_level::toggle(audio_level::MICROPHONE, feedback.is_none())
                    }
                    Action::Mute => audio_level::toggle(audio_level::SPEAKERS, feedback.is_none()),
                    Action::MicVolume(value) => audio_level::slider(audio_level::MICROPHONE, value),
                    Action::Volume(value) => audio_level::slider(audio_level::SPEAKERS, value),
                    Action::Mode(p) => crate::power_profiles::set(p).map(|_| String::new()),
                    Action::Bluetooth(path, on) => {
                        crate::bluetooth::power(&path, on).map(|_| String::new())
                    }
                    Action::Wifi(enabled) => run(
                        "nmcli",
                        &["radio", "wifi", if enabled { "on" } else { "off" }],
                    ),
                };
                if result.is_ok()
                    && let Some(control) = control
                {
                    use crate::osd::Control;
                    let confirmed = match control {
                        Control::Brightness => {
                            crate::backlight::read().ok().map(|level| (level, false))
                        }
                        Control::Speakers | Control::Microphone => {
                            let target = if matches!(control, Control::Speakers) {
                                "@DEFAULT_AUDIO_SINK@"
                            } else {
                                "@DEFAULT_AUDIO_SOURCE@"
                            };
                            run("wpctl", &["get-volume", target])
                                .ok()
                                .and_then(|s| volume(&s))
                        }
                    };
                    if let Some((percent, muted)) = confirmed {
                        if updates.send(Update::Level(crate::osd::Level { control, percent, muted }, feedback.is_some())).is_err() {
                            break;
                        }
                        if let Some(done) = completion {
                            let _ = updates.send(Update::Completed(done, Ok(())));
                        }
                        continue;
                    }
                }
                let result = if result.is_ok() && completion.is_some() {
                    Err("The device level could not be read back".to_owned())
                } else { result };
                let acknowledgement = completion.map(|done| (done, result.as_ref().map(|_| ()).map_err(Clone::clone)));
                let mut state = snapshot(result.err());
                state.last_mode = remember(state.modes.as_ref());
                if updates.send(Update::Snapshot(state)).is_err() {
                    break;
                }
                if let Some((done, outcome)) = acknowledgement {
                    let _ = updates.send(Update::Completed(done, outcome));
                }
            }
        });
        let _ = tx.try_send(Request::Command(Action::Refresh, None));
        Self {
            feedback: None,
            audio_watch: AudioWatch::start(),
            profile_watch: None,
            scroll_remainder: None,
            pending_scroll: [None; 3],
            tx,
            rx,
            state: Snapshot::default(),
        }
    }
}
impl Service {
    pub fn panel_scroll(&mut self, direction: Direction, steps: f64, time: u32, show_only: bool) {
        let slider = match direction {
            Direction::Output => Slider::Volume,
            Direction::Input => Slider::Microphone,
        };
        if steps == 0. || !steps.is_finite() { return; }
        if show_only {
            self.scroll_remainder = None;
            self.pending_scroll[slider as usize].get_or_insert((0, true)).1 = true;
        } else {
            self.scroll_slider(slider, -steps, time, true);
        }
    }

    pub fn scroll_slider(&mut self, slider: Slider, steps: f64, time: u32, show_osd: bool) {
        if steps == 0. || !steps.is_finite() { return; }
        let remainder = self.scroll_remainder
            .filter(|(previous, last, _)| *previous == slider && time.wrapping_sub(*last) < 500)
            .map_or(0., |(_, _, value)| value);
        let percent = remainder + 2. * steps;
        self.scroll_remainder = Some((slider, time, percent.fract()));
        if percent.abs() >= 1. {
            self.adjust_slider(slider, percent as i16, show_osd);
        }
    }

    pub fn adjust_slider(&mut self, slider: Slider, percent: i16, show_osd: bool) {
        let (pending, display) = self.pending_scroll[slider as usize].get_or_insert((0, false));
        *pending = pending.saturating_add(percent);
        *display |= show_osd;
    }

    /// Acknowledge an absolute write after the UI consumes the provider's readback.
    pub fn set_slider(
        &self,
        slider: Slider,
        value: u8,
        done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<(), &'static str> {
        self.tx
            .try_send(Request::SetSlider(slider, value, Box::new(done)))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => "org.freedesktop.DBus.Error.LimitsExceeded",
                mpsc::TrySendError::Disconnected(_) => "org.freedesktop.DBus.Error.Disconnected",
            })
    }

    pub fn media_key(&self, action: Action, control: crate::osd::Control) {
        let _ = self.tx.try_send(Request::Command(action, Some(control)));
    }
    pub fn request(&self, action: Action) {
        let _ = self.tx.try_send(Request::Command(action, None));
    }
    pub fn poll(&mut self) -> bool {
        for slider in [Slider::Volume, Slider::Microphone, Slider::Brightness] {
            let pending = &mut self.pending_scroll[slider as usize];
            if let Some((delta, display)) = *pending
                && self.tx.try_send(Request::Command(Action::Scroll(slider, delta), display.then(|| slider.control()))).is_ok()
            {
                *pending = None;
            }
        }
        if let Some(watch) = &self.profile_watch {
            watch.dispatch();
            if watch.changed.get()
                && self.tx.try_send(Request::Command(Action::ProfilesChanged, None)).is_ok()
            {
                watch.changed.set(false);
            }
        }
        if let Some(watch) = &mut self.audio_watch {
            if watch.closed.load(std::sync::atomic::Ordering::Acquire) {
                self.audio_watch = None;
            } else {
                watch.refresh(&self.tx);
            }
        }
        let mut changed = false;
        let old_headphones = self.state.playback.headphones;
        for update in self.rx.try_iter() {
            match update {
                Update::ProfileBus(bus) => {
                    self.profile_watch = Some(crate::power_profiles::Watch::start(bus));
                }
                Update::Completed(done, result) => done(result),
                Update::Level(level, show_osd) => {
                    match level.control {
                        crate::osd::Control::Speakers => {
                            self.state.playback.volume = Some(level.percent);
                            self.state.playback.muted = level.muted;
                        }
                        crate::osd::Control::Microphone => {
                            if let Some(capture) = &mut self.state.microphone {
                                capture.level = (level.percent, level.muted);
                            }
                        }
                        crate::osd::Control::Brightness => {
                            self.state.brightness = Some(level.percent)
                        }
                    }
                    if show_osd { self.feedback = Some(level); }
                    changed = true;
                }
                Update::Profiles(modes, last) => {
                    changed |= self.state.modes != modes || self.state.last_mode != last;
                    self.state.modes = modes;
                    self.state.last_mode = last;
                }
                Update::Snapshot(state) => {
                    changed |= self.state != state;
                    self.state = state;
                }
                Update::Playback(playback) => {
                    changed |= self.state.playback != playback;
                    self.state.playback = playback;
                }
                Update::Microphone(mic) => {
                    changed |= self.state.microphone != mic;
                    self.state.microphone = mic;
                }
            }
        }
        let playback = &self.state.playback;
        if let (Some(previous), Some(current), Some(percent)) =
            (old_headphones, playback.headphones, playback.volume)
            && previous != current
            && self.feedback.is_none()
        {
            self.feedback = Some(crate::osd::Level {
                control: crate::osd::Control::Speakers,
                percent,
                muted: playback.muted,
            });
        }
        changed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_focus_visits_available_controls_in_visual_order() {
        let state = Snapshot::default();
        assert_eq!(state.next_focus(None, false), 4);
        assert_eq!(state.next_focus(Some(POWER), false), 2);
        assert_eq!(state.next_focus(Some(2), true), POWER);
        assert_eq!(state.next_focus(None, true), 3);
        let state = Snapshot {
            playback: Playback {
                volume: Some(51),
                ..Default::default()
            },
            wifi: Some(false),
            ..state
        };
        assert_eq!(state.next_focus(Some(POWER), false), 0);
        assert_eq!(state.next_focus(Some(0), false), VOLUME_SLIDER);
        assert_eq!(state.next_focus(Some(VOLUME_SLIDER), false), 1);
        assert_eq!(state.next_focus(Some(VOLUME_SLIDER), true), 0);
    }

    #[test]
    fn headphones_follow_the_active_port_or_device_form_factor() {
        let sink = |form, active: serde_json::Value| Sink {
            device: AudioDevice {
                name: "test".into(),
                description: "Headphones".into(),
            },
            properties: serde_json::json!({"device.form_factor": form}),
            active_port: active,
        };
        assert!(sink("headset", serde_json::Value::Null).headphones());
        assert!(sink("headphone", serde_json::Value::Null).headphones());
        assert!(sink("internal", serde_json::json!("Analog-Output-Headphones")).headphones());
        assert!(
            sink(
                "internal",
                serde_json::json!({"name":"analog-output-headphones"})
            )
            .headphones()
        );
        assert!(!sink("internal", serde_json::json!("analog-output-speaker")).headphones());
        let state = Snapshot {
            playback: Playback {
                volume: Some(50),
                muted: true,
                headphones: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(state.output_slider_icon(), "audio-headphones-symbolic");
        assert_eq!(state.volume_icon(), "audio-volume-muted-symbolic");
    }
    #[test]
    fn provider_state_selects_status_icons() {
        let state = Snapshot {
            playback: Playback {
                volume: Some(23),
                ..Default::default()
            },
            wifi: Some(true),
            wifi_signal: Some(57),
            battery: Some(43),
            charging: true,
            ..Default::default()
        };
        assert_eq!(state.volume_icon(), "audio-volume-low-symbolic");
        assert_eq!(
            state.network_icon(),
            "network-wireless-signal-good-symbolic"
        );
        assert_eq!(
            state.battery_icon().as_deref(),
            Some("battery-level-40-charging-symbolic")
        );
    }
    #[test]
    fn active_capture_filters_meter_apps_and_paused_clients() {
        let streams = r#"[{"source":3,"corked":false,"properties":{"application.id":"recorder"}},
            {"source":4,"corked":true},{"source":5,"properties":{"application.id":"org.gnome.VolumeControl"}},
            {"source":6,"properties":{"application.id":"org.PulseAudio.pavucontrol"}}]"#;
        assert_eq!(recording_sources(streams), vec![3]);
    }
    #[test]
    fn parses_volume_and_rejects_invalid() {
        assert_eq!(volume("Volume: 0.42 [MUTED]"), Some((42, true)));
        assert_eq!(volume("Volume: 1.20"), Some((120, false)));
        assert!(volume("Volume: NaN").is_none());
        assert!(volume("unavailable").is_none());
    }
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(default)]
pub struct Style {
    pub width: i32,
    pub padding: i32,
    pub gap: i32,
    pub tile_height: i32,
    pub radius: f32,
    pub toggle_radius: f32,
    pub slider: SliderStyle,
    pub tile_fill: Option<[u8; 4]>,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            width: 400,
            padding: 18,
            gap: 12,
            tile_height: 48,
            radius: 16.8,
            toggle_radius: 999.,
            slider: SliderStyle::default(),
            tile_fill: None,
        }
    }
}

pub type Rect = (i32, i32, i32, i32);

/// Position a span measured from the reading-order start of a row.
pub fn start_x(row: Rect, inset: i32, width: i32, rtl: bool) -> i32 {
    if rtl { row.0 + row.2 - inset - width } else { row.0 + inset }
}

pub fn submenu_back(key: u32, rtl: bool) -> bool {
    use smithay::input::keyboard::keysyms;
    key == keysyms::KEY_Escape || key == if rtl { keysyms::KEY_Right } else { keysyms::KEY_Left }
}
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct SliderStyle {
    pub track_height: i32,
    pub handle_radius: i32,
}
impl Default for SliderStyle {
    fn default() -> Self {
        Self { track_height: 4, handle_radius: 8 }
    }
}
impl SliderStyle {
    /// The horizontal extent is the travel of the handle center.
    pub fn geometry(self, row: Rect) -> (Rect, i32) {
        let (x, y, w, h) = row;
        let radius = self.handle_radius.clamp(2, 14);
        let height = self.track_height.clamp(2, 26);
        let inset = radius.max((height + 1) / 2);
        let track = (x + 36 + inset, y + (h - height) / 2, (w - 38 - 2 * inset).max(1), height);
        (track, radius)
    }
    pub fn value(self, row: Rect, px: i32, maximum: u8) -> u8 {
        let ((start, _, width, _), _) = self.geometry(row);
        let fraction = ((px - start) as f64 / f64::from(width)).clamp(0., 1.);
        let fraction = if crate::typography::right_to_left() { 1. - fraction } else { fraction };
        audio_level::snap_percent((fraction * f64::from(maximum)).round() as u8, maximum)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Volume,
    Microphone,
    Brightness,
}
impl Slider {
    /// Presented value shared by shell paint and accessibility, including a live drag.
    pub fn display_value(self, state: &Snapshot, drag: Option<(Self, u8)>, audio_limit: u8) -> Option<(u8, u8)> {
        let actual = match self {
            Self::Volume => state.playback.volume.map(|v| if state.playback.muted { 0 } else { v }),
            Self::Microphone => state.microphone.as_ref().map(Capture::gain),
            Self::Brightness => state.brightness,
        }?;
        let maximum = if self == Self::Brightness { 100 } else { audio_limit };
        let shown = drag.filter(|(control, _)| *control == self).map_or(actual, |(_, v)| v);
        Some((shown.min(maximum), maximum))
    }

    fn control(self) -> crate::osd::Control {
        match self {
            Self::Volume => crate::osd::Control::Speakers,
            Self::Microphone => crate::osd::Control::Microphone,
            Self::Brightness => crate::osd::Control::Brightness,
        }
    }

    pub fn action(self, value: u8) -> Action {
        match self {
            Self::Volume => Action::Volume(value),
            Self::Microphone => Action::MicVolume(value),
            Self::Brightness => Action::Backlight(crate::backlight::Change::Percent(value)),
        }
    }
}
pub struct Layout {
    pub slider: SliderStyle,
    pub audio_limit: u8,
    pub compact: bool,
    pub bounds: Rect,
    pub expand: Option<Rect>,
    pub avatar: Option<Rect>,
    pub screenshot: Option<Rect>,
    pub lock: Option<Rect>,
    pub gear: Rect,
    pub power: Rect,
    pub power_rows: Option<Vec<Rect>>,
    pub audio: Rect,
    pub microphone: Option<Rect>,
    pub brightness: Option<Rect>,
    pub tiles: Vec<Rect>,
    pub tile_ids: Vec<usize>,
    pub mode_arrow: bool,
    pub hidden_tiles: Vec<usize>,
    pub output_menu: Option<Rect>,
    pub input_menu: Option<Rect>,
    pub devices: Vec<(usize, Rect)>,
    pub page_buttons: Option<[Rect; 2]>,
    pub device_header: Option<Rect>,
}
pub enum Hit {
    Control(usize),
    Volume(u8),
    Outside,
    Padding,
    Brightness(u8),
    MicVolume(u8),
    PowerRow(usize),
    PowerBack,
    Device(usize),
    Page(bool),
}
impl Layout {
    pub fn new(size: (i32, i32), style: impl Into<LayoutStyle>, error: bool, bluetooth: bool, modes: usize, airplane: bool) -> Self {
        let style = style.into();
        let w = style.width.clamp(240, 800).min((size.0 - 16).max(1));
        let p = style.padding.clamp(6, 32).min(w / 8);
        let g = style.gap.clamp(4, 24);
        let th = style.tile_height.clamp(40, 72);
        let columns = if w < 300 { 1 } else { 2 };
        let tile_ids: Vec<_> = TILE_ORDER.into_iter().filter(|&id| match id {
            BLUETOOTH => bluetooth,
            MODE => modes > 0,
            AIRPLANE => airplane,
            _ => true,
        }).collect();
        let rows = (tile_ids.len() as i32 + columns - 1) / columns;
        let x = (size.0 - 8 - w).max(0);
        let y = 40;
        let h = 2 * p + 40 + g + 36 + g + rows * th + (rows - 1) * g + if error { 26 } else { 0 };
        let power = (x + w - p - 40, y + p, 40, 40);
        let gear = (power.0 - 40 - 8, y + p, 40, 40);
        let audio = (x + p, y + p + 40 + g, w - 2 * p, 36);
        let tw = ((w - 2 * p - (columns - 1) * g) / columns).max(1);
        let tiles = (0..tile_ids.len())
            .map(|i| {
                (
                    x + p + (i as i32 % columns) * (tw + g),
                    audio.1 + 36 + g + (i as i32 / columns) * (th + g),
                    tw,
                    th,
                )
            })
            .collect();
        Self {
            slider: style.slider,
            expand: None,
            avatar: None,
            audio_limit: 100,
            compact: false,
            mode_arrow: modes > 2,
            hidden_tiles: Vec::new(),
            tile_ids,
            brightness: None,
            microphone: None,
            output_menu: None,
            input_menu: None,
            devices: Vec::new(),
            page_buttons: None,
            device_header: None,
            bounds: (x, y, w, h),
            screenshot: None,
            lock: None,
            gear,
            power,
            power_rows: None,
            audio,
            tiles,
        }
    }
    pub fn arrange_header(&mut self, reserved: i32) {
        let (_, y, w, h) = self.gear;
        let step = self.power.0 - self.lock.unwrap_or(self.gear).0;
        let x = self.power.0 - step;
        let left = self.audio.0 + reserved;
        self.lock = (x - step >= left).then_some((x, y, w, h));
        self.gear.0 = if self.lock.is_some() { x - step } else { x };
        self.screenshot = (x - 2 * step >= left).then_some((x - 2 * step, y, w, h));
    }
    pub fn header_controls(&self) -> impl Iterator<Item = (usize, Rect, &'static str)> {
        [
            self.screenshot.map(|r| (SCREENSHOT, r, "camera-photo-symbolic")),
            Some((4, self.gear, "preferences-system-symbolic")),
            self.lock.map(|r| (LOCK, r, "system-lock-screen-symbolic")),
            Some((POWER, self.power, "system-shutdown-symbolic")),
        ].into_iter().flatten()
    }
    pub fn focus_controls(&self, avatar_action: bool, hardware_blocked: bool) -> Vec<(usize, Rect)> {
        let mut controls = Vec::new();
        controls.extend(self.avatar.filter(|_| avatar_action).map(|r| (AVATAR, r)));
        controls.extend(self.header_controls().map(|(id, r, _)| (id, r)));
        for (row, mute, slider, menu, menu_id) in [
            (Some(self.audio), 0, VOLUME_SLIDER, self.output_menu, OUTPUT_MENU),
            (self.microphone, MICROPHONE, MICROPHONE_SLIDER, self.input_menu, INPUT_MENU),
        ] {
            if let Some((x, y, w, h)) = row.filter(|r| r.3 > 0) {
                let icon = w.min(36);
                controls.push((mute, (x, y, icon, h)));
                controls.push((slider, (x + icon, y, w - icon, h)));
                controls.extend(menu.map(|r| (menu_id, r)));
            }
        }
        controls.extend(self.brightness.map(|r| (BRIGHTNESS, r)));
        for (&id, &(x, y, w, h)) in self.tile_ids.iter().zip(&self.tiles) {
            if id == AIRPLANE && hardware_blocked { continue; }
            if let Some(menu) = self.tile_menu(id) {
                let arrow = if self.compact { w } else { w.min(34) };
                if w > arrow { controls.push((id, (x, y, w - arrow, h))); }
                controls.push((menu, (x + w - arrow, y, arrow, h)));
            } else {
                controls.push((id, (x, y, w, h)));
            }
        }
        controls.extend(self.expand.map(|r| (EXPAND, r)));
        controls
    }

    /// Keep focus on the same tile when its split button or overflow representation changes.
    pub fn reconcile_focus(&self, current: usize, state: &Snapshot, avatar_action: bool, hardware_blocked: bool) -> usize {
        let controls = self.focus_controls(avatar_action, hardware_blocked);
        let available = |id| state.focus_enabled(id) && controls.iter().any(|(control, _)| *control == id);
        if available(current) {
            return current;
        }
        let tile = primary_tile(current);
        if available(tile) {
            return tile;
        }
        if let Some(menu) = self.tile_menu(tile).filter(|&id| available(id)) {
            return menu;
        }
        if self.hidden_tiles.contains(&tile) && state.focus_enabled(tile) && !(tile == AIRPLANE && hardware_blocked) {
            return MORE_TILES;
        }
        4 // Settings is present in every main-page header.
    }

    pub fn first_overflow_focus(&self, state: &Snapshot, hardware_blocked: bool) -> usize {
        self.hidden_tiles.iter().copied()
            .filter(|&id| id != AIRPLANE || !hardware_blocked)
            .map(|id| self.tile_menu(id).unwrap_or(id))
            .find(|&id| state.focus_enabled(id))
            .unwrap_or(4)
    }

    pub fn tile_menu(&self, id: usize) -> Option<usize> {
        match id {
            1 if !self.compact => Some(WIFI_MENU),
            BLUETOOTH if !self.compact => Some(BLUETOOTH_MENU),
            MODE if self.mode_arrow => Some(MODE_MENU),
            _ => None,
        }
    }
    fn slider_step(&self) -> i32 {
        self.tiles[0].1 - self.audio.1
    }

    pub fn bounds_with_sliders(&self, microphone: bool, brightness: bool) -> Rect {
        let (x, y, w, h) = self.bounds;
        (x, y, w, h + self.slider_step() * (i32::from(microphone) + i32::from(brightness)))
    }

    pub fn with_sliders(mut self, microphone: bool, brightness: bool) -> Self {
        let (x, y, w, h) = self.audio;
        let step = self.slider_step();
        let mut shift = 0;
        for (slot, enabled) in [
            (&mut self.microphone, microphone),
            (&mut self.brightness, brightness),
        ] {
            if enabled {
                shift += step;
                *slot = Some((x, y + shift, w, h));
            }
        }
        self.bounds.3 += shift;
        for tile in &mut self.tiles {
            tile.1 += shift;
        }
        self
    }
    pub fn compact(mut self, volume: bool, double: bool) -> Self {
        self.compact = true;
        let (x, y, w, h) = self.audio;
        let gap = self.tiles[0].1
            - self
                .brightness
                .or(self.microphone)
                .map_or(y + h, |r| r.1 + r.3);
        let shift = if volume { 0 } else { h + gap };
        if !volume {
            self.audio.3 = 0;
            for r in self.brightness.iter_mut().chain(self.microphone.iter_mut()) {
                r.1 -= shift;
            }
        }
        let top = self.tiles[0].1 - shift;
        let diameter = 48.min(w.max(1));
        let gap = 12;
        let per_row = ((w + gap) / (diameter + gap)).clamp(1, 6) as usize;
        let old_bottom = self.tiles.last().map_or(top, |r| r.1 + r.3);
        if !double && self.tile_ids.len() > per_row {
            self.hidden_tiles = self.tile_ids.split_off(per_row - 1);
            self.tile_ids.push(MORE_TILES);
            self.tiles.truncate(per_row);
        }
        let columns = per_row.min(self.tiles.len()) as i32;
        let left = x + (w - columns * diameter - (columns - 1) * gap) / 2;
        for (i, r) in self.tiles.iter_mut().enumerate() {
            *r = (left + (i % per_row) as i32 * (diameter + gap),
                top + (i / per_row) as i32 * (diameter + gap), diameter, diameter);
        }
        self.bounds.3 += self.tiles.last().map(|r| r.1 + r.3).unwrap_or(top) - old_bottom;
        self
    }
    pub fn device_menu(
        mut self,
        direction: Direction,
        size: (i32, i32),
        count: usize,
        selected: Option<usize>,
    ) -> Self {
        let slider = match direction {
            Direction::Output => Some(&mut self.audio),
            Direction::Input => self.microphone.as_mut(),
        };
        let Some(slider) = slider.filter(|r| r.3 > 0 && count > 1) else {
            return self;
        };
        let (x, y, w, h) = *slider;
        slider.2 -= 40;
        let arrow = Some((x + w - 36, y, 36, h));
        match direction {
            Direction::Output => self.output_menu = arrow,
            Direction::Input => self.input_menu = arrow,
        }
        if let Some(index) = selected {
            let row = 36;
            let available = size.1 - self.bounds.1 - self.bounds.3 - 8;
            let paged = available < (count as i32 + 1) * row;
            let capacity = if paged {
                ((available / row - 2).max(1) as usize).min(count)
            } else {
                count
            };
            let start = index.min(count - 1) / capacity * capacity;
            let top = y + h + 4;
            self.device_header = Some((x, top, w, row));
            self.devices = (start..count.min(start + capacity))
                .enumerate()
                .map(|(offset, i)| (i, (x, top + row * (offset as i32 + 1), w, row)))
                .collect();
            let mut extra = row * (1 + self.devices.len() as i32);
            if paged {
                self.page_buttons = Some([
                    (x, top + extra, w / 2, row),
                    (x + w / 2, top + extra, w - w / 2, row),
                ]);
                extra += row;
            }
            for rect in self.brightness.iter_mut().chain(self.microphone.iter_mut()) {
                if rect.1 > y {
                    rect.1 += extra;
                }
            }
            self.bounds.3 += extra;
            for tile in &mut self.tiles {
                tile.1 += extra;
            }
        }
        self
    }
    pub fn power_page(mut self, rows: usize, rtl: bool) -> Self {
        let (x, y, w, _) = self.bounds;
        let p = self.audio.0 - x;
        self.gear = (start_x(self.bounds, p, 40, rtl), y + p, 40, 40);
        let top = y + p + 56;
        self.power_rows = Some(
            (0..rows)
                .map(|i| (x + p, top + i as i32 * 42, w - 2 * p, 40))
                .collect(),
        );
        self.bounds.3 = top - y + (rows as i32 * 42).max(22) + p;
        self
    }
    pub fn hit(&self, px: i32, py: i32) -> Hit {
        let inside = |(x, y, w, h): Rect| (x..x + w).contains(&px) && (y..y + h).contains(&py);
        if !inside(self.bounds) {
            return Hit::Outside;
        }
        if let Some(rows) = &self.power_rows {
            if inside(self.gear) {
                return Hit::PowerBack;
            }
            return rows
                .iter()
                .position(|r| inside(*r))
                .map_or(Hit::Padding, Hit::PowerRow);
        }
        if self.expand.is_some_and(inside) {
            return Hit::Control(EXPAND);
        }
        if self.avatar.is_some_and(inside) {
            return Hit::Control(AVATAR);
        }
        if let Some((id, _, _)) = self.header_controls().find(|(_, rect, _)| inside(*rect)) {
            return Hit::Control(id);
        }
        if self.input_menu.is_some_and(inside) {
            return Hit::Control(INPUT_MENU);
        }
        if self.output_menu.is_some_and(inside) {
            return Hit::Control(OUTPUT_MENU);
        }
        for &(i, rect) in &self.devices {
            if inside(rect) {
                return Hit::Device(i);
            }
        }
        if let Some(buttons) = self.page_buttons {
            for (i, rect) in buttons.into_iter().enumerate() {
                if inside(rect) {
                    return Hit::Page(i == 1);
                }
            }
        }
        if let Some(rect) = self.microphone.filter(|rect| inside(*rect)) {
            return if px < rect.0 + 36 {
                Hit::Control(MICROPHONE)
            } else {
                Hit::MicVolume(self.slider.value(rect, px, self.audio_limit))
            };
        }
        if let Some(rect) = self.brightness.filter(|rect| inside(*rect)) {
            return if px < rect.0 + 36 {
                Hit::Padding
            } else {
                Hit::Brightness(self.slider.value(rect, px, 100))
            };
        }
        if inside(self.audio) {
            let x = self.audio.0;
            if px < x + 36 {
                return Hit::Control(0);
            }
            return Hit::Volume(self.slider.value(self.audio, px, self.audio_limit));
        }
        for (&id, &rect) in self.tile_ids.iter().zip(&self.tiles) {
            if inside(rect) {
                let menu = self.tile_menu(id).filter(|_| self.compact || px >= rect.0 + rect.2 - 34);
                return Hit::Control(menu.unwrap_or(id));
            }
        }
        Hit::Padding
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn custom_slider_uses_the_drawn_handle_travel_for_input() {
        let row = (12, 30, 300, 36);
        let style = SliderStyle { track_height: 16, handle_radius: 12 };
        let ((start, y, width, height), radius) = style.geometry(row);
        assert_eq!((start, y, width, height, radius), (60, 40, 238, 16, 12));
        let mut values = [style.value(row, start, 100), style.value(row, start + width, 100)];
        values.sort();
        assert_eq!(values, [0, 100]);
        assert_eq!(style.value(row, start + width / 2, 100), 50);
    }

    #[test]
    fn boosted_audio_targets_leave_brightness_at_one_hundred() {
        let mut layout =
            Layout::new((1024, 800), Style::default(), false, false, 0, false).with_sliders(true, true);
        layout.audio_limit = strata_shell::sound_preferences::BOOST_LIMIT;
        let right = |r: Rect| layout.hit(r.0 + r.2 - 10, r.1 + 10);
        assert!(matches!(right(layout.audio), Hit::Volume(153)));
        assert!(matches!(
            right(layout.microphone.unwrap()),
            Hit::MicVolume(153)
        ));
        assert!(matches!(
            right(layout.brightness.unwrap()),
            Hit::Brightness(100)
        ));
    }
    #[test]
    fn microphone_hit_targets_follow_compact_and_output_menu_layouts() {
        let size = (1024, 800);
        let base = || Layout::new(size, Style::default(), false, false, 0, false).with_sliders(true, true);
        for layout in [
            base().device_menu(Direction::Output, size, 3, Some(1)),
            base().compact(false, false),
        ] {
            let (x, y, w, h) = layout.microphone.unwrap();
            assert!(layout.devices.iter().all(|(_, row)| row.1 + row.3 <= y));
            assert!(layout.brightness.unwrap().1 >= y + h);
            assert!(matches!(layout.hit(x + 8, y + 1), Hit::Control(MICROPHONE)));
            assert!(matches!(layout.hit(x + w - 10, y + 1), Hit::MicVolume(100)));
        }
    }
    #[test]
    fn input_chooser_keeps_output_and_microphone_targets_separate() {
        let size = (1024, 800);
        let layout = Layout::new(size, Style::default(), false, false, 0, false)
            .with_sliders(true, true)
            .device_menu(Direction::Output, size, 2, None)
            .device_menu(Direction::Input, size, 3, Some(1));
        for (button, control) in [
            (layout.input_menu, INPUT_MENU),
            (layout.output_menu, OUTPUT_MENU),
        ] {
            let (x, y, _, _) = button.unwrap();
            assert!(matches!(layout.hit(x+1,y+1), Hit::Control(id) if id == control));
        }
        let (_, y, _, h) = layout.microphone.unwrap();
        assert!(
            layout
                .devices
                .iter()
                .all(|(_, r)| r.1 >= y + h && r.1 + r.3 <= layout.brightness.unwrap().1)
        );
        let (x, y, _, _) = layout.devices[1].1;
        assert!(matches!(layout.hit(x + 2, y + 2), Hit::Device(1)));
    }
    #[test]
    fn arrow_focus_follows_visible_full_and_compact_tile_controls() {
        use smithay::input::keyboard::keysyms::{KEY_Left, KEY_Right};
        let snapshot = Snapshot { wifi: Some(true), ..Default::default() };
        let layout = Layout::new((1280, 720), Style::default(), false, true, 0, false);
        let full = layout.focus_controls(false, false);
        assert_eq!(arrow_focus(&full, &snapshot, 1, KEY_Right), WIFI_MENU);
        assert_eq!(arrow_focus(&full, &snapshot, WIFI_MENU, KEY_Left), 1);
        let compact = layout.compact(false, false).focus_controls(false, false);
        assert_eq!(arrow_focus(&compact, &snapshot, 1, KEY_Right), NIGHT_LIGHT);
        assert_eq!(arrow_focus(&compact, &snapshot, 1, KEY_Left), 1);
    }

    #[test]
    fn dragging_across_split_controls_preserves_unavailable_and_overflow_slots() {
        let saved = [MODE, BLUETOOTH, 1, NIGHT_LIGHT, 3, DO_NOT_DISTURB];
        let visible = [MODE, 1, NIGHT_LIGHT, MORE_TILES];
        assert_eq!(reorder_tiles(&saved, &visible, WIFI_MENU, MODE_MENU).unwrap(),
            [1, BLUETOOTH, MODE, NIGHT_LIGHT, 3, DO_NOT_DISTURB, 2, AIRPLANE]);
        assert_eq!(reorder_tiles(&saved, &visible, MODE, MORE_TILES), None);
        assert_eq!(reorder_tiles(&saved, &visible, MODE, MODE_MENU), None);
        assert_eq!(reorder_tiles(&[], &TILE_ORDER, BLUETOOTH_MENU, WIFI_MENU).unwrap(),
            [BLUETOOTH, 1, MODE, NIGHT_LIGHT, 2, DO_NOT_DISTURB, AIRPLANE, 3]);
    }

    #[test]
    fn focus_tracks_split_buttons_hidden_tiles_and_reordered_overflow() {
        let state = Snapshot { wifi: Some(true), ..Default::default() };
        let mut layout = Layout::new((1280, 720), Style::default(), false, true, 3, true);
        layout.tile_ids = vec![1, 2, MODE, BLUETOOTH, NIGHT_LIGHT, AIRPLANE, 3, DO_NOT_DISTURB];
        let compact = layout.compact(false, false);
        let focus = |id| compact.reconcile_focus(id, &state, false, true);
        assert_eq!(focus(WIFI_MENU), 1);
        assert_eq!(focus(3), MORE_TILES);
        assert_eq!(focus(DO_NOT_DISTURB), MORE_TILES);
        assert_eq!(focus(AIRPLANE), 4);
        assert_eq!(focus(BLUETOOTH_MENU), 4);
        assert_eq!(focus(VOLUME_SLIDER), 4);
        assert_eq!(compact.first_overflow_focus(&state, true), 3);
        assert_eq!(compact.first_overflow_focus(&state, false), AIRPLANE);
    }

    #[test]
    fn compact_overflow_and_full_split_buttons_match_their_hit_targets() {
        let layout = || Layout::new((1280, 720), Style::default(), false, true, 3, true);
        let full = layout();
        for (id, menu) in [(1, WIFI_MENU), (BLUETOOTH, BLUETOOTH_MENU), (MODE, MODE_MENU)] {
            let i = full.tile_ids.iter().position(|n| *n == id).unwrap();
            let (x, y, w, h) = full.tiles[i];
            assert!(matches!(full.hit(x + 20, y + h / 2), Hit::Control(n) if n == id));
            assert!(matches!(full.hit(x + w - 12, y + h / 2), Hit::Control(n) if n == menu));
        }
        let small = layout().compact(true, false);
        assert_eq!(small.hidden_tiles.len(), 3);
        let &(x, y, w, h) = small.tiles.last().unwrap();
        assert_eq!((w, h), (48, 48));
        assert!(matches!(small.hit(x + w/2, y + h/2), Hit::Control(MORE_TILES)));
        let all = layout().compact(true, true);
        assert_eq!(all.tile_ids, full.tile_ids);
        assert!(all.tiles.last().unwrap().1 > all.tiles[0].1);
        assert!(all.hidden_tiles.is_empty());
    }

    #[test]
    fn compact_hidden_audio_reflows_brightness_and_keeps_tile_targets() {
        let layout = Layout::new((480, 640), Style::default(), false, true, 3, false)
            .with_sliders(false, true)
            .compact(false, true)
            .device_menu(Direction::Output, (480, 640), 2, None);
        assert_eq!(layout.audio.3, 0);
        assert_eq!(layout.brightness.unwrap().1, layout.audio.1);
        assert!(layout.output_menu.is_none());
        for (&id, &(x, y, w, h)) in layout.tile_ids.iter().zip(&layout.tiles) {
            assert_eq!(w, h);
            assert!(
                matches!(layout.hit(x+w/2,y+h/2),Hit::Control(action) if action==if id==MODE{MODE_MENU}else{id})
            );
        }
    }
    #[test]
    fn expanded_output_list_keeps_backlight_separate_from_device_rows_and_tiles() {
        let size = (1024, 640);
        let layout = Layout::new(size, Style::default(), false, false, 0, false)
            .with_sliders(false, true)
            .device_menu(Direction::Output, size, 3, Some(1));
        let (x, y, w, _) = layout.brightness.unwrap();
        assert!(layout.devices.iter().all(|(_, r)| r.1 + r.3 <= y));
        assert!(layout.tiles.iter().all(|r| y + 36 < r.1));
        assert!(matches!(layout.hit(x + 44, y + 17), Hit::Brightness(0)));
        assert!(matches!(
            layout.hit(x + w - 10, y + 17),
            Hit::Brightness(100)
        ));
    }

    #[test]
    fn output_pages_hit_the_correct_sink_and_keep_slider_separate() {
        let size = (1024, 640);
        let layout = Layout::new(size, Style::default(), false, false, 0, false).device_menu(
            Direction::Output,
            size,
            20,
            Some(16),
        );
        let (i, (x, y, _, _)) = layout.devices.iter().find(|(i, _)| *i == 16).unwrap();
        assert!(matches!(layout.hit(x+6,y+4),Hit::Device(n) if n == *i));
        let (x, y, _, _) = layout.output_menu.unwrap();
        assert!(matches!(
            layout.hit(x + 2, y + 2),
            Hit::Control(OUTPUT_MENU)
        ));
        assert!(layout.page_buttons.is_some());
        assert!(layout.bounds.1 + layout.bounds.3 <= size.1);
        assert!(
            Layout::new(size, Style::default(), false, false, 0, false)
                .device_menu(Direction::Output, size, 1, None)
                .output_menu
                .is_none()
        );
    }

    #[test]
    fn airplane_mode_has_a_hit_target_only_while_available() {
        let layout = |available| Layout::new((1024, 800), Style::default(), false, true, 3, available);
        assert!(!layout(false).tile_ids.contains(&AIRPLANE));
        for view in [layout(true), layout(true).compact(true, true)] {
            let index = view.tile_ids.iter().position(|id| *id == AIRPLANE).unwrap();
            let (x, y, w, h) = view.tiles[index];
            assert!(matches!(view.hit(x + w / 2, y + h / 2), Hit::Control(AIRPLANE)));
        }
    }

    #[test]
    fn bluetooth_occupies_the_second_tile_with_matching_pointer_target() {
        for width in [260, 1024] {
            let layout = Layout::new((width, 640), Style::default(), false, true, 0, false);
            let (x, y, w, h) = layout.tiles[1];
            assert!(matches!(
                layout.hit(x + w / 2, y + h / 2),
                Hit::Control(BLUETOOTH)
            ));
            assert_eq!(layout.tile_ids, [1, BLUETOOTH, NIGHT_LIGHT, 2, DO_NOT_DISTURB, 3]);
            assert!(
                !Layout::new((width, 640), Style::default(), false, false, 0, false)
                    .tile_ids
                    .contains(&BLUETOOTH)
            );
        }
    }
    #[test]
    fn power_mode_arrow_is_a_separate_target_only_for_three_profiles() {
        for count in [2, 3] {
            let layout = Layout::new((1024, 640), Style::default(), false, false, count, false);
            let (x, y, w, h) =
                layout.tiles[layout.tile_ids.iter().position(|id| *id == MODE).unwrap()];
            assert!(matches!(layout.hit(x + 12, y + h / 2), Hit::Control(MODE)));
            assert!(
                matches!(layout.hit(x+w-10,y+h/2),Hit::Control(id) if id==if count>2 {MODE_MENU} else {MODE})
            );
        }
    }
    #[test]
    fn header_actions_respect_status_space_and_visual_order() {
        for (width, expected) in [(1024, vec![SCREENSHOT, 4, LOCK, POWER]), (272, vec![4, POWER])] {
            let mut layout = Layout::new((width, 640), Style::default(), false, false, 0, false);
            layout.arrange_header(120);
            let mut ids = Vec::new();
            let mut left = layout.audio.0 + 120;
            for (id, (x, y, w, h), _) in layout.header_controls() {
                assert!(x >= left);
                assert!(matches!(layout.hit(x + w / 2, y + h / 2), Hit::Control(hit) if hit == id));
                ids.push(id);
                left = x + w;
            }
            assert_eq!(ids, expected);
        }
    }

    #[test]
    fn submenu_back_key_and_hit_target_follow_the_reading_direction() {
        use smithay::input::keyboard::keysyms::{KEY_Left, KEY_Right, KEY_Escape};
        for (rtl, back, forward) in [(false, KEY_Left, KEY_Right), (true, KEY_Right, KEY_Left)] {
            let menu = Layout::new((1024, 640), Style::default(), false, false, 0, false)
                .power_page(3, rtl);
            let (x, y, w, _) = menu.bounds;
            let margin = menu.audio.0 - x;
            let (back_x, other_x) = (x + margin + 20, x + w - margin - 20);
            let (back_x, other_x) = if rtl { (other_x, back_x) } else { (back_x, other_x) };
            assert!(matches!(menu.hit(back_x, y + margin + 20), Hit::PowerBack));
            assert!(matches!(menu.hit(other_x, y + margin + 20), Hit::Padding));
            assert!(submenu_back(back, rtl));
            assert!(submenu_back(KEY_Escape, rtl));
            assert!(!submenu_back(forward, rtl));
        }
    }

    #[test]
    fn avatar_and_expansion_are_clickable_on_the_main_page() {
        let mut layout = Layout::new((1024, 640), Style::default(), false, false, 0, false);
        let (x, y, _, _) = layout.bounds;
        layout.avatar = Some((x + 10, y + 10, 40, 40));
        layout.expand = Some((x + 56, y + 10, 40, 40));
        assert!(matches!(layout.hit(x + 30, y + 30), Hit::Control(AVATAR)));
        assert!(matches!(layout.hit(x + 76, y + 30), Hit::Control(EXPAND)));
        let menu = layout.power_page(3, false);
        assert!(matches!(
            menu.hit(menu.gear.0 + 20, menu.gear.1 + 20),
            Hit::PowerBack
        ));
    }

    #[test]
    fn wide_and_narrow_tiles_hit_the_rendered_controls() {
        for width in [260, 1024] {
            let layout = Layout::new((width, 640), Style::default(), false, false, 0, false);
            for (&id, &(x, y, w, h)) in layout.tile_ids.iter().zip(&layout.tiles) {
                assert!(matches!(layout.hit(x+w/2,y+h/2),Hit::Control(n) if n==id));
            }
            assert!(matches!(
                layout.hit(layout.gear.0 + 20, layout.gear.1 + 20),
                Hit::Control(4)
            ));
        }
    }
}
