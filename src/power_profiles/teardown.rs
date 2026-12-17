//! Exercise subscription delivery and teardown on a private D-Bus only.
use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct PrivateBus(Child);

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn changed(watch: &Watch) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !watch.changed.replace(false) {
        assert!(
            Instant::now() < deadline,
            "profile signal was not dispatched"
        );
        watch.last_dispatch.set(None);
        watch.dispatch();
        std::thread::yield_now();
    }
}

#[test]
#[ignore = "requires dbus-daemon and a private test process for descriptor counting"]
fn private_profile_subscriptions_retire_with_their_context() {
    let mut bus = PrivateBus(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let connection = gio::DBusConnection::for_address_sync(
        address.trim(),
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
    .unwrap();
    connection.set_exit_on_close(false);
    let mut counts = Vec::new();
    for frame in 0..16 {
        let watch = Watch::start(connection.clone());
        assert!(watch.changed.replace(false));
        if frame == 0 {
            let owner = connection
                .call_sync(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "RequestName",
                    Some(&(NAME, 4u32).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    2000,
                    gio::Cancellable::NONE,
                )
                .unwrap();
            assert_eq!(owner.get::<(u32,)>(), Some((1,)));
            changed(&watch);
        }
        let payload = (NAME, Props::new(), vec!["ActiveProfile"]).to_variant();
        connection
            .emit_signal(
                None,
                PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                Some(&payload),
            )
            .unwrap();
        changed(&watch);
        let weak = Rc::downgrade(&watch);
        drop(watch);
        assert!(weak.upgrade().is_none());
        counts.push(std::fs::read_dir("/proc/self/fd").unwrap().count());
    }
    let stable = &counts[2..];
    eprintln!("  profile watcher descriptors: {counts:?}");
    assert!(
        stable.iter().max().unwrap() - stable.iter().min().unwrap() <= 2,
        "profile descriptors leaked: {counts:?}"
    );
}
