//! Short-lived reasons to keep otherwise empty dynamic workspaces.
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const DIALOG_GRACE: Duration = Duration::from_secs(1);
pub(crate) const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

pub enum Launch {
    Client,
    Process {
        pid: u32,
        exit_success: Arc<OnceLock<bool>>,
    },
    Desktop {
        app_id: String,
        helper: u32,
    },
}

impl Launch {
    pub fn process(mut child: std::process::Child) -> Self {
        let exit_success = Arc::new(OnceLock::new());
        let launch = Self::Process {
            pid: child.id(),
            exit_success: exit_success.clone(),
        };
        std::thread::spawn(move || {
            let _ = exit_success.set(child.wait().is_ok_and(|status| status.success()));
        });
        launch
    }
}

#[derive(Default)]
pub struct Lifetime {
    pub identity: std::sync::Arc<()>,
    dialog_until: Option<Instant>,
    launches: Vec<(
        Launch,
        Instant,
        smithay::wayland::xdg_activation::XdgActivationToken,
    )>,
}

impl Lifetime {
    pub fn removed_window(&mut self, dialog: bool, now: Instant) {
        self.dialog_until = dialog.then(|| now + DIALOG_GRACE);
    }

    pub fn launching(
        &mut self,
        launch: Launch,
        token: smithay::wayland::xdg_activation::XdgActivationToken,
        now: Instant,
    ) {
        self.launches.push((launch, now + STARTUP_TIMEOUT, token));
    }

    pub fn refresh(&mut self, now: Instant) {
        self.launches.retain(|(launch, until, _)| {
            *until > now
                && match launch {
                    Launch::Process { exit_success, .. } => exit_success.get() != Some(&false),
                    Launch::Desktop { .. } | Launch::Client => true,
                }
        });
    }

    pub fn held(&self, now: Instant) -> bool {
        self.dialog_until.is_some_and(|until| until > now) || !self.launches.is_empty()
    }

    fn finish(&mut self, matches: impl Fn(&Launch) -> bool) -> bool {
        if let Some(i) = self
            .launches
            .iter()
            .position(|(launch, _, _)| matches(launch))
        {
            self.launches.remove(i);
            true
        } else {
            false
        }
    }

    pub fn finish_token(&mut self, token: &smithay::wayland::xdg_activation::XdgActivationToken) {
        self.launches.retain(|(_, _, pending)| pending != token);
    }

    pub fn take_process(&mut self, pid: u32) -> bool {
        self.finish(|launch| {
            matches!(launch, Launch::Process { pid: candidate, exit_success }
            if *candidate == pid && exit_success.get().is_none())
        })
    }

    pub fn finish_desktop_launch(&mut self, id: &str) -> bool {
        self.finish(|launch| matches!(launch, Launch::Desktop { app_id, .. } if app_id == id))
    }

    pub fn finish_helper(&mut self, pid: u32) -> bool {
        self.finish(|launch| matches!(launch, Launch::Desktop { helper, .. } if *helper == pid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successful_launcher_exit_keeps_only_its_own_token_pending() {
        let now = Instant::now();
        let mut state = Lifetime::default();
        let token =
            |s: &str| smithay::wayland::xdg_activation::XdgActivationToken::from(s.to_string());
        for (pid, id) in [(7, "first"), (8, "second")] {
            state.launching(
                Launch::Process {
                    pid,
                    exit_success: Arc::new(OnceLock::from(true)),
                },
                token(id),
                now,
            );
        }
        state.refresh(now);
        assert!(!state.take_process(7));
        state.finish_token(&token("first"));
        state.finish_token(&token("first"));
        assert!(state.held(now));
        state.finish_token(&token("second"));
        assert!(!state.held(now));
    }

    #[test]
    fn expiry_exit_and_the_last_window_control_retention() {
        let now = Instant::now();
        let mut state = Lifetime::default();
        state.removed_window(true, now);
        assert!(state.held(now + Duration::from_millis(999)));
        assert!(!state.held(now + DIALOG_GRACE));
        state.removed_window(false, now);
        assert!(!state.held(now));
        let exit_success = Arc::new(OnceLock::new());
        state.launching(
            Launch::Process {
                pid: 42,
                exit_success: exit_success.clone(),
            },
            "process".to_string().into(),
            now,
        );
        assert!(!state.finish_desktop_launch("test"));
        assert!(!state.take_process(43));
        exit_success.set(false).unwrap();
        assert!(!state.take_process(42));
        state.refresh(now);
        assert!(!state.held(now));
        for helper in 10..13 {
            state.launching(
                Launch::Desktop {
                    app_id: "test".into(),
                    helper,
                },
                helper.to_string().into(),
                now,
            );
        }
        assert!(state.finish_helper(11));
        assert!(!state.finish_helper(11));
        assert!(state.finish_desktop_launch("test"));
        assert!(state.held(now));
        state.refresh(now + STARTUP_TIMEOUT);
        assert!(!state.held(now + STARTUP_TIMEOUT));
    }
}
