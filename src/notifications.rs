//! Freedesktop desktop notifications for Strata's application bus.
use gio::{glib, prelude::*};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

use strata_shell::notification_preferences::{AppPolicy, BannerPolicies};

const BANNER_DURATION: Duration = Duration::from_secs(4);
const BANNER_LIMIT: usize = 3;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const XML: &str = r#"<node><interface name="org.freedesktop.Notifications">
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
<signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
</interface></node>"#;

#[derive(Clone, Copy, Default, PartialEq)]
enum BannerHover {
    #[default]
    New,
    AppearedUnderPointer,
    Outside,
    Inside,
    Leaving(Instant),
}

impl BannerHover {
    fn update(self, inside: bool, now: Instant) -> Self {
        match (self, inside) {
            (Self::New | Self::AppearedUnderPointer, true) => Self::AppearedUnderPointer,
            (_, true) => Self::Inside,
            (Self::Inside, false) => Self::Leaving(now + Duration::from_millis(200)),
            (Self::Leaving(until), false) if now < until => self,
            (_, false) => Self::Outside,
        }
    }

    fn holds(self) -> bool {
        matches!(self, Self::Inside | Self::Leaving(_))
    }
}

/// Changes when the presented notification content or its effective expansion changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BannerPaintKey {
    content_revision: u64,
    expanded: bool,
}

#[derive(Default)]
pub struct Banner {
    content_revision: u64,
    pub id: u32,
    pub pinned: bool,
    pub pin_order: u64,
    manual_pin: bool,
    hover: BannerHover,
    expanded_by_user: bool,
    visible: bool,
    queue_order: u64,
    requested_timeout: i32,
    transient: bool,
    pub source: String,
    policy: Option<AppPolicy>,
    sound: Option<crate::notification_sound::Sound>,
    app_name: String,
    received: Option<i64>,
    layout: RefCell<Option<BannerLayout>>,
    pub title: String,
    pub body: String,
    pub icon: String,
    sender: String,
    default_action: bool,
    resident: bool,
    buttons: Vec<(String, String)>,
    critical: bool,
    deadline: Option<Instant>,
}
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Clone)]
struct SavedPin {
    #[serde(default)]
    app_name: String,
    #[serde(default)]
    received: Option<i64>,
    #[serde(default)]
    pin_order: u64,
    #[serde(default)]
    manual_pin: bool,
    #[serde(default)]
    source: String,
    title: String,
    body: String,
    icon: String,
}
fn pins_path() -> std::path::PathBuf {
    let root = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| glib::home_dir().join(".local/state"));
    crate::config::state_directory(&root).join("pinned.json")
}
fn write_pins(pins: &[SavedPin]) -> std::io::Result<()> {
    let path = pins_path();
    if pins.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    }
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(tmp.as_file(), pins)?;
    tmp.persist(path)?;
    Ok(())
}
#[derive(Default)]
struct Inbox {
    items: VecDeque<Banner>,
    next: u32,
    queue_sequence: u64,
    active: Option<u32>,
    saved: Vec<SavedPin>,
    keep: bool,
    changed: bool,
    history_revision: u64,
}
impl Inbox {
    fn history_changed(&mut self) {
        self.history_revision = self.history_revision.wrapping_add(1);
        self.changed = true;
    }

    fn next_id(&mut self) -> u32 {
        loop {
            self.next = self.next.wrapping_add(1);
            if self.next != 0 && self.items.iter().all(|b| b.id != self.next) {
                return self.next;
            }
        }
    }

