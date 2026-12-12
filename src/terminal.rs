//! Preferred terminal discovery.
//!
//! Terminals are not hardcoded. The XDG default-terminal convention is consulted
//! first, then `$TERMINAL`, then the desktop's GNOME setting, and finally any
//! installed desktop entry with the `TerminalEmulator` category. When none is
//! available the shell falls back to GNOME Console and can install it on demand.

use gio::{glib::variant::ToVariant, prelude::*};
use std::path::Path;

/// Last-resort terminal used by the dock when nothing else is installed.
pub const FALLBACK_ID: &str = "org.gnome.Console";
pub const FALLBACK_EXECUTABLE: &str = "kgx";
pub const FALLBACK_ICON: &str = "utilities-terminal";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    /// Desktop entry id without the `.desktop` suffix.
    pub id: String,
    pub name: String,
    pub icon: String,
    pub executable: String,
    /// Arguments that belong to the terminal itself.
    pub arguments: Vec<String>,
    /// Argument which introduces a command run inside the terminal.
    pub execution_argument: Vec<String>,
}

impl Terminal {
    pub fn launch(&self) -> Vec<String> {
        let mut argv = vec![self.executable.clone()];
        argv.extend(self.arguments.iter().cloned());
        argv
    }

    pub fn command(&self, command: Vec<String>) -> Vec<String> {
        let mut argv = self.launch();
        argv.extend(self.execution_argument.iter().cloned());
        argv.extend(command);
        argv
    }
}

/// Resolve the terminal desktop entry and its launch arguments.
pub fn preferred() -> Option<Terminal> {
    xdg().or_else(environment).or_else(gnome).or_else(installed)
}

/// argv which launches the preferred terminal with `command` inside it.
pub fn command(command: Vec<String>) -> Option<Vec<String>> {
    if xdg_available() {
        let mut argv = vec!["xdg-terminal-exec".into(), "--".into()];
        argv.extend(command);
        return Some(argv);
    }
    preferred().map(|terminal| terminal.command(command))
}

/// Icon name from a desktop entry, if that entry is installed.
pub fn desktop_icon(id: &str) -> Option<String> {
    let id = if id.ends_with(".desktop") {
        id.to_owned()
    } else {
        format!("{id}.desktop")
    };
    gio::DesktopAppInfo::new(&id)
        .and_then(|info| info.string("Icon"))
        .map(|icon| icon.to_string())
        .filter(|icon| !icon.is_empty())
}

/// Install the last-resort terminal when the system has none.
///
/// This uses PackageKit, matching the existing uninstall flow, and is meant to
/// run on a worker thread. It is only reached when no terminal was discovered.
pub fn install_fallback() -> Result<(), String> {
    if gio::DesktopAppInfo::new("org.gnome.Console.desktop").is_some() {
        return Ok(());
    }
    let mut last_error = None;
    for name in ["gnome-console", FALLBACK_EXECUTABLE, "gnome-terminal", "xterm"] {
        let candidates = match crate::uninstall::transaction(
            "Resolve",
            (0u64, vec![name.to_owned()]).to_variant(),
            false,
        ) {
            Ok(candidates) => candidates,
            Err(error) => {
                last_error = Some(error);
                continue;
            }
        };
        let ids: Vec<_> = candidates
            .into_iter()
            .filter(|id| id.split(';').next() == Some(name))
            .collect();
        if ids.is_empty() {
            continue;
        }
        match crate::uninstall::transaction("InstallPackages", (0u64, ids).to_variant(), true) {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        "No terminal emulator package was found. Install GNOME Console from your package manager."
            .into()
    }))
}

fn xdg_available() -> bool {
    executable("xdg-terminal-exec")
}

