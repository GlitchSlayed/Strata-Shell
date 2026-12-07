//! Route user-initiated Wayland activation through the originating workspace.
use crate::{Smallvil, workspace_lifetime::STARTUP_TIMEOUT};
use smithay::{
    input::Seat,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::Serial,
    wayland::{
        compositor::with_states,
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
    },
};
use std::{
    sync::{Mutex, Weak},
    time::Instant,
};

#[derive(Clone)]
struct Origin {
    workspace: Weak<()>,
    epoch: u64,
}

pub(super) struct Created(pub Instant);
struct Pending(Mutex<Option<(Origin, Instant, XdgActivationToken)>>);

pub(crate) struct TouchActivation {
    pub surface: WlSurface,
    pub slot: i32,
    pub down: Serial,
    pub up: Option<Serial>,
    pub time: Instant,
}

impl TouchActivation {
    fn matches(&self, serial: Serial, source: Option<&WlSurface>, focus: &WlSurface) -> bool {
        self.time.elapsed() < STARTUP_TIMEOUT
            && (serial == self.down || self.up == Some(serial))
            && self.surface.id().same_client_as(&focus.id())
            && source.is_none_or(|s| s == &self.surface || s == focus)
    }
}

impl Smallvil {
    fn activation_origin(&self) -> Origin {
        Origin {
            workspace: std::sync::Arc::downgrade(
                &self.shell.workspace_lifetimes[self.shell.workspace].identity,
            ),
            epoch: self.lock.epoch,
        }
    }

    fn origin_workspace(&self, origin: &Origin, created: Instant) -> Option<usize> {
        if self.lock.active
            || self.lock.epoch != origin.epoch
            || created.elapsed() >= STARTUP_TIMEOUT
        {
            return None;
        }
        let id = origin.workspace.upgrade()?;
        self.shell
            .workspace_lifetimes
            .iter()
            .position(|l| std::sync::Arc::ptr_eq(&l.identity, &id))
    }

    pub(super) fn pending_activation_workspace(&mut self, surface: &WlSurface) -> Option<usize> {
        let (origin, created, token) = with_states(surface, |s| {
            s.data_map.get::<Pending>()?.0.lock().ok()?.take()
        })?;
        let ws = self.origin_workspace(&origin, created)?;
        self.shell.workspace_lifetimes[ws].finish_token(&token);
        Some(ws)
    }

    pub(crate) fn spawn_activated(
        &mut self,
        command: &mut std::process::Command,
    ) -> std::io::Result<(std::process::Child, XdgActivationToken)> {
        let origin = self.activation_origin();
        let (token, data) = self.activation.create_external_token(None);
        data.user_data.insert_if_missing_threadsafe(|| origin);
        let token = token.clone();
        match command.env("XDG_ACTIVATION_TOKEN", token.as_str()).spawn() {
            Ok(child) => Ok((child, token)),
            Err(error) => {
                self.activation.remove_token(&token);
                Err(error)
            }
        }
    }
}

impl XdgActivationHandler for Smallvil {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation
    }

    fn token_created(&mut self, token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let Some((serial, seat)) = &data.serial else {
            return false;
        };
        if self.lock.active || Seat::from_resource(seat) != Some(self.seat.clone()) {
            return false;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return false;
        };
        let Some(focus) = keyboard.current_focus() else {
            return false;
        };
        if focus.client().map(|client| client.id()) != data.client_id {
            return false;
        }
        let key = self
            .last_client_key
            .as_ref()
            .is_some_and(|(s, surface)| s == serial && surface == &focus);
        let pointer = self
            .seat
            .get_pointer()
            .is_some_and(|p| p.has_grab(*serial) && p.current_focus().as_ref() == Some(&focus));
        let touch = self
            .last_client_touch
            .as_ref()
            .is_some_and(|tap| tap.matches(*serial, data.surface.as_ref(), &focus));
        let focused_source = data.surface.as_ref().is_none_or(|s| s == &focus);
        if !touch && !(focused_source && (key || pointer || keyboard.last_enter() == Some(*serial)))
        {
            return false;
        }
        // At most one outstanding request per client for the same input serial.
        self.activation.retain_tokens(|previous, other| {
            let keep = other.client_id != data.client_id || other.serial != data.serial;
            if !keep {
                for lifetime in &mut self.shell.workspace_lifetimes {
                    lifetime.finish_token(previous);
                }
            }
            keep
        });
        self.shell.workspace_lifetimes[self.shell.workspace].launching(
            crate::workspace_lifetime::Launch::Client,
            token,
            Instant::now(),
        );
        data.user_data
            .insert_if_missing_threadsafe(|| self.activation_origin());
        true
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.activation.remove_token(&token);
        let Some(origin) = data.user_data.get::<Origin>() else {
            return;
        };
        let Some(ws) = self.origin_workspace(origin, data.timestamp) else {
            return;
        };
        let window = self
            .space
            .elements()
            .chain(
                self.shell
                    .parked
                    .iter()
                    .chain(&self.shell.minimized)
                    .flatten()
                    .map(|(w, _)| w),
            )
            .find(|w| w.toplevel().is_some_and(|top| top.wl_surface() == &surface))
            .cloned();
        if let Some(window) = window {
            let source = if self.space.element_location(&window).is_some() {
                Some(self.shell.workspace)
            } else {
                self.shell
                    .parked
                    .iter()
                    .zip(&self.shell.minimized)
                    .position(|(parked, hidden)| {
                        parked
                            .iter()
                            .chain(hidden)
                            .any(|(saved, _)| saved == &window)
                    })
            };
            if let Some(from) = source.filter(|&from| from != ws)
                && !self.shell.sticky.contains(&window)
                && self.modal_family(&window, from).iter().all(|w| {
                    w.user_data()
                        .get::<Created>()
                        .is_some_and(|created| created.0 >= data.timestamp)
                })
            {
                self.relocate_window(&window, from, ws);
            }
            if ws == self.shell.workspace {
                self.activate_selected_window(&window);
            }
            self.shell.workspace_lifetimes[ws].finish_token(&token);
        } else {
            with_states(&surface, |s| {
                s.data_map
                    .insert_if_missing_threadsafe(|| Pending(Mutex::new(None)));
                *s.data_map.get::<Pending>().unwrap().0.lock().unwrap() =
                    Some((origin.clone(), data.timestamp, token));
            });
        }
    }
}
