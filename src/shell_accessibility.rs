//! The AT-SPI monitor owns transport discovery. Wayland dispatch owns semantic state.
mod component;
mod protocol;
mod text;
mod transport;
mod tree;
use crate::{Smallvil, quick_settings::Slider, shell_ui::snapshot::Snapshot};
use gio::{glib, prelude::*};
use protocol::{Objects, Reference, reference};
use smithay::reexports::calloop::{EventLoop, channel};
use std::{cell::RefCell, rc::Rc};
use tree::NULL;

struct Request {
    sender: String,
    serial: u32,
    path: String,
    interface: String,
    method: String,
    args: glib::Variant,
}
enum Message {
    Attach(gio::DBusConnection),
    Embedded(gio::DBusConnection, Reference),
    Query(gio::DBusConnection, Request),
    Detach(gio::DBusConnection),
}

struct Publisher {
    objects: Objects,
    revision: Option<(u64, u64)>,
    locked: bool,
    editor_revision: Option<u64>,
    levels: Option<[Option<(u8, u8)>; 3]>,
    layout: Vec<(
        smithay::output::Output,
        smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        u64,
    )>,
}
impl Publisher {
    fn refresh(&mut self, state: &Smallvil) {
        let outputs = || {
            state.space.outputs().filter_map(|output| {
                Some((
                    output.clone(),
                    state.space.output_geometry(output)?,
                    output.current_scale().fractional_scale().to_bits(),
                ))
            })
        };
        let shell = &state.shell;
        // Device readback can precede the next paint (including on an idle output).
        let levels = (shell.quick_open && !state.lock.active).then(|| {
            [Slider::Volume, Slider::Microphone, Slider::Brightness].map(|slider| {
                slider.display_value(&shell.system.state, shell.slider_drag, shell.audio_limit)
            })
        });
        let editor_revision = shell
            .run_dialog
            .as_ref()
            .map(|dialog| dialog.editor_revision);
        if self.editor_revision == editor_revision
            && self.levels == levels
            && self.locked == state.lock.active
            && self.revision == Some(shell.accessibility_revision())
            && outputs().eq(self.layout.iter().cloned())
        {
            return;
        }
        self.editor_revision = editor_revision;
        self.levels = levels;
        self.layout.clear();
        self.layout.extend(outputs());
        self.locked = state.lock.active;
        self.revision = Some(shell.accessibility_revision());
        self.objects.update(tree::build(Snapshot::capture(state)));
    }
}
fn send_reply(
    bus: &gio::DBusConnection,
    destination: &str,
    serial: u32,
    answer: Result<glib::Variant, (&str, &str)>,
) {
    let reply = gio::DBusMessage::new();
    reply.set_destination(Some(destination));
    reply.set_reply_serial(serial);
    match answer {
        Ok(body) => {
            reply.set_message_type(gio::DBusMessageType::MethodReturn);
            reply.set_body(&body);
        }
        Err((name, message)) => {
            reply.set_message_type(gio::DBusMessageType::Error);
            reply.set_error_name(name);
            reply.set_body(&(message,).to_variant());
        }
    }
    let _ = bus.send_message(&reply, gio::DBusSendMessageFlags::NONE);
}

/// Locate the requested control in the current input surface. Only the selected
/// output needs a semantic snapshot. Application and frame objects have no widget.
fn live_control(
    state: &Smallvil,
    path: &str,
) -> Result<Option<crate::shell_ui::semantics::Node>, &'static str> {
    const MISSING: &str = "org.freedesktop.DBus.Error.UnknownObject";
    if path == tree::ROOT {
        return Ok(None);
    }
    if state.lock.active {
        return Err(MISSING);
    }
    let mut segments = path
        .strip_prefix(tree::ROOT)
        .and_then(|tail| tail.strip_prefix('/'))
        .ok_or(MISSING)?
        .split('/')
        .peekable();
    let name = segments.next().and_then(tree::segment_id).ok_or(MISSING)?;
    let output = state
        .space
        .outputs()
        .find(|output| output.name() == name)
        .ok_or(MISSING)?;
    let geometry = state.space.output_geometry(output).ok_or(MISSING)?;
    if segments.peek().is_none() {
        return Ok(None);
    }
    if !state.has_shell_controls(output) { return Err(MISSING); }
    let mut children = state
        .shell
        .semantic_surfaces((geometry.size.w, geometry.size.h));
    while let Some(segment) = segments.next() {
        let id = tree::segment_id(segment).ok_or(MISSING)?;
        let node = children
            .into_iter()
            .find(|node| node.id == id)
            .ok_or(MISSING)?;
        if segments.peek().is_none() {
            return Ok(Some(node));
        }
        children = node.children;
    }
    Err(MISSING)
}