fn xdg() -> Option<Terminal> {
    if !xdg_available() {
        return None;
    }
    let output = std::process::Command::new("xdg-terminal-exec")
        .arg("--print-id")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    let id = raw.trim().split(':').next()?.trim();
    if id.is_empty() {
        return None;
    }
    let id = id.strip_suffix(".desktop").unwrap_or(id).to_owned();
    let info = gio::DesktopAppInfo::new(&format!("{id}.desktop"));
    let (name, icon) = info
        .as_ref()
        .map(|info| {
            (
                info.name().to_string(),
                info.string("Icon")
                    .map(|icon| icon.to_string())
                    .filter(|icon| !icon.is_empty())
                    .unwrap_or_else(|| FALLBACK_ICON.into()),
            )
        })
        .unwrap_or_else(|| ("Terminal".into(), FALLBACK_ICON.into()));
    Some(Terminal {
        id,
        name,
        icon,
        executable: "xdg-terminal-exec".into(),
        arguments: Vec::new(),
        execution_argument: vec!["--".into()],
    })
}

fn environment() -> Option<Terminal> {
    let value = std::env::var("TERMINAL").ok()?;
    let argv = shlex::split(&value)?;
    let executable = argv.first()?.clone();
    if !executable_path(&executable) {
        return None;
    }
    let mut terminal = desktop_for_executable(&executable)
        .and_then(from_desktop)
        .unwrap_or_else(|| Terminal {
            id: id_for_executable(&executable),
            name: executable.clone(),
            icon: FALLBACK_ICON.into(),
            executable: executable.clone(),
            arguments: Vec::new(),
            execution_argument: vec!["-e".into()],
        });
    terminal.executable = executable;
    terminal.arguments = argv[1..].to_vec();
    Some(terminal)
}

fn gnome() -> Option<Terminal> {
    let settings = desktop_settings("org.gnome.desktop.default-applications.terminal")?;
    let exec = settings.string("exec").to_string();
    let argv = shlex::split(&exec)?;
    let executable = argv.first()?.clone();
    if !executable_path(&executable) {
        return None;
    }
    let declared = shlex::split(&settings.string("exec-arg")).unwrap_or_default();
    let mut terminal = desktop_for_executable(&executable)
        .and_then(from_desktop)
        .unwrap_or_else(|| Terminal {
            id: id_for_executable(&executable),
            name: executable.clone(),
            icon: FALLBACK_ICON.into(),
            executable: executable.clone(),
            arguments: Vec::new(),
            execution_argument: if declared.is_empty() {
                vec!["-e".into()]
            } else {
                declared
            },
        });
    terminal.executable = executable;
    terminal.arguments = argv[1..].to_vec();
    Some(terminal)
}

fn installed() -> Option<Terminal> {
    let mut entries: Vec<_> = gio::AppInfo::all()
        .into_iter()
        .filter_map(|app| app.downcast::<gio::DesktopAppInfo>().ok())
        .filter(|info| {
            info.should_show()
                && info.categories().is_some_and(|categories| {
                    categories.split(';').any(|v| v == "TerminalEmulator")
                })
                && entry_runnable(info)
        })
        .collect();
    entries.sort_by_key(|info| info.name().to_lowercase().to_string());
    entries.into_iter().find_map(from_desktop)
}

fn entry_runnable(info: &gio::DesktopAppInfo) -> bool {
    match info.string("TryExec") {
        Some(try_exec) => executable_path(&try_exec),
        None => info
            .string("Exec")
            .and_then(|exec| shlex::split(&exec))
            .and_then(|argv| argv.first().cloned())
            .is_some_and(|program| executable_path(&program)),
    }
}

fn from_desktop(info: gio::DesktopAppInfo) -> Option<Terminal> {
    let full_id = info.id()?;
    let id = full_id.strip_suffix(".desktop").unwrap_or(&full_id).to_owned();
    let argv = shlex::split(&info.string("Exec")?)?;
    let executable = argv.first()?.clone();
    let arguments = argv
        .iter()
        .skip(1)
        .filter(|arg| !arg.starts_with('%'))
        .cloned()
        .collect();
    let execution_argument = info
        .string("X-TerminalArgExec")
        .or_else(|| info.string("TerminalArgExec"))
        .or_else(|| info.string("X-ExecArg"))
        .map(|arg| arg.to_string())
        .unwrap_or_else(|| "-e".into());
    Some(Terminal {
        id,
        name: info.name().to_string(),
        icon: info
            .string("Icon")
            .map(|icon| icon.to_string())
            .filter(|icon| !icon.is_empty())
            .unwrap_or_else(|| FALLBACK_ICON.into()),
        executable,
        arguments,
        execution_argument: shlex::split(&execution_argument).unwrap_or_default(),
    })
}

