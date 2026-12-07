//! Preserve the host's XDG search order and supply Strata's bundled theme last.
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};
pub fn user_data_dir() -> Option<PathBuf> {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
}

pub fn system_dirs() -> Vec<PathBuf> {
    let existing = env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| OsString::from("/usr/local/share:/usr/share"));
    env::split_paths(&existing)
        .filter(|p| p.is_absolute())
        .collect()
}

pub fn bundled_dir() -> Option<PathBuf> {
    let installed = env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.parent()?.join("share/strata-shell")));
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/share");
    installed
        .into_iter()
        .chain([source])
        .find(|dir| dir.join("icons/Yaru/index.theme").is_file())
}

pub fn dirs() -> Vec<PathBuf> {
    let mut dirs = system_dirs();
    if let Some(dir) = bundled_dir()
        && !dirs.contains(&dir)
    {
        dirs.push(dir);
    }
    dirs
}
