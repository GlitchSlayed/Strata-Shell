//! Driven by the lock-output measurement harness through the private locker socket.
mod client;
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut client = client::Client::new(wayland_client::Connection::connect_to_env()?)?;
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::var_os("STRATA_TEST_LOCK_EVENTS").ok_or("missing event log")?)?;
    writeln!(log, "ready")?;
    log.flush()?;
    let commands =
        File::open(std::env::var_os("STRATA_TEST_LOCK_COMMANDS").ok_or("missing command FIFO")?)?;
    for line in BufReader::new(commands).lines() {
        let command = line?;
        if command == "quit" {
            break;
        }
        client.command(&command)?;
        serde_json::to_writer(&mut log, &client.events)?;
        writeln!(log)?;
        log.flush()?;
    }
    Ok(())
}
