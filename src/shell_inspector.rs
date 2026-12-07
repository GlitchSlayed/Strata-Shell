//! Query-only developer socket. The dispatch thread captures current logical state.
//! A bounded worker serializes and writes replies so a slow reader cannot stall rendering.
use crate::{Smallvil, shell_ui::snapshot::Snapshot};
use smithay::reexports::calloop::EventLoop;
use smithay::wayland::socket::ListeningSocketSource;
use std::{error::Error, io::Write, os::unix::net::UnixStream, sync::mpsc, time::Duration};

pub fn start(
    events: &EventLoop<Smallvil>,
    display: &std::ffi::OsStr,
) -> Result<(), Box<dyn Error>> {
    let name = format!("{}-inspect", display.to_string_lossy());
    let socket = ListeningSocketSource::with_name(&name)?;
    let (send, receive) = mpsc::sync_channel::<(UnixStream, Snapshot)>(1);
    std::thread::Builder::new()
        .name("strata-inspector".into())
        .spawn(move || {
            for (stream, tree) in receive {
                if stream.set_nonblocking(false).is_ok()
                    && stream
                        .set_write_timeout(Some(Duration::from_millis(250)))
                        .is_ok()
                    && let Ok(bytes) = serde_json::to_vec(&tree)
                {
                    let _ = (&stream).write_all(&bytes);
                }
            }
        })?;
    events
        .handle()
        .insert_source(socket, move |stream, _, state| {
            if let Err(mpsc::TrySendError::Full((mut stream, _))) =
                send.try_send((stream, Snapshot::capture(state)))
                && stream.set_nonblocking(true).is_ok()
            {
                let _ = stream.write_all(br#"{"error":"busy"}"#);
            }
        })?;
    eprintln!("Strata inspector socket: {name}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::{
        output::{Mode, Output as Monitor, PhysicalProperties, Scale, Subpixel},
        reexports::wayland_server::Display,
    };
    use std::path::PathBuf;

    #[test]
    #[ignore = "requires a private XDG_RUNTIME_DIR and desktop service fixture"]
    fn live_socket_survives_disconnect_and_withholds_shell_state_while_locked() {
        let mut events = EventLoop::try_new().unwrap();
        let mut state = Smallvil::new(&mut events, Display::new().unwrap(), false, "inspect-test");
        let monitor = Monitor::new(
            "test".to_owned(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "test".into(),
                model: "test".into(),
                serial_number: "test".into(),
            },
        );
        monitor.change_current_state(
            Some(Mode {
                size: (1000, 700).into(),
                refresh: 60000,
            }),
            None,
            Some(Scale::Fractional(1.25)),
            Some((20, 30).into()),
        );
        state.space.map_output(&monitor, (20, 30));
        state.open_run_dialog();
        for ch in "private".chars() {
            state.command_key(ch as u32, Some(ch), 0);
        }
        let path = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
            .join(format!("{}-inspect", state.socket_name.to_string_lossy()));
        assert!(!path.exists());
        start(&events, &state.socket_name).unwrap();
        assert!(start(&events, &state.socket_name).is_err());
        drop(UnixStream::connect(&path).unwrap());
        events
            .dispatch(Duration::from_millis(200), &mut state)
            .unwrap();
        for locked in [false, true, false] {
            state.lock.active = locked;
            let tree = (0..8)
                .find_map(|_| {
                    let client = UnixStream::connect(&path).unwrap();
                    client
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    events
                        .dispatch(Duration::from_millis(200), &mut state)
                        .unwrap();
                    let tree: serde_json::Value = serde_json::from_reader(client).unwrap();
                    if tree["error"] == "busy" {
                        std::thread::sleep(Duration::from_millis(10));
                        None
                    } else {
                        Some(tree)
                    }
                })
                .expect("inspector writer should accept a new request after the peer disconnects");
            assert_eq!(tree["locked"], locked);
            let output = &tree["outputs"][0];
            assert_eq!(output["size"], serde_json::json!([800, 560]));
            assert_eq!(output["origin"], serde_json::json!([20, 30]));
            assert_eq!(output["surfaces"].as_array().unwrap().is_empty(), locked);
            if locked {
                assert!(!tree.to_string().contains("private"));
            } else {
                assert_eq!(output["surfaces"][0]["id"], "run-dialog");
                assert_eq!(output["surfaces"][0]["children"][0]["text"]["content"], "private");
            }
        }
        drop(state);
        drop(events);
        assert!(!path.exists());
    }
}