    fn pinned_order(&self) -> Vec<usize> {
        let mut order: Vec<_> = (0..self.items.len())
            .rev()
            .filter(|&i| self.items[i].pinned)
            .collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.items[i].pin_order));
        order
    }

    fn save_order(&mut self, order: &[usize]) {
        for (i, &index) in order.iter().enumerate() {
            self.items[index].pin_order = (order.len() - i) as u64;
        }
        self.history_changed();
    }

    fn toggle_pin(&mut self, id: u32) {
        let Some(index) = self.items.iter().position(|b| b.id == id && b.allowed()) else {
            return;
        };
        if self.items[index].pinned {
            let b = &mut self.items[index];
            b.pinned = false;
            b.manual_pin = false;
            b.pin_order = 0;
            self.history_changed();
            return;
        }
        let mut order = self.pinned_order();
        self.items[index].pinned = true;
        // Keep manually placed cards in their slots. Fill the other slots newest first.
        let mut next = index;
        for slot in &mut order {
            if !self.items[*slot].manual_pin {
                std::mem::swap(slot, &mut next);
            }
        }
        order.push(next);
        self.save_order(&order);
    }

    fn move_pin(&mut self, id: u32, target: u32) {
        let mut order = self.pinned_order();
        let position = |id| order.iter().position(|&index| self.items[index].id == id);
        let (Some(from), Some(to)) = (position(id), position(target)) else {
            return;
        };
        if from == to {
            return;
        }
        let index = order.remove(from);
        order.insert(to, index);
        self.items[index].manual_pin = true;
        self.save_order(&order);
    }

    fn source_closed(&mut self, id: u32) -> bool {
        let Some(index) = self
            .items
            .iter()
            .position(|b| b.id == id && !b.sender.is_empty())
        else {
            return false;
        };
        if self.keep && self.items[index].retain_pin() {
            // The sender's ID and actions end here. Retain a local, inert copy.
            let local_id = self.next_id();
            let b = &mut self.items[index];
            b.id = local_id;
            b.visible = false;
            b.deadline = None;
            b.default_action = false;
            b.buttons.clear();
            b.sender.clear();
        } else {
            self.items.remove(index);
        }
        self.history_changed();
        true
    }

    fn current_index(&self, quiet: bool) -> Option<usize> {
        if let Some(active) = self.active
            && let Some(index) = self.items.iter().position(|b| b.id == active && b.visible && b.allowed() && (!quiet || b.critical))
        {
            return Some(index);
        }
        self.items.iter().enumerate().filter(|(_, b)| b.visible && b.allowed() && (!quiet || b.critical))
            .min_by_key(|(_, b)| (!b.critical, b.queue_order))
            .map(|(index, _)| index)
    }

    fn enqueue(&mut self, mut banner: Banner, urgency: u8, previous: Option<&Banner>, show_banners: bool, now: Instant) {
        if let Some(old) = previous {
            banner.pinned = old.pinned;
            banner.pin_order = old.pin_order;
            banner.manual_pin = old.manual_pin;
            if old.visible && self.active == Some(old.id) {
                banner.hover = old.hover;
                banner.expanded_by_user = old.expanded_by_user;
            }
        }
        let previous_order = previous.filter(|old| old.visible).map(|old| old.queue_order);
        banner.critical = urgency == 2;
        banner.visible = banner.allowed() && urgency != 0 && (banner.critical || show_banners && (previous_order.is_some()
            || self.items.iter().filter(|b| b.visible).count() < BANNER_LIMIT));
        if banner.visible {
            banner.queue_order = previous_order.unwrap_or_else(|| {
                self.queue_sequence += 1;
                self.queue_sequence
            });
        } else if banner.transient && banner.requested_timeout < 0 {
            banner.deadline = Some(now + BANNER_DURATION);
        }
        self.history_changed();
        banner.content_revision = self.history_revision;
        if let Some(old) = previous
            && banner.body == old.body && banner.buttons.is_empty() == old.buttons.is_empty()
        {
            // The layout validates output size, font and expansion at its next use.
            banner.layout = RefCell::new(old.layout.take());
            if banner.title == old.title && banner.icon == old.icon
                && banner.buttons == old.buttons && banner.default_action == old.default_action
            {
                banner.content_revision = old.content_revision;
            }
        }
        self.items.push_back(banner);
    }

    fn hide_presentation(&mut self, id: u32, expire: impl FnOnce(u32)) {
        let Some(index) = self.items.iter().position(|banner| banner.id == id && banner.visible) else {
            return;
        };
        if self.items[index].transient {
            self.items.remove(index);
            self.history_changed();
            expire(id);
        } else {
            let banner = &mut self.items[index];
            banner.visible = false;
            if banner.requested_timeout <= 0 {
                banner.deadline = None;
            }
        }
        self.changed = true;
    }

    fn update_banners(
        &mut self,
        now: Instant,
        quiet: bool,
        focused: Option<u32>,
        can_present: bool,
        mut expire: impl FnMut(u32),
    ) -> bool {
        let before = self.items.len();
        let mut hidden = false;
        self.items.retain_mut(|b| {
            if b.visible && (!b.allowed() || quiet && !b.critical) {
                if b.transient {
                    expire(b.id);
                    return false;
                }
                b.visible = false;
                hidden = true;
            }
            if (!b.visible || (Some(b.id) != focused && !b.hover.holds())) && b.deadline.is_some_and(|d| d <= now) {
                if b.requested_timeout <= 0 && !b.transient {
                    b.visible = false;
                    b.deadline = None;
                    hidden = true;
                    return true;
                }
                expire(b.id);
                false
            } else {
                true
            }
        });
        // Start the shell's display timeout when the banner reaches the screen.
        // An explicit client expiry continues to run while its notification waits.
        self.active = self.current_index(quiet)
            .filter(|&index| can_present || Some(self.items[index].id) == self.active)
            .map(|index| {
                let banner = &mut self.items[index];
                let persistent_transient = banner.transient && banner.requested_timeout == 0;
                if !banner.critical && !persistent_transient && banner.deadline.is_none() {
                    banner.deadline = Some(now + BANNER_DURATION);
                }
                banner.id
            });
        if before != self.items.len() {
            self.history_changed();
        }
        std::mem::take(&mut self.changed) || hidden
    }
}
fn closed(bus: &gio::DBusConnection, id: u32, reason: u32) {
    let _ = bus.emit_signal(
        None,
        PATH,
        NAME,
        "NotificationClosed",
        Some(&(id, reason).to_variant()),
    );
}
/// Read-only items and their geometry invalidation key, captured together on the UI thread.
pub struct HistorySnapshot<'a> {
    pub items: std::cell::Ref<'a, VecDeque<Banner>>,
    pub revision: (u64, u64),
}

