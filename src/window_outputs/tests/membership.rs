//! Compare wl_surface output events with the placement of a real client tree.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{Event as ScaleEvent, WpFractionalScaleV1},
};

pub(super) type ScaleManager = WpFractionalScaleManagerV1;
delegate_noop!(Client: ignore ScaleManager);

#[derive(Clone, Default, Debug)]
pub(super) struct MonitorEvents {
    pub root: u32,
    pub popup: u32,
    pub child: u32,
    pub unassigned: u32,
    scale_events: usize,
    names: BTreeMap<u32, String>,
    entered: BTreeMap<u32, BTreeSet<u32>>,
    changes: usize,
    fractional: BTreeMap<u32, u32>,
    integer: BTreeMap<u32, i32>,
}

impl Dispatch<wl_output::WlOutput, ()> for Client {
    fn event(
        s: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            s.monitors.names.insert(output.id().protocol_id(), name);
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for Client {
    fn event(
        s: &mut Self,
        surface: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_surface::Event;
        let id = surface.id().protocol_id();
        let m = &mut s.monitors;
        match event {
            Event::Enter { output } => {
                assert!(
                    m.entered
                        .entry(id)
                        .or_default()
                        .insert(output.id().protocol_id())
                );
                m.changes += 1;
            }
            Event::Leave { output } => {
                assert!(
                    m.entered
                        .entry(id)
                        .or_default()
                        .remove(&output.id().protocol_id())
                );
                m.changes += 1;
            }
            Event::PreferredBufferScale { factor } => {
                m.scale_events += 1;
                m.integer.insert(id, factor);
            }
            _ => {}
        }
    }
}

impl Dispatch<WpFractionalScaleV1, u32> for Client {
    fn event(
        s: &mut Self,
        _: &WpFractionalScaleV1,
        event: ScaleEvent,
        surface: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ScaleEvent::PreferredScale { scale } = event {
            s.monitors.scale_events += 1;
            s.monitors.fractional.insert(*surface, scale);
        }
    }
}

impl MonitorEvents {
    fn check(&self, id: u32, names: &[&str], scale: u32) {
        let entered: BTreeSet<_> = self
            .entered
            .get(&id)
            .into_iter()
            .flatten()
            .map(|o| self.names[o].as_str())
            .collect();
        assert_eq!(entered, names.iter().copied().collect(), "surface {id}");
        assert_eq!(self.fractional[&id], scale);
        assert_eq!(
            self.integer.get(&id).copied().unwrap_or(1),
            scale.div_ceil(120) as i32
        );
    }
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn floating_popup_and_oversized_fullscreen_report_the_visible_monitors() {
    with_desktop(|state, _, sample| {
        sample(state, None);
        sample(state, Some(Request::WatchOutputs));
        let window = state.space.elements().next().unwrap().clone();
        let mut refresh = |state: &mut Smallvil, req| {
            if let Some(req) = req {
                sample(state, Some(req));
            }
            state.refresh_window_scales(false);
            state.refresh_output_membership();
            sample(state, Some(Request::Sync)).monitors
        };

        state.set_window_position(&window, (40, 50).into());
        let m = refresh(state, Some(Request::MapLeftPopup));
        m.check(m.root, &["primary"], 120);
        m.check(m.popup, &["primary", "secondary"], 120);

        // Only eight pixels at the left of the popup's surface are outside its xdg geometry.
        // The surface begins at x=-4 while the popup geometry begins at x=4.
        state.set_window_position(&window, (164, 50).into());
        let m = refresh(state, None);
        m.check(m.popup, &["primary", "secondary"], 120);
        state.set_window_position(&window, (168, 50).into());
        let m = refresh(state, None);
        m.check(m.popup, &["primary"], 120);

        state.set_window_position(&window, (-200, 50).into());
        let m = refresh(state, Some(Request::WideBuffer));
        m.check(m.root, &["primary", "secondary"], 120);
        let m = refresh(state, Some(Request::Full(1)));
        m.check(m.root, &["secondary"], 150);
        m.check(m.popup, &[], 150);
        assert_eq!(refresh(state, None).changes, m.changes);
        let m = refresh(state, Some(Request::Full(0)));
        m.check(m.root, &["primary"], 120);
        m.check(m.popup, &[], 120);
        let m = refresh(state, Some(Request::Leave));
        m.check(m.root, &["primary", "secondary"], 120);
        m.check(m.popup, &["secondary"], 120);
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn retained_surfaces_follow_the_surviving_output_and_workspace_restore() {
    with_desktop(|state, [primary, secondary], sample| {
        sample(state, None);
        sample(state, Some(Request::WatchOutputs));
        let window = state.space.elements().next().unwrap().clone();
        state.set_window_position(&window, (-440, 50).into());
        sample(state, Some(Request::MapSubsurface));
        sample(state, Some(Request::MapPopup));

        let mut refresh = |state: &mut Smallvil, changed| {
            state.refresh_window_scales(changed);
            state.refresh_output_membership();
            sample(state, Some(Request::Sync)).monitors
        };
        let check_tree = |m: &MonitorEvents, names: &[&str], scale| {
            for id in [m.root, m.child, m.popup] {
                m.check(id, names, scale);
            }
        };
        let m = refresh(state, false);
        check_tree(&m, &["secondary"], 150);
        m.check(m.unassigned, &[], 120);

        state.space.unmap_output(&secondary);
        state.set_window_position(&window, (300, 50).into());
        let m = refresh(state, false);
        check_tree(&m, &["primary"], 120);
        assert_eq!(refresh(state, false).scale_events, m.scale_events);

        primary.change_current_state(None, None, Some(Scale::Fractional(1.5)), None);
        state.set_window_position(&window, (100, 50).into());
        let m = refresh(state, true);
        check_tree(&m, &["primary"], 180);
        m.check(m.unassigned, &[], 180);
        assert_eq!(refresh(state, true).scale_events, m.scale_events);

        state.space.map_output(&secondary, (-640, -120));
        let m = refresh(state, false);
        check_tree(&m, &["primary"], 180);
        m.check(m.unassigned, &[], 180);
        state.space.unmap_elem(&window);
        state.shell.parked[0].push((window.clone(), (-440, 50).into()));
        secondary.change_current_state(None, None, Some(Scale::Fractional(1.75)), None);
        let m = refresh(state, true);
        check_tree(&m, &[], 210);

        state.shell.parked[0].pop().unwrap();
        state.space.map_element(window, (100, 50), false);
        let m = refresh(state, false);
        check_tree(&m, &["primary"], 180);
        m.check(m.unassigned, &[], 180);
        assert_eq!(refresh(state, false).scale_events, m.scale_events);
    });
}

#[test]
#[ignore = "profiles scale dispatch with socket-backed Wayland windows"]
fn profile_scale_dispatch() {
    use std::cell::Cell;
    use std::hint::black_box;

    // The preceding implementation looked up each surface independently on a scale
    // edit and searched Space for the location of every window on ordinary refresh.
    struct PreviousScale(Cell<f64>);
    fn previous(state: &Smallvil, edit: bool) {
        if edit {
            for surface in state.compositor_state.surfaces() {
                crate::output_scale::notify(
                    surface,
                    state
                        .surface_output_scale(surface)
                        .unwrap_or(state.output_scale),
                );
            }
        }
        for window in state.space.elements() {
            let scale = state
                .window_output(window)
                .unwrap()
                .current_scale()
                .fractional_scale();
            window
                .user_data()
                .insert_if_missing(|| PreviousScale(Cell::new(0.)));
            if window
                .user_data()
                .get::<PreviousScale>()
                .unwrap()
                .0
                .replace(scale)
                != scale
            {
                window.with_surfaces(|surface, states| {
                    crate::output_scale::notify_state(surface, states, scale)
                });
            }
        }
    }

    with_desktop(|state, _, sample| {
        sample(state, None);
        let initial = state.space.elements().next().unwrap().clone();
        let location = state.window_location(&initial).unwrap();
        state.space.unmap_elem(&initial);
        for count in [0, 1, 16, 64] {
            if count == 1 {
                state.space.map_element(initial.clone(), location, false);
            }
            while state.space.elements().len() < count {
                sample(state, Some(Request::SecondWindow));
            }
            let stack: Vec<_> = state.space.elements().cloned().collect();
            for (i, w) in stack.iter().enumerate() {
                state.set_window_position(w, (if i % 2 == 0 { 240 } else { -400 }, 50).into());
            }
            for edit in [false, true] {
                previous(state, edit);
                state.refresh_window_scales(edit);
                let repeats = if edit { 32 } else { 128 };
                for round in 0..7 {
                    for revised in [round % 2 == 0, round % 2 != 0] {
                        let start = Instant::now();
                        for _ in 0..repeats {
                            if revised {
                                state.refresh_window_scales(black_box(edit));
                            } else {
                                previous(state, black_box(edit));
                            }
                        }
                        let ns = start.elapsed().as_nanos() / repeats;
                        println!("scale_dispatch,{count},{edit},{revised},{round},{ns}");
                    }
                }
            }
        }
    });
}

#[test]
#[ignore = "requires an isolated desktop test session"]
fn cable_changes_update_the_entire_client_tree_at_fractional_scale() {
    with_desktop(|state, [primary, secondary], sample| {
        sample(state, None);
        sample(state, Some(Request::WatchOutputs));
        let window = state.space.elements().next().unwrap().clone();
        state.set_window_position(&window, (-440, 50).into());
        sample(state, Some(Request::MapSubsurface));
        sample(state, Some(Request::MapPopup));
        state.refresh_window_scales(false);
        state.refresh_output_membership();

        let mut check = |state: &mut Smallvil, names: &[&str], scale| {
            let m = sample(state, Some(Request::Sync)).monitors;
            for id in [m.root, m.popup, m.child] {
                m.check(id, names, scale);
            }
            (m.changes, m.scale_events)
        };
        check(state, &["secondary"], 150);
        state.recover_outputs(vec![secondary.clone()]);
        let changes = check(state, &["primary"], 120);
        state.recover_outputs(vec![secondary.clone()]);
        assert_eq!(check(state, &["primary"], 120), changes);
        state.recover_outputs(vec![primary.clone(), secondary]);
        check(state, &[], 120);
        state.recover_outputs(vec![primary]);
        check(state, &["secondary"], 150);
        state.recover_outputs(Vec::new());
        check(state, &["secondary"], 150);
    });
}