fn desktop_for_executable(executable: &str) -> Option<gio::DesktopAppInfo> {
    let program = Path::new(executable).file_name()?.to_str()?;
    let mut entries: Vec<_> = gio::AppInfo::all()
        .into_iter()
        .filter_map(|app| app.downcast::<gio::DesktopAppInfo>().ok())
        .collect();
    entries.sort_by_key(|info| info.id().map(|id| id.to_string()).unwrap_or_default());
    entries.into_iter().find(|info| {
        info.string("TryExec")
            .is_some_and(|try_exec| file_name_eq(&try_exec, program))
            || info
                .string("Exec")
                .and_then(|exec| shlex::split(&exec))
                .and_then(|argv| argv.first().map(|first| file_name_eq(first, program)))
                .unwrap_or(false)
    })
}

fn file_name_eq(value: &str, program: &str) -> bool {
    Path::new(value)
        .file_name()
        .and_then(|name| name.to_str())
        == Some(program)
}

fn id_for_executable(executable: &str) -> String {
    Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(executable)
        .to_owned()
}

fn desktop_settings(schema: &str) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
    Some(gio::Settings::new_full(
        &schema,
        gio::SettingsBackend::NONE,
        None,
    ))
}

/// Split a desktop Exec or terminal command into argv-style words.
#[cfg(test)]
pub fn argv(exec: &str, exec_arg: &str, command: Vec<String>) -> Option<Vec<String>> {
    let mut argv = shlex::split(exec)?;
    if argv.first().is_none_or(String::is_empty) {
        return None;
    }
    argv.extend(shlex::split(exec_arg)?);
    argv.extend(command);
    Some(argv)
}

fn executable(program: &str) -> bool {
    executable_path(program)
}

fn executable_path(program: &str) -> bool {
    if program.contains('/') {
        return crate::applications::executable_file(Path::new(program));
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths)
            .any(|path| crate::applications::executable_file(&path.join(program)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_keeps_quoted_terminal_commands_and_appends_the_command() {
        let command = vec!["printf".into(), "hello world".into()];
        assert_eq!(
            argv("terminal --title 'Run Command'", "-e", command.clone()).unwrap(),
            ["terminal", "--title", "Run Command", "-e", "printf", "hello world"]
        );
        assert_eq!(
            argv("terminal", "", command).unwrap()[1..],
            ["printf", "hello world"]
        );
    }

    #[test]
    fn argv_rejects_a_missing_or_unbalanced_program() {
        assert!(argv("", "-e", vec!["true".into()]).is_none());
        assert!(argv("terminal", "'", vec!["true".into()]).is_none());
    }

    #[test]
    fn fallback_is_console_and_never_names_a_hardcoded_primary_terminal() {
        assert_eq!(FALLBACK_ID, "org.gnome.Console");
        assert_eq!(FALLBACK_ICON, "utilities-terminal");
        assert_eq!(FALLBACK_EXECUTABLE, "kgx");
    }

    fn terminal() -> Terminal {
        Terminal {
            id: "com.example.Terminal".into(),
            name: "Example".into(),
            icon: "com.example.Terminal".into(),
            executable: "example-terminal".into(),
            arguments: vec!["--title".into(), "Example".into()],
            execution_argument: vec!["-e".into()],
        }
    }

    #[test]
    fn commands_keep_terminal_arguments_and_separate_the_child_command() {
        let terminal = terminal();
        assert_eq!(
            terminal.launch(),
            ["example-terminal", "--title", "Example"]
        );
        assert_eq!(
            terminal.command(vec!["printf".into(), "hi".into()]),
            ["example-terminal", "--title", "Example", "-e", "printf", "hi"]
        );
    }

    #[test]
    fn executable_names_are_compared_without_directories() {
        assert!(file_name_eq("/usr/bin/ghostty", "ghostty"));
        assert!(file_name_eq("ghostty", "ghostty"));
        assert!(!file_name_eq("/usr/bin/kgx", "ghostty"));
        assert_eq!(id_for_executable("/usr/bin/ghostty"), "ghostty");
        assert_eq!(id_for_executable("ghostty"), "ghostty");
    }
}