fn percentage(value: f64, maximum: u8) -> Result<u8, &'static str> {
    if (0.0..=f64::from(maximum)).contains(&value) {
        Ok(value.round() as u8)
    } else {
        Err("org.freedesktop.DBus.Error.InvalidArgs")
    }
}

impl Publisher {
    fn handle(
        &mut self,
        state: &mut Smallvil,
        q: &Request,
    ) -> Result<Option<glib::Variant>, &'static str> {
        if text::is_mutation(&q.interface, &q.method) {
            let item = live_control(state, &q.path)?
                .ok_or("org.freedesktop.DBus.Error.UnknownInterface")?;
            let target = item
                .text_target
                .filter(|_| item.enabled && item.text.is_some())
                .ok_or("org.freedesktop.DBus.Error.UnknownInterface")?;
            if q.interface == text::EDITABLE {
                const INVALID: &str = "org.freedesktop.DBus.Error.InvalidArgs";
                match (target, q.method.as_str()) {
                    (crate::shell_ui::text::TextTarget::RunCommand, "CopyText" | "CutText") => {
                        let (a, b) = q.args.get::<(i32, i32)>().ok_or(INVALID)?;
                        let cut = q.method == "CutText";
                        let accepted = state.copy_command(a..b, cut);
                        if cut {
                            if accepted {
                                self.refresh(state);
                            }
                            return Ok(Some((accepted,).to_variant()));
                        }
                        return accepted.then(|| Some(().to_variant())).ok_or(INVALID);
                    }
                    (crate::shell_ui::text::TextTarget::RunCommand, "PasteText") => {
                        let (at,) = q.args.get::<(i32,)>().ok_or(INVALID)?;
                        let (bus, sender, serial, path) = (
                            self.objects.bus.clone(),
                            q.sender.clone(),
                            q.serial,
                            q.path.clone(),
                        );
                        state.paste_command(
                            at..at,
                            move |state| {
                                live_control(state, &path).is_ok_and(|node| {
                                    node.is_some_and(|node| {
                                        node.enabled && node.text_target == Some(target)
                                    })
                                })
                            },
                            move |accepted| {
                                send_reply(&bus, &sender, serial, Ok((accepted,).to_variant()))
                            },
                        );
                        return Ok(None);
                    }
                    _ => {}
                }
            }
            let Some(edit) = text::edit(&q.method, &q.args)? else {
                return Ok(Some((false,).to_variant()));
            };
            let changed = match target {
                crate::shell_ui::text::TextTarget::RunCommand => state
                    .shell
                    .run_dialog
                    .as_mut()
                    .and_then(|dialog| dialog.edit_accessible(edit)),
            };
            if changed == Some(true) {
                state.shell.invalidate_overlay();
                self.refresh(state);
            }
            return Ok(Some((changed.is_some(),).to_variant()));
        }
        if q.interface == protocol::COMPONENT && q.method == "GrabFocus" {
            q.args
                .get::<()>()
                .ok_or("org.freedesktop.DBus.Error.InvalidArgs")?;
            let item = live_control(state, &q.path)?;
            let Some(item) = item else {
                if q.path == tree::ROOT {
                    return Err("org.freedesktop.DBus.Error.UnknownInterface");
                }
                return Ok(Some((false,).to_variant()));
            };
            let panel_inhibited = matches!(
                item.focus_target,
                Some(crate::shell_ui::semantics::FocusTarget::Panel(_))
            ) && !state.shell.overview
                && state.active_shortcut_inhibitor().is_some();
            let grabbed = if state.adjustment.is_some()
                || state.shell.capture_ui.is_some()
                || state.shell.switcher.is_some()
                || state.shell.layout_chooser.is_some()
                || state.shell.folder_edit.is_some()
                || state.shell.grid_key_press.is_some()
                || panel_inhibited
                || state.shell.slider_drag.is_some()
                || state.shell.tile_drag.is_some()
                || state.shell.preview_drag.is_some()
                || state.seat.get_keyboard().is_some_and(|kb| kb.is_grabbed())
                || state.seat.get_pointer().is_some_and(|p| p.is_grabbed())
            {
                false
            } else if item.focused {
                true
            } else if item
                .focus_target
                .filter(|_| item.enabled)
                .is_some_and(|target| state.focus_shell_control(target))
            {
                // Publish the new input owner before the caller's follow-up state query.
                self.objects.update(tree::build(Snapshot::capture(state)));
                true
            } else {
                false
            };
            return Ok(Some((grabbed,).to_variant()));
        }

