//! Discover the selected session's accessibility bus off the Wayland dispatch thread.
use super::{
    Message, Request,
    protocol::{Reference, reference},
    tree::{CACHE, ROOT},
};
use gio::{glib, prelude::*};
use smithay::reexports::calloop::channel::SyncSender;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const LAUNCHER: &str = "org.a11y.Bus";
const LAUNCHER_PATH: &str = "/org/a11y/bus";
const REGISTRY: &str = "org.a11y.atspi.Registry";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn connect(address: &str) -> Result<gio::DBusConnection> {
    let bus = gio::DBusConnection::for_address_sync(
        address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )?;
    bus.set_exit_on_close(false);
    Ok(bus)
}
fn call(
    bus: &gio::DBusConnection,
    dest: &str,
    path: &str,
    iface: &str,
    method: &str,
    args: Option<glib::Variant>,
) -> Result<glib::Variant> {
    Ok(bus.call_sync(
        Some(dest),
        path,
        iface,
        method,
        args.as_ref(),
        None,
        gio::DBusCallFlags::NONE,
        3000,
        gio::Cancellable::NONE,
    )?)
}

struct Connection {
    bus: gio::DBusConnection,
    filter: Option<gio::FilterId>,
    _registry: gio::SignalSubscription,
}
impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(filter) = self.filter.take() {
            self.bus.remove_filter(filter);
        }
        let _ = self.bus.close_sync(gio::Cancellable::NONE);
    }
}
fn attach(
    session: &gio::DBusConnection,
    send: &SyncSender<Message>,
    retry: Rc<Cell<bool>>,
    context: &glib::MainContext,
) -> Result<Connection> {
    let address = call(
        session,
        LAUNCHER,
        LAUNCHER_PATH,
        LAUNCHER,
        "GetAddress",
        None,
    )?
    .get::<(String,)>()
    .ok_or("invalid accessibility bus address")?
    .0;
    let bus = connect(&address)?;
    let name = bus
        .unique_name()
        .ok_or("accessibility bus supplied no application name")?;
    let tx = send.clone();
    let filter = bus.add_filter(move |bus, msg, incoming| {
        let path = msg.path().unwrap_or_default();
        if !incoming
            || msg.message_type() != gio::DBusMessageType::MethodCall
            || !(path == ROOT
                || path == CACHE
                || path.starts_with("/org/a11y/atspi/accessible/root/"))
        {
            return Some(msg.clone());
        }
        let request = Request {
            serial: msg.serial(),
            sender: msg.sender()?.to_string(),
            path: path.into(),
            interface: msg.interface().unwrap_or_default().into(),
            method: msg.member().unwrap_or_default().into(),
            args: msg.body().unwrap_or_else(|| ().to_variant()),
        };
        if tx.try_send(Message::Query(bus.clone(), request)).is_err() {
            let error = msg.new_method_error_literal(
                "org.freedesktop.DBus.Error.LimitsExceeded",
                "Shell accessibility queue is full",
            );
            let _ = bus.send_message(&error, gio::DBusSendMessageFlags::NONE);
        }
        None
    });
    let registry = bus.subscribe_to_signal(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        Some(REGISTRY),
        gio::DBusSignalFlags::NONE,
        move |signal| {
            if let Some((_, old, _)) = signal.parameters.get::<(String, String, String)>()
                && !old.is_empty()
            {
                retry.set(true);
            }
        },
    );
    let wake = context.clone();
    bus.connect_closed(move |_, _, _| wake.wakeup());
    let connection = Connection {
        bus: bus.clone(),
        filter: Some(filter),
        _registry: registry,
    };
    send.send(Message::Attach(bus.clone()))
        .map_err(|_| "shell closed")?;
    let result = call(
        &bus,
        REGISTRY,
        ROOT,
        "org.a11y.atspi.Socket",
        "Embed",
        Some((reference(&name, ROOT),).to_variant()),
    )
    .and_then(|v| {
        v.get::<(Reference,)>()
            .ok_or_else(|| "invalid desktop reference".into())
    });
    match result {
        Ok((desktop,)) => {
            send.send(Message::Embedded(bus, desktop))
                .map_err(|_| "shell closed")?;
            Ok(connection)
        }
        Err(e) => {
            let _ = send.send(Message::Detach(bus));
            Err(e)
        }
    }
}

