//! A private Wayland connection lets the authenticated locker own the nested
//! output without exposing session-lock recovery to ordinary desktop clients.
mod output;
use crate::{Smallvil, state::ClientState};
use output::LockedOutput;
use smithay::{
    backend::{input::InputTime, renderer::element::surface::SurfaceTreeSnapshot},
    input::pointer::MotionEvent,
    reexports::wayland_server::{
        Resource,
        protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    },
    utils::SERIAL_COUNTER,
    wayland::session_lock::{
        LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
    },
};
use smithay::{
    output::Output,
    reexports::wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1,
};
use std::collections::HashMap;
use std::{
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, Command},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LockUpdate {
    Unchanged,
    Surface,
    Full,
}

#[derive(Default)]
pub struct Lock {
    pub active: bool,
    pub epoch: u64,
    next_generation: u64,
    owner: Option<ExtSessionLockV1>,
    pending: Option<SessionLocker>,
    outputs: HashMap<Output, LockedOutput>,
    child: Option<Child>,
    retry: Option<Instant>,
}
impl Lock {
    pub(crate) fn needs_service(&self) -> bool {
        self.active || self.child.is_some()
    }

    pub(crate) fn needs_redraw(&self, output: &Output) -> bool {
        self.active && self.outputs.get(output).is_none_or(|head| head.dirty || head.surface_committed)
    }

    pub(crate) fn surface(&self, output: &Output) -> Option<WlSurface> {
        self.outputs.get(output)?.wl_surface().cloned()
    }

    pub(crate) fn scale_for(&self, surface: &WlSurface) -> Option<f64> {
        if !self.active {
            return None;
        }
        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        self.outputs
            .iter()
            .find(|(_, head)| head.wl_surface() == Some(&root))
            .map(|(output, _)| output.current_scale().fractional_scale())
    }

    pub(crate) fn surface_committed(&mut self, root: &WlSurface) {
        if let Some(head) = self
            .outputs
            .values_mut()
            .find(|h| h.wl_surface() == Some(root))
        {
            head.surface_committed = true;
        }
    }

    pub(crate) fn surface_removed(&mut self, surface: &WlSurface) {
        for head in self.outputs.values_mut() {
            head.removed(surface);
        }
    }

    pub(crate) fn invalidate(&mut self) {
        for head in self.outputs.values_mut() {
            head.dirty = true;
        }
    }