        if q.interface == protocol::ACTION && q.method == "DoAction" {
            let (index,) = q
                .args
                .get::<(i32,)>()
                .ok_or("org.freedesktop.DBus.Error.InvalidArgs")?;
            let item = live_control(state, &q.path)?;
            let action = item
                .and_then(|node| node.activation)
                .ok_or("org.freedesktop.DBus.Error.UnknownMethod")?;
            if index != 0 || state.adjustment.is_some() {
                return Ok(Some((false,).to_variant()));
            }
            match action {
                crate::shell_ui::semantics::Activation::Panel(item) => state.activate_panel(item),
                crate::shell_ui::semantics::Activation::Workspace(index) => {
                    if !state.shell.unobstructed_picker()
                        || index.abs_diff(state.shell.workspace) != 1
                        || index >= state.shell.parked.len()
                    {
                        return Ok(Some((false,).to_variant()));
                    }
                    state.switch_workspace(index);
                    state.redraw_outputs();
                }
            }
            return Ok(Some((true,).to_variant()));
        }

        if q.interface == protocol::PROPERTIES && q.method == "Set" {
            let (iface, key, value) = q
                .args
                .get::<(String, String, glib::Variant)>()
                .ok_or("org.freedesktop.DBus.Error.InvalidArgs")?;
            if iface == protocol::VALUE && key == "CurrentValue" {
                let item = live_control(state, &q.path)?
                    .ok_or("org.freedesktop.DBus.Error.UnknownInterface")?;
                let range = item
                    .value
                    .ok_or("org.freedesktop.DBus.Error.UnknownInterface")?;
                let slider = item
                    .value_target
                    .filter(|_| item.enabled)
                    .ok_or("org.freedesktop.DBus.Error.PropertyReadOnly")?;
                if state.adjustment.is_some()
                    || state.shell.capture_ui.is_some()
                    || state.shell.switcher.is_some()
                    || state.shell.layout_chooser.is_some()
                    || state
                        .shell
                        .slider_drag
                        .is_some_and(|(kind, _)| kind == slider)
                {
                    return Err("org.freedesktop.DBus.Error.AccessDenied");
                }
                let percent = percentage(
                    value
                        .get::<f64>()
                        .ok_or("org.freedesktop.DBus.Error.InvalidArgs")?,
                    range.maximum,
                )?;
                let (bus, sender, serial) = (self.objects.bus.clone(), q.sender.clone(), q.serial);
                state
                    .shell
                    .system
                    .set_slider(slider, percent, move |result| {
                        let answer = result
                            .as_ref()
                            .map(|_| ().to_variant())
                            .map_err(|msg| ("org.freedesktop.DBus.Error.Failed", msg.as_str()));
                        send_reply(&bus, &sender, serial, answer);
                    })?;
                return Ok(None);
            }
        }
        self.refresh(state);
        if q.interface == text::TEXT
            && let Some((query, space)) = text::GeometryQuery::parse(&q.method, &q.args)?
        {
            const MISSING: &str = "org.freedesktop.DBus.Error.UnknownObject";
            const NO_TEXT: &str = "org.freedesktop.DBus.Error.UnknownInterface";
            let tree = &self.objects.tree;
            let item = tree.get(&q.path).ok_or(MISSING)?;
            let published = item.text.as_deref().ok_or(NO_TEXT)?;
            let control = item.geometry.ok_or(NO_TEXT)?;
            let translated = control.in_space(space, || tree.get(&item.parent)?.geometry)?;
            let translation = (
                i64::from(translated.0) - i64::from(control.local.0),
                i64::from(translated.1) - i64::from(control.local.1),
            );
            let output_name = q
                .path
                .strip_prefix(tree::ROOT)
                .and_then(|p| p.strip_prefix('/'))
                .and_then(|p| p.split('/').next())
                .and_then(tree::segment_id)
                .ok_or(MISSING)?;
            let (_, output, scale) = self
                .layout
                .iter()
                .find(|(o, _, _)| o.name() == output_name)
                .ok_or(MISSING)?;
            let geometry = match item.text_target.ok_or(NO_TEXT)? {
                crate::shell_ui::text::TextTarget::RunCommand => {
                    let dialog = state.shell.run_dialog.as_ref().ok_or(MISSING)?;
                    dialog.text_geometry(
                        &output_name,
                        (output.size.w, output.size.h),
                        state.shell.theme.run_dialog,
                        f64::from_bits(*scale),
                        &mut state.shell.typography.borrow_mut(),
                    )
                }
            };
            return query.reply(published, &geometry, translation).map(Some);
        }
        self.objects
            .reply(&q.path, &q.interface, &q.method, &q.args)
            .map(Some)
    }
}
pub struct Bridge {
    publisher: Rc<RefCell<Option<Publisher>>>,
    _monitor: Option<transport::Monitor>,
}
impl Bridge {
    pub fn refresh(&self, state: &Smallvil) {
        if let Some(p) = self.publisher.borrow_mut().as_mut() {
            p.refresh(state);
        }
    }
}
pub fn start(
    events: &EventLoop<Smallvil>,
    state: &Smallvil,
    shared_bus: bool,
) -> Result<Bridge, Box<dyn std::error::Error>> {
    let publisher = Rc::new(RefCell::new(None::<Publisher>));
    let address = state.app_session.as_ref().map(|s| s.address().to_string());
    if address.is_none() && !shared_bus {
        return Ok(Bridge {
            publisher,
            _monitor: None,
        });
    }
    let (send, receive) = channel::sync_channel(64);
    let local = publisher.clone();
    events
        .handle()
        .insert_source(receive, move |event, _, state| {
            let channel::Event::Msg(message) = event else {
                return;
            };
            let mut slot = local.borrow_mut();
            match message {
                Message::Attach(bus) => {
                    let Some(name) = bus.unique_name() else {
                        return;
                    };
                    let mut p = Publisher {
                        objects: Objects {
                            bus,
                            name: name.into(),
                            desktop: reference("", NULL),
                            app_id: 0,
                            cache: None,
                            tree: Default::default(),
                        },
                        revision: None,
                        locked: false,
                        editor_revision: None,
                        levels: None,
                        layout: Vec::new(),
                    };
                    p.refresh(state);
                    *slot = Some(p);
                }
                Message::Embedded(bus, desktop) => {
                    if let Some(p) = slot.as_mut().filter(|p| p.objects.bus == bus) {
                        p.objects.embedded(desktop);
                    }
                }
                Message::Detach(bus) => {
                    if slot.as_ref().is_some_and(|p| p.objects.bus == bus) {
                        slot.take();
                    }
                }
                Message::Query(bus, q) => {
                    let answer = slot
                        .as_mut()
                        .filter(|p| p.objects.bus == bus)
                        .ok_or("org.freedesktop.DBus.Error.Disconnected")
                        .and_then(|p| p.handle(state, &q));
                    match answer {
                        Ok(Some(body)) => send_reply(&bus, &q.sender, q.serial, Ok(body)),
                        Err(name) => send_reply(&bus, &q.sender, q.serial, Err((name, name))),
                        Ok(None) => {} // The device worker will acknowledge after readback.
                    }
                }
            }
        })?;
    let monitor = transport::Monitor::start(address, send)?;
    Ok(Bridge {
        publisher,
        _monitor: Some(monitor),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn value_writes_use_whole_percentages_within_the_advertised_range() {
        assert_eq!(percentage(27.5, 100), Ok(28));
        assert_eq!(percentage(0., 100), Ok(0));
        assert_eq!(percentage(153., 153), Ok(153));
        for value in [100.01, -0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(percentage(value, 100).is_err());
        }
    }
}