pub struct Monitor {
    stop: Arc<AtomicBool>,
    context: glib::MainContext,
}
impl Monitor {
    pub fn start(address: Option<String>, send: SyncSender<Message>) -> std::io::Result<Self> {
        let context = glib::MainContext::new();
        let worker = context.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("strata-atspi".into())
            .spawn(move || {
                let run = worker.with_thread_default(|| -> Result<()> {
                    let address = match address {
                        Some(a) => a,
                        None => gio::dbus_address_get_for_bus_sync(
                            gio::BusType::Session,
                            gio::Cancellable::NONE,
                        )?
                        .into(),
                    };
                    let session = connect(&address)?;
                    let dirty = Rc::new(Cell::new(true));
                    let flag = dirty.clone();
                    let _props = session.subscribe_to_signal(
                        Some(LAUNCHER),
                        Some("org.freedesktop.DBus.Properties"),
                        Some("PropertiesChanged"),
                        Some(LAUNCHER_PATH),
                        Some("org.a11y.Status"),
                        gio::DBusSignalFlags::NONE,
                        move |_| flag.set(true),
                    );
                    let flag = dirty.clone();
                    let _owners = session.subscribe_to_signal(
                        Some("org.freedesktop.DBus"),
                        Some("org.freedesktop.DBus"),
                        Some("NameOwnerChanged"),
                        Some("/org/freedesktop/DBus"),
                        Some(LAUNCHER),
                        gio::DBusSignalFlags::NONE,
                        move |_| flag.set(true),
                    );
                    let reconnect = Rc::new(Cell::new(false));
                    let mut active: Option<Connection> = None;
                    let mut enabled = false;
                    let mut retry_after = None::<std::time::Instant>;
                    while !stopped.load(Ordering::Acquire) {
                        if dirty.replace(false) {
                            enabled = call(
                                &session,
                                LAUNCHER,
                                LAUNCHER_PATH,
                                "org.freedesktop.DBus.Properties",
                                "Get",
                                Some(("org.a11y.Status", "IsEnabled").to_variant()),
                            )
                            .ok()
                            .and_then(|v| v.get::<(glib::Variant,)>())
                            .and_then(|(v,)| v.get::<bool>())
                            .unwrap_or(false);
                        }
                        if (!enabled
                            || reconnect.replace(false)
                            || active.as_ref().is_some_and(|c| c.bus.is_closed()))
                            && let Some(c) = active.take()
                        {
                            let _ = send.send(Message::Detach(c.bus.clone()));
                        }
                        if !enabled {
                            retry_after = None;
                        }
                        if enabled
                            && active.is_none()
                            && retry_after
                                .is_none_or(|deadline| std::time::Instant::now() >= deadline)
                        {
                            match attach(&session, &send, reconnect.clone(), &worker) {
                                Ok(c) => {
                                    active = Some(c);
                                    retry_after = None;
                                }
                                Err(e) => {
                                    eprintln!("Strata accessibility registry: {e}");
                                    retry_after =
                                        Some(std::time::Instant::now() + Duration::from_secs(3));
                                }
                            }
                        }
                        if !stopped.load(Ordering::Acquire) {
                            let timer = retry_after.map(|deadline| {
                                let source = glib::timeout_source_new(
                                    deadline.saturating_duration_since(std::time::Instant::now()),
                                    None,
                                    glib::Priority::DEFAULT,
                                    || glib::ControlFlow::Break,
                                );
                                source.attach(Some(&worker));
                                source
                            });
                            worker.iteration(true);
                            if let Some(source) = timer {
                                source.destroy();
                            }
                        }
                    }
                    Ok(())
                });
                if let Ok(Err(e)) = run {
                    eprintln!("Strata accessibility bus: {e}");
                }
            })?;
        Ok(Self { context, stop })
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.context.wakeup();
    }
}
