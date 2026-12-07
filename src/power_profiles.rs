//! GNOME 51's UPower power-profiles D-Bus API.
use gio::{glib::Variant, prelude::*};
use std::{
    cell::{Cell, OnceCell},
    collections::BTreeMap,
    rc::Rc,
};
const NAME: &str = "org.freedesktop.UPower.PowerProfiles";
const PATH: &str = "/org/freedesktop/UPower/PowerProfiles";
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    Performance,
    Balanced,
    PowerSaver,
}
impl Profile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::Balanced => "Balanced",
            Self::PowerSaver => "Power Saver",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Performance => "power-profile-performance-symbolic",
            Self::Balanced => "power-profile-balanced-symbolic",
            Self::PowerSaver => "power-profile-power-saver-symbolic",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Performance => "performance",
            Self::Balanced => "balanced",
            Self::PowerSaver => "power-saver",
        }
    }
    fn parse(id: &str) -> Option<Self> {
        [Self::Performance, Self::Balanced, Self::PowerSaver]
            .into_iter()
            .find(|p| p.id() == id)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Modes {
    pub supported: Vec<Profile>,
    pub active: Option<Profile>,
}
impl Modes {
    pub fn toggle(&self, last: Profile) -> Option<Profile> {
        if self.active != Some(Profile::Balanced) && self.supported.contains(&Profile::Balanced) {
            return Some(Profile::Balanced);
        }
        if last != Profile::Balanced && self.supported.contains(&last) {
            return Some(last);
        }
        self.supported
            .iter()
            .copied()
            .rev()
            .find(|p| *p != Profile::Balanced)
    }
}
fn call(method: &str, args: Variant, flags: gio::DBusCallFlags) -> Result<Variant, String> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    bus.call_sync(
        Some(NAME),
        PATH,
        "org.freedesktop.DBus.Properties",
        method,
        Some(&args),
        None,
        flags,
        3000,
        gio::Cancellable::NONE,
    )
    .map_err(|mut e| {
        gio::DBusError::strip_remote_error(&mut e);
        e.message().to_string()
    })
}
type Props = BTreeMap<String, Variant>;
/// Signals are coalesced until the system worker can accept a profile read.
#[derive(Default)]
pub struct Watch {
    pub changed: Cell<bool>,
    context: gio::glib::MainContext,
    last_dispatch: Cell<Option<std::time::Instant>>,
    subscriptions: OnceCell<[gio::SignalSubscription; 2]>,
}

impl Watch {
    pub fn dispatch(&self) {
        if self
            .last_dispatch
            .get()
            .is_some_and(|last| last.elapsed() < std::time::Duration::from_millis(100))
        {
            return;
        }
        self.last_dispatch.set(Some(std::time::Instant::now()));
        self.context
            .with_thread_default(|| {
                for _ in 0..8 {
                    if !self.context.iteration(false) {
                        break;
                    }
                }
            })
            .expect("profile context belongs to this thread");
    }

    pub fn start() -> Rc<Self> {
        let watch = Rc::new(Self {
            context: gio::glib::MainContext::new(),
            ..Default::default()
        });
        let weak = Rc::downgrade(&watch);
        watch
            .context
            .with_thread_default(|| {
                gio::bus_get(
                    gio::BusType::System,
                    gio::Cancellable::NONE,
                    move |connection| {
                        let (Ok(bus), Some(watch)) = (connection, weak.upgrade()) else {
                            return;
                        };
                        let props = bus.subscribe_to_signal(
                            Some(NAME),
                            Some("org.freedesktop.DBus.Properties"),
                            Some("PropertiesChanged"),
                            Some(PATH),
                            Some(NAME),
                            gio::DBusSignalFlags::NONE,
                            {
                                let weak = weak.clone();
                                move |signal| {
                                    if let Some((_, changed, invalidated)) =
                                        signal.parameters.get::<(String, Props, Vec<String>)>()
                                        && ["ActiveProfile", "Profiles"].iter().any(|&key| {
                                            changed.contains_key(key)
                                                || invalidated.iter().any(|name| name == key)
                                        })
                                        && let Some(watch) = weak.upgrade()
                                    {
                                        watch.changed.set(true);
                                    }
                                }
                            },
                        );
                        let owner = bus.subscribe_to_signal(
                            Some("org.freedesktop.DBus"),
                            Some("org.freedesktop.DBus"),
                            Some("NameOwnerChanged"),
                            Some("/org/freedesktop/DBus"),
                            Some(NAME),
                            gio::DBusSignalFlags::NONE,
                            move |_| {
                                if let Some(watch) = weak.upgrade() {
                                    watch.changed.set(true);
                                }
                            },
                        );
                        let _ = watch.subscriptions.set([props, owner]);
                        watch.changed.set(true);
                    },
                )
            })
            .expect("new profile context must be available");
        watch
    }
}

pub fn read() -> Option<Modes> {
    let reply = call(
        "GetAll",
        (NAME,).to_variant(),
        gio::DBusCallFlags::NO_AUTO_START,
    )
    .ok()?;
    let (props,) = reply.get::<(Props,)>()?;
    let active = Profile::parse(props.get("ActiveProfile")?.str()?);
    let mut supported = Vec::new();
    for entry in props
        .get("Profiles")?
        .get::<Vec<Props>>()?
        .into_iter()
        .rev()
    {
        if let Some(profile) = entry
            .get("Profile")
            .and_then(Variant::str)
            .and_then(Profile::parse)
        {
            if !supported.contains(&profile) {
                supported.push(profile);
            }
        }
    }
    Some(Modes { supported, active })
}
pub fn set(profile: Profile) -> Result<(), String> {
    call(
        "Set",
        (NAME, "ActiveProfile", profile.id().to_variant()).to_variant(),
        gio::DBusCallFlags::NO_AUTO_START,
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toggle_falls_back_to_an_advertised_profile() {
        let modes = Modes {
            active: Some(Profile::Balanced),
            supported: vec![Profile::Balanced, Profile::PowerSaver],
        };
        assert_eq!(
            modes.toggle(Profile::Performance),
            Some(Profile::PowerSaver)
        );
        assert_eq!(
            Modes {
                active: Some(Profile::PowerSaver),
                ..modes
            }
            .toggle(Profile::PowerSaver),
            Some(Profile::Balanced)
        );
    }
}
