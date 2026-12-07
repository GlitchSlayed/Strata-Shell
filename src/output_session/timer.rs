//! Dispatch deadlines shared by all logical outputs in a session.
use crate::{
    Smallvil,
    frame_callbacks::pacing::OutputCallbacks,
    output_timing::{DEFAULT_REFRESH, frame_period, update_nested_mode},
    presentation::Host,
};
use smithay::{
    output::Output,
    reexports::calloop::{
        EventLoop, LoopHandle, RegistrationToken,
        timer::{TimeoutAction, Timer},
    },
};
use std::time::{Duration, Instant};

const SERVICE_PERIOD: Duration = Duration::from_millis(100);

/// Only native sessions with a working settings-reply source can sleep indefinitely.
pub(crate) struct ServiceTimer {
    settings_wake: bool,
    token: Option<RegistrationToken>,
    parked: bool,
}

impl ServiceTimer {
    pub(crate) fn new(settings_wake: bool) -> Self {
        Self {
            settings_wake,
            token: None,
            parked: false,
        }
    }

    pub(super) fn register(&mut self, token: RegistrationToken) {
        self.token = Some(token);
    }

    pub(crate) fn update(
        &mut self,
        handle: &LoopHandle<'_, Smallvil>,
        all_offline: bool,
        locker: bool,
    ) -> smithay::reexports::calloop::Result<()> {
        let Some(token) = &self.token else {
            return Ok(());
        };
        let park = self.settings_wake && all_offline && !locker;
        if park != self.parked {
            if park {
                handle.disable(token)?;
            } else {
                handle.enable(token)?;
            }
            self.parked = park;
        }
        Ok(())
    }
}

fn next_capture_check(now: Instant, due: Instant, refresh: i32) -> Instant {
    if due > now {
        due
    } else {
        now + frame_period(refresh)
    }
}

pub(super) fn install(
    event_loop: &EventLoop<Smallvil>,
    first: &Output,
    host: &Host,
    callbacks: &OutputCallbacks,
) -> Result<RegistrationToken, Box<dyn std::error::Error>> {
    let nested =
        matches!(host, Host::Nested(_)).then(|| (first.clone(), host.clone(), callbacks.clone()));
    let mut service_at = Instant::now();
    let token = event_loop
        .handle()
        .insert_source(Timer::immediate(), move |_, _, state| {
            let now = Instant::now();
            let service_due = now >= service_at;
            let mut settings_changed = false;
            if service_due {
                service_at = now + SERVICE_PERIOD;
                state.poll_locker();
                settings_changed = state.apply_output_settings();
                if state.lock.active {
                    // Scheduled colour changes also affect a lock surface with no client damage.
                    state.refresh_night_light();
                } else if state.offline_outputs.len() < state.output_hosts.len() {
                    crate::shell::Shell::dispatch_desktop_events();
                }
                if let Some((out, host, callbacks)) = &nested
                    && let Some(mode) = out.current_mode()
                    && update_nested_mode(out, mode.size, host.refresh())
                {
                    callbacks.mode_changed(state);
                }
            }

            let mut next = service_at;
            let recording = state.capture.recording_deadline();
            for (output, host) in &state.output_hosts {
                let capture = recording.filter(|_| state.has_shell_controls(output));
                let service =
                    service_due && (settings_changed || state.output_needs_scene_redraw(output));
                if service || capture.is_some_and(|due| due <= now) {
                    host.redraw();
                }
                if let Some(due) = capture {
                    let rate = output
                        .current_mode()
                        .map_or(DEFAULT_REFRESH, |mode| mode.refresh);
                    next = next.min(next_capture_check(now, due, rate));
                }
            }
            TimeoutAction::ToInstant(next)
        })?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_settings_wake_and_active_locker_keep_service_registered() {
        let event_loop = EventLoop::<Smallvil>::try_new().unwrap();
        let handle = event_loop.handle();
        for settings_wake in [true, false] {
            let mut service = ServiceTimer::new(settings_wake);
            let token = handle
                .insert_source(Timer::immediate(), |_, _, _| {
                    TimeoutAction::ToDuration(SERVICE_PERIOD)
                })
                .unwrap();
            service.register(token);
            for (offline, locker) in [(true, false), (true, true), (true, false), (false, false)] {
                service.update(&handle, offline, locker).unwrap();
                assert_eq!(service.parked, settings_wake && offline && !locker);
            }
            handle.remove(token);
        }
    }

    #[test]
    fn recording_waits_for_the_encoder_deadline_and_bounds_an_overdue_retry() {
        let now = Instant::now();
        let due = now + Duration::from_millis(65);
        for refresh in [0, 59940, 144000] {
            assert_eq!(next_capture_check(now, due, refresh), due);
            assert_eq!(
                next_capture_check(now, now, refresh) - now,
                frame_period(refresh)
            );
            assert_eq!(
                next_capture_check(due, now, refresh) - due,
                frame_period(refresh)
            );
        }
    }
}
