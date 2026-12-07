//! The read-only Accessible tree, application registration and libatspi cache.
use super::text;
use super::tree::{CACHE, FOCUSED, Item, NULL, ROOT, STATES, Tree};
use gio::{
    glib::{Variant, variant::ObjectPath},
    prelude::*,
};
use std::collections::BTreeMap;

pub const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
pub const COMPONENT: &str = "org.a11y.atspi.Component";
pub const APPLICATION: &str = "org.a11y.atspi.Application";
pub const ACTION: &str = "org.a11y.atspi.Action";
const CACHE_IFACE: &str = "org.a11y.atspi.Cache";
pub const VALUE: &str = "org.a11y.atspi.Value";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub type Reference = (String, ObjectPath);

pub fn reference(name: &str, path: &str) -> Reference {
    (
        name.into(),
        ObjectPath::try_from(path).expect("generated AT-SPI object path"),
    )
}
fn interfaces(path: &str, item: &Item) -> Vec<&'static str> {
    let mut result = vec![ACCESSIBLE];
    if path == ROOT {
        result.push(APPLICATION);
    }
    if item.text.is_some() {
        result.push(text::TEXT);
    }
    if item.text_target.is_some() {
        result.push(text::EDITABLE);
    }
    if item.geometry.is_some() {
        result.push(COMPONENT);
    }
    if item.activation.is_some() {
        result.push(ACTION);
    }
    if item.value.is_some() {
        result.push(VALUE);
    }
    result
}
const VALUE_PROPERTIES: [&str; 6] = [
    "version",
    "MinimumValue",
    "MaximumValue",
    "MinimumIncrement",
    "CurrentValue",
    "Text",
];

fn value_property(range: crate::shell_ui::semantics::RangeValue, key: &str) -> Option<Variant> {
    Some(match key {
        "version" => 1u32.to_variant(),
        "MinimumValue" => 0.0_f64.to_variant(),
        "MaximumValue" => f64::from(range.maximum).to_variant(),
        "MinimumIncrement" => 1.0_f64.to_variant(),
        "CurrentValue" => f64::from(range.current).to_variant(),
        "Text" => format!("{}%", range.current).to_variant(),
        _ => return None,
    })
}