pub struct Service {
    inbox: Rc<RefCell<Inbox>>,
    player: Option<crate::notification_sound::Player>,
    policies: Rc<RefCell<BannerPolicies>>,
    context: glib::MainContext,
    bus: gio::DBusConnection,
}
impl Service {
    pub fn new(address: Option<&str>, keep: bool) -> Result<Self, Box<dyn std::error::Error>> {
        let context = glib::MainContext::new();
        let policies = Rc::new(RefCell::new(BannerPolicies::load()));
        let mut restored = Inbox {
            keep,
            ..Default::default()
        };
        if keep
            && let Ok(file) = std::fs::File::open(pins_path())
            && let Ok(pins) = serde_json::from_reader::<_, Vec<SavedPin>>(file)
        {
            for p in pins.into_iter().take(64) {
                restored.next += 1;
                restored.items.push_back(Banner {
                    id: restored.next,
                    pinned: true,
                    pin_order: p.pin_order,
                    manual_pin: p.manual_pin,
                    policy: policies.borrow_mut().resolve(&p.source, &p.app_name),
                    source: p.source.clone(),
                    app_name: p.app_name.clone(),
                    received: p.received,
                    title: p.title.clone(),
                    body: p.body.clone(),
                    icon: p.icon.clone(),
                    ..Default::default()
                });
                restored.saved.push(p);
            }
        }
        let player = crate::notification_sound::Player::new();
        let supports_sound = player.is_some();
        let inbox = Rc::new(RefCell::new(restored));
        let bus = context.with_thread_default(|| -> Result<_, Box<dyn std::error::Error>> {
            let address = match address {
                Some(a) => a.into(),
                None => gio::dbus_address_get_for_bus_sync(
                    gio::BusType::Session,
                    gio::Cancellable::NONE,
                )?,
            };
            let bus = gio::DBusConnection::for_address_sync(
                &address,
                gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                    | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
                None,
                gio::Cancellable::NONE,
            )?;
            bus.set_exit_on_close(false);
            let state = inbox.clone();
            let policies = policies.clone();
            let interface = gio::DBusNodeInfo::for_xml(XML)?
                .lookup_interface(NAME)
                .unwrap();
            bus.register_object(PATH, &interface)
                .method_call(move |bus, sender, _, _, method, args, reply| {
                    let mut state = state.borrow_mut();
                    match method {
                        "Notify" => {
                            let requested = args.child_get::<u32>(1);
                            let previous = state.items.iter()
                                .position(|b| b.id == requested && !b.sender.is_empty())
                                .and_then(|index| state.items.remove(index));
                            let id = previous.as_ref().map_or_else(|| state.next_id(), |old| old.id);
                            let hints = glib::VariantDict::new(Some(&args.child_value(6)));
                            let urgency = hints.lookup::<u8>("urgency").ok().flatten().unwrap_or(1);
                            let timeout = args.child_get::<i32>(7);
                            let now = Instant::now();
                            let field = |n, limit| {
                                args.child_value(n)
                                    .str()
                                    .unwrap_or_default()
                                    .chars()
                                    .take(limit)
                                    .collect::<String>()
                            };
                            let title = field(3, 512);
                            let icon = field(2, 512);
                            if state.items.len() >= 64 {
                                let n = state.items.iter().position(|b| !b.pinned).unwrap_or(0);
                                let evicted = state.items.remove(n).unwrap();
                                if !evicted.sender.is_empty() {
                                    closed(&bus, evicted.id, 4);
                                }
                            }
                            let mut buttons = Vec::new();
                            let mut default_action = false;
                            for pair in args.child_get::<Vec<String>>(5).chunks_exact(2) {
                                if pair[0] == "default" {
                                    default_action = true;
                                } else if !pair[0].is_empty() && buttons.len() < 3
                                    && !buttons.iter().any(|(key, _)| key == &pair[0]) {
                                    buttons.push((
                                        pair[0].clone(),
                                        pair[1].chars().take(128).collect(),
                                    ));
                                }
                            }
                            let app_name = field(0, 512);
                            let desktop_id = hints.lookup::<String>("desktop-entry").ok().flatten().filter(|s| !s.is_empty());
                            let source = previous.as_ref().map(|old| old.source.clone()).or(desktop_id).unwrap_or_else(|| app_name.clone());
                            let policy = policies.borrow_mut().resolve(&source, &app_name);
                            let show_banners = policy.as_ref().is_none_or(AppPolicy::show_banners);
                            state.enqueue(Banner {
                                sound: crate::notification_sound::Sound::from_hints(&hints),
                                policy,
                                source,
                                app_name,
                                received: Some(chrono::Utc::now().timestamp()),
                                requested_timeout: timeout,
                                transient: hints
                                    .lookup::<bool>("transient")
                                    .ok()
                                    .flatten()
                                    .unwrap_or(false),
                                sender: sender.unwrap_or_default().to_owned(),
                                resident: hints
                                    .lookup::<bool>("resident")
                                    .ok()
                                    .flatten()
                                    .unwrap_or(false),
                                buttons,
                                default_action,
                                id,
                                title: if title.trim().is_empty() {
                                    field(0, 512)
                                } else {
                                    title
                                },
                                body: field(4, 16384),
                                icon: if icon.is_empty() || icon.contains('/') {
                                    "preferences-system-notifications-symbolic".into()
                                } else {
                                    icon
                                },
                                deadline: (timeout > 0).then(|| now + Duration::from_millis(timeout as u64)),
                                ..Default::default()
                            }, urgency, previous.as_ref(), show_banners, now);
                            reply.return_value(Some(&(id,).to_variant()));
                        }
                        "CloseNotification" => {
                            let id = args.child_get::<u32>(0);
                            if state.source_closed(id) {
                                closed(&bus, id, 3);
                            }
                            reply.return_value(None);
                        }
                        "GetCapabilities" => {
                            let mut capabilities = vec!["body", "actions"];
                            if supports_sound { capabilities.push("sound"); }
                            reply.return_value(Some(&(capabilities,).to_variant()))
                        }
                        "GetServerInformation" => reply.return_value(Some(
                            &("Strata Shell", "Strata", env!("CARGO_PKG_VERSION"), "1.2")
                                .to_variant(),
                        )),
                        _ => reply.return_dbus_error(
                            "org.freedesktop.DBus.Error.UnknownMethod",
                            "Unknown method",
                        ),
                    }
                })
                .build()?;
            let result = bus.call_sync(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "RequestName",
                Some(&(NAME, 4u32).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                2000,
                gio::Cancellable::NONE,
            )?;
            if result.get::<(u32,)>() != Some((1,)) {
                return Err("another notification service owns this bus".into());
            }
            Ok(bus)
        })??;
        Ok(Self {
            bus,
            context,
            policies,
            player,
            inbox,
        })
    }
    pub fn has_pending_events(&self) -> bool {
        self.context.pending()
    }

    pub fn poll(&self, keep: bool, quiet: bool, focused: Option<u32>, can_present: bool, pointer_inside: impl Fn(&Banner) -> bool) -> bool {
        for _ in 0..32 {
            if !self.context.iteration(false) {
                break;
            }
        }
        let mut state = self.inbox.borrow_mut();
        state.changed |= self.policies.borrow().take_changed();
        let now = Instant::now();
        let current = state.current_index(quiet).filter(|_| can_present);
        let mut expansion_changed = false;
        for (index, banner) in state.items.iter_mut().enumerate() {
            let was_expanded = banner.expanded_by_user;
            if Some(index) == current {
                banner.hover = banner.hover.update(pointer_inside(banner), now);
                banner.expanded_by_user |= banner.hover.holds() || focused == Some(banner.id);
            } else {
                banner.hover = BannerHover::New;
                banner.expanded_by_user = false;
            }
            expansion_changed |= was_expanded != banner.expanded_by_user;
        }
        let changed = state.update_banners(now, quiet, focused, can_present, |id| {
            closed(&self.bus, id, 1)
        });
        if can_present && let Some(id) = state.active
            && let Some(banner) = state.items.iter_mut().find(|b| b.id == id)
            && let Some(sound) = banner.sound.take()
            && banner.policy.as_ref().is_none_or(AppPolicy::sound_enabled)
            && let Some(player) = &self.player
        {
            player.play(sound);
        }
        if state.keep != keep || keep && changed {
            let pins: Vec<_> = state
                .items
                .iter()
                .filter(|b| keep && b.retain_pin())
                .map(|b| SavedPin {
                    pin_order: b.pin_order,
                    manual_pin: b.manual_pin,
                    source: b.source.clone(),
                    app_name: b.app_name.clone(),
                    received: b.received,
                    title: b.title.clone(),
                    body: b.body.clone(),
                    icon: b.icon.clone(),
                })
                .collect();
            if pins != state.saved || state.keep != keep {
                match write_pins(&pins) {
                    Ok(()) => state.saved = pins,
                    Err(e) => eprintln!("Cannot save notification pins: {e}"),
                }
            }
            state.keep = keep;
        }
        changed || expansion_changed
    }
    pub fn current(&self, dnd: bool) -> Option<std::cell::Ref<'_, Banner>> {
        std::cell::Ref::filter_map(self.inbox.borrow(), |i| {
            i.current_index(dnd).map(|index| &i.items[index])
        })
        .ok()
    }
    /// Changes immediately when items, pin order or per-source visibility change.
    pub fn history_snapshot(&self) -> HistorySnapshot<'_> {
        let inbox = self.inbox.borrow();
        HistorySnapshot {
            revision: (inbox.history_revision, self.policies.borrow().revision()),
            items: std::cell::Ref::map(inbox, |state| &state.items),
        }
    }

    pub fn history(&self) -> std::cell::Ref<'_, VecDeque<Banner>> {
        std::cell::Ref::map(self.inbox.borrow(), |i| &i.items)
    }
    pub fn pin(&self, id: u32) {
        self.inbox.borrow_mut().toggle_pin(id);
    }
    pub fn move_pin(&self, id: u32, target: u32) {
        self.inbox.borrow_mut().move_pin(id, target);
    }
    pub fn clear_unpinned(&self) -> bool {
        let mut inbox = self.inbox.borrow_mut();
        let before = inbox.items.len();
        inbox.items.retain(|b| {
            if b.pinned || !b.allowed() {
                return true;
            }
            if !b.sender.is_empty() {
                closed(&self.bus, b.id, 2);
            }
            false
        });
        let removed = inbox.items.len() != before;
        if removed { inbox.history_changed(); }
        removed
    }
    pub fn hide_banner(&self, id: u32) {
        self.inbox.borrow_mut().hide_presentation(id, |id| closed(&self.bus, id, 1));
    }
    pub fn dismiss_banner(&self, id: u32) {
        let mut i = self.inbox.borrow_mut();
        if let Some(n) = i.items.iter().position(|b| b.id == id && b.allowed()) {
            if i.items[n].retain_pin() {
                i.items[n].visible = false;
            } else {
                let removed = i.items.remove(n).unwrap();
                i.history_changed();
                if !removed.sender.is_empty() {
                    closed(&self.bus, id, 2);
                }
            }
            i.changed = true;
        }
    }
    pub fn invoke(&self, id: u32, key: &str) {
        let mut state = self.inbox.borrow_mut();
        let Some(n) = state.items.iter().position(|b| b.id == id && b.allowed()) else {
            return;
        };
        let b = &state.items[n];
        if !(key == "default" && b.default_action) && !b.buttons.iter().any(|(k, _)| k == key) {
            return;
        }
        let _ = self.bus.emit_signal(
            Some(&b.sender),
            PATH,
            NAME,
            "ActionInvoked",
            Some(&(id, key).to_variant()),
        );
        if !b.resident && !b.pinned {
            state.items.remove(n);
            closed(&self.bus, id, 2);
            state.history_changed();
        }
    }
    pub fn click(&self, dnd: bool, size: (i32, i32), pos: (i32, i32), font: &mut crate::typography::Typography) {
        let i = self.inbox.borrow();
        if let Some(n) = i.current_index(dnd)
        {
            let b = &i.items[n];
            let layout = b.layout(size, font);
            let (x, y, w, _) = layout.rect;
            let buttons_top = layout.buttons_top;
            drop(layout);
            let action = if let Some(top) = buttons_top.filter(|&top| pos.1 >= top - 2) {
                let Some((index, _, _)) = b.button_layout(size).find(|(_, left, width)| {
                    pos.0 >= *left && pos.0 < left + width && (top..top + 28).contains(&pos.1)
                }) else {
                    return;
                };
                Some(b.buttons[index].0.as_str())
            } else if b.default_action && !(pos.0 >= x + w - 36 && pos.1 < y + 36) {
                Some("default")
            } else {
                None
            };
            if let Some(key) = action {
                let id = b.id;
                let key = key.to_string();
                drop(i);
                self.invoke(id, &key);
                return;
            }
            let id = b.id;
            drop(i);
            self.dismiss_banner(id);
        }
    }
}
/// Lay out a row of equally sized actions in reading order, keeping both edge insets equal.
pub fn action_cell(left: i32, width: i32, count: usize, index: usize, rtl: bool) -> (i32, i32) {
    let gap = 4;
    let space = (width - gap * (count as i32 - 1)).max(0);
    let start = space * index as i32 / count as i32;
    let end = space * (index + 1) as i32 / count as i32;
    let offset = start + gap * index as i32;
    let w = end - start;
    (left + if rtl { width - offset - w } else { offset }, w)
}

