//! Per-output adaptive sync on a Mutter display host. All calls run on a settings worker.
use gio::{glib::Variant, prelude::*};
use std::collections::BTreeMap;

pub(crate) type Properties = BTreeMap<String, Variant>;
pub(crate) type Id = (String, String, String, String);
pub(crate) type Mode = (String, i32, i32, f64, f64, Vec<f64>, Properties);
type Monitor = (Id, Vec<Mode>, Properties);
type Layout = (i32, i32, f64, u32, bool, Vec<Id>, Properties);
pub(crate) type State = (u32, Vec<Monitor>, Vec<Layout>, Properties);
pub(crate) type AppliedLayout = (i32, i32, f64, u32, bool, Vec<(String, String, Properties)>);
const SERVICE: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub connector: String,
    pub name: String,
    pub variable: bool,
    pub switchable: bool,
}
pub(crate) fn flag(props: &Properties, key: &str) -> bool {
    props.get(key).and_then(Variant::get).unwrap_or(false)
}
fn variable(mode: &Mode) -> bool {
    mode.6.get("refresh-rate-mode").and_then(Variant::str) == Some("variable")
}
fn counterpart<'a>(
    modes: &'a [Mode],
    current: &Mode,
    scale: f64,
    enabled: bool,
) -> Option<&'a Mode> {
    modes
        .iter()
        .filter(|m| {
            variable(m) == enabled
                && (m.1, m.2) == (current.1, current.2)
                && flag(&m.6, "is-interlaced") == flag(&current.6, "is-interlaced")
                && (m.3 - current.3).abs() < 0.1
                && m.5.contains(&scale)
        })
        .min_by(|a, b| (a.3 - current.3).abs().total_cmp(&(b.3 - current.3).abs()))
}
fn list(state: &State) -> Vec<Output> {
    state
        .2
        .iter()
        .flat_map(|l| {
            l.5.iter().filter_map(|id| {
                let (_, modes, props) = state.1.iter().find(|m| &m.0 == id)?;
                let active = modes.iter().find(|m| flag(&m.6, "is-current"))?;
                Some(Output {
                    connector: id.0.clone(),
                    name: props
                        .get("display-name")
                        .and_then(Variant::str)
                        .unwrap_or(&id.0)
                        .to_owned(),
                    variable: variable(active),
                    switchable: counterpart(modes, active, l.2, !variable(active)).is_some(),
                })
            })
        })
        .collect()
}
pub(crate) fn monitor_properties(props: &Properties) -> Properties {
    let mut retained = Properties::new();
    for (key, dest) in [
        ("is-underscanning", "underscanning"),
        ("color-mode", "color-mode"),
        ("rgb-range", "rgb-range"),
    ] {
        if let Some(value) = props.get(key) {
            retained.insert(dest.into(), value.clone());
        }
    }
    retained
}
fn configuration(
    state: &State,
    connector: &str,
    enabled: bool,
) -> Result<(Vec<AppliedLayout>, Properties), String> {
    let mut found = false;
    let mut layout = Vec::new();
    for (x, y, scale, transform, primary, ids, _) in &state.2 {
        let mut monitors = Vec::new();
        for id in ids {
            let (_, modes, props) = state
                .1
                .iter()
                .find(|m| &m.0 == id)
                .ok_or("Output disconnected")?;
            let active = modes
                .iter()
                .find(|m| flag(&m.6, "is-current"))
                .ok_or("Current mode unavailable")?;
            let selected = if id.0 == connector {
                found = true;
                counterpart(modes, active, *scale, enabled)
                    .ok_or("Refresh mode unavailable for the current resolution and scale")?
            } else {
                active
            };
            let retained = monitor_properties(props);
            monitors.push((id.0.clone(), selected.0.clone(), retained));
        }
        layout.push((*x, *y, *scale, *transform, *primary, monitors));
    }
    if !found {
        return Err("Output disconnected".into());
    }
    let props = global_properties(state);
    Ok((layout, props))
}
pub(crate) fn global_properties(state: &State) -> Properties {
    let mut props = Properties::new();
    if flag(&state.3, "supports-changing-layout-mode")
        && let Some(mode) = state.3.get("layout-mode")
    {
        props.insert("layout-mode".into(), mode.clone());
    }
    let leased: Vec<_> = state
        .1
        .iter()
        .filter(|m| flag(&m.2, "is-for-lease"))
        .map(|m| &m.0)
        .collect();
    if !leased.is_empty() {
        props.insert("monitors-for-lease".into(), leased.to_variant());
    }
    props
}
pub(crate) fn call(
    bus: &gio::DBusConnection,
    method: &str,
    args: Option<&Variant>,
) -> Result<Variant, String> {
    bus.call_sync(
        Some(SERVICE),
        PATH,
        SERVICE,
        method,
        args,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2500,
        gio::Cancellable::NONE,
    )
    .map_err(|e| e.message().to_owned())
}
pub(crate) fn state(bus: &gio::DBusConnection) -> Result<State, String> {
    call(bus, "GetCurrentState", None)?
        .get()
        .ok_or_else(|| "Unsupported display configuration format".into())
}
pub(crate) fn connection() -> Result<gio::DBusConnection, String> {
    match std::env::var("STRATA_HOST_SESSION_BUS_ADDRESS") {
        Ok(addr) => gio::DBusConnection::for_address_sync(
            &addr,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        ),
        Err(_) => gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE),
    }
    .map_err(|e| e.to_string())
}
pub fn refresh(change: Option<(String, bool)>) -> Result<Vec<Output>, String> {
    if let Some((host, path)) = crate::host_outputs::detected() {
        return crate::host_outputs::refresh(&path, host, change);
    }
    let bus = connection()?;
    let before = state(&bus)?;
    if let Some((output, on)) = change {
        let (layout, props) = configuration(&before, &output, on)?;
        // Verify and apply the same generation. A hotplug invalidates the serial.
        for method in [0u32, 1] {
            call(
                &bus,
                "ApplyMonitorsConfig",
                Some(&(before.0, method, &layout, &props).to_variant()),
            )?;
        }
        let outputs = list(&state(&bus)?);
        if !outputs
            .iter()
            .any(|o| o.connector == output && o.variable == on)
        {
            return Err("The display host did not apply this refresh mode".into());
        }
        Ok(outputs)
    } else {
        Ok(list(&before))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_switch_preserves_layout_and_lease() {
        let id = ("DP-1".into(), "Vendor".into(), "Panel".into(), "1".into());
        let lease = ("DP-2".into(), "Vendor".into(), "HMD".into(), "2".into());
        let fixed: Mode = (
            "fixed".into(),
            1920,
            1080,
            144.,
            1.,
            vec![1., 2.],
            Properties::from([("is-current".into(), true.to_variant())]),
        );
        let mut adaptive = fixed.clone();
        adaptive.0 = "vrr".into();
        adaptive.6 = Properties::from([("refresh-rate-mode".into(), "variable".to_variant())]);
        let mut slow = adaptive.clone();
        slow.0 = "vrr-60".into();
        slow.3 = 60.;
        let state: State = (
            12,
            vec![
                (
                    id.clone(),
                    vec![fixed, slow, adaptive],
                    Properties::from([
                        ("color-mode".into(), 1u32.to_variant()),
                        ("is-underscanning".into(), false.to_variant()),
                    ]),
                ),
                (
                    lease.clone(),
                    vec![],
                    Properties::from([("is-for-lease".into(), true.to_variant())]),
                ),
            ],
            vec![(-200, 74, 2., 3, true, vec![id], Properties::new())],
            Properties::from([
                ("layout-mode".into(), 2u32.to_variant()),
                ("supports-changing-layout-mode".into(), true.to_variant()),
            ]),
        );
        let result = list(&state);
        assert_eq!(result.len(), 1);
        assert!(result[0].switchable && !result[0].variable);
        let (layout, props) = configuration(&state, "DP-1", true).unwrap();
        assert_eq!(
            layout[0],
            (
                -200,
                74,
                2.,
                3,
                true,
                vec![(
                    "DP-1".into(),
                    "vrr".into(),
                    Properties::from([
                        ("color-mode".into(), 1u32.to_variant()),
                        ("underscanning".into(), false.to_variant())
                    ])
                )]
            )
        );
        assert_eq!(props["layout-mode"].get::<u32>(), Some(2));
        assert_eq!(
            props["monitors-for-lease"].get::<Vec<Id>>(),
            Some(vec![lease])
        );
        assert!(configuration(&state, "unknown", true).is_err());
    }
}