fn states(item: &Item) -> [u32; 2] {
    [item.states as u32, (item.states >> 32) as u32]
}
type CacheItem = (
    Reference,
    Reference,
    Reference,
    i32,
    i32,
    Vec<&'static str>,
    String,
    u32,
    String,
    Vec<u32>,
);
pub struct Objects {
    pub bus: gio::DBusConnection,
    pub name: String,
    pub desktop: Reference,
    pub app_id: i32,
    pub tree: Tree,
    pub cache: Option<Variant>,
}
impl Objects {
    fn parent(&self, item: &Item) -> Reference {
        if item.parent.is_empty() {
            self.desktop.clone()
        } else {
            reference(&self.name, &item.parent)
        }
    }
    fn cache_item(&self, path: &str, item: &Item) -> CacheItem {
        (
            reference(&self.name, path),
            reference(&self.name, ROOT),
            self.parent(item),
            item.index,
            item.children.len() as i32,
            interfaces(path, item),
            item.name.clone(),
            item.role.0,
            item.description.clone(),
            states(item).to_vec(),
        )
    }
    fn properties(&self, iface: &str, path: &str) -> Option<BTreeMap<&'static str, Variant>> {
        let mut values = BTreeMap::new();
        if iface == CACHE_IFACE && path == CACHE {
            values.insert("version", 1u32.to_variant());
        } else if iface == APPLICATION && path == ROOT {
            values.extend([
                ("ToolkitName", "Strata".to_variant()),
                ("Version", env!("CARGO_PKG_VERSION").to_variant()),
                ("ToolkitVersion", env!("CARGO_PKG_VERSION").to_variant()),
                ("AtspiVersion", "2.1".to_variant()),
                ("InterfaceVersion", 1u32.to_variant()),
                ("Id", self.app_id.to_variant()),
            ]);
        } else if iface == ACTION && self.tree.get(path)?.activation.is_some() {
            values.extend([
                ("version", 1u32.to_variant()),
                ("NActions", 1i32.to_variant()),
            ]);
        } else if iface == text::TEXT {
            let text = self.tree.get(path)?.text.as_ref()?;
            values.extend([
                ("version", 1u32.to_variant()),
                ("CharacterCount", (text.count as i32).to_variant()),
                ("CaretOffset", (text.value.caret as i32).to_variant()),
            ]);
        } else if iface == text::EDITABLE && self.tree.get(path)?.text_target.is_some() {
            values.insert("version", 1u32.to_variant());
        } else if iface == COMPONENT && self.tree.get(path)?.geometry.is_some() {
            values.insert("version", 1u32.to_variant());
        } else if iface == VALUE {
            let range = self.tree.get(path)?.value?;
            values.extend(
                VALUE_PROPERTIES
                    .into_iter()
                    .filter_map(|key| Some((key, value_property(range, key)?))),
            );
        } else if iface == ACCESSIBLE {
            let item = self.tree.get(path)?;
            values.extend([
                ("version", 1u32.to_variant()),
                ("Name", item.name.to_variant()),
                ("Description", item.description.to_variant()),
                ("Parent", self.parent(item).to_variant()),
                ("ChildCount", (item.children.len() as i32).to_variant()),
                ("Locale", locale().to_variant()),
                ("AccessibleId", item.id.to_variant()),
                ("HelpText", "".to_variant()),
            ]);
        } else {
            return None;
        }
        Some(values)
    }

    pub fn reply(
        &mut self,
        path: &str,
        iface: &str,
        method: &str,
        args: &Variant,
    ) -> Result<Variant, &'static str> {
        const INVALID: &str = "org.freedesktop.DBus.Error.InvalidArgs";
        const UNKNOWN: &str = "org.freedesktop.DBus.Error.UnknownMethod";
        if path != CACHE && !self.tree.contains_key(path) {
            return Err("org.freedesktop.DBus.Error.UnknownObject");
        }
        if iface == PROPERTIES {
            return match method {
                "Get" => {
                    let (interface, key) = args.get::<(String, String)>().ok_or(INVALID)?;
                    let value = if interface == VALUE {
                        self.tree
                            .get(path)
                            .and_then(|item| item.value)
                            .and_then(|range| value_property(range, &key))
                    } else {
                        self.properties(&interface, path)
                            .and_then(|mut values| values.remove(key.as_str()))
                    }
                    .ok_or("org.freedesktop.DBus.Error.UnknownProperty")?;
                    Ok((value,).to_variant())
                }
                "GetAll" => {
                    let (interface,) = args.get::<(String,)>().ok_or(INVALID)?;
                    Ok((self
                        .properties(&interface, path)
                        .ok_or("org.freedesktop.DBus.Error.UnknownInterface")?,)
                        .to_variant())
                }
                "Set" => {
                    let (interface, key, value) =
                        args.get::<(String, String, Variant)>().ok_or(INVALID)?;
                    if path != ROOT || interface != APPLICATION || key != "Id" {
                        return Err("org.freedesktop.DBus.Error.PropertyReadOnly");
                    }
                    self.app_id = value.get::<i32>().ok_or(INVALID)?;
                    Ok(().to_variant())
                }
                _ => Err(UNKNOWN),
            };
        }
        if iface == "org.freedesktop.DBus.Introspectable" && method == "Introspect" {
            let mut xml = String::from("<node>");
            if path == CACHE {
                xml.push_str(include_str!("cache.xml"));
            } else {
                xml.push_str(include_str!("accessible.xml"));
                if path == ROOT {
                    xml.push_str(include_str!("application.xml"));
                }
                if self.tree[path].text.is_some() {
                    xml.push_str(include_str!("text.xml"));
                }
                if self.tree[path].text_target.is_some() {
                    xml.push_str(include_str!("editable_text.xml"));
                }
                if self.tree[path].geometry.is_some() {
                    xml.push_str(include_str!("component.xml"));
                }
                if self.tree[path].activation.is_some() {
                    xml.push_str(include_str!("action.xml"));
                }
                if self.tree[path].value.is_some() {
                    xml.push_str(include_str!("value.xml"));
                }
                for child in &self.tree[path].children {
                    xml.push_str(&format!(
                        "<node name=\"{}\"/>",
                        child.rsplit('/').next().unwrap()
                    ));
                }
            }
            xml.push_str("</node>");
            return Ok((xml,).to_variant());
        }
        if path == CACHE && iface == CACHE_IFACE && method == "GetItems" {
            if let Some(reply) = &self.cache {
                return Ok(reply.clone());
            }
            let items = self
                .tree
                .iter()
                .map(|(path, item)| self.cache_item(path, item))
                .collect::<Vec<_>>();
            let reply = (items,).to_variant();
            self.cache = Some(reply.clone());
            return Ok(reply);
        }
        if path == ROOT && iface == APPLICATION {
            return match method {
                "GetLocale" => Ok((locale(),).to_variant()),
                "GetApplicationBusAddress" => Ok(("",).to_variant()),
                _ => Err(UNKNOWN),
            };
        }
        if iface == text::TEXT {
            let value = self
                .tree
                .get(path)
                .and_then(|item| item.text.as_deref())
                .ok_or("org.freedesktop.DBus.Error.UnknownInterface")?;
            return text::read(value, method, args);
        }
        if iface == COMPONENT {
            return super::component::reply(
                &self.tree,
                self.tree.get(path).ok_or(UNKNOWN)?,
                &self.name,
                method,
                args,
            );
        }
        if iface == ACTION
            && self
                .tree
                .get(path)
                .is_some_and(|item| item.activation.is_some())
        {
            if method == "GetActions" {
                return Ok((vec![("click", "Activate this control", "")],).to_variant());
            }
            let (index,) = args.get::<(i32,)>().ok_or(INVALID)?;
            if index != 0 {
                return Err(INVALID);
            }
            return Ok(match method {
                "GetName" | "GetLocalizedName" => ("click",).to_variant(),
                "GetDescription" => ("Activate this control",).to_variant(),
                "GetKeyBinding" => ("",).to_variant(),
                _ => return Err(UNKNOWN),
            });
        }
        if iface != ACCESSIBLE {
            return Err(UNKNOWN);
        }
        let item = self.tree.get(path).ok_or(UNKNOWN)?;
        Ok(match method {
            "GetChildren" => (item
                .children
                .iter()
                .map(|p| reference(&self.name, p))
                .collect::<Vec<_>>(),)
                .to_variant(),
            "GetChildAtIndex" => {
                let (index,) = args.get::<(i32,)>().ok_or(INVALID)?;
                (item
                    .children
                    .get(index as usize)
                    .map(|p| reference(&self.name, p))
                    .unwrap_or_else(|| reference("", NULL)),)
                    .to_variant()
            }
            "GetIndexInParent" => (item.index,).to_variant(),
            "GetApplication" => (reference(&self.name, ROOT),).to_variant(),
            "GetInterfaces" => (interfaces(path, item),).to_variant(),
            "GetRole" => (item.role.0,).to_variant(),
            "GetRoleName" | "GetLocalizedRoleName" => (item.role.1,).to_variant(),
            "GetState" => (states(item).to_vec(),).to_variant(),
            "GetAttributes" => (BTreeMap::<String, String>::new(),).to_variant(),
            "GetRelationSet" => (Vec::<(u32, Vec<Reference>)>::new(),).to_variant(),
            _ => return Err(UNKNOWN),
        })
    }

    fn signal(&self, path: &str, iface: &str, member: &str, args: Variant) {
        let _ = self.bus.emit_signal(None, path, iface, member, Some(&args));
    }
    fn event(&self, path: &str, member: &str, detail: &str, index: i32, value: Variant) {
        self.signal(
            path,
            "org.a11y.atspi.Event.Object",
            member,
            (
                detail,
                index,
                0i32,
                value,
                BTreeMap::<String, Variant>::new(),
            )
                .to_variant(),
        );
    }
    fn text_update(&self, path: &str, before: &text::Published, after: &text::Published) {
        let mut changed = BTreeMap::new();
        if before.value.content != after.value.content {
            let (start, removed, inserted) = text::difference(
                &before.value.content,
                &after.value.content,
                after.count - after.value.caret,
            );
            for (detail, fragment) in [("delete", removed), ("insert", inserted)] {
                if !fragment.is_empty() {
                    self.signal(
                        path,
                        "org.a11y.atspi.Event.Object",
                        "TextChanged",
                        (
                            detail,
                            start,
                            fragment.chars().count() as i32,
                            fragment.to_variant(),
                            BTreeMap::<String, Variant>::new(),
                        )
                            .to_variant(),
                    );
                }
            }
            if before.count != after.count {
                changed.insert("CharacterCount", (after.count as i32).to_variant());
            }
        }
        if before.value.caret != after.value.caret {
            self.event(
                path,
                "TextCaretMoved",
                "",
                after.value.caret as i32,
                0i32.to_variant(),
            );
            changed.insert("CaretOffset", (after.value.caret as i32).to_variant());
        }
        if before.value.selection != after.value.selection {
            self.event(path, "TextSelectionChanged", "", 0, 0i32.to_variant());
        }
        if !changed.is_empty() {
            self.signal(
                path,
                PROPERTIES,
                "PropertiesChanged",
                (text::TEXT, changed, Vec::<String>::new()).to_variant(),
            );
        }
    }
    pub fn embedded(&mut self, desktop: Reference) {
        self.desktop = desktop;
        self.cache = None;
        self.event(
            ROOT,
            "PropertyChange",
            "accessible-parent",
            0,
            self.desktop.to_variant(),
        );
    }
    pub fn update(&mut self, next: Tree) {
        if next == self.tree {
            return;
        }
        let old = std::mem::replace(&mut self.tree, next);
        // Value levels are served by Properties and do not appear in Cache.GetItems.
        if self.cache.is_some()
            && (old.len() != self.tree.len()
                || self.tree.iter().any(|(path, item)| {
                    old.get(path)
                        .is_none_or(|previous| !previous.same_cache_item(item))
                }))
        {
            self.cache = None;
        }
        // Register all new objects in client caches before referring to them.
        for (path, item) in &self.tree {
            if old.get(path).is_none_or(|previous| {
                previous.role != item.role
                    || previous.text.is_some() != item.text.is_some()
                    || previous.text_target.is_some() != item.text_target.is_some()
                    || previous.activation != item.activation
                    || previous.value.is_some() != item.value.is_some()
            }) {
                self.signal(
                    CACHE,
                    CACHE_IFACE,
                    "AddAccessible",
                    (self.cache_item(path, item),).to_variant(),
                );
            }
        }
        for (path, item) in &old {
            let current = self.tree.get(path);
            // Deliver focus loss before any gain, including when an entire popup closes.
            if item.states & FOCUSED != 0 && current.is_none_or(|node| node.states & FOCUSED == 0) {
                self.event(path, "StateChanged", "focused", 0, 0i32.to_variant());
            }
            if let Some(current) = current {
                if let (Some(before), Some(after)) = (&item.text, &current.text)
                    && before != after
                {
                    self.text_update(path, before, after);
                }

                if let (Some(previous), Some(next)) = (item.geometry, current.geometry)
                    && previous.screen() != next.screen()
                {
                    self.event(path, "BoundsChanged", "", 0, next.screen().to_variant());
                }
                if let (Some(before), Some(after)) = (item.value, current.value)
                    && before != after
                {
                    let mut changed = BTreeMap::new();
                    if before.current != after.current {
                        let level = f64::from(after.current).to_variant();
                        self.event(path, "PropertyChange", "accessible-value", 0, level.clone());
                        changed.insert("CurrentValue", level);
                        changed.insert("Text", format!("{}%", after.current).to_variant());
                    }
                    if before.maximum != after.maximum {
                        changed.insert("MaximumValue", f64::from(after.maximum).to_variant());
                    }
                    self.signal(
                        path,
                        PROPERTIES,
                        "PropertiesChanged",
                        (VALUE, changed, Vec::<String>::new()).to_variant(),
                    );
                }
                if item.role != current.role {
                    self.event(
                        path,
                        "PropertyChange",
                        "accessible-role",
                        0,
                        current.role.0.to_variant(),
                    );
                }
                if current.children != item.children {
                    for (index, key) in item.children.iter().enumerate().rev() {
                        if current.children.get(index) != Some(key) {
                            self.event(
                                path,
                                "ChildrenChanged",
                                "remove",
                                index as i32,
                                reference(&self.name, key).to_variant(),
                            );
                        }
                    }
                    for (index, key) in current.children.iter().enumerate() {
                        if item.children.get(index) != Some(key) {
                            self.event(
                                path,
                                "ChildrenChanged",
                                "add",
                                index as i32,
                                reference(&self.name, key).to_variant(),
                            );
                        }
                    }
                }
                for (name, a, b) in [
                    ("accessible-name", &item.name, &current.name),
                    (
                        "accessible-description",
                        &item.description,
                        &current.description,
                    ),
                ] {
                    if a != b {
                        self.event(path, "PropertyChange", name, 0, b.to_variant());
                    }
                }
            }
        }
        for (path, item) in &self.tree {
            let prev = old.get(path);
            let previous = prev.map_or(0, |item| item.states);
            for &(bit, name) in STATES {
                let mask = 1u64 << bit;
                if mask == FOCUSED && item.states & mask == 0 {
                    continue;
                }
                if (previous ^ item.states) & mask != 0 && (prev.is_some() || mask == FOCUSED) {
                    self.event(
                        path,
                        "StateChanged",
                        name,
                        i32::from(item.states & mask != 0),
                        0i32.to_variant(),
                    );
                }
            }
        }
        for path in old.keys().rev().filter(|p| !self.tree.contains_key(*p)) {
            self.signal(
                CACHE,
                CACHE_IFACE,
                "RemoveAccessible",
                (reference(&self.name, path),).to_variant(),
            );
        }
    }
}
fn locale() -> String {
    gio::glib::language_names()
        .first()
        .map_or_else(|| "C".into(), ToString::to_string)
}
