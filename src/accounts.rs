//! AccountsService is the authority for user identities and authorization.
use gio::{glib, prelude::*};
use std::collections::HashMap;
const BUS: &str = "org.freedesktop.Accounts";
const ROOT: &str = "/org/freedesktop/Accounts";
const USER: &str = "org.freedesktop.Accounts.User";
type ObjectPath = glib::variant::ObjectPath;
#[derive(Clone)]
pub struct Profile {
    pub locked: bool,
    pub path: String,
    pub login: String,
    pub name: String,
    pub icon: String,
    pub email: String,
    pub admin: bool,
    pub auto_login: bool,
    pub home: String,
}
fn call(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    args: Option<&glib::Variant>,
    edit: bool,
) -> Result<glib::Variant, String> {
    bus.call_sync(
        Some(BUS),
        path,
        interface,
        method,
        args,
        None,
        if edit {
            gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION
        } else {
            gio::DBusCallFlags::NONE
        },
        if edit { 120000 } else { 2000 },
        gio::Cancellable::NONE,
    )
    .map_err(|e| e.message().to_string())
}
pub fn list() -> Result<Vec<Profile>, String> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    let mut paths = call(&bus, ROOT, BUS, "ListCachedUsers", None, false)?
        .get::<(Vec<ObjectPath>,)>()
        .ok_or("Invalid account list")?
        .0;
    let login = glib::user_name().to_string_lossy().into_owned();
    if let Ok(v) = call(
        &bus,
        ROOT,
        BUS,
        "FindUserByName",
        Some(&(login.as_str(),).to_variant()),
        false,
    ) && let Some((me,)) = v.get::<(ObjectPath,)>()
        && !paths.contains(&me)
    {
        paths.push(me);
    }
    let mut profiles = Vec::new();
    for path in paths {
        let v = call(
            &bus,
            path.as_str(),
            "org.freedesktop.DBus.Properties",
            "GetAll",
            Some(&(USER,).to_variant()),
            false,
        )?;
        let (props,) = v
            .get::<(HashMap<String, glib::Variant>,)>()
            .ok_or("Invalid account properties")?;
        let string = |k: &str| props.get(k).and_then(|v| v.str()).unwrap_or("").to_owned();
        let flag = |k: &str| props.get(k).and_then(|v| v.get::<bool>()).unwrap_or(false);
        let username = string("UserName");
        if username.is_empty() || flag("SystemAccount") && username != login {
            continue;
        }
        profiles.push(Profile {
            locked: flag("Locked"),
            path: path.as_str().into(),
            login: username,
            name: string("RealName"),
            email: string("Email"),
            icon: string("IconFile"),
            home: string("HomeDirectory"),
            auto_login: flag("AutomaticLogin"),
            admin: props.get("AccountType").and_then(|v| v.get::<i32>()) == Some(1),
        });
    }
    profiles.sort_by_key(|p| (p.login != login, p.login.to_lowercase()));
    Ok(profiles)
}
pub enum Edit {
    Name(String),
    Email(String),
    Picture(String),
    Administrator(bool),
    AutomaticLogin(bool),
}
pub fn apply(path: &str, edit: Edit) -> Result<(), String> {
    let (method, arg) = match edit {
        Edit::Name(s) => ("SetRealName", (s,).to_variant()),
        Edit::Email(s) => ("SetEmail", (s,).to_variant()),
        Edit::Picture(s) => ("SetIconFile", (s,).to_variant()),
        Edit::Administrator(b) => ("SetAccountType", (i32::from(b),).to_variant()),
        Edit::AutomaticLogin(b) => ("SetAutomaticLogin", (b,).to_variant()),
    };
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    call(&bus, path, USER, method, Some(&arg), true)?;
    Ok(())
}
