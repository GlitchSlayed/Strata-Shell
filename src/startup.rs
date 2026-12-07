//! User-managed XDG autostart entries in the Strata session.
use gio::prelude::*;
use std::{
    io,
    path::{Path, PathBuf},
};

pub fn dir() -> PathBuf {
    gio::glib::user_config_dir().join("autostart")
}
pub fn entries() -> Vec<(PathBuf, gio::DesktopAppInfo)> {
    let mut entries: Vec<_> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension()? != "desktop" {
                return None;
            }
            let app = gio::DesktopAppInfo::from_filename(&path)?;
            if app.is_hidden()
                || (app.has_key("X-GNOME-Autostart-enabled")
                    && !app.boolean("X-GNOME-Autostart-enabled"))
            {
                return None;
            }
            Some((path, app))
        })
        .collect();
    entries.sort_by_key(|(_, app)| app.display_name().to_lowercase());
    entries
}
pub fn add(app: &gio::DesktopAppInfo) -> io::Result<()> {
    let source = app
        .filename()
        .ok_or_else(|| io::Error::other("Missing desktop file"))?;
    let id = app
        .id()
        .ok_or_else(|| io::Error::other("Missing application ID"))?;
    if Path::new(id.as_str()).file_name() != Some(std::ffi::OsStr::new(id.as_str())) {
        return Err(io::Error::other("Invalid desktop file name"));
    }
    std::fs::create_dir_all(dir())?;
    let dest = dir().join(id.as_str());
    let mut tmp = tempfile::NamedTempFile::new_in(dir())?;
    io::copy(&mut std::fs::File::open(source)?, &mut tmp)?;
    tmp.persist_noclobber(dest)?;
    Ok(())
}