pub struct BannerLayout {
    size: (i32, i32),
    face: crate::typography::InterfaceFace,
    scale: f32,
    expanded: bool,
    pub rect: (i32, i32, i32, i32),
    pub body_top: i32,
    pub line_height: i32,
    pub lines: Vec<String>,
    pub buttons_top: Option<i32>,
}

impl Banner {
    pub fn semantics(&self, size: (i32, i32), font: &mut crate::typography::Typography,
        focus: Option<&crate::system_focus::BannerFocus>) -> crate::shell_ui::semantics::Node {
        use crate::shell_ui::semantics::{Node, Role};
        let layout = self.layout(size, font);
        let (x, y, w, h) = layout.rect;
        let focused = |key| focus.is_some_and(|f| f.id == self.id && f.key.as_deref() == key);
        let mut banner = Node::new(format!("banner-{}", self.id), Role::Notification, &self.title, layout.rect);
        banner.description = Some(self.body.clone());
        if self.default_action {
            let mut open = Node::new("default", Role::Button, &self.title, (x + 4, y + 4, w - 40, h.min(56)));
            open.focused = focused(Some("default"));
            banner.children.push(open);
        }
        let mut close = Node::new("close", Role::Button, "Dismiss", (x + w - 34, y + 2, 30, 30));
        close.focused = focused(None);
        banner.children.push(close);
        if let Some(top) = layout.buttons_top {
            for (key, label, left, width) in self.button_labels(size) {
                let mut action = Node::new(format!("action-{key}"), Role::Button, label, (left, top, width, 28));
                action.focused = focused(Some(key));
                banner.children.push(action);
            }
        }
        banner
    }
    fn expanded(&self) -> bool {
        self.expanded_by_user || self.critical || self.policy.as_ref().is_some_and(AppPolicy::force_expanded)
    }

    pub(crate) fn paint_key(&self) -> BannerPaintKey {
        BannerPaintKey { content_revision: self.content_revision, expanded: self.expanded() }
    }

    pub fn allowed(&self) -> bool { self.policy.as_ref().is_none_or(AppPolicy::enabled) }

    pub fn source_line(&self) -> String {
        let name = if self.app_name.is_empty() {
            self.source.as_str()
        } else {
            &self.app_name
        };
        let Some(stamp) = self.received else {
            return name.to_owned();
        };
        let age = crate::notification_time::label(chrono::Utc::now().timestamp().saturating_sub(stamp));
        if name.is_empty() {
            age
        } else {
            format!("{name}  ·  {age}")
        }
    }