    fn next_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        self.next_generation
    }

    fn confirm_if_secure(&mut self) {
        if self.pending.is_some()
            && self.outputs.values().all(|h| h.secure)
            && let Some(lock) = self.pending.take()
            && lock.ext_session_lock().is_alive()
        {
            lock.lock();
        }
    }

    pub(crate) fn prepare(
        &mut self,
        output: &Output,
        force: bool,
        callbacks: &mut crate::frame_callbacks::FrameCallbacks,
    ) -> Option<(u64, LockUpdate, Option<Arc<SurfaceTreeSnapshot>>)> {
        let head = self.outputs.get_mut(output)?;
        head.dirty |= force;
        if !head.dirty && !head.surface_committed {
            return None;
        }
        let surface = head.wl_surface().cloned();
        if let Some(s) = &surface {
            callbacks.surface_tree(s);
        }
        let update = head.update_snapshot(surface.as_ref());
        Some((head.generation, update, head.snapshot()))
    }
}
impl Smallvil {
    pub fn start_locker(&mut self) {
        if self.lock.child.is_some() {
            return;
        }
        let mut spawn = || -> std::io::Result<Child> {
            let (server, client) = UnixStream::pair()?;
            let fd = client.as_raw_fd();
            self.display_handle.insert_client(
                server,
                Arc::new(ClientState {
                    locker: true,
                    ..Default::default()
                }),
            )?;
            let mut cmd = Command::new("swaylock");
            cmd.args(["--config", "/dev/null", "--color", "000000"])
                .env("WAYLAND_SOCKET", fd.to_string())
                .env_remove("DISPLAY");
            // The socket stays CLOEXEC in the compositor and is inherited only by this child.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            cmd.spawn()
        };
        match spawn() {
            Ok(child) => self.lock.child = Some(child),
            Err(e) => eprintln!("Cannot start swaylock: {e}"),
        }
    }
    pub fn poll_locker(&mut self) {
        if let Some(child) = &mut self.lock.child
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            self.lock.child = None;
            self.lock.invalidate();
            self.lock.retry = Some(Instant::now() + Duration::from_secs(2));
        }
        if self.lock.active {
            self.sync_lock_outputs();
            if self
                .lock
                .owner
                .as_ref()
                .is_some_and(|owner| !owner.is_alive())
            {
                self.lock.owner = None;
                self.lock.pending = None;
                for head in self.lock.outputs.values_mut() {
                    head.forget_surface();
                }
            } else {
                for head in self.lock.outputs.values_mut() {
                    if head.surface.as_ref().is_some_and(|s| !s.alive()) {
                        head.forget_surface();
                    }
                }
            }
        }
        if self.lock.active
            && self.lock.owner.is_none()
            && self.lock.child.is_none()
            && self.lock.retry.is_none_or(|t| Instant::now() >= t)
        {
            self.lock.retry = Some(Instant::now() + Duration::from_secs(2));
            self.start_locker();
        }
    }
    pub(crate) fn sync_lock_outputs(&mut self) {
        if !self.lock.active {
            return;
        }
        self.lock
            .outputs
            .retain(|output, _| self.space.outputs().any(|o| o == output));
        for output in self.space.outputs() {
            if !self.lock.outputs.contains_key(output) {
                let generation = self.lock.next_generation();
                self.lock
                    .outputs
                    .insert(output.clone(), LockedOutput::new(generation));
            }
        }
        self.lock.confirm_if_secure();
    }

    pub(crate) fn configure_locker(&mut self, output: &Output) {
        if !self.lock.active {
            return;
        }
        let Some(area) = self.space.output_geometry(output) else {
            return;
        };
        let generation = self.lock.next_generation();
        if let Some(head) = self.lock.outputs.get_mut(output) {
            head.generation = generation;
            head.secure = false;
            head.dirty = true;
            if let Some(surface) = head.surface.as_ref().filter(|s| s.alive()) {
                surface.with_pending_state(|s| {
                    s.size = Some((area.size.w as u32, area.size.h as u32).into())
                });
                surface.send_configure();
                crate::output_scale::notify_tree(
                    surface.wl_surface(),
                    output.current_scale().fractional_scale(),
                );
            }
        }
    }

    /// A completed black fallback is secure even if a client texture could not be imported.
    /// Only a complete tree can serve the client's frame callbacks.
    pub(crate) fn confirm_lock_frame(
        &mut self,
        output: &Output,
        generation: u64,
        complete: bool,
    ) -> bool {
        self.sync_lock_outputs();
        let Some(head) = self
            .lock
            .outputs
            .get_mut(output)
            .filter(|h| h.generation == generation)
        else {
            return false;
        };
        head.secure = true;
        head.tree_presented = complete;
        self.lock.confirm_if_secure();
        complete
    }
}
impl SessionLockHandler for Smallvil {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.lock_manager
    }
    fn lock(&mut self, confirmation: SessionLocker) {
        if self
            .lock
            .owner
            .as_ref()
            .is_some_and(|owner| owner.is_alive())
        {
            return;
        }
        self.shell.cancel_grid_key();
        // A quick unlock must not resurrect pre-lock media feedback.
        self.shell.osd = None;
        self.shell.system.feedback = None;
        self.shell.components.rasters.clear();
        self.shell.components.panel_tree.clear();
        self.finish_switch(false);
        self.lock.active = true;
        self.reset_cursor();
        self.lock.epoch = self.lock.epoch.wrapping_add(1);
        self.lock.owner = Some(confirmation.ext_session_lock().clone());
        self.lock.pending = Some(confirmation);
        self.lock.outputs.clear();
        self.sync_lock_outputs();
        self.app_hold = None;
        self.shell.app_menu = None;
        self.keyboard_edge = None;
        self.shell.screen_keyboard.visible = false;
        self.capture.stop();
        self.capture.pending = None;
        self.shell.recording = false;
        self.shell.capture_ui = None;
        self.shell.super_tap = false;
        self.shell.last_super_tap = None;
        self.gestures = Default::default();
        self.cancel_client_touches();
        self.touch_target = None;
        self.wm_drag_button = None;
        self.intercepted_keys.clear();
        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.unset_grab(self);
        keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        let pointer = self.seat.get_pointer().unwrap();
        let serial = SERIAL_COUNTER.next_serial();
        let time = InputTime::now();
        pointer.unset_grab(self, serial, time);
        pointer.motion(
            self,
            None,
            &MotionEvent {
                location: pointer.current_location(),
                serial,
                time,
            },
        );
        pointer.frame(self);
        self.redraw_outputs();
    }
    fn unlock(&mut self) {
        self.lock.epoch = self.lock.epoch.wrapping_add(1);
        self.lock.active = false;
        self.lock.outputs.clear();
        self.lock.owner = None;
        self.lock.pending = None;
        self.focus_front_window();
        self.shell.invalidate_overlay();
        self.redraw_outputs();
    }
    fn new_surface(&mut self, surface: LockSurface, resource: WlOutput) {
        if self.lock.owner.as_ref() != Some(surface.ext_session_lock()) {
            return;
        }
        let Some(output) = Output::from_resource(&resource) else {
            return;
        };
        self.sync_lock_outputs();
        let Some(head) = self.lock.outputs.get_mut(&output) else {
            return;
        };
        if head.wl_surface().is_some() {
            return;
        }
        let wl = surface.wl_surface().clone();
        head.surface = Some(surface);
        self.configure_locker(&output);
        let keyboard = self.seat.get_keyboard().unwrap();
        if keyboard.current_focus().is_none() || self.pointer_output() == Some(&output) {
            keyboard.set_focus(self, Some(wl), SERIAL_COUNTER.next_serial());
        }
    }
}

#[cfg(test)]
mod tests;
