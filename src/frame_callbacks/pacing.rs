//! Pace ready Wayland clients against the output that rendered their snapshot.
use super::FrameCallbacks;
use crate::{
    Smallvil,
    output_timing::{CallbackClock, DEFAULT_REFRESH, frame_period},
};
use smithay::{
    desktop::Window,
    output::{Output, WeakOutput},
    reexports::calloop::{
        Dispatcher, RegistrationToken,
        timer::{TimeoutAction, Timer},
    },
};
use std::{cell::RefCell, rc::Rc, time::Instant};

#[derive(Default)]
struct Ready {
    callbacks: FrameCallbacks,
    epoch: u64,
    last_release: Option<Instant>,
    last_output: Option<WeakOutput>,
    scheduled_output: Option<WeakOutput>,
    timer: Option<RegistrationToken>,
}

impl Ready {
    fn deadline(&self, output: &Output) -> Option<Instant> {
        let rate = output.current_mode().map_or(DEFAULT_REFRESH, |m| m.refresh);
        self.last_release.map(|last| last + frame_period(rate))
    }

    fn release(&mut self, state: &Smallvil, now: Instant) {
        let callbacks = std::mem::take(&mut self.callbacks);
        let output = self.scheduled_output.take();
        if self.epoch == state.lock.epoch && callbacks.presented(now - state.start_time) {
            self.last_release = Some(now);
            self.last_output = output;
        }
    }
}

#[derive(Clone)]
pub(crate) struct OutputCallbacks {
    output: Output,
    queue: CallbackQueue,
}

impl OutputCallbacks {
    pub fn new(output: &Output) -> Self {
        Self {
            output: output.clone(),
            queue: CallbackQueue::new(),
        }
    }

    pub fn completed(&self, callbacks: FrameCallbacks, state: &Smallvil, clock: CallbackClock) {
        self.queue
            .enqueue(&self.output, callbacks, state, clock, false);
    }

    // Dispatch owns this window-local queue. A spanning window and its previews can
    // complete on several workers. The queue holds only weak references to outputs.
    pub(super) fn window_completed(
        &self,
        window: &Window,
        callbacks: FrameCallbacks,
        state: &Smallvil,
        clock: CallbackClock,
    ) {
        window
            .user_data()
            .get_or_insert(CallbackQueue::new)
            .enqueue(&self.output, callbacks, state, clock, true);
    }

    pub(super) fn window_clock_exists(window: &Window) -> bool {
        window.user_data().get::<CallbackQueue>().is_some()
    }

    pub(super) fn mapped(&self, state: &Smallvil) -> bool {
        state.space.outputs().any(|output| output == &self.output)
    }

    pub fn mode_changed(&self, state: &Smallvil) {
        self.queue.mode_changed(&self.output, state);
        // Also rearm a pending presentation from this controller if another monitor
        // has since disconnected. Mode changes are rare compared with presentations.
        for window in state.space.elements().chain(
            state
                .shell
                .parked
                .iter()
                .chain(&state.shell.minimized)
                .flatten()
                .map(|(w, _)| w),
        ) {
            if let Some(queue) = window.user_data().get::<CallbackQueue>() {
                queue.mode_changed(&self.output, state);
            }
        }
    }
}

#[derive(Clone)]
struct CallbackQueue {
    ready: Rc<RefCell<Ready>>,
    timer: Dispatcher<'static, Timer, Smallvil>,
}

impl CallbackQueue {
    fn new() -> Self {
        let ready = Rc::new(RefCell::new(Ready::default()));
        let pending = ready.clone();
        let timer = Dispatcher::new(Timer::immediate(), move |_, _, state: &mut Smallvil| {
            let mut ready = pending.borrow_mut();
            ready.timer = None;
            ready.release(state, Instant::now());
            TimeoutAction::Drop
        });
        Self { ready, timer }
    }

    fn enqueue(
        &self,
        output: &Output,
        callbacks: FrameCallbacks,
        state: &Smallvil,
        mut clock: CallbackClock,
        shared: bool,
    ) {
        if callbacks.is_empty() {
            return;
        }
        let mut ready = self.ready.borrow_mut();
        if ready.epoch != state.lock.epoch {
            if let Some(token) = ready.timer.take() {
                state.loop_handle.remove(token);
            }
            ready.scheduled_output = None;
            ready.epoch = state.lock.epoch;
            ready.callbacks = FrameCallbacks::default();
            ready.last_release = None;
            ready.last_output = None;
        }
        if shared {
            if !ready.callbacks.merge_presentations(callbacks) {
                return;
            }
            if ready
                .last_output
                .as_ref()
                .is_some_and(|last| last != output)
            {
                // Two nearly simultaneous page flips on different CRTCs do not represent
                // two periods on the client's clock. Either visible output can advance it.
                clock = CallbackClock::Timer;
            }
        } else {
            ready.callbacks.merge(callbacks);
        }
        self.schedule(output, &mut ready, state, clock, shared);
    }

    fn mode_changed(&self, output: &Output, state: &Smallvil) {
        let mut ready = self.ready.borrow_mut();
        if ready.timer.is_some()
            && ready
                .scheduled_output
                .as_ref()
                .is_none_or(|scheduled| scheduled == output)
        {
            self.schedule(output, &mut ready, state, CallbackClock::Timer, false);
        }
    }

    fn schedule(
        &self,
        output: &Output,
        ready: &mut Ready,
        state: &Smallvil,
        clock: CallbackClock,
        shared: bool,
    ) {
        let handle = &state.loop_handle;
        let now = Instant::now();
        let next = match clock {
            CallbackClock::Timer => ready.deadline(output).filter(|next| *next > now),
            CallbackClock::PageFlip => None,
        };
        if shared {
            if let Some(next) = next
                && ready.timer.is_some()
                && self
                    .timer
                    .as_source_ref()
                    .current_deadline()
                    .is_some_and(|armed| armed <= next)
            {
                return;
            }
            ready.scheduled_output = Some(output.downgrade());
        }
        let Some(next) = next else {
            if let Some(token) = ready.timer.take() {
                handle.remove(token);
            }
            ready.release(state, now);
            return;
        };
        if ready.timer.is_some() && self.timer.as_source_ref().current_deadline() == Some(next) {
            return;
        }
        self.timer.as_source_mut().set_deadline(next);
        let armed = match ready.timer {
            Some(token) => handle.update(&token).map(|()| token),
            None => handle.register_dispatcher(self.timer.clone()),
        };
        match armed {
            Ok(token) => ready.timer = Some(token),
            Err(error) => {
                eprintln!("Could not schedule frame callbacks: {error}");
                if let Some(token) = ready.timer.take() {
                    handle.remove(token);
                }
                ready.release(state, now);
            }
        }
    }
}
