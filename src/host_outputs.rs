//! Native output IPC for Sway and niri hosts. All requests are scoped to a connector.
use crate::vrr::Output;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};
const LIMIT: usize = 2 * 1024 * 1024;
#[derive(Clone, Copy)]
pub enum Host {
    Sway,
    Niri,
}
pub fn detected() -> Option<(Host, PathBuf)> {
    [("NIRI_SOCKET", Host::Niri), ("SWAYSOCK", Host::Sway)]
        .into_iter()
        .find_map(|(key, host)| {
            let path = PathBuf::from(std::env::var_os(key)?);
            path.is_absolute().then_some((host, path))
        })
}
fn request(
    path: &Path,
    host: Host,
    change: Option<(&str, bool)>,
) -> Result<Value, Box<dyn std::error::Error>> {
    let mut socket = UnixStream::connect(path)?;
    let timeout = Some(Duration::from_secs(2));
    socket.set_write_timeout(timeout)?;
    socket.set_read_timeout(timeout)?;
    match host {
        Host::Niri => {
            let request = match change {
                Some((output, on)) => {
                    json!({"Output":{"output":output,"action":{"Vrr":{"vrr":{"vrr":on,"on_demand":false}}}}})
                }
                None => json!("Outputs"),
            };
            serde_json::to_writer(&mut socket, &request)?;
            socket.write_all(b"\n")?;
            let mut response = Vec::new();
            BufReader::new(socket)
                .take(LIMIT as u64 + 1)
                .read_until(b'\n', &mut response)?;
            if response.len() > LIMIT {
                return Err("Output response too large".into());
            }
            let value: Value = serde_json::from_slice(&response)?;
            if let Some(message) = value.get("Err").and_then(Value::as_str) {
                return Err(message.to_owned().into());
            }
            let reply = value.get("Ok").ok_or("Invalid niri response")?;
            if change.is_some()
                && reply.get("OutputConfigChanged").and_then(Value::as_str) != Some("Applied")
            {
                return Err("The output is no longer connected".into());
            }
            Ok(reply.clone())
        }
        Host::Sway => {
            let (kind, command) = if let Some((connector, on)) = change {
                if connector.is_empty()
                    || !connector
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                {
                    return Err("Invalid output connector".into());
                }
                (
                    0u32,
                    format!(
                        "output {connector} adaptive_sync {}",
                        if on { "on" } else { "off" }
                    ),
                )
            } else {
                (3u32, String::new())
            };
            socket.write_all(b"i3-ipc")?;
            socket.write_all(&(command.len() as u32).to_ne_bytes())?;
            socket.write_all(&kind.to_ne_bytes())?;
            socket.write_all(command.as_bytes())?;
            let mut header = [0u8; 14];
            socket.read_exact(&mut header)?;
            let size = u32::from_ne_bytes(header[6..10].try_into()?) as usize;
            if &header[..6] != b"i3-ipc" || header[10..] != kind.to_ne_bytes() || size > LIMIT {
                return Err("Invalid Sway output response".into());
            }
            let mut reply = vec![0; size];
            socket.read_exact(&mut reply)?;
            let reply: Value = serde_json::from_slice(&reply)?;
            if change.is_some()
                && reply.pointer("/0/success").and_then(Value::as_bool) != Some(true)
            {
                return Err(reply
                    .pointer("/0/error")
                    .and_then(Value::as_str)
                    .unwrap_or("Output change failed")
                    .to_owned()
                    .into());
            }
            Ok(reply)
        }
    }
}
fn outputs(path: &Path, host: Host) -> Result<Vec<Output>, String> {
    let value = request(path, host, None).map_err(|e| e.to_string())?;
    let mut outputs = match host {
        Host::Niri => value
            .get("Outputs")
            .and_then(Value::as_object)
            .ok_or("Invalid output list")?
            .iter()
            .filter(|(_, v)| v["current_mode"].is_number())
            .map(|(id, v)| Output {
                connector: id.clone(),
                name: v["model"].as_str().unwrap_or(id).into(),
                variable: v["vrr_enabled"] == true,
                switchable: v["vrr_supported"] == true,
            })
            .collect::<Vec<_>>(),
        Host::Sway => value
            .as_array()
            .ok_or("Invalid output list")?
            .iter()
            .filter(|v| v["active"] == true)
            .filter_map(|v| {
                let id = v["name"].as_str()?;
                let status = v["adaptive_sync_status"].as_str();
                Some(Output {
                    connector: id.into(),
                    name: v["model"].as_str().unwrap_or(id).into(),
                    variable: status == Some("enabled"),
                    switchable: matches!(status, Some("enabled" | "disabled")),
                })
            })
            .collect(),
    };
    outputs.sort_by(|a, b| a.connector.cmp(&b.connector));
    Ok(outputs)
}
pub fn refresh(
    path: &Path,
    host: Host,
    change: Option<(String, bool)>,
) -> Result<Vec<Output>, String> {
    let before = outputs(path, host)?;
    let Some((name, on)) = change else {
        return Ok(before);
    };
    let current = before
        .iter()
        .find(|o| o.connector == name)
        .ok_or("Output disconnected")?;
    if current.variable == on {
        return Ok(before);
    }
    if !current.switchable {
        return Err("Adaptive sync unavailable on this output".into());
    }
    request(path, host, Some((&name, on))).map_err(|e| e.to_string())?;
    let after = outputs(path, host)?;
    if !after
        .iter()
        .any(|o| o.connector == name && o.variable == on)
    {
        return Err("The host did not apply adaptive sync".into());
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn niri_activation_targets_only_selected_output_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("niri.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for step in 0..3 {
                let (mut client, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&client).read_line(&mut line).unwrap();
                let packet: Value = serde_json::from_str(&line).unwrap();
                let reply = if step == 1 {
                    assert_eq!(
                        packet,
                        json!({"Output":{"output":"DP-1","action":{"Vrr":{"vrr":{"vrr":true,"on_demand":false}}}}})
                    );
                    json!({"Ok":{"OutputConfigChanged":"Applied"}})
                } else {
                    assert_eq!(packet, "Outputs");
                    json!({"Ok":{"Outputs":{"DP-1":{"current_mode":0,"model":"Panel","vrr_supported":true,"vrr_enabled":step==2},"HDMI-1":{"current_mode":null}}}})
                };
                writeln!(client, "{}", reply).unwrap();
            }
        });
        let readback = refresh(&path, Host::Niri, Some(("DP-1".into(), true))).unwrap();
        server.join().unwrap();
        assert_eq!(readback.len(), 1);
        assert!(readback[0].variable);
    }
    #[test]
    fn sway_reply_requires_driver_state_to_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sway.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for step in 0..3 {
                let (mut client, _) = listener.accept().unwrap();
                let mut header = [0; 14];
                client.read_exact(&mut header).unwrap();
                assert_eq!(&header[..6], b"i3-ipc");
                let size = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
                let mut payload = vec![0; size];
                client.read_exact(&mut payload).unwrap();
                let value = if step == 1 {
                    assert_eq!(payload, b"output DP-1 adaptive_sync on");
                    assert_eq!(&header[10..], &0u32.to_ne_bytes());
                    json!([{"success":true}])
                } else {
                    assert_eq!(&header[10..], &3u32.to_ne_bytes());
                    json!([{"name":"DP-1","model":"Panel","active":true,"adaptive_sync_status":"disabled"}])
                };
                let data = value.to_string();
                header[6..10].copy_from_slice(&(data.len() as u32).to_ne_bytes());
                client.write_all(&header).unwrap();
                client.write_all(data.as_bytes()).unwrap();
            }
        });
        assert!(
            refresh(&path, Host::Sway, Some(("DP-1".into(), true)))
                .unwrap_err()
                .contains("did not apply")
        );
        server.join().unwrap();
    }
}
