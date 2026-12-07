//! The native output reports accepted DRM state to Settings on its own Wayland session.
use serde::{Deserialize, Serialize};
use std::{env, ffi::OsStr, fs, io, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RefreshStatus {
    pub connectors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disconnected: Vec<String>,
    /// Number of additional independent output groups in the session.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub extended_groups: usize,
    pub supported: bool,
    /// Density-based recommendation, quantized to fractional-scale protocol units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_scale_120: Option<u32>,
    /// None means the selected controllers have different states or lack the property.
    pub enabled: Option<bool>,
    pub error: Option<String>,
}

/// Resolve relative and absolute WAYLAND_DISPLAY names to the same companion file.
pub fn status_path(socket: &OsStr) -> Option<PathBuf> {
    let mut path = PathBuf::from(socket);
    if path.is_relative() {
        path = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?).join(path);
    }
    path.as_mut_os_string().push(".strata-display.json");
    Some(path)
}

fn is_zero(count: &usize) -> bool { *count == 0 }

/// Preserve the original status filename for the primary monitor and mirror group.
pub fn group_path(primary: &std::path::Path, index: usize) -> PathBuf {
    let mut path = primary.to_path_buf();
    if index > 0 { path.as_mut_os_string().push(format!(".{index}")); }
    path
}

impl RefreshStatus {
    pub fn read(path: &std::path::Path) -> io::Result<Self> {
        Ok(serde_json::from_reader(fs::File::open(path)?)?)
    }

    pub fn publish(&self, path: &std::path::Path) -> io::Result<()> {
        let file =
            tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        serde_json::to_writer(&file, self)?;
        file.persist(path)?;
        Ok(())
    }
}

pub mod placement;
pub mod monitors;
pub mod mode;
pub mod scale;