    fn retain_pin(&self) -> bool {
        self.pinned && !self.transient
    }
    pub fn actions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.default_action
            .then_some(("default", "Open"))
            .into_iter()
            .chain(self.buttons.iter().map(|(k, l)| (k.as_str(), l.as_str())))
    }
    fn geometry(&self, size: (i32, i32)) -> (i32, i32, i32, bool) {
        let width = 336.min((size.0 - 16).max(1));
        let buttons = !self.buttons.is_empty() && size.1 >= 138 && width >= 100;
        (size.0 - width - 8, 40, width, buttons)
    }

    pub fn contains(&self, size: (i32, i32), point: (i32, i32), font: &mut crate::typography::Typography) -> bool {
        let (x, y, w, h) = self.layout(size, font).rect;
        point.0 >= x && point.0 < x + w && point.1 >= y && point.1 < y + h
    }

    pub fn layout(
        &self,
        size: (i32, i32),
        font: &mut crate::typography::Typography,
    ) -> std::cell::Ref<'_, BannerLayout> {
        let expanded = self.expanded();
        if self.layout.borrow().as_ref().is_none_or(|l| {
            l.size != size || l.face != font.face || l.scale != font.scale || l.expanded != expanded
        }) {
            let (x, y, w, buttons) = self.geometry(size);
            let controls = if buttons { 34 } else { 0 };
            let body_top = 32.max(9 + (20. * font.scale).ceil() as i32);
            let line_height = (18. * font.scale).ceil() as i32;
            let room = (size.1 - y - controls - body_top - 6).max(0);
            let limit = (room / line_height).min(if expanded { 6 } else { 1 }) as usize;
            let width = (w - 62).max(1);
            let lines = if self.body.is_empty() || limit == 0 || w < 100 {
                Vec::new()
            } else if expanded {
                font.wrap_preview(&self.body, 13., width, limit)
            } else {
                vec![font.fit(&self.body, 13., width)]
            };
            let content = 64.max(body_top + line_height * lines.len() as i32 + 14);
            let height = (content + controls).min((size.1 - y).max(0));
            self.layout.replace(Some(BannerLayout {
                size,
                face: font.face.clone(),
                scale: font.scale,
                expanded,
                rect: (x, y, w, height),
                body_top,
                line_height,
                lines,
                buttons_top: buttons.then_some(y + height - 36),
            }));
        }
        std::cell::Ref::map(self.layout.borrow(), |layout| layout.as_ref().unwrap())
    }

    fn button_layout(&self, size: (i32, i32)) -> impl Iterator<Item = (usize, i32, i32)> {
        let (x, _, w, buttons) = self.geometry(size);
        let count = if buttons { self.buttons.len() } else { 0 };
        (0..count).map(move |i| {
            let (left, width) = action_cell(x + 8, w - 16, count, i, crate::typography::right_to_left());
            (i, left, width)
        })
    }

    pub fn button_labels(&self, size: (i32, i32)) -> impl Iterator<Item = (&str, &str, i32, i32)> {
        self.button_layout(size).map(|(i, x, w)| {
            let (key, label) = &self.buttons[i];
            (key.as_str(), label.as_str(), x, w)
        })
    }

    // A missing key represents the close button, which is always the last stop.
    pub fn focus_keys(&self, size: (i32, i32)) -> impl Iterator<Item = Option<&str>> {
        self.default_action.then_some(Some("default")).into_iter()
            .chain(self.button_labels(size).map(|(key, _, _, _)| Some(key)))
            .chain(std::iter::once(None))
    }
}

#[cfg(test)]
mod quiet_tests {
    use super::*;

    #[test]
    fn hiding_the_banner_preserves_history_and_client_deadlines_and_expires_transients() {
        let now = Instant::now();
        let mut inbox = Inbox::default();
        for (id, timeout, transient) in [(1, -1, false), (2, 3000, false), (3, 0, true)] {
            inbox.enqueue(Banner { id, requested_timeout: timeout, transient, deadline: Some(now), ..Default::default() },
                1, None, true, now);
        }
        let mut expired = Vec::new();
        for id in 1..=3 {
            assert_eq!(inbox.current_index(false).map(|i| inbox.items[i].id), Some(id));
            inbox.hide_presentation(id, |id| expired.push(id));
        }
        assert!(inbox.current_index(false).is_none());
        assert_eq!(expired, [3]);
        inbox.update_banners(now, false, None, true, |id| expired.push(id));
        assert_eq!(expired, [3, 2]);
        assert_eq!(inbox.items.len(), 1);
        assert_eq!(inbox.items[0].id, 1);
    }

    #[test]
    fn paint_key_tracks_the_presented_delivery_and_its_expansion() {
        let now = Instant::now();
        let mut inbox = Inbox::default();
        let post = |inbox: &mut Inbox, id, urgency, previous: Option<&Banner>| {
            inbox.enqueue(Banner { id, ..Default::default() }, urgency, previous, true, now);
        };
        post(&mut inbox, 1, 1, None);
        let visible = |i: &Inbox| i.current_index(false).map(|n| i.items[n].paint_key());
        let first = visible(&inbox).unwrap();
        post(&mut inbox, 2, 0, None);
        inbox.toggle_pin(2);
        assert_eq!(visible(&inbox), Some(first));

        inbox.items[0].expanded_by_user = true;
        let expanded = visible(&inbox).unwrap();
        assert_ne!(expanded, first);
        let old = inbox.items.pop_front().unwrap();
        post(&mut inbox, 1, 1, Some(&old));
        let replacement = visible(&inbox).unwrap();
        // Delivery metadata can change independently of what the painter draws.
        assert_eq!(replacement, first);
        assert_ne!(replacement, expanded);
        let index = inbox.current_index(false).unwrap();
        let old = inbox.items.remove(index).unwrap();
        inbox.enqueue(Banner { id: 1, title: "Updated".into(), ..Default::default() }, 1, Some(&old), true, now);
        assert_ne!(visible(&inbox), Some(replacement));
        inbox.hide_presentation(1, |_| unreachable!());
        assert_eq!(visible(&inbox), None);
    }

