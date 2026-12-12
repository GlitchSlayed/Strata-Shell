//! Resolve the package which owns the selected desktop entry. Mutating transactions
//! are separate from lookup and recheck ownership after user confirmation.
use gio::{glib, prelude::*};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};
#[derive(Clone, Debug, PartialEq)]
pub enum Package {
    Flatpak { reference: String, user: bool },
    Snap(String),
    System(String),
}
impl Package {
    pub fn description(&self) -> String {
        match self {
            Self::Flatpak { reference, user } => format!(
                "{} Flatpak · {}",
                if *user { "User" } else { "System" },
                reference
            ),
            Self::Snap(name) => format!("System Snap · {name}"),
            Self::System(id) => {
                let mut fields = id.split(';');
                format!(
                    "System package · {} {}",
                    fields.next().unwrap_or(""),
                    fields.next().unwrap_or("")
                )
            }
        }
    }
}
fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let result = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !result.status.success() {
        let err = String::from_utf8_lossy(&result.stderr);
        return Err(if err.trim().is_empty() {
            format!("{program} exited with {}", result.status)
        } else {
            err.trim().chars().take(300).collect()
        });
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().into())
}
fn valid_id(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn from_flatpak(path: &Path, root: &Path, user: bool) -> Option<Result<Package, String>> {
    let directory = root.join("exports/share/applications");
    if path.parent() != Some(directory.as_path()) {
        return None;
    }
    Some((|| {
        let file = glib::KeyFile::new();
        file.load_from_file(path, glib::KeyFileFlags::NONE)
            .map_err(|e| e.to_string())?;
        let id = file
            .string("Desktop Entry", "X-Flatpak")
            .map_err(|_| "The desktop entry does not identify a Flatpak app")?;
        if !valid_id(&id) {
            return Err("Invalid Flatpak application ID".into());
        }
        let reference = output(
            "flatpak",
            &[
                "info",
                if user { "--user" } else { "--system" },
                "--show-ref",
                &id,
            ],
        )?;
        let parts: Vec<_> = reference.split('/').collect();
        if parts.len() != 4
            || parts[0] != "app"
            || parts[1] != id.as_str()
            || !parts[2..].iter().all(|v| valid_id(v))
        {
            return Err("Flatpak did not confirm an installed application ref".into());
        }
        // The export must belong to this app deployment. Desktop entries can contain arbitrary metadata.
        let real = path.canonicalize().map_err(|e| e.to_string())?;
        let deploy = root
            .join("app")
            .join(id.as_str())
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !real.starts_with(deploy) {
            return Err("The Flatpak deployment does not own this desktop entry".into());
        }
        Ok(Package::Flatpak { reference, user })
    })())
}
pub fn resolve(path: &Path) -> Result<Package, String> {
    if !path.is_absolute() || !path.is_file() {
        return Err("The desktop entry is no longer installed".into());
    }
    let user = std::env::var_os("FLATPAK_USER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| glib::user_data_dir().join("flatpak"));
    let system = std::env::var_os("FLATPAK_SYSTEM_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/lib/flatpak".into());
    for (root, user) in [(&user, true), (&system, false)] {
        if let Some(result) = from_flatpak(path, root, user) {
            return result;
        }
    }
    if path.parent() == Some(Path::new("/var/lib/snapd/desktop/applications")) {
        let file = glib::KeyFile::new();
        file.load_from_file(path, glib::KeyFileFlags::NONE)
            .map_err(|e| e.to_string())?;
        let name = file
            .string("Desktop Entry", "X-SnapInstanceName")
            .map_err(|_| "Snap desktop entry has no instance name")?;
        if !valid_id(&name)
            || !path
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.starts_with(&format!("{name}_")))
        {
            return Err("Unknown Snap package owner".into());
        }
        output("snap", &["list", &name])?;
        return Ok(Package::Snap(name.to_string()));
    }
    let path = path.to_str().ok_or("Invalid desktop entry path")?;
    let result = transaction("SearchFiles", (1u64 << 2, vec![path]).to_variant(), false)?;
    match result.as_slice() {
        [id] if id.split(';').count() == 4 => Ok(Package::System(id.clone())),
        [] => Err("No installed package owns this desktop entry.".into()),
        _ => Err("The package manager could not identify one installed owner.".into()),
    }
}
pub fn remove(path: &Path, expected: &Package) -> Result<(), String> {
    if resolve(path)? != *expected {
        return Err("This application changed since confirmation. Open its menu again.".into());
    }
    match expected {
        Package::Flatpak { reference, user } => {
            output(
                "flatpak",
                &[
                    "uninstall",
                    if *user { "--user" } else { "--system" },
                    "--noninteractive",
                    "--assumeyes",
                    reference,
                ],
            )?;
        }
        Package::Snap(name) => {
            output("snap", &["remove", name])?;
        }
        Package::System(id) => {
            transaction(
                "RemovePackages",
                (0u64, vec![id], false, false).to_variant(),
                true,
            )?;
        }
    }
    Ok(())
}
pub(crate) fn transaction(method: &str, args: glib::Variant, edit: bool) -> Result<Vec<String>, String> {
    const BUS: &str = "org.freedesktop.PackageKit";
    const ROOT: &str = "/org/freedesktop/PackageKit";
    const TX: &str = "org.freedesktop.PackageKit.Transaction";
    let context = glib::MainContext::new();
    context.with_thread_default(||{
       let bus=gio::bus_get_sync(gio::BusType::System,gio::Cancellable::NONE).map_err(|e|e.to_string())?;
       let call=|path,interface,method,args:Option<&glib::Variant>|bus.call_sync(Some(BUS),path,interface,method,args,None,if edit{gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION}else{gio::DBusCallFlags::NONE},10000,gio::Cancellable::NONE).map_err(|e|e.message().to_string());
       let (path,)=call(ROOT,BUS,"CreateTransaction",None)?.get::<(glib::variant::ObjectPath,)>().ok_or("PackageKit returned no transaction")?;
       let result=Rc::new(RefCell::new((Vec::new(),None,None)));
       let record=result.clone();
       let _signals=bus.subscribe_to_signal(Some(BUS),Some(TX),None,Some(path.as_str()),None,gio::DBusSignalFlags::NONE,move|signal|{
          let mut state=record.borrow_mut();let p=signal.parameters;
          match signal.signal_name{
             "Package"=>if let Some((_,id,_))=p.get::<(u32,String,String)>(){if !state.0.contains(&id){state.0.push(id)}},
             "ErrorCode"=>if let Some((_,message))=p.get::<(u32,String)>(){state.1=Some(message)},
             "Finished"=>state.2=p.get::<(u32,u32)>().map(|v|v.0),
             _=>{}
          }
       });
       if edit{call(path.as_str(),TX,"SetHints",Some(&(vec!["interactive=true"],).to_variant()))?;}
       call(path.as_str(),TX,method,Some(&args))?;
       let start=Instant::now();
       loop{
         while context.pending(){context.iteration(false);}
         let mut state=result.borrow_mut();
         if let Some(code)=state.2{return if code==1{Ok(std::mem::take(&mut state.0))}else{Err(state.1.take().unwrap_or_else(||format!("Package transaction ended with status {code}")))}}
         if start.elapsed()>Duration::from_secs(if edit{600}else{12}){return Err("Timed out waiting for the package manager. Check the installed applications before retrying.".into())}
         drop(state);std::thread::sleep(Duration::from_millis(12));
       }
    }).map_err(|e|e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn untrusted_flatpak_metadata_cannot_select_a_package() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let exports = root.join("exports/share/applications");
        std::fs::create_dir_all(&exports).unwrap();
        let app = exports.join("example.desktop");
        std::fs::write(&app, "[Desktop Entry]\nX-Flatpak=--all\n").unwrap();
        assert!(from_flatpak(&app, root, true).unwrap().is_err());
        assert!(from_flatpak(&root.join("example.desktop"), root, true).is_none());
        assert!(valid_id("org.example.Editor"));
        assert!(!valid_id("../Editor"));
    }
}
