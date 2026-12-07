//! Native display mode identities and the bounded preview exchange with a single output worker.
use serde::{Deserialize, Serialize};
use std::{
    io,
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
}
impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} × {} at {:.2} Hz",
            self.width,
            self.height,
            f64::from(self.refresh_mhz) / 1000.
        )
    }
}
#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Command {
    Preview { current: Mode, requested: Mode },
    Keep,
    Revert,
}

pub fn control_path(status: &Path) -> PathBuf {
    let mut path = status.as_os_str().to_owned();
    path.push(".mode");
    path.into()
}
pub const PREVIEW_SECONDS: u64 = 20;

/// The source address identifies a preview owner. An abandoned preview expires in the compositor.
pub struct Preview {
    socket: UnixDatagram,
    _directory: tempfile::TempDir,
}
impl Preview {
    pub fn begin(status: &Path, current: Mode, requested: Mode) -> Result<Self, String> {
        let open = || -> io::Result<Self> {
            let dir = tempfile::Builder::new()
                .prefix(".sm")
                .tempdir_in(status.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            let socket = UnixDatagram::bind(dir.path().join("c"))?;
            socket.set_read_timeout(Some(Duration::from_secs(30)))?;
            socket.set_write_timeout(Some(Duration::from_secs(2)))?;
            socket.connect(control_path(status))?;
            Ok(Self {
                socket,
                _directory: dir,
            })
        };
        let owner = open().map_err(|e| e.to_string())?;
        owner.request(Command::Preview { current, requested })?;
        Ok(owner)
    }
    fn request(&self, command: Command) -> Result<(), String> {
        let mut response = [0; 2048];
        self.socket
            .send(&serde_json::to_vec(&command).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let n = self.socket.recv(&mut response).map_err(|e| e.to_string())?;
        serde_json::from_slice::<Result<(), String>>(&response[..n]).map_err(|e| e.to_string())?
    }
    pub fn finish(self, keep: bool) -> Result<(), String> {
        self.request(if keep { Command::Keep } else { Command::Revert })
    }
}