    #[test]
    fn replacement_preserves_layout_but_updates_expiry_and_actions() {
        let now = Instant::now();
        let mut inbox = Inbox::default();
        let mut font = crate::typography::Typography::default();
        let make = |label: &str, deadline| Banner {
            id: 7,
            title: "Transfer".into(),
            body: "Working".into(),
            buttons: vec![("open".into(), label.into())],
            requested_timeout: 500,
            deadline: Some(deadline),
            ..Default::default()
        };
        inbox.enqueue(make("Open", now), 1, None, true, now);
        let first = inbox.items.pop_front().unwrap();
        drop(first.layout((800, 600), &mut font));
        let later = now + Duration::from_millis(500);
        inbox.enqueue(make("Open", later), 1, Some(&first), true, now);
        let second = inbox.items.pop_front().unwrap();
        assert_eq!(first.paint_key(), second.paint_key());
        assert_eq!(second.deadline, Some(later));
        assert!(second.layout.borrow().is_some());
        inbox.enqueue(make("Show", later), 1, Some(&second), true, now);
        let third = &inbox.items[0];
        assert_ne!(second.paint_key(), third.paint_key());
        assert_eq!(third.actions().collect::<Vec<_>>(), [("open", "Show")]);
        assert!(third.layout.borrow().is_some());
        let mut expired = Vec::new();
        inbox.update_banners(later, false, None, true, |id| expired.push(id));
        assert_eq!(expired, [7]);
    }

    #[test]
    fn replacing_an_active_banner_preserves_reading_state_and_restarts_its_timeout() {
        let now = Instant::now();
        let mut inbox = Inbox::default();
        let send = |inbox: &mut Inbox, previous: Option<&Banner>, time| {
            inbox.enqueue(Banner { id: 1, requested_timeout: -1, ..Default::default() }, 1, previous, true, time);
            inbox.update_banners(time, false, None, true, |_| unreachable!());
        };
        send(&mut inbox, None, now);
        let mut old = inbox.items.pop_back().unwrap();
        old.hover = BannerHover::Inside;
        old.expanded_by_user = true;
        let updated = now + Duration::from_secs(2);
        send(&mut inbox, Some(&old), updated);
        let current = &inbox.items[0];
        assert!(current.hover.holds() && current.expanded_by_user);
        assert_eq!(current.deadline, Some(updated + BANNER_DURATION));
        inbox.hide_presentation(1, |_| unreachable!());
        let hidden = inbox.items.pop_back().unwrap();
        send(&mut inbox, Some(&hidden), updated);
        assert!(!inbox.items[0].expanded_by_user && !inbox.items[0].hover.holds());
    }

    #[test]
    fn deliberate_hover_survives_expiry_until_the_pointer_leaves() {
        let start = Instant::now();
        let mut inbox = Inbox::default();
        inbox.enqueue(Banner { id: 1, deadline: Some(start), requested_timeout: 1, ..Default::default() },
            1, None, true, start);
        let hover = &mut inbox.items[0].hover;
        *hover = hover.update(true, start);
        assert!(!hover.holds());
        *hover = hover.update(false, start).update(true, start);
        assert!(hover.holds());
        inbox.update_banners(start, false, None, true, |_| panic!("hovered banner expired"));
        let hover = &mut inbox.items[0].hover;
        *hover = hover.update(false, start);
        assert!(hover.update(false, start + Duration::from_millis(199)).holds());
        *hover = hover.update(true, start + Duration::from_millis(199));
        let leave = start + Duration::from_secs(1);
        *hover = hover.update(false, leave).update(false, leave + Duration::from_millis(200));
        let mut expired = Vec::new();
        inbox.update_banners(leave + Duration::from_millis(200), false, None, true, |id| expired.push(id));
        assert_eq!(expired, vec![1]);
    }

    #[test]
    fn expanded_banners_fit_six_lines_and_keep_actions_below_the_body() {
        let mut font = crate::typography::Typography::default();
        let mut banner = Banner {
            body: (1..=8).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\n"),
            buttons: vec![("later".into(), "Later".into())],
            ..Default::default()
        };
        let compact = banner.layout((640, 480), &mut font);
        assert_eq!(compact.lines.len(), 1);
        assert_eq!(compact.buttons_top, Some(102));
        drop(compact);
        banner.critical = true;
        let wide = banner.layout((640, 480), &mut font);
        assert_eq!(wide.lines.len(), 6);
        assert_eq!(wide.lines.last().unwrap(), "Line 6…");
        assert_eq!(wide.buttons_top, Some(102 + 5 * 18));
        drop(wide);
        font.scale = 1.5;
        let short = banner.layout((300, 180), &mut font);
        assert!(short.lines.len() < 6);
        assert!(short.rect.1 + short.rect.3 <= 180);
        assert!(short.rect.1 + short.body_top + short.line_height * short.lines.len() as i32
            <= short.buttons_top.unwrap());
    }

