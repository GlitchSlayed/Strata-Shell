//! Native mode previews run on the owning render thread, between completed presentations.
use super::{Render, RenderMessage, Worker};
use crate::kms::native::modes::ModeUse;
use crate::{presentation::Graphics, state::Smallvil};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};
use std::{
    io,
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use strata_shell::native_display::mode::{Command, Mode as Choice, PREVIEW_SECONDS, control_path};

#[derive(Clone)]
pub(super) struct Request {
    command: Command,
    socket: Arc<UnixDatagram>,
    owner: PathBuf,
}
impl Request {
    fn reply(&self, result: Result<(), String>) -> bool {
        serde_json::to_vec(&result)
            .ok()
            .is_some_and(|bytes| self.socket.send_to(&bytes, &self.owner).is_ok())
    }
}
struct Endpoint {
    socket: Arc<UnixDatagram>,
    path: PathBuf,
}
impl std::os::fd::AsFd for Endpoint {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.socket.as_fd()
    }
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Worker {
    pub(crate) fn install_mode_control(
        &self,
        handle: &LoopHandle<'_, Smallvil>,
        status: &Path,
    ) -> Result<(), super::Error> {
        let path = control_path(status);
        // The compositor already owns the Wayland socket associated with this status file.
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let socket = Arc::new(UnixDatagram::bind(&path)?);
        socket.set_nonblocking(true)?;
        let sender = Arc::downgrade(self.sender.as_ref().unwrap());
        handle
            .insert_source(
                Generic::new(Endpoint { socket, path }, Interest::READ, Mode::Level),
                move |_, endpoint, state| {
                    let mut bytes = [0u8; 1024];
                    if let Ok((n, addr)) = endpoint.socket.recv_from(&mut bytes)
                        && n < bytes.len()
                        && let Some(path) = addr.as_pathname()
                        && let Ok(command) = serde_json::from_slice::<Command>(&bytes[..n])
                    {
                        let request = Request {
                            command,
                            socket: endpoint.socket.clone(),
                            owner: path.to_owned(),
                        };
                        if state.lock.active && !matches!(request.command, Command::Revert) {
                            request.reply(Err("The session is locked".into()));
                        } else if let Some(tx) = sender.upgrade() {
                            let _ = tx.send(RenderMessage::Display(request));
                        }
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| e.error)?;
        Ok(())
    }
}

pub(super) struct Trial {
    owner: PathBuf,
    previous: Choice,
    phase: Phase,
}

enum Phase {
    Preview(Instant),
    Saving,
    Restoring(Instant),
}

impl Trial {
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Preview(end) | Phase::Restoring(end) => Some(end),
            Phase::Saving => None,
        }
    }

    fn check_editable(&self) -> Result<(), super::Error> {
        match self.phase {
            Phase::Preview(_) => Ok(()),
            Phase::Saving => Err("The confirmed mode is being saved".into()),
            Phase::Restoring(_) => Err("The previous display mode is being restored".into()),
        }
    }
}

impl Render {
    fn switch_mode(&mut self, mode: Choice, usage: ModeUse) -> Result<(), super::Error> {
        self.finish_waiting()?;
        let Graphics::Kms(native) = &mut self.backend else {
            return Err("Native output required".into());
        };
        let previous = native.current_mode();
        native.change_mode(mode, usage)?;
        if previous != mode
            && let Some(wake) = &self.mode_changed
        {
            wake.ping();
        }
        if (mode.width, mode.height) == (previous.width, previous.height) {
            return Ok(());
        }
        self.release_client_elements();
        self.last = None;
        self.stage = Default::default();
        self.lock_frames = Default::default();
        self.overlay_texture = Default::default();
        self.output_damage = Default::default();
        self.retained = None;
        self.animate = false;
        self.animation_deadline = None;
        Ok(())
    }
    pub(super) fn expire_mode(&mut self) {
        if self
            .trial
            .as_ref()
            .and_then(Trial::deadline)
            .is_some_and(|end| Instant::now() >= end)
            && let Err(error) = self.restore_trial()
        {
            eprintln!("Cannot restore monitor preview: {error}");
        }
    }

    fn restore_trial(&mut self) -> Result<(), super::Error> {
        let previous = self
            .trial
            .as_ref()
            .ok_or("No active display preview")?
            .previous;
        match self.switch_mode(previous, ModeUse::Restore) {
            Ok(()) => {
                self.trial = None;
                Ok(())
            }
            Err(error) => {
                // A canceled preview stays owned by this worker until the old mode is back.
                self.trial.as_mut().unwrap().phase =
                    Phase::Restoring(Instant::now() + Duration::from_secs(2));
                Err(error)
            }
        }
    }

    fn save_confirmed_mode(
        &mut self,
        request: &Request,
        inbox: &std::sync::Weak<std::sync::mpsc::Sender<RenderMessage>>,
    ) -> Result<(), super::Error> {
        let trial = self
            .trial
            .as_mut()
            .filter(|t| t.owner == request.owner)
            .ok_or("The preview expired or belongs to another editor")?;
        trial.check_editable()?;
        let Graphics::Kms(native) = &self.backend else {
            return Err("Native output required".into());
        };
        let output = native.output().clone();
        let mode = native.current_mode();
        let reply = request.clone();
        let inbox = inbox.clone();
        std::thread::Builder::new()
            .name("strata-display-io".into())
            .spawn(move || {
                let result = strata_shell::config::Config::set_native_mode_if(
                    output.group_key.clone(),
                    mode,
                    || output.validate_mode(mode, ModeUse::Apply),
                )
                .map_err(|e| e.to_string());
                if let Some(tx) = inbox.upgrade() {
                    let _ = tx.send(RenderMessage::ModeSaved(reply, result));
                }
            })?;
        trial.phase = Phase::Saving;
        Ok(())
    }
    pub(super) fn mode_saved(&mut self, request: Request, result: Result<(), String>) {
        if result.is_err() {
            if let Err(error) = self.restore_trial() {
                eprintln!("Cannot restore monitor preview: {error}");
            }
        } else {
            self.trial = None;
        }
        request.reply(result);
    }
    pub(super) fn display_request(
        &mut self,
        request: Request,
        inbox: &std::sync::Weak<std::sync::mpsc::Sender<RenderMessage>>,
    ) {
        self.expire_mode();
        if matches!(request.command, Command::Keep) {
            if let Err(e) = self.save_confirmed_mode(&request, inbox) {
                request.reply(Err(e.to_string()));
            }
            return;
        }
        let preview = matches!(request.command, Command::Preview { .. });
        let result = (|| -> Result<(), super::Error> {
            let Graphics::Kms(native) = &mut self.backend else {
                return Err("Native output required".into());
            };
            match request.command {
                Command::Preview { current, requested } => {
                    if self.trial.is_some() {
                        return Err("Another preview is in progress".into());
                    }
                    if native.current_mode() != current {
                        return Err("Display mode changed. Reopen Displays.".into());
                    }
                    self.switch_mode(requested, ModeUse::Apply)?;
                    self.trial = Some(Trial {
                        owner: request.owner.clone(),
                        previous: current,
                        phase: Phase::Preview(
                            Instant::now() + Duration::from_secs(PREVIEW_SECONDS),
                        ),
                    });
                }
                Command::Keep => unreachable!("confirmation is saved asynchronously"),
                Command::Revert => {
                    let trial = self
                        .trial
                        .as_ref()
                        .filter(|t| t.owner == request.owner)
                        .ok_or("The preview expired or belongs to another editor")?;
                    trial.check_editable()?;
                    self.restore_trial()?;
                }
            }
            Ok(())
        })();
        let accepted = preview && result.is_ok();
        if !request.reply(result.map_err(|e| e.to_string()))
            && accepted
            && let Err(error) = self.restore_trial()
        {
            eprintln!("Cannot restore monitor preview: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unconfirmed_preview_accepts_editor_decisions() {
        let end = Instant::now();
        let mut trial = Trial {
            owner: PathBuf::from("editor"),
            previous: Choice {
                width: 800,
                height: 600,
                refresh_mhz: 60_000,
            },
            phase: Phase::Preview(end),
        };
        assert!(trial.check_editable().is_ok());
        assert_eq!(trial.deadline(), Some(end));
        trial.phase = Phase::Saving;
        assert!(trial.check_editable().is_err());
        assert_eq!(trial.deadline(), None);
        trial.phase = Phase::Restoring(end);
        assert!(trial.check_editable().is_err());
        assert_eq!(trial.deadline(), Some(end));
    }
}
