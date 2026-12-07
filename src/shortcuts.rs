use std::{collections::BTreeMap, sync::OnceLock};
#[derive(serde::Deserialize)]
pub struct Action {
    #[serde(default)]
    pub unavailable: bool,
    #[serde(default)]
    pub command: Vec<String>,
    pub id: String,
    pub title: String,
    pub group: String,
    pub keys: Vec<String>,
}
pub type Bindings = BTreeMap<String, Vec<String>>;
pub fn actions() -> &'static [Action] {
    static ACTIONS: OnceLock<Vec<Action>> = OnceLock::new();
    ACTIONS.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/shortcuts.json")).expect("shortcut catalog")
    })
}
pub fn defaults(action: &Action, tiling: bool) -> Vec<String> {
    let directions = [
        ("Left", "tile-left", "tiling-move-window-left"),
        ("Right", "tile-right", "tiling-move-window-right"),
        ("Up", "maximize", "tiling-move-window-up"),
        ("Down", "unmaximize", "tiling-move-window-down"),
    ];
    let mut keys = action.keys.clone();
    if tiling {
        for (key, original, replacement) in directions {
            let chord = format!("<Super>{key}");
            if action.id == replacement {
                keys.push(chord)
            } else if action.id == original {
                keys.retain(|k| k != &chord);
            }
        }
    }
    keys
}
pub fn effective(action: &Action, overrides: &Bindings, tiling: bool) -> Vec<String> {
    overrides
        .get(&action.id)
        .cloned()
        .unwrap_or_else(|| defaults(action, tiling))
}
fn key_name(key: &str) -> String {
    let name = key.to_ascii_lowercase();
    match name.as_str() {
        "prior" => "page_up".into(),
        "next" => "page_down".into(),
        "kp_prior" => "kp_page_up".into(),
        "kp_next" => "kp_page_down".into(),
        _ => name,
    }
}
pub fn normalize(value: &str) -> Option<(u8, String)> {
    let mut value = value.trim();
    let mut mods = 0;
    while let Some(rest) = value.strip_prefix('<') {
        let (modifier, next) = rest.split_once('>')?;
        mods |= match modifier.to_ascii_lowercase().as_str() {
            "primary" | "ctrl" | "control" => 1,
            "alt" => 2,
            "shift" => 4,
            "super" | "mod4" | "meta" => 8,
            _ => return None,
        };
        value = next;
    }
    (!value.is_empty()).then(|| (mods, key_name(value)))
}
pub fn lookup(overrides: &Bindings, mods: u8, key: &str, tiling: bool) -> Option<&'static str> {
    // Rebuild only when the persisted overrides change, including after a live edit.
    thread_local! {
        static CACHE: std::cell::RefCell<Option<(Bindings,bool,std::collections::HashMap<(u8,String),&'static str>)>>=const{std::cell::RefCell::new(None)};
    }
    CACHE.with_borrow_mut(|cached| {
        if cached
            .as_ref()
            .is_none_or(|(previous, old, _)| previous != overrides || *old != tiling)
        {
            let mut index = std::collections::HashMap::new();
            // An explicit custom binding wins over a default installed by either shortcut set.
            let mut ordered: Vec<_> = actions().iter().filter(|a| !a.unavailable).collect();
            ordered.sort_by_key(|a| !overrides.contains_key(&a.id));
            for action in ordered {
                for binding in effective(action, overrides, tiling) {
                    if let Some(chord) = normalize(&binding) {
                        index.entry(chord).or_insert(action.id.as_str());
                    }
                }
            }
            *cached = Some((overrides.clone(), tiling, index));
        }
        cached
            .as_ref()?
            .2
            .get(&(mods, key_name(key)))
            .copied()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiling_keys_restore_gnome_defaults_when_disabled() {
        let mut bindings = Bindings::new();
        assert_eq!(
            lookup(&bindings, 8, "Left", true),
            Some("tiling-move-window-left")
        );
        assert_eq!(lookup(&bindings, 8, "Left", false), Some("tile-left"));
        bindings.insert("close".into(), vec!["<Super>Left".into()]);
        assert_eq!(lookup(&bindings, 8, "Left", true), Some("close"));
    }
    #[test]
    fn xkb_page_key_aliases_match_workspace_shortcuts() {
        let bindings = Bindings::new();
        for key in ["Prior", "Page_Up", "KP_Prior", "KP_Page_Up"] {
            assert_eq!(
                lookup(&bindings, 8, key, false),
                Some("switch-to-workspace-left")
            );
        }
        for key in ["Next", "Page_Down", "KP_Next", "KP_Page_Down"] {
            assert_eq!(
                lookup(&bindings, 12, key, false),
                Some("move-to-workspace-right")
            );
        }
    }
    #[test]
    fn defaults_round_trip_and_disabled_actions_stay_disabled() {
        let mut overrides = Bindings::new();
        for action in actions().iter().filter(|action| !action.unavailable) {
            for key in &action.keys {
                let (mods, key) = normalize(key).unwrap();
                assert_eq!(
                    lookup(&overrides, mods, &key, false),
                    Some(action.id.as_str())
                );
            }
        }
        overrides.insert("close".into(), vec![]);
        assert_eq!(lookup(&overrides, 2, "F4", false), None);
        overrides.insert("close".into(), vec!["<Shift><Control>F4".into()]);
        assert_eq!(lookup(&overrides, 5, "F4", false), Some("close"));
    }
}