    #[test]
    fn disabling_a_source_hides_critical_and_queued_messages_without_replaying_them() {
        let Some(schema) = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup("org.gnome.desktop.notifications.application", true)) else { return };
        let settings = gio::Settings::new_full(&schema, Some(&gio::memory_settings_backend_new()), Some("/test/notifications/"));
        let dirty = Rc::new(std::cell::Cell::new(false));
        let policy = AppPolicy::new(settings.clone(), dirty.clone());
        let now = Instant::now();
        let mut inbox = Inbox::default();
        for id in 1..=2 {
            inbox.enqueue(Banner { id, policy: Some(policy.clone()), ..Default::default() },
                2, None, true, now);
        }
        assert_eq!(inbox.current_index(false), Some(0));
        settings.set_boolean("enable", false).unwrap();
        assert!(dirty.replace(false));
        inbox.update_banners(now, false, None, true, |_| unreachable!());
        assert!(inbox.current_index(false).is_none());
        assert!(inbox.items.iter().all(|b| !b.allowed()));
        settings.set_boolean("enable", true).unwrap();
        assert!(dirty.get());
        assert_eq!(inbox.items.iter().filter(|b| b.allowed()).count(), 2);
        assert!(inbox.current_index(false).is_none());
    }

    #[test]
    fn history_revision_tracks_direct_actions_and_expiry_before_another_poll() {
        let mut inbox = Inbox::default();
        let now = Instant::now();
        for id in 1..=3 {
            let transient = id == 3;
            inbox.enqueue(Banner { id, sender: ":1.1".into(), transient, ..Default::default() }, 1, None, true, now);
        }
        let start = inbox.history_revision;
        inbox.toggle_pin(1);
        inbox.toggle_pin(2);
        inbox.move_pin(1, 2);
        assert_eq!(inbox.history_revision, start + 3);
        inbox.move_pin(1, 1);
        inbox.hide_presentation(2, |_| unreachable!());
        assert_eq!(inbox.history_revision, start + 3);
        inbox.hide_presentation(3, |id| assert_eq!(id, 3));
        assert_eq!(inbox.history_revision, start + 4);
        inbox.keep = true;
        assert!(inbox.source_closed(1));
        assert!(inbox.items.iter().all(|b| b.id != 1));
        let expired = inbox.items.back_mut().unwrap();
        expired.requested_timeout = 1;
        expired.deadline = Some(now);
        inbox.update_banners(now, false, None, true, |_| ());
        assert_eq!(inbox.history_revision, start + 6);
        inbox.update_banners(now, false, None, true, |_| ());
        assert_eq!(inbox.history_revision, start + 6);
    }

    #[test]
    fn banner_queue_preserves_order_and_times_each_presentation() {
        let mut inbox = Inbox::default();
        let start = Instant::now();
        let show = |inbox: &mut Inbox, secs| {
            inbox.update_banners(start + Duration::from_secs(secs), false, None, true, |_| panic!("unexpected expiry"));
            inbox.active
        };
        let send = |inbox: &mut Inbox, id, urgency| {
            inbox.enqueue(Banner { id, requested_timeout: -1, ..Default::default() }, urgency, None, true, start);
        };
        send(&mut inbox, 1, 1);
        assert_eq!(show(&mut inbox, 0), Some(1));
        for (id, urgency) in [(2, 1), (3, 1), (4, 1), (5, 0), (6, 2)] {
            send(&mut inbox, id, urgency);
        }
        let old = inbox.items.remove(1).unwrap();
        inbox.enqueue(Banner { id: 2, ..Default::default() }, 1, Some(&old), true, start);
        assert_eq!(show(&mut inbox, 3), Some(1));
        assert_eq!(show(&mut inbox, 4), Some(6));
        assert_eq!(show(&mut inbox, 40), Some(6));
        inbox.items.retain(|b| b.id != 6);
        inbox.update_banners(start + Duration::from_secs(40), false, None, false, |_| unreachable!());
        assert_eq!(inbox.active, None);
        assert_eq!(show(&mut inbox, 41), Some(2));
        assert_eq!(show(&mut inbox, 45), Some(3));
        assert_eq!(show(&mut inbox, 49), None);
        assert_eq!(inbox.items.len(), 5);
    }

    #[test]
    fn action_order_mirrors_and_short_banners_skip_hidden_buttons() {
        let banner = Banner {
            default_action: true,
            buttons: vec![("accept".into(), "Accept".into()), ("later".into(), "Remind me later".into())],
            ..Default::default()
        };
        assert_eq!(banner.focus_keys((640, 400)).collect::<Vec<_>>(),
            [Some("default"), Some("accept"), Some("later"), None]);
        assert_eq!(banner.focus_keys((640, 100)).collect::<Vec<_>>(), [Some("default"), None]);
        for count in 1..=4 {
            for i in 0..count {
                let (x, w) = action_cell(17, 301, count, i, false);
                let (rx, rw) = action_cell(17, 301, count, i, true);
                assert_eq!((rx, rw), (17 + 301 - (x - 17) - w, w));
                if i + 1 < count {
                    assert_eq!(action_cell(17, 301, count, i + 1, false).0 - x - w, 4);
                }
            }
        }
    }

    #[test]
    fn source_close_retires_actions_but_keeps_a_local_copy_when_requested() {
        let mut inbox = Inbox {
            next: 42,
            keep: true,
            ..Default::default()
        };
        inbox.items.push_back(Banner {
            id: 42,
            pinned: true,
            pin_order: 9,
            visible: true,
            title: "Invoice".into(),
            sender: ":1.5".into(),
            buttons: vec![("pay".into(), "Pay".into())],
            default_action: true,
            deadline: Some(Instant::now()),
            ..Default::default()
        });
        assert!(inbox.source_closed(42));
        let copy = &inbox.items[0];
        assert_ne!(copy.id, 42);
        assert!(copy.pinned && !copy.visible);
        assert_eq!((copy.pin_order, copy.title.as_str()), (9, "Invoice"));
        assert!(copy.deadline.is_none() && copy.sender.is_empty() && copy.actions().count() == 0);
        assert!(!inbox.source_closed(42));
        inbox.keep = false;
        let id = inbox.items[0].id;
        assert!(!inbox.source_closed(id));
        inbox.items.push_back(Banner {
            id: 50,
            sender: ":1.6".into(),
            pinned: true,
            ..Default::default()
        });
        assert!(inbox.source_closed(50));
        assert_eq!(inbox.items.len(), 1);
    }

    #[test]
    fn reordered_pin_keeps_its_position_when_other_cards_are_pinned() {
        let mut inbox = Inbox::default();
        inbox.items.extend((1..=5).map(|id| Banner {
            id,
            ..Default::default()
        }));
        let ids = |inbox: &Inbox| {
            inbox
                .pinned_order()
                .into_iter()
                .map(|i| inbox.items[i].id)
                .collect::<Vec<_>>()
        };
        for id in 1..=3 {
            inbox.toggle_pin(id);
        }
        inbox.move_pin(1, 2);
        assert_eq!(ids(&inbox), [3, 1, 2]);
        inbox.toggle_pin(4);
        assert_eq!(ids(&inbox), [4, 1, 3, 2]);
        inbox.move_pin(4, 2);
        inbox.toggle_pin(5);
        assert_eq!(ids(&inbox), [1, 5, 3, 4, 2]);
        inbox.toggle_pin(1);
        inbox.toggle_pin(1);
        assert_eq!(ids(&inbox), [1, 5, 4, 3, 2]);
        inbox.move_pin(42, 1);
        assert_eq!(ids(&inbox), [1, 5, 4, 3, 2]);
    }

    #[test]
    fn standalone_footer_only_takes_space_when_cards_are_hidden() {
        use crate::island::{Hit, Island};
        let island = Island::default();
        let mut font = crate::typography::Typography::default();
        let mut layout = |items: &VecDeque<Banner>, height| {
            island.layout(
                (0, 0, 360, 0),
                height,
                items,
                Default::default(),
                crate::config::NotificationLayout::Island,
                &mut font,
            )
        };
        let mut items = VecDeque::new();
        assert!(layout(&items, 150).is_none());
        items.push_back(Banner {
            id: 1,
            pinned: true,
            ..Default::default()
        });
        let one = layout(&items, 130).unwrap();
        assert_eq!(one.rect.3, 100);
        assert!(!one.controls().contains(&Hit::Clear));
        assert_eq!(one.hit(20, one.rect.1 + one.rect.3 - 2), Some(Hit::Padding));
        items.push_back(Banner {
            id: 2,
            pinned: true,
            ..Default::default()
        });
        let both = layout(&items, 202).unwrap();
        assert_eq!(both.rows.len(), 2);
        assert!(!both.controls().contains(&Hit::Toggle));
        let clipped = layout(&items, 190).unwrap();
        assert_eq!(clipped.rows.len(), 1);
        assert!(clipped.controls().contains(&Hit::Clear));
        assert!(clipped.controls().contains(&Hit::Toggle));
    }

    #[test]
    fn embedded_controls_follow_their_painted_side() {
        use crate::{
            config::NotificationLayout,
            island::{Hit, Island},
        };
        let items = VecDeque::from([
            Banner {
                id: 1,
                ..Default::default()
            },
            Banner {
                id: 2,
                ..Default::default()
            },
        ]);
        let mut font = crate::typography::Typography::default();
        let island = Island::default();
        for placement in [NotificationLayout::Merged, NotificationLayout::Island] {
            let layout = island
                .layout(
                    (0, 20, 360, 60),
                    400,
                    &items,
                    Default::default(),
                    placement,
                    &mut font,
                )
                .unwrap();
            let (_, y, _, height) = layout.rect;
            assert_eq!(y, if placement == NotificationLayout::Merged { 80 } else { 92 });
            let controls_y = if placement == NotificationLayout::Merged {
                y + 10
            } else {
                y + height - 32
            };
            assert_eq!(layout.hit(40, controls_y), Some(Hit::Clear));
            assert_eq!(layout.hit(280, controls_y), Some(Hit::Toggle));
            let (_, top, h) = layout.rows[0];
            assert_eq!(layout.hit(30, top + h / 2), Some(Hit::Detail(2)));
            assert_eq!(controls_y < top, placement == NotificationLayout::Merged);
        }
    }

    #[test]
    fn collapsed_stack_reserves_space_for_at_most_two_decorative_edges() {
        use crate::island::{Hit, Island};
        let mut items = VecDeque::new();
        let mut font = crate::typography::Typography::default();
        let island = Island::default();
        for (id, height) in [(1, 100), (2, 148), (3, 154), (4, 154)] {
            items.push_back(Banner {
                id,
                ..Default::default()
            });
            let layout = island
                .layout(
                    (0, 0, 360, 0),
                    300,
                    &items,
                    Default::default(),
                    crate::config::NotificationLayout::Island,
                    &mut font,
                )
                .unwrap();
            assert_eq!(layout.rect.3, height);
            let (_, top, h) = layout.rows[0];
            assert_eq!(layout.hit(180, top + h + 1), Some(Hit::Padding));
        }
        let tight = island
            .layout(
                (0, 0, 360, 0),
                162,
                &items,
                Default::default(),
                crate::config::NotificationLayout::Island,
                &mut font,
            )
            .unwrap();
        assert_eq!(tight.rect.3, 142);
        assert_eq!(tight.rows.len(), 1);
    }

    #[test]
    fn compact_island_shows_two_recently_pinned_cards_within_available_height() {
        let island = crate::island::Island::default();
        let mut items = VecDeque::from_iter((1..=4).map(|id| Banner {
            id,
            ..Default::default()
        }));
        let mut typeface = crate::typography::Typography::default();
        let mut rows = |items: &VecDeque<Banner>, height| {
            island
                .layout(
                    (0, 0, 360, 0),
                    height,
                    items,
                    Default::default(),
                    crate::config::NotificationLayout::Island,
                    &mut typeface,
                )
                .unwrap()
                .rows
                .iter()
                .map(|&(id, _, _)| id)
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&items, 300), [4]);
        for (i, order) in [(1, 1), (0, 3), (2, 2)] {
            items[i].pinned = true;
            items[i].pin_order = order;
        }
        assert_eq!(rows(&items, 300), [1, 3]);
        assert_eq!(rows(&items, 116), [1]);
        let cards = island
            .layout(
                (0, 0, 360, 0),
                300,
                &items,
                Default::default(),
                crate::config::NotificationLayout::Island,
                &mut typeface,
            )
            .unwrap();
        use crate::island::Hit;
        let (_, top, height) = cards.rows[0];
        assert_eq!(cards.rect.1, 12);
        assert_eq!(top - cards.rect.1, 12);
        assert_eq!(cards.rows[1].1 - top - height, 6);
        assert_eq!(cards.hit(4, top + 8), Some(Hit::Padding));
        assert_eq!(cards.hit(40, top + height + 1), Some(Hit::Padding));
        let footer = cards.rect.1 + cards.rect.3 - 20;
        assert_eq!(cards.hit(40, footer), Some(Hit::Clear));
        assert_eq!(cards.hit(280, footer), Some(Hit::Toggle));
    }

    #[test]
    fn transient_timeout_and_quiet_mode_retire_banners_once() {
        let now = Instant::now();
        let mut inbox = Inbox::default();
        for id in 1..=4 {
            inbox.items.push_back(Banner {
                id,
                visible: true,
                transient: id != 1,
                critical: id == 4,
                deadline: (id <= 2).then_some(now),
                pinned: id == 2,
                ..Default::default()
            });
        }
        assert!(!inbox.items[1].retain_pin());
        let mut expired = Vec::new();
        inbox.update_banners(now, false, Some(2), true, |id| expired.push(id));
        assert!(expired.is_empty());
        inbox.update_banners(now, false, None, true, |id| expired.push(id));
        assert_eq!(expired, [2]);
        inbox.update_banners(now, true, None, true, |id| expired.push(id));
        assert_eq!(expired, [2, 3]);
        assert_eq!(inbox.items.len(), 2);
        assert!(inbox.items[1].visible);
        assert!(!inbox.update_banners(now, true, None, true, |_| unreachable!()));
    }

    #[test]
    fn quiet_messages_remain_in_history_without_reappearing_as_banners() {
        let now = Instant::now();
        let mut inbox = Inbox::default();
        inbox.items.extend([
            Banner {
                id: 1,
                visible: true,
                ..Default::default()
            },
            Banner {
                id: 2,
                visible: true,
                critical: true,
                ..Default::default()
            },
            Banner {
                id: 3,
                visible: true,
                deadline: Some(now),
                requested_timeout: 1,
                ..Default::default()
            },
        ]);
        let mut expired = Vec::new();
        assert!(inbox.update_banners(now, true, Some(3), true, |id| expired.push(id)));
        assert_eq!(expired, [3]);
        assert_eq!(inbox.items.len(), 2);
        assert!(!inbox.update_banners(now, false, None, true, |_| unreachable!()));
        assert!(!inbox.items[0].visible && inbox.items[1].visible);
    }
}
