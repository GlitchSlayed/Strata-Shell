//! A nested app bus lets the real portal broker select Strata's Settings backend
//! without replacing the outer desktop's settings or its bus name.
use gio::prelude::*;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};
use std::{
    os::unix::process::CommandExt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tempfile::TempDir;

fn warm_portal(address: &str) -> Result<(), gio::glib::Error> {
    let bus = gio::DBusConnection::for_address_sync(
        address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )?;
    bus.call_sync(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
        "ReadAll",
        Some(&(vec!["org.gnome.desktop.interface"],).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        20000,
        gio::Cancellable::NONE,
    )?;
    Ok(())
}
/// Launch the desktop entry in the client helper so service activation never
/// blocks the compositor. Keep the connection alive until the app replies.
pub fn run_desktop_entry(id: &str, action: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let info = gio::DesktopAppInfo::new(id).ok_or("desktop entry is unavailable")?;
    if action.is_some_and(|action| !info.list_actions().iter().any(|declared| declared == action)) {
        return Err("desktop entry does not declare this action".into());
    }
    let bus_name = id.strip_suffix(".desktop").unwrap_or("");
    if !info.boolean("DBusActivatable") || !gio::Application::id_is_valid(bus_name)
        || (action.is_none() && env::var_os("XDG_ACTIVATION_TOKEN").is_none()) {
        match action {
            Some(action) => info.launch_action(action, gio::AppLaunchContext::NONE),
            None => gio::glib::MainContext::default().block_on(info.launch_uris_future(&[], gio::AppLaunchContext::NONE))?,
        }
        return Ok(());
    }

    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let path = format!("/{}", bus_name.replace('.', "/").replace('-', "_"));
    let mut platform_data = std::collections::HashMap::new();
    for (env_name, key) in [("XDG_ACTIVATION_TOKEN", "activation-token"), ("DESKTOP_STARTUP_ID", "desktop-startup-id")] {
        if let Ok(value) = env::var(env_name) {
            platform_data.insert(key, value.to_variant());
        }
    }
    let (method, args) = match action {
        Some(action) => ("ActivateAction", (action, Vec::<gio::glib::Variant>::new(), platform_data).to_variant()),
        None => ("Activate", (platform_data,).to_variant()),
    };
    bus.call_sync(Some(bus_name), &path, "org.freedesktop.Application", method,
        Some(&args), None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE)?;
    Ok(())
}

pub fn start_client() -> io::Result<()> {
    let mut args = env::args_os().skip(2);
    let executable = args
        .next()
        .ok_or_else(|| io::Error::other("missing client executable"))?;
    if let Ok(address) = env::var("DBUS_SESSION_BUS_ADDRESS") {
        if let Err(e) = warm_portal(&address) {
            eprintln!("Strata appearance portal: {e}");
        }
    }
    Err(Command::new(executable).args(args).exec())
}
pub struct Session {
    font_config: PathBuf,
    data_dirs: OsString,
    bus: Child,
    _dir: TempDir,
    address: String,
    ready: Arc<AtomicBool>,
}
fn executable(path: &Path) -> bool {
    path.is_file()
        && path
            .metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}
fn broker() -> io::Result<PathBuf> {
    let options = env::var_os("STRATA_PORTAL_EXECUTABLE")
        .or_else(|| env::var_os("AURORA_PORTAL_EXECUTABLE"))
        .map(PathBuf::from)
        .into_iter()
        .chain(
            [
                "/usr/libexec/xdg-desktop-portal",
                "/usr/lib/xdg-desktop-portal",
                "/usr/lib/xdg-desktop-portal/xdg-desktop-portal",
            ]
            .map(PathBuf::from),
        )
        .chain(
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .map(|p| p.join("xdg-desktop-portal"))
                .collect::<Vec<_>>(),
        );
    options.into_iter().find(|p| executable(p)).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "install xdg-desktop-portal for native app theme synchronization",
        )
    })
}
fn service(dir: &Path, name: &str, program: &Path, args: &str) -> io::Result<()> {
    let exec = program
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 executable path"))?;
    if exec.contains(['\n', '\r']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid executable path",
        ));
    }
    let exec = gio::glib::shell_quote(exec);
    fs::write(
        dir.join(format!("{name}.service")),
        format!(
            "[D-BUS Service]\nName={name}\nExec={} {args}\n",
            exec.to_string_lossy()
        ),
    )
}
impl Session {
    pub fn start(socket: &OsStr) -> io::Result<Self> {
        let portal = broker().ok();
        let runtime = env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing XDG_RUNTIME_DIR"))?;
        let dir = tempfile::Builder::new()
            .prefix("strata-apps-")
            .tempdir_in(&runtime)?;
        let font_dir = dir.path().join("fonts");
        fs::create_dir(&font_dir)?;
        for (name, bytes) in crate::fonts::FACES.iter().chain(crate::fonts::APP_FACES) {
            fs::write(font_dir.join(name), bytes)?;
        }
        let base = env::var_os("FONTCONFIG_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("fonts.conf"));
        let search = env::var_os("FONTCONFIG_PATH").unwrap_or_default();
        let inherited = if base.is_absolute() {
            base
        } else {
            env::split_paths(&search)
                .filter(|p| !p.as_os_str().is_empty())
                .map(|dir| dir.join(&base))
                .find(|path| path.is_file())
                .unwrap_or_else(|| Path::new("/etc/fonts").join(&base))
        };
        let aliases = dir.path().join("font-aliases.conf");
        let font_config = dir.path().join("fonts.conf");
        fs::write(
            &font_config,
            format!(
                "<fontconfig><include ignore_missing=\"yes\">{}</include><include>{}</include><dir>{}</dir></fontconfig>",
                gio::glib::markup_escape_text(&aliases.to_string_lossy()),
                gio::glib::markup_escape_text(&inherited.to_string_lossy()),
                gio::glib::markup_escape_text(&font_dir.to_string_lossy())
            ),
        )?;
        let data = dir.path().join("share");
        let services = data.join("dbus-1/services");
        let descriptors = data.join("xdg-desktop-portal");
        fs::create_dir_all(&services)?;
        fs::create_dir_all(descriptors.join("portals"))?;
        fs::write(
            descriptors.join("portals/strata.portal"),
            include_bytes!("../data/xdg-desktop-portal/portals/strata.portal"),
        )?;
        fs::write(
            descriptors.join("strata-portals.conf"),
            include_bytes!("../data/xdg-desktop-portal/strata-portals.conf"),
        )?;
        service(
            &services,
            "org.freedesktop.impl.portal.desktop.strata",
            &env::current_exe()?,
            "--appearance-portal",
        )?;
        if let Some(portal) = &portal {
            service(&services, "org.freedesktop.portal.Desktop", portal, "")?;
        } else {
            service(
                &services,
                "org.freedesktop.portal.Desktop",
                &env::current_exe()?,
                "--session-settings-portal",
            )?;
        }
        let dirs = env::join_paths(std::iter::once(data).chain(crate::session_data::dirs()))
            .map_err(io::Error::other)?;
        let mut daemon = Command::new("dbus-daemon");
        daemon
            .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
            .env("STRATA_SESSION_FONT_ALIASES", &aliases)
            .env("FONTCONFIG_FILE", &font_config)
            .env("XDG_DATA_DIRS", &dirs)
            .env("XDG_CURRENT_DESKTOP", "Strata:GNOME")
            .env("WAYLAND_DISPLAY", socket)
            .env_remove("AT_SPI_BUS_ADDRESS")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DISPLAY")
            .stdout(Stdio::piped());
        let parent = std::process::id();
        // SAFETY: prctl/getppid are raw Linux syscalls and no allocation occurs on the success path.
        unsafe {
            daemon.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let bus = daemon.spawn()?;
        let env_path = dir.path().join("environment");
        let mut session = Self {
            bus,
            font_config,
            data_dirs: dirs,
            _dir: dir,
            address: String::new(),
            ready: Arc::new(AtomicBool::new(false)),
        };
        BufReader::new(session.bus.stdout.take().unwrap()).read_line(&mut session.address)?;
        session.address.truncate(session.address.trim_end().len());
        if session.address.is_empty() {
            return Err(io::Error::other("private app bus failed to start"));
        }
        fs::write(
            &env_path,
            format!(
                "unset AT_SPI_BUS_ADDRESS\nexport WAYLAND_DISPLAY={}\nexport DBUS_SESSION_BUS_ADDRESS={}\nexport XDG_CURRENT_DESKTOP=Strata:GNOME\nexport FONTCONFIG_FILE={}\nexport XDG_DATA_DIRS={}\n",
                gio::glib::shell_quote(socket).to_string_lossy(),
                gio::glib::shell_quote(&session.address).to_string_lossy(),
                gio::glib::shell_quote(&session.font_config).to_string_lossy(),
                gio::glib::shell_quote(&session.data_dirs).to_string_lossy()
            ),
        )?;
        let ready = session.ready.clone();
        let address = session.address.clone();
        std::thread::spawn(move || {
            {
                match warm_portal(&address) {
                    Ok(()) => ready.store(true, Ordering::Release),
                    Err(e) => eprintln!("Strata appearance portal: {e}"),
                }
            }
            eprintln!("Strata app environment: {}", env_path.display());
        });
        Ok(session)
    }
    pub fn address(&self) -> &str {
        &self.address
    }
    pub fn command(&self, program: &Path) -> io::Result<Command> {
        let mut command = if self.ready.load(Ordering::Acquire) {
            Command::new(program)
        } else {
            let mut helper = Command::new(env::current_exe()?);
            helper.arg("--session-client").arg(program);
            helper
        };
        command.env("XDG_DATA_DIRS", &self.data_dirs);
        command.env("FONTCONFIG_FILE", &self.font_config);
        command.env_remove("AT_SPI_BUS_ADDRESS");
        command.env("DBUS_SESSION_BUS_ADDRESS", &self.address);
        Ok(command)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.bus.kill();
        let _ = self.bus.wait();
    }
}
